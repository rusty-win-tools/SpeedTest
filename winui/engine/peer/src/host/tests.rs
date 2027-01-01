use super::*;
use crate::{PROBES, ROUNDS};
use reqwest::{Client, RequestBuilder, header};
use serde_json::{Value, json};

#[tokio::test]
async fn browser_completes_a_room_test_only_after_all_payloads_are_acknowledged() -> Result<()> {
    let host = host(1, Link::Ethernet)?;
    let phone = Phone::new(&host)?;
    let url = host.invite()?;
    let key = phone
        .call("join", url.split_once('#').unwrap().1, json!("Phone"))
        .await?["key"]
        .as_str()
        .unwrap()
        .to_owned();
    phone
        .call("measure", &key, json!({"cell":4,"name":"Office"}))
        .await?;
    let ticket = phone.ticket(&key).await?;
    for _ in 0..PROBES + 2 {
        phone
            .post("echo", &ticket)
            .send()
            .await?
            .error_for_status()?;
    }
    let mut samples = crate::Samples {
        idle: vec![1200; PROBES],
        ..Default::default()
    };
    phone.call("report", &ticket, json!(samples)).await?;
    let mut metrics = Value::Null;
    for upload in [false, true] {
        for _ in 0..ROUNDS {
            if upload {
                phone
                    .post("up", &ticket)
                    .body(vec![1; BLOCK])
                    .send()
                    .await?
                    .error_for_status()?;
                samples.up.push(250_000);
            } else {
                let response = phone
                    .post("down", &ticket)
                    .send()
                    .await?
                    .error_for_status()?;
                assert_eq!(response.bytes().await?.len(), BLOCK);
                samples.down.push(125_000);
            }
            phone
                .post("echo", &ticket)
                .send()
                .await?
                .error_for_status()?;
            samples.loaded.push(5000);
            metrics = phone.call("report", &ticket, json!(samples)).await?;
        }
    }
    assert_eq!(metrics, json!(samples.metrics()));
    let (view, entries) = host.poll();
    assert!(!view.busy);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].room.as_ref().unwrap().name, "Office");
    assert_eq!(entries[0].samples, samples);
    assert!(phone.call("report", &ticket, json!(samples)).await.is_err());
    assert!(host.poll().1.is_empty());
    Ok(())
}

fn host(last: u8, link: Link) -> Result<Host> {
    Host::open(
        Adapter::test(),
        Device {
            name: format!("PC {last}"),
            link,
        },
    )
}

#[test]
fn a_native_station_measures_two_announced_peers_in_order_and_stops() -> Result<()> {
    let mut station = host(1, Link::PC)?;
    let first = host(2, Link::Companion)?;
    let second = host(3, Link::Wifi)?;
    let sender = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let inbox = station
        .discovery_address
        .context("Missing discovery socket")?;
    for peer in [&station, &first, &first, &second] {
        sender.send_to(&peer.identity.packet()?, inbox)?;
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while station.poll().0.peers.len() < 2 {
        assert!(Instant::now() < deadline, "No local announcements received");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(station.poll().0.peers.len(), 2);
    assert!(station.test(Some("not advertised"), None).is_err());
    station.test(None, None)?;
    assert!(station.test(None, None).is_err());
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut entries = vec![];
    loop {
        let (status, results) = station.poll();
        entries.extend(results);
        if !status.busy {
            assert_eq!(entries.len(), 2, "{}", status.message);
            break;
        }
        assert!(Instant::now() < deadline, "{}", status.message);
        thread::sleep(Duration::from_millis(30));
    }
    assert_eq!(entries[0].device.name, "PC 2");
    assert_eq!(entries[1].device.name, "PC 3");
    assert!(entries.iter().all(ResultEntry::valid));
    assert!(
        entries[0]
            .samples
            .metrics()
            .into_iter()
            .all(|m| m.is_some())
    );
    station.stop();
    assert!(station.test(None, None).is_err());
    assert!(std::net::TcpListener::bind(station.address).is_ok());
    Ok(())
}

struct Phone {
    client: Client,
    origin: String,
}

impl Phone {
    fn new(server: &Host) -> Result<Self> {
        Ok(Self {
            client: Client::builder()
                .local_address(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST))
                .no_proxy()
                .timeout(Duration::from_secs(5))
                .build()?,
            origin: format!("http://{}", server.address),
        })
    }

    fn post(&self, path: &str, key: &str) -> RequestBuilder {
        self.client
            .post(format!("{}/v1/{path}", self.origin))
            .header(header::ORIGIN, &self.origin)
            .bearer_auth(key)
    }

    async fn call(&self, path: &str, key: &str, data: Value) -> Result<Value> {
        let bytes = self
            .post(path, key)
            .body(serde_json::to_vec(&data)?)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        Ok(if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)?
        })
    }

    async fn ticket(&self, key: &str) -> Result<String> {
        for _ in 0..50 {
            let status = self.call("poll", key, Value::Null).await?;
            if let Some(ticket) = status["test"]["ticket"].as_str() {
                return Ok(ticket.to_string());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        anyhow::bail!("No assignment")
    }
}

#[tokio::test]
async fn qr_is_one_use_and_browser_cannot_save_unmeasured_or_canceled_runs() -> Result<()> {
    let host = host(1, Link::Ethernet)?;
    let phone = Phone::new(&host)?;
    let url = host.invite()?;
    let token = url.split_once('#').unwrap().1;
    let joined = phone.call("join", token, json!("Pocket")).await?;
    let key = joined["key"].as_str().unwrap();
    assert!(phone.call("join", token, json!("Other")).await.is_err());
    assert!(
        phone
            .call("measure", key, json!({"cell":9,"name":"Study"}))
            .await
            .is_err()
    );
    phone
        .call("measure", key, json!({"cell":1,"name":"Study"}))
        .await?;
    let ticket = phone.ticket(key).await?;
    assert!(phone.call("report", &ticket, json!({
        "idle":vec![1; PROBES], "down":vec![1; ROUNDS], "up":vec![1; ROUNDS], "loaded":vec![1; ROUNDS*2]
    })).await.is_err());
    assert_eq!(phone.post("down", &ticket).send().await?.status(), 409);
    host.cancel();
    assert_eq!(phone.post("echo", &ticket).send().await?.status(), 403);
    assert!(host.poll().1.is_empty());
    host.disconnect(&host.poll().0.peers[0].id);
    assert!(phone.call("poll", key, Value::Null).await.is_err());
    Ok(())
}
