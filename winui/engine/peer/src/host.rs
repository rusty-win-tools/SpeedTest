use crate::{
    Adapter, BLOCK, Device, Link, ResultEntry, Room, SESSION, Snapshot, adapters, client,
    discovery::{self, Announcement, Beacon},
    nonce, server,
    session::{Session, Shared},
    valid_name,
};
use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use std::{
    net::{Ipv4Addr, SocketAddr, TcpListener},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, sync::oneshot};

pub struct Host {
    address: SocketAddr,
    #[cfg(test)]
    identity: Announcement,
    #[cfg(test)]
    discovery_address: Option<SocketAddr>,
    session: Shared,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

pub(crate) struct Service {
    pub adapter: Adapter,
    pub authority: String,
    pub identity: Announcement,
    pub session: Shared,
    pub block: Bytes,
    pub desktop: bool,
}

impl Host {
    pub fn start(ip: Ipv4Addr, device: Device) -> Result<Self> {
        let adapter = adapters()?
            .into_iter()
            .find(|a| a.ip == ip)
            .context("Choose a connected private IPv4 adapter and try again.")?;
        Self::open(adapter, device)
    }

    pub(crate) fn open(adapter: Adapter, device: Device) -> Result<Self> {
        ensure!(
            valid_name(&device.name) && device.link != Link::Browser,
            "Use a device name with 1-32 letters, numbers, spaces or . _ - '."
        );
        #[cfg(test)]
        ensure!(adapter.ip.is_loopback(), "Tests only run on loopback.");
        let listener =
            TcpListener::bind((adapter.ip, 0)).context("Unable to listen on this adapter.")?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let session = Arc::new(Mutex::new(Session::default()));
        let mut block = vec![0; BLOCK];
        getrandom::fill(&mut block)
            .map_err(|_| anyhow::anyhow!("Failed to generate test data."))?;
        let service = Arc::new(Service {
            adapter,
            authority: address.to_string(),
            desktop: device.link != Link::Companion,
            identity: Announcement {
                device,
                id: nonce()?,
                port: address.port(),
                busy: false,
            },
            session: session.clone(),
            block: block.into(),
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (stop, shutdown) = oneshot::channel();
        let inbox = if service.desktop {
            discovery::listen().ok()
        } else {
            None
        };
        #[cfg(test)]
        let identity = service.identity.clone();
        #[cfg(test)]
        let discovery_address = inbox
            .as_ref()
            .map(|socket| socket.local_addr())
            .transpose()?;
        let thread = thread::Builder::new().name("Local speed test".into()).spawn(move || {
            let outcome = runtime.block_on(async {
                tokio::select! {
                    _ = shutdown => Ok("Session stopped."),
                    _ = tokio::time::sleep(SESSION) => Ok("Local session expired. Start a new session to reconnect."),
                    result = server::listen(listener, &service) => result,
                    result = drive(&service, inbox) => result,
                }
            });
            let message = match outcome {
                Ok(message) => message.to_owned(),
                Err(error) => format!("Session stopped: {error}"),
            };
            service.session.lock().unwrap().close(message);
            runtime.shutdown_background();
        })?;
        Ok(Self {
            address,
            #[cfg(test)]
            identity,
            #[cfg(test)]
            discovery_address,
            session,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    pub fn invite(&self) -> Result<String> {
        let key = self.session.lock().unwrap().invite()?;
        Ok(format!("http://{}/#{key}", self.address))
    }

    pub fn revoke(&self) {
        self.session.lock().unwrap().revoke();
    }

    pub fn test(&self, peer: Option<&str>, room: Option<Room>) -> Result<()> {
        self.session.lock().unwrap().enqueue(peer, room)
    }

    pub fn cancel(&self) {
        self.session.lock().unwrap().cancel();
    }

    pub fn disconnect(&self, peer: &str) {
        self.session.lock().unwrap().disconnect(peer);
    }

    pub fn poll(&self) -> (Snapshot, Vec<ResultEntry>) {
        let mut state = self.session.lock().unwrap();
        (state.snapshot(), state.finished.drain(..).collect())
    }

    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests;

impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn drive(service: &Arc<Service>, inbox: Option<std::net::UdpSocket>) -> Result<&'static str> {
    let adapter = &service.adapter;
    let mut beacon = None;
    let inbox = inbox.map(UdpSocket::from_std).transpose()?;
    if service.desktop && inbox.is_none() {
        service.session.lock().unwrap().warning = Some(
            "Nearby discovery is unavailable. Close other Speed Test sessions or pair a browser."
                .into(),
        );
    }
    if !cfg!(test) {
        beacon = Some(Beacon::bind(adapter, service.identity.clone()).await?);
    }
    let mut clock = tokio::time::interval(Duration::from_millis(125));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut announce = Instant::now();
    let mut buf = [0; discovery::BUFFER];
    loop {
        clock.tick().await;
        if let Some(socket) = &inbox {
            for _ in 0..32 {
                let Ok((size, SocketAddr::V4(from))) = socket.try_recv_from(&mut buf) else {
                    break;
                };
                if adapter.permits(*from.ip())
                    && let Some(msg) = Announcement::read(&buf[..size])
                    && msg.id != service.identity.id
                {
                    service.session.lock().unwrap().observe(*from.ip(), msg);
                }
            }
        }
        if let Some(beacon) = &beacon
            && Instant::now() >= announce
        {
            if !adapters()?.contains(adapter) {
                return Ok("The selected network changed. Choose an adapter again.");
            }
            announce = Instant::now() + Duration::from_secs(2);
            let busy = service.session.lock().unwrap().busy();
            if beacon.send(busy).await.is_err() {
                service.session.lock().unwrap().warning =
                    Some("Cannot advertise on this network.".into());
            }
        }
        let job = service.session.lock().unwrap().tick(adapter.ip)?;
        if let Some(job) = job {
            let service = service.clone();
            tokio::spawn(async move {
                let result = client::run(
                    job.target,
                    &service.identity.device,
                    service.block.clone(),
                    job.stop,
                    |samples| {
                        if let Some(run) = &mut service.session.lock().unwrap().active
                            && run.ticket == job.ticket
                        {
                            run.reading.samples = samples.clone();
                        }
                    },
                )
                .await;
                let mut state = service.session.lock().unwrap();
                if state
                    .active
                    .as_ref()
                    .is_some_and(|run| run.ticket == job.ticket)
                {
                    state.finish(result.map(|_| ()));
                }
            });
        }
    }
}
