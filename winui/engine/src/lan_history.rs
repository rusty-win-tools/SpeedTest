use anyhow::{Context, Result, ensure};
use rusty_speedtest_peer::ResultEntry;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use time::{OffsetDateTime, macros::format_description};

const LIMIT: usize = 100;
const MAX_BYTES: u64 = 256 * 1024;

fn timestamp(utc: i64) -> String {
    OffsetDateTime::from_unix_timestamp(utc)
        .ok()
        .and_then(|d| {
            d.format(format_description!(
                "[year]-[month]-[day] [hour]:[minute]:[second]"
            ))
            .ok()
        })
        .unwrap_or_default()
}

fn load(path: &Path) -> Result<Vec<ResultEntry>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_file() && meta.len() <= MAX_BYTES,
        "Expected a small regular file."
    );
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let entries: Vec<ResultEntry> = serde_json::from_slice(&bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_BYTES
            && entries.len() <= LIMIT
            && entries.iter().all(ResultEntry::valid),
        "Invalid LAN history."
    );
    Ok(entries)
}

pub(crate) struct Book {
    path: PathBuf,
    disk: Vec<ResultEntry>,
    visible: Vec<(ResultEntry, bool)>,
    pub revision: u64,
    pub warning: Option<String>,
}

impl Book {
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("lan-history.json");
        let (disk, warning) = match load(&path) {
            Ok(entries) => (entries, None),
            Err(error) => (
                vec![],
                Some(format!(
                    "Cannot read lan-history.json: {error}. Repair or move it, then reopen the app. Session-only testing is still available."
                )),
            ),
        };
        let visible = disk.iter().cloned().map(|row| (row, true)).collect();
        Self {
            path,
            disk,
            visible,
            revision: 1,
            warning,
        }
    }

    fn replace(&mut self, next: Vec<ResultEntry>) -> Result<()> {
        ensure!(
            self.warning.is_none() && load(&self.path)? == self.disk,
            "LAN history changed. Reopen the app to load the latest results."
        );
        let mut temp =
            tempfile::NamedTempFile::new_in(self.path.parent().context("Missing history folder")?)?;
        serde_json::to_writer(&mut temp, &next)?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path).map_err(|err| err.error)?;
        self.disk = next;
        Ok(())
    }

    pub fn record(&mut self, entries: Vec<ResultEntry>, save: bool) {
        if entries.is_empty() {
            return;
        }
        let mut saved = save && self.warning.is_none();
        if saved {
            let next = entries
                .iter()
                .rev()
                .chain(&self.disk)
                .take(LIMIT)
                .cloned()
                .collect();
            if let Err(error) = self.replace(next) {
                self.warning = Some(format!("LAN results are session only: {error}"));
                saved = false;
            }
        }
        for entry in entries {
            self.visible.insert(0, (entry, saved));
        }
        self.visible.truncate(LIMIT);
        self.revision += 1;
    }

    pub fn clear(&mut self, revision: u64) -> Result<()> {
        ensure!(
            revision == self.revision,
            "Reload the LAN results and confirm again."
        );
        self.replace(Vec::new())?;
        self.visible.clear();
        self.revision += 1;
        Ok(())
    }

    pub fn entries(&self) -> Vec<Value> {
        self.visible
            .iter()
            .map(|(row, saved)| {
                json!({"time":timestamp(row.utc), "saved":saved, "device":row.device, "room":row.room,
                "samples":row.samples, "metrics":row.samples.metrics()})
            })
            .collect()
    }

    pub fn export(&self, path: &Path, indices: Option<Vec<usize>>) -> Result<()> {
        let indices = indices.unwrap_or_else(|| (0..self.visible.len()).collect());
        ensure!(!indices.is_empty(), "No local results to export.");
        ensure!(
            indices.iter().all(|&index| index < self.visible.len())
                && indices.windows(2).all(|pair| pair[0] < pair[1]),
            "Reload LAN history and select the results again."
        );
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("Choose a folder.")?)?;
        temp.write_all(b"completed_utc,device,link,room,square,download_mbps,upload_mbps,idle_ms,jitter_ms,loaded_ms\r\n")?;
        for index in indices {
            let (row, _) = &self.visible[index];
            // Validated labels exclude quotes, commas and line breaks.
            let label = |s: &str| {
                if s.starts_with('-') {
                    format!("'{s}")
                } else {
                    s.to_owned()
                }
            };
            let (room, cell) = row
                .room
                .as_ref()
                .map(|r| (label(&r.name), (r.cell + 1).to_string()))
                .unwrap_or_default();
            let metrics = row
                .samples
                .metrics()
                .map(|m| format!("{:.3}", m.unwrap_or_default()));
            write!(
                temp,
                "{},{},{},{room},{cell},{}\r\n",
                timestamp(row.utc),
                label(&row.device.name),
                serde_json::to_string(&row.device.link)?,
                metrics.join(",")
            )?;
        }
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path).map_err(|err| err.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusty_speedtest_peer::{Device, Link, PROBES, ROUNDS, Room, Samples};

    #[test]
    fn only_saved_rooms_survive_and_clear_requires_an_unchanged_history() -> Result<()> {
        let dir = tempfile::tempdir_in(".")?;
        let mut book = Book::open(dir.path());
        let row = ResultEntry {
            utc: 1_700_000_001,
            device: Device {
                name: "Phone".into(),
                link: Link::Browser,
            },
            room: Some(Room {
                cell: 0,
                name: "Study".into(),
            }),
            samples: Samples {
                idle: vec![100; PROBES],
                loaded: vec![200; ROUNDS * 2],
                down: vec![50000; ROUNDS],
                up: vec![60000; ROUNDS],
            },
        };
        book.record(vec![row.clone()], true);
        let revision = book.revision;
        let mut other = row;
        other.device.name = "Tablet".into();
        book.record(vec![other], false);
        assert_eq!(book.entries()[0]["saved"], false);
        assert!(book.clear(revision).is_err());
        let reopened = Book::open(dir.path());
        assert_eq!(reopened.entries().len(), 1);
        assert_eq!(reopened.entries()[0]["room"]["name"], "Study");
        let csv = dir.path().join("measurements.csv");
        assert!(book.export(&csv, Some(vec![2])).is_err());
        assert!(book.export(&csv, Some(vec![0, 0])).is_err());
        book.export(&csv, Some(vec![1]))?;
        let text = fs::read_to_string(&csv)?;
        assert!(text.contains("Phone,\"Browser\",Study,1,"));
        assert!(!text.contains("Tablet"));
        assert!(reopened.export(&csv, None).is_err());
        fs::write(&book.path, "broken")?;
        assert!(book.clear(book.revision).is_err());
        assert!(Book::open(dir.path()).warning.is_some());
        assert_eq!(fs::read_to_string(&book.path)?, "broken");
        Ok(())
    }
}
