use crate::{
    Device, Link, MAX_PEERS, PROBES, ROUNDS, RUN, ResultEntry, Room, Samples, client::Target,
    discovery::Announcement, nonce, valid_name,
};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::{
    collections::VecDeque,
    net::{Ipv4Addr, SocketAddrV4},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::oneshot;

pub(crate) type Shared = Arc<Mutex<Session>>;

#[derive(Serialize)]
pub struct Snapshot {
    pub peers: Vec<PeerView>,
    pub busy: bool,
    pub pending: usize,
    pub message: String,
    pub warning: Option<String>,
    pub live: Option<Measurement>,
    pub inviting: bool,
    pub closed: bool,
}

#[derive(Serialize)]
pub struct PeerView {
    pub id: String,
    pub device: Device,
    pub address: Ipv4Addr,
    pub status: &'static str,
    pub latest: Option<[Option<f64>; 5]>,
    pub error: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct Measurement {
    pub device: Device,
    pub room: Option<Room>,
    pub samples: Samples,
}

struct Peer {
    id: String,
    ip: Ipv4Addr,
    device: Device,
    // A browser measures against this host. It never supplies a target address.
    endpoint: Endpoint,
    seen: Instant,
    busy: bool,
    latest: Option<[Option<f64>; 5]>,
    error: Option<String>,
}

enum Endpoint {
    Native(u16),
    Browser(String),
}

struct Job {
    id: String,
    room: Option<Room>,
}

pub(crate) struct Outgoing {
    pub target: Target,
    pub ticket: String,
    pub stop: oneshot::Receiver<()>,
}

pub(crate) enum Role {
    Client(oneshot::Sender<()>),
    Browser,
    Receiver,
}

pub(crate) struct Run {
    id: String,
    ip: Ipv4Addr,
    pub ticket: String,
    pub role: Role,
    started: Instant,
    pub echoes: usize,
    pub downloads: usize,
    pub uploads: usize,
    pub receiving: bool,
    pub reading: Measurement,
}

impl Run {
    fn new(
        id: String,
        ip: Ipv4Addr,
        device: Device,
        room: Option<Room>,
        role: Role,
    ) -> Result<Self> {
        Ok(Self {
            id,
            ip,
            ticket: nonce()?,
            role,
            started: Instant::now(),
            echoes: 0,
            downloads: 0,
            uploads: 0,
            receiving: false,
            reading: Measurement {
                device,
                room,
                samples: Samples::default(),
            },
        })
    }

    pub fn matches(&self, ip: Ipv4Addr, ticket: &str) -> bool {
        !matches!(self.role, Role::Client(_))
            && self.ip == ip
            && self.ticket == ticket
            && self.started.elapsed() < RUN
    }

    pub fn all_blocks(&self) -> bool {
        self.echoes == 2 + PROBES + ROUNDS * 2 && self.downloads == ROUNDS && self.uploads == ROUNDS
    }

    pub fn browser_report(&mut self, samples: Samples) -> bool {
        let previous = &self.reading.samples;
        if !matches!(self.role, Role::Browser)
            || !samples.valid_prefix()
            || samples.idle.len() != PROBES
            || samples.down.len() != self.downloads
            || samples.up.len() != self.uploads
            || self.echoes != 2 + PROBES + self.downloads + self.uploads
            || !samples.idle.starts_with(&previous.idle)
            || !samples.down.starts_with(&previous.down)
            || !samples.up.starts_with(&previous.up)
            || !samples.loaded.starts_with(&previous.loaded)
        {
            return false;
        }
        self.reading.samples = samples;
        true
    }
}

pub(crate) struct Session {
    peers: Vec<Peer>,
    queue: VecDeque<Job>,
    pub active: Option<Run>,
    invitation: Option<(String, Instant)>,
    pub finished: VecDeque<ResultEntry>,
    last: Option<Measurement>,
    message: String,
    pub warning: Option<String>,
    pub closed: bool,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            peers: Vec::new(),
            queue: VecDeque::new(),
            active: None,
            invitation: None,
            finished: VecDeque::new(),
            last: None,
            message: "Ready for local tests.".into(),
            warning: None,
            closed: false,
        }
    }
}

impl Session {
    pub fn busy(&self) -> bool {
        self.active.is_some() || !self.queue.is_empty()
    }

    pub fn snapshot(&self) -> Snapshot {
        let peers = self
            .peers
            .iter()
            .map(|p| {
                let status = if self.active.as_ref().is_some_and(|r| r.id == p.id) {
                    "Testing"
                } else if self.queue.iter().any(|job| job.id == p.id) {
                    "Queued"
                } else if p.busy {
                    "Busy"
                } else {
                    "Ready"
                };
                PeerView {
                    id: p.id.clone(),
                    device: p.device.clone(),
                    address: p.ip,
                    status,
                    latest: p.latest,
                    error: p.error.clone(),
                }
            })
            .collect();
        let live = match &self.active {
            Some(run) if matches!(run.role, Role::Receiver) => None,
            Some(run) => Some(run.reading.clone()),
            None => self.last.clone(),
        };
        Snapshot {
            peers,
            busy: self.busy(),
            pending: self.queue.len(),
            message: self.message.clone(),
            warning: self.warning.clone(),
            live,
            inviting: self.invitation.is_some(),
            closed: self.closed,
        }
    }

    pub fn observe(&mut self, ip: Ipv4Addr, msg: Announcement) {
        if let Some(peer) = self.peers.iter_mut().find(|p| p.id == msg.id) {
            if peer.ip == ip
                && matches!(peer.endpoint, Endpoint::Native(port) if port == msg.port)
                && peer.device == msg.device
            {
                peer.seen = Instant::now();
                peer.busy = msg.busy;
            }
        } else if self.peers.len() < MAX_PEERS {
            self.peers.push(Peer {
                id: msg.id,
                ip,
                device: msg.device,
                endpoint: Endpoint::Native(msg.port),
                seen: Instant::now(),
                busy: msg.busy,
                latest: None,
                error: None,
            });
        }
    }

    pub fn invite(&mut self) -> Result<String> {
        ensure!(
            !self.closed && self.peers.len() < MAX_PEERS,
            "No room for another browser."
        );
        let key = nonce()?;
        self.invitation = Some((key.clone(), Instant::now()));
        Ok(key)
    }

    pub fn revoke(&mut self) {
        self.invitation = None;
    }

    pub fn join(&mut self, ip: Ipv4Addr, key: &str, name: String) -> Result<String> {
        ensure!(
            valid_name(&name)
                && self.peers.len() < MAX_PEERS
                && self.invitation.as_ref().is_some_and(
                    |(token, when)| key == token && when.elapsed() < Duration::from_secs(120)
                ),
            "Invalid invitation or name."
        );
        let secret = nonce()?;
        let id = nonce()?;
        self.invitation = None;
        self.peers.push(Peer {
            id,
            ip,
            device: Device {
                name,
                link: Link::Browser,
            },
            endpoint: Endpoint::Browser(secret.clone()),
            seen: Instant::now(),
            busy: false,
            latest: None,
            error: None,
        });
        Ok(secret)
    }

    pub fn browser(&mut self, ip: Ipv4Addr, key: &str) -> Option<String> {
        let peer = self.peers.iter_mut().find(|p| {
            p.ip == ip && matches!(&p.endpoint, Endpoint::Browser(secret) if secret == key)
        })?;
        peer.seen = Instant::now();
        Some(peer.id.clone())
    }

    pub fn assignment(&self, id: &str) -> Option<(&str, &Option<Room>)> {
        self.active
            .as_ref()
            .filter(|r| matches!(r.role, Role::Browser) && r.id == id)
            .map(|r| (r.ticket.as_str(), &r.reading.room))
    }

    pub fn disconnect(&mut self, id: &str) {
        self.peers.retain(|p| p.id != id);
        self.queue.retain(|job| job.id != id);
        if self.assignment(id).is_some() {
            self.finish(Err(anyhow::anyhow!("Browser disconnected.")));
        }
    }

    pub fn enqueue(&mut self, id: Option<&str>, room: Option<Room>) -> Result<()> {
        ensure!(
            !self.closed && !self.busy(),
            "Wait for the current tests to finish."
        );
        if let Some(place) = &room {
            ensure!(id.is_some(), "Choose one device for a room measurement.");
            place.validate()?;
        }
        for peer in &self.peers {
            if !peer.busy && id.is_none_or(|id| id == peer.id) {
                self.queue.push_back(Job {
                    id: peer.id.clone(),
                    room: room.clone(),
                });
            }
        }
        ensure!(
            !self.queue.is_empty(),
            "No ready devices. Refresh the local session."
        );
        self.message = format!("{} queued", self.queue.len());
        self.last = None;
        Ok(())
    }

    pub fn begin_incoming(&mut self, ip: Ipv4Addr, device: Device) -> Result<String> {
        ensure!(
            !self.busy()
                && !self.closed
                && valid_name(&device.name)
                && device.link != Link::Browser,
            "Peer unavailable."
        );
        let run = Run::new(String::new(), ip, device, None, Role::Receiver)?;
        self.message = format!("Responding to {} ({ip})", run.reading.device.name);
        let ticket = run.ticket.clone();
        self.active = Some(run);
        Ok(ticket)
    }

    pub fn tick(&mut self, local: Ipv4Addr) -> Result<Option<Outgoing>> {
        if self
            .invitation
            .as_ref()
            .is_some_and(|(_, when)| when.elapsed() >= Duration::from_secs(120))
        {
            self.revoke();
        }
        if self
            .active
            .as_ref()
            .is_some_and(|run| run.started.elapsed() >= RUN)
        {
            self.finish(Err(anyhow::anyhow!("Test timed out.")));
        }
        self.peers.retain(|p| {
            self.active.as_ref().is_some_and(|run| p.id == run.id)
                || p.seen.elapsed() < Duration::from_secs(9)
        });
        if self.active.is_some() {
            return Ok(None);
        }
        while let Some(job) = self.queue.pop_front() {
            let Some(peer) = self.peers.iter_mut().find(|p| p.id == job.id) else {
                self.message = "A queued device disconnected.".into();
                continue;
            };
            if peer.busy {
                peer.error = Some("Skipped: device busy.".into());
                self.message = format!("{} is busy.", peer.device.name);
                continue;
            }
            let (cancel, stop) = oneshot::channel();
            let role = match peer.endpoint {
                Endpoint::Browser(_) => Role::Browser,
                Endpoint::Native(_) => Role::Client(cancel),
            };
            let run = Run::new(job.id, peer.ip, peer.device.clone(), job.room, role)?;
            peer.error = None;
            self.message = format!("Testing {}", peer.device.name);
            let ticket = run.ticket.clone();
            self.active = Some(run);
            if let Endpoint::Native(port) = peer.endpoint {
                return Ok(Some(Outgoing {
                    target: Target {
                        local,
                        address: SocketAddrV4::new(peer.ip, port),
                        announcement: peer.id.clone(),
                    },
                    ticket,
                    stop,
                }));
            }
            break;
        }
        Ok(None)
    }

    pub fn finish(&mut self, result: Result<()>) {
        let Some(run) = self.active.take() else {
            return;
        };
        let name = &run.reading.device.name;
        if matches!(run.role, Role::Receiver) {
            self.message = match result {
                Ok(()) => format!("{name} completed a test against this device."),
                Err(error) => format!("{name}: {error}"),
            };
            return;
        }
        let Some(peer) = self.peers.iter_mut().find(|p| p.id == run.id) else {
            self.message = format!("{name} disconnected.");
            return;
        };
        // A phone pauses its heartbeat while transferring, including during a
        // long test that the user cancels. Allow time for its next poll.
        peer.seen = Instant::now();
        if let Err(error) = result {
            peer.error = Some(error.to_string());
            self.message = format!("{name}: {error}");
            self.last = None;
            return;
        }
        let entry = ResultEntry {
            utc: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64,
            device: run.reading.device.clone(),
            room: run.reading.room.clone(),
            samples: run.reading.samples.clone(),
        };
        if !entry.valid() {
            self.message = format!("{name}: invalid measurement. Not saved.");
            return;
        }
        peer.latest = Some(entry.samples.metrics());
        self.message = format!("{name} · Complete");
        self.last = Some(run.reading);
        if self.finished.len() == 100 {
            self.finished.pop_front();
        }
        self.finished.push_back(entry);
    }

    pub fn cancel(&mut self) {
        self.queue.clear();
        if let Some(run) = self.active.take() {
            match run.role {
                Role::Client(cancel) => {
                    let _ = cancel.send(());
                }
                Role::Browser => {
                    if let Some(peer) = self.peers.iter_mut().find(|p| p.id == run.id) {
                        peer.seen = Instant::now();
                    }
                }
                Role::Receiver => {}
            }
        }
        self.last = None;
        self.message = "Canceled. No incomplete results were saved.".into();
    }

    pub fn close(&mut self, message: String) {
        self.cancel();
        self.revoke();
        self.peers.clear();
        self.closed = true;
        self.message = message;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_browser_test_can_be_canceled_and_retried_without_pairing_again() -> Result<()> {
        let mut session = Session::default();
        let ip = Ipv4Addr::LOCALHOST;
        let invitation = session.invite()?;
        let key = session.join(ip, &invitation, "Phone".into())?;
        let id = session.browser(ip, &key).unwrap();
        for cancel_on_pc in [true, false] {
            session.enqueue(Some(&id), None)?;
            session.tick(ip)?;
            assert!(session.assignment(&id).is_some());
            session.peers[0].seen -= Duration::from_secs(15);
            if cancel_on_pc {
                session.cancel();
            } else {
                session.finish(Err(anyhow::anyhow!("Canceled on phone.")));
            }
            session.tick(ip)?;
            assert!(!session.busy());
            assert_eq!(session.browser(ip, &key).as_ref(), Some(&id));
            assert!(session.finished.is_empty());
        }
        session.peers[0].seen -= Duration::from_secs(15);
        session.tick(ip)?;
        assert!(session.browser(ip, &key).is_none());
        Ok(())
    }
}
