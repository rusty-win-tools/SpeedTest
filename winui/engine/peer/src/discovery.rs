use crate::{Device, Link, valid_name};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
};
use tokio::net::UdpSocket;

const PORT: u16 = 45447;
const PREFIX: &[u8] = b"RustySpeed/1\n";
pub(crate) const BUFFER: usize = 384;

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Adapter {
    pub ip: Ipv4Addr,
    pub name: String,
    #[serde(skip)]
    mask: Ipv4Addr,
}

pub fn adapters() -> Result<Vec<Adapter>> {
    let mut entries = Vec::new();
    for nic in if_addrs::get_if_addrs()? {
        if nic.is_oper_up()
            && !nic.is_p2p()
            && let if_addrs::IfAddr::V4(addr) = nic.addr
            && addr.ip.is_private()
            && (8..=30).contains(&addr.prefixlen)
            && addr.ip != addr.ip & addr.netmask
            && addr.ip != addr.ip | !addr.netmask
        {
            entries.push(Adapter {
                ip: addr.ip,
                name: nic.name,
                mask: addr.netmask,
            });
        }
    }
    entries.sort_by_key(|a| a.ip);
    entries.dedup_by_key(|a| a.ip);
    Ok(entries)
}

impl Adapter {
    pub(crate) fn permits(&self, ip: Ipv4Addr) -> bool {
        #[cfg(test)]
        if self.ip.is_loopback() {
            return ip == self.ip;
        }
        ip.is_private()
            && ip != self.ip
            && ip != self.ip & self.mask
            && ip != self.ip | !self.mask
            && ip & self.mask == self.ip & self.mask
    }

    #[cfg(test)]
    pub(crate) fn test() -> Self {
        Self {
            ip: Ipv4Addr::LOCALHOST,
            name: "Test".to_owned(),
            mask: Ipv4Addr::new(255, 255, 255, 0),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Announcement {
    pub device: Device,
    pub id: String,
    pub port: u16,
    pub busy: bool,
}

impl Announcement {
    pub(crate) fn packet(&self) -> Result<Vec<u8>> {
        let mut packet = PREFIX.to_vec();
        serde_json::to_writer(&mut packet, self)?;
        ensure!(packet.len() < BUFFER, "Choose a shorter device name.");
        Ok(packet)
    }

    pub(crate) fn read(bytes: &[u8]) -> Option<Self> {
        if bytes.len() >= BUFFER {
            return None;
        }
        let msg: Self = serde_json::from_slice(bytes.strip_prefix(PREFIX)?).ok()?;
        (valid_name(&msg.device.name)
            && msg.device.link != Link::Browser
            && msg.port >= 1024
            && msg.id.len() == 48
            && msg.id.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(msg)
    }
}

pub(crate) struct Beacon {
    socket: UdpSocket,
    address: SocketAddrV4,
    packets: [Vec<u8>; 2],
}

impl Beacon {
    pub async fn bind(adapter: &Adapter, mut announcement: Announcement) -> Result<Self> {
        let socket = UdpSocket::bind((adapter.ip, 0)).await?;
        socket.set_broadcast(true)?;
        socket.set_ttl(1)?;
        let available = announcement.packet()?;
        announcement.busy = true;
        Ok(Self {
            socket,
            address: SocketAddrV4::new(adapter.ip | !adapter.mask, PORT),
            packets: [available, announcement.packet()?],
        })
    }

    pub async fn send(&self, busy: bool) -> io::Result<usize> {
        self.socket
            .send_to(&self.packets[usize::from(busy)], self.address)
            .await
    }
}

// Receive only the application's own short-lived announcements. No subnet
// enumeration or probe packets are required to populate the device list.
pub(crate) fn listen() -> io::Result<std::net::UdpSocket> {
    let address = if cfg!(test) {
        (Ipv4Addr::LOCALHOST, 0)
    } else {
        (Ipv4Addr::UNSPECIFIED, PORT)
    };
    let socket = std::net::UdpSocket::bind(address)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_other_hosts_on_the_selected_private_network_can_participate() {
        let nic = Adapter {
            ip: Ipv4Addr::new(192, 168, 1, 42),
            ..Adapter::test()
        };
        assert!(nic.permits(Ipv4Addr::new(192, 168, 1, 40)));
        for ip in [
            "192.168.1.42",
            "192.168.1.255",
            "192.168.1.0",
            "192.168.2.40",
            "8.8.8.8",
        ] {
            assert!(!nic.permits(ip.parse().unwrap()));
        }
    }

    #[test]
    fn ignore_unknown_protocols_malformed_names_and_truncated_announcements() {
        let mut message = Announcement {
            device: Device {
                name: "Desk".into(),
                link: Link::PC,
            },
            id: crate::nonce().unwrap(),
            port: 60231,
            busy: false,
        };
        let bytes = message.packet().unwrap();
        assert_eq!(Announcement::read(&bytes).unwrap().id, message.id);
        assert!(Announcement::read(&bytes[1..]).is_none());
        assert!(Announcement::read(&bytes[..bytes.len() - 1]).is_none());
        message.device.name = "pc\nname".into();
        assert!(Announcement::read(&message.packet().unwrap()).is_none());
    }
}
