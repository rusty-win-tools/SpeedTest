use crate::lan_history::Book;
use anyhow::{Context, Result, bail, ensure};
use qrcode::{Color, QrCode};
use rusty_speedtest_peer::{BLOCK, Device, Host, Link, PROBES, ROUNDS, adapters};
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) struct Lan {
    host: Option<Host>,
    history: Option<Book>,
    save: bool,
}

fn invite_view(url: String) -> Result<Value> {
    let code = QrCode::new(url.as_bytes())
        .map_err(|_| anyhow::anyhow!("Cannot encode this invitation."))?;
    let modules: String = code
        .to_colors()
        .into_iter()
        .map(|color| if color == Color::Dark { '1' } else { '0' })
        .collect();
    Ok(json!({"url":url, "size":code.width(), "modules":modules}))
}

impl Lan {
    pub fn open(&self) -> bool {
        self.host.is_some()
    }

    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        let op = request["op"].as_str().context("Missing LAN command.")?;
        if op == "lan_options" {
            return Ok(json!({
                "adapters":adapters()?, "block":BLOCK, "rounds":ROUNDS, "probes":PROBES,
                "name":std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into())
            }));
        }
        if self.history.is_none() {
            self.history = Some(Book::open(&crate::data_dir()?));
        }
        let book = self.history.as_mut().context("LAN history unavailable.")?;
        let mut invitation = None;
        let peer = || request["peer"].as_str().context("Choose a ready device.");
        let host = || self.host.as_ref().context("Start a local session first.");
        match op {
            "lan_open" => {
                ensure!(
                    self.host.is_none() && request["confirmed"] == true,
                    "Confirm the selected network before starting a new session."
                );
                let device: Device = serde_json::from_value(request["device"].clone())?;
                ensure!(
                    matches!(device.link, Link::PC | Link::Wifi | Link::Ethernet),
                    "Select a PC adapter."
                );
                let save = request["save"]
                    .as_bool()
                    .context("Choose a storage option.")?;
                ensure!(
                    !save || book.warning.is_none(),
                    "Turn off Save locally to continue without history."
                );
                self.host = Some(Host::start(
                    serde_json::from_value(request["ip"].clone())?,
                    device,
                )?);
                self.save = save;
            }
            "lan_invite" => invitation = Some(invite_view(host()?.invite()?)?),
            "lan_revoke" => host()?.revoke(),
            "lan_disconnect" => host()?.disconnect(peer()?),
            "lan_test" => host()?.test(
                Some(peer()?),
                serde_json::from_value(request["room"].clone())?,
            )?,
            "lan_all" => host()?.test(None, None)?,
            "lan_cancel" => host()?.cancel(),
            "lan_stop" => {
                if let Some(host) = &mut self.host {
                    host.stop();
                }
            }
            "lan_export" => {
                ensure!(
                    request["revision"].as_u64() == Some(book.revision),
                    "LAN results changed. Review the new results before exporting."
                );
                let path = crate::app::export_path(
                    std::path::Path::new(request["folder"].as_str().context("Choose a folder.")?),
                    request["name"].as_str().context("Choose a CSV name.")?,
                )?;
                book.export(&path, serde_json::from_value(request["indices"].clone())?)?;
                return Ok(json!(path));
            }
            "lan_clear" => {
                ensure!(
                    self.host.is_none() && request["confirmed"] == true,
                    "End the session and confirm before clearing LAN history."
                );
                book.clear(
                    request["revision"]
                        .as_u64()
                        .context("Review the LAN history first.")?,
                )?;
            }
            "lan_state" => {}
            _ => bail!("Unknown local network command."),
        }
        let session = self.host.as_ref().map(|host| {
            let (status, completed) = host.poll();
            book.record(completed, self.save);
            status
        });
        if session.as_ref().is_some_and(|status| status.closed) {
            self.host = None;
        }
        let metrics = session
            .as_ref()
            .and_then(|status| status.live.as_ref())
            .map(|live| live.samples.metrics());
        let entries = (request["revision"].as_u64() != Some(book.revision)).then(|| book.entries());
        Ok(json!({
            "session":session, "metrics":metrics, "invitation":invitation,
            "entries":entries, "revision":book.revision, "warning":book.warning
        }))
    }

    pub fn shutdown(&mut self) {
        if let Some(mut host) = self.host.take() {
            host.stop();
            if let Some(book) = &mut self.history {
                book.record(host.poll().1, self.save);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_state_and_unapproved_network_commands_never_start_a_listener() -> Result<()> {
        let dir = tempfile::tempdir_in(".")?;
        let mut lan = Lan {
            history: Some(Book::open(dir.path())),
            ..Default::default()
        };
        let state = lan.handle(&json!({"op":"lan_state"}))?;
        assert_eq!(state["entries"], json!([]));
        assert!(state["session"].is_null());
        for op in ["lan_open", "lan_test", "lan_invite", "lan_all", "lan_clear"] {
            assert!(lan.handle(&json!({"op":op})).is_err());
        }
        assert!(!lan.open());
        assert_eq!(dir.path().read_dir()?.count(), 0);
        Ok(())
    }
}
