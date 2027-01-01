use crate::{BLOCK, Device, PROBES, REQUEST, ROUNDS, Room, Samples, host::Service, session::Role};
use anyhow::Result;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, body::Incoming, header, server::conn::http1, service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::json;
use std::{
    convert::Infallible,
    net::{IpAddr, Ipv4Addr, TcpListener},
    sync::Arc,
};
use tokio::{sync::Semaphore, time::timeout};

type Reply = Response<Full<Bytes>>;

pub(crate) async fn listen(listener: TcpListener, service: &Arc<Service>) -> Result<&'static str> {
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let slots = Arc::new(Semaphore::new(24));
    loop {
        let (stream, remote) = listener.accept().await?;
        let IpAddr::V4(ip) = remote.ip() else {
            continue;
        };
        if !service.adapter.permits(ip) {
            continue;
        }
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let service = service.clone();
        let _ = stream.set_nodelay(true);
        tokio::spawn(async move {
            let _slot = slot;
            let handler = service_fn(move |request| {
                let service = service.clone();
                async move {
                    let reply = timeout(REQUEST, route(&service, ip, request))
                        .await
                        .unwrap_or(Err(408))
                        .unwrap_or_else(empty);
                    Ok::<_, Infallible>(reply)
                }
            });
            let connection = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(REQUEST)
                .max_headers(48)
                .max_buf_size(32 * 1024)
                .serve_connection(TokioIo::new(stream), handler);
            let _ = connection.await;
        });
    }
}

fn reply(status: u16, mime: &str, content: impl Into<Bytes>) -> Reply {
    let bytes = content.into();
    Response::builder().status(status)
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "no-store, no-transform")
        .header("X-Rusty-Speed", "1")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "same-origin")
        .header("Cross-Origin-Resource-Policy", "same-origin")
        .header("Content-Security-Policy", "default-src 'none'; connect-src 'self'; script-src 'self'; style-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")
        .body(Full::new(bytes)).expect("static response headers")
}

fn empty(code: u16) -> Reply {
    reply(code, "application/octet-stream", Bytes::new())
}

async fn route(service: &Service, ip: Ipv4Addr, request: Request<Incoming>) -> Result<Reply, u16> {
    let (parts, mut body) = request.into_parts();
    let headers = &parts.headers;
    let get = |key: header::HeaderName| headers.get(key).and_then(|h| h.to_str().ok());
    if get(header::HOST) != Some(service.authority.as_str())
        || headers.get_all(header::HOST).iter().count() != 1
        || parts.uri.authority().is_some()
        || parts.uri.query().is_some()
        || headers.contains_key(header::TRANSFER_ENCODING)
        || headers.contains_key(header::CONTENT_ENCODING)
    {
        return Err(400);
    }
    let path = parts.uri.path();
    let size = get(header::CONTENT_LENGTH)
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| 400u16)?;
    if service.desktop && parts.method == Method::GET && size == 0 {
        return match path {
            "/" => Ok(reply(
                200,
                "text/html; charset=utf-8",
                include_str!("phone.html"),
            )),
            "/phone.css" => Ok(reply(
                200,
                "text/css; charset=utf-8",
                include_str!("phone.css"),
            )),
            "/phone.js" => Ok(reply(
                200,
                "text/javascript; charset=utf-8",
                include_str!("phone.js"),
            )),
            _ => Err(404),
        };
    }
    if parts.method != Method::POST
        || get(header::ORIGIN).and_then(|v| v.strip_prefix("http://")) != Some(&service.authority)
        || headers.get_all(header::ORIGIN).iter().count() != 1
        || headers.get_all(header::AUTHORIZATION).iter().count() != 1
    {
        return Err(403);
    }
    let key = get(header::AUTHORIZATION)
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| v.len() == 48)
        .ok_or(401u16)?;
    if path == "/v1/up" {
        if size != BLOCK {
            return Err(413);
        }
        {
            let mut state = service.session.lock().unwrap();
            let run = state
                .active
                .as_mut()
                .filter(|r| r.matches(ip, key))
                .ok_or(403u16)?;
            if run.downloads != ROUNDS || run.uploads >= ROUNDS || run.receiving {
                return Err(409);
            }
            run.receiving = true;
        }
        // Drain, don't buffer or persist an uploaded block. No acknowledgment
        // unless every byte arrived and the same test is still in progress.
        let mut left = BLOCK;
        while let Some(frame) = body.frame().await {
            let bytes = frame.map_err(|_| 400u16)?.into_data().map_err(|_| 400u16)?;
            left = left.checked_sub(bytes.len()).ok_or(413u16)?;
        }
        let mut state = service.session.lock().unwrap();
        let run = state
            .active
            .as_mut()
            .filter(|r| r.matches(ip, key))
            .ok_or(403u16)?;
        if left != 0 {
            return Err(400);
        }
        run.receiving = false;
        run.uploads += 1;
        return Ok(empty(200));
    }
    if size > 2048 {
        return Err(413);
    }
    let data = Limited::new(body, 2048)
        .collect()
        .await
        .map_err(|_| 400u16)?
        .to_bytes();
    control(service, ip, path, key, &data)
}

fn control(
    service: &Service,
    ip: Ipv4Addr,
    path: &str,
    key: &str,
    data: &[u8],
) -> Result<Reply, u16> {
    let mut state = service.session.lock().unwrap();
    if state.closed {
        return Err(410);
    }
    let json_reply = |value: serde_json::Value| reply(200, "application/json", value.to_string());
    match path {
        "/v1/begin" if key == service.identity.id => {
            let device: Device = serde_json::from_slice(data).map_err(|_| 400u16)?;
            let ticket = state.begin_incoming(ip, device).map_err(|_| 409u16)?;
            return Ok(reply(200, "text/plain", ticket));
        }
        "/v1/join" if service.desktop => {
            let name: String = serde_json::from_slice(data).map_err(|_| 400u16)?;
            let key = state.join(ip, key, name).map_err(|_| 403u16)?;
            return Ok(json_reply(json!({
                "key": key, "block": BLOCK, "rounds": ROUNDS, "probes": PROBES,
                "station": service.identity.device.name, "timeout": REQUEST.as_millis(),
            })));
        }
        "/v1/poll" | "/v1/measure" | "/v1/leave" if service.desktop => {
            let id = state.browser(ip, key).ok_or(403u16)?;
            if path == "/v1/leave" {
                state.disconnect(&id);
                return Ok(empty(200));
            }
            if path == "/v1/measure" {
                let room: Option<Room> = serde_json::from_slice(data).map_err(|_| 400u16)?;
                state.enqueue(Some(&id), room).map_err(|_| 409u16)?;
            }
            return Ok(json_reply(json!({
                "busy": state.busy(),
                "test": state.assignment(&id).map(|(ticket, room)| json!({"ticket":ticket, "room":room}))
            })));
        }
        _ => {}
    }
    let run = state
        .active
        .as_mut()
        .filter(|r| r.matches(ip, key))
        .ok_or(403u16)?;
    match path {
        "/v1/echo" if data.is_empty() && run.echoes < 2 + PROBES + 2 * ROUNDS => {
            run.echoes += 1;
        }
        "/v1/down" if data.is_empty() && run.echoes >= 2 + PROBES && run.downloads < ROUNDS => {
            run.downloads += 1;
            return Ok(reply(
                200,
                "application/octet-stream",
                service.block.clone(),
            ));
        }
        "/v1/report" => {
            let samples: Samples = serde_json::from_slice(data).map_err(|_| 400u16)?;
            if !run.browser_report(samples) {
                return Err(409);
            }
            if run.all_blocks() {
                let metrics = run.reading.samples.metrics();
                state.finish(Ok(()));
                return Ok(json_reply(json!(metrics)));
            }
        }
        "/v1/finish" if matches!(run.role, Role::Receiver) && run.all_blocks() => {
            state.finish(Ok(()));
        }
        "/v1/cancel" => state.finish(Err(anyhow::anyhow!("Peer canceled the test."))),
        _ => return Err(409),
    }
    Ok(empty(200))
}
