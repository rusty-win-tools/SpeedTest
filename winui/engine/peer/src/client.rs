use crate::{BLOCK, Device, PROBES, REQUEST, ROUNDS, RUN, Samples};
use anyhow::{Result, bail, ensure};
use bytes::Bytes;
use reqwest::{Client, header};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::{Duration, Instant},
};
use tokio::{sync::oneshot, time::timeout};

pub(crate) struct Target {
    pub local: Ipv4Addr,
    pub address: SocketAddrV4,
    pub announcement: String,
}

struct Connection {
    client: Client,
    origin: String,
    key: String,
}

impl Connection {
    async fn send(&self, path: &str, body: Bytes, expected: usize) -> Result<Bytes> {
        let mut reply = self
            .client
            .post(format!("{}/v1/{path}", self.origin))
            .header(header::ORIGIN, &self.origin)
            .header(header::ACCEPT_ENCODING, "identity")
            .bearer_auth(&self.key)
            .body(body)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("Peer unavailable or timed out."))?;
        if reply.status() == 409 {
            bail!("The peer is busy. Try again when it is ready.");
        }
        ensure!(
            reply.status() == 200
                && reply
                    .headers()
                    .get("x-rusty-speed")
                    .is_some_and(|h| h == "1")
                && !reply.headers().contains_key(header::CONTENT_ENCODING)
                && reply.content_length() == Some(expected as u64),
            "The peer returned an unexpected response."
        );
        if expected == 48 {
            return Ok(reply.bytes().await?);
        }
        let mut remaining = expected;
        while let Some(chunk) = reply.chunk().await? {
            remaining = remaining
                .checked_sub(chunk.len())
                .ok_or_else(|| anyhow::anyhow!("Oversized transfer."))?;
        }
        ensure!(remaining == 0, "The peer sent an incomplete block.");
        Ok(Bytes::new())
    }

    async fn timed(&self, path: &str, body: Bytes, expected: usize) -> Result<u64> {
        let start = Instant::now();
        self.send(path, body, expected).await?;
        Ok((start.elapsed().as_micros() as u64).max(1))
    }

    async fn sample(&self, block: Bytes, mut publish: impl FnMut(&Samples)) -> Result<Samples> {
        let mut data = Samples::default();
        // Warm both connections. The second carries probes during each transfer.
        tokio::try_join!(
            self.send("echo", Bytes::new(), 0),
            self.send("echo", Bytes::new(), 0)
        )?;
        for _ in 0..PROBES {
            data.idle.push(self.timed("echo", Bytes::new(), 0).await?);
            publish(&data);
        }
        for upload in [false, true] {
            for _ in 0..ROUNDS {
                let transfer = if upload {
                    self.timed("up", block.clone(), 0)
                } else {
                    self.timed("down", Bytes::new(), BLOCK)
                };
                let probe = async {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                    self.timed("echo", Bytes::new(), 0).await
                };
                let (elapsed, loaded) = tokio::try_join!(transfer, probe)?;
                if upload {
                    data.up.push(elapsed);
                } else {
                    data.down.push(elapsed);
                }
                data.loaded.push(loaded);
                publish(&data);
            }
        }
        ensure!(data.complete(), "Incomplete measurement.");
        self.send("finish", Bytes::new(), 0).await?;
        Ok(data)
    }
}

pub(crate) async fn run(
    target: Target,
    local: &Device,
    block: Bytes,
    mut stop: oneshot::Receiver<()>,
    publish: impl FnMut(&Samples),
) -> Result<Samples> {
    let mut conn = Connection {
        client: Client::builder()
            .http1_only()
            .local_address(std::net::IpAddr::V4(target.local))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(4))
            .timeout(REQUEST)
            .build()?,
        origin: format!("http://{}", target.address),
        key: target.announcement,
    };
    let start = conn.send("begin", serde_json::to_vec(local)?.into(), 48);
    let ticket = tokio::select! {
        _ = &mut stop => bail!("Canceled."),
        result = timeout(Duration::from_secs(6), start) => result??,
    };
    ensure!(
        ticket.len() == 48 && ticket.iter().all(u8::is_ascii_hexdigit),
        "Not a Rusty peer."
    );
    conn.key = String::from_utf8(ticket.to_vec())?;
    let result = tokio::select! {
        _ = stop => Err(anyhow::anyhow!("Canceled.")),
        result = timeout(RUN, conn.sample(block, publish)) =>
            result.unwrap_or_else(|_| Err(anyhow::anyhow!("Test timed out."))),
    };
    if result.is_err() {
        let _ = timeout(Duration::from_secs(1), conn.send("cancel", Bytes::new(), 0)).await;
    }
    result
}
