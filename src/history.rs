use crate::measurement::{Metric, Reading};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const LIMIT: usize = 100;
const MAX_FILE: u64 = 512 * 1024;

pub struct History {
    path: PathBuf,
    pub readings: Vec<Reading>,
    pub problem: Option<String>,
}

fn load(path: &Path) -> io::Result<Vec<Reading>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    if !meta.is_file() || meta.len() > MAX_FILE {
        return Err(io::Error::other("Expected a small regular history file."));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)?;
    let entries: Vec<Reading> = serde_json::from_slice(&bytes)?;
    if bytes.len() as u64 > MAX_FILE || entries.len() > LIMIT || !entries.iter().all(Reading::valid)
    {
        return Err(io::Error::other("Invalid history records."));
    }
    Ok(entries)
}

impl History {
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("history.json");
        match load(&path) {
            Ok(readings) => Self {
                path,
                readings,
                problem: None,
            },
            Err(e) => Self {
                path,
                readings: Vec::new(),
                problem: Some(format!(
                    "Couldn't read history.json: {e} The file was left untouched. Repair or move it, then retry."
                )),
            },
        }
    }

    fn replace(&mut self, readings: Vec<Reading>) -> io::Result<()> {
        if self.problem.is_some() || !readings.iter().all(Reading::valid) {
            return Err(io::Error::other("Cannot save invalid history."));
        }
        let mut staged = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        serde_json::to_writer(&mut staged, &readings)?;
        staged.as_file().sync_all()?;
        staged.persist(&self.path).map_err(|e| e.error)?;
        self.readings = readings;
        Ok(())
    }

    pub fn record(&mut self, reading: &Reading) -> io::Result<()> {
        let mut entries = self.readings.clone();
        entries.insert(0, reading.clone());
        entries.truncate(LIMIT);
        self.replace(entries)
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.replace(Vec::new())
    }

    pub fn export(&self, path: &Path) -> io::Result<()> {
        if self.readings.is_empty() {
            return Err(io::Error::other("There are no saved tests to export."));
        }
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("Choose a folder."))?;
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
            || !path
                .file_name()
                .is_some_and(|name| !name.to_string_lossy().contains(':'))
        {
            return Err(io::Error::other(
                "Choose a new file with the .csv extension.",
            ));
        }
        let mut staged = tempfile::NamedTempFile::new_in(parent)?;
        staged.write_all(b"completed_utc,profile,download_mbps,upload_mbps,latency_ms,jitter_ms,download_bytes,upload_bytes\r\n")?;
        for entry in &self.readings {
            let [down, up, latency, jitter] = Metric::ALL.map(|metric| {
                metric
                    .value(entry)
                    .map(|n| format!("{n:.3}"))
                    .unwrap_or_default()
            });
            write!(
                staged,
                "{},{},{down},{up},{latency},{jitter},{},{}\r\n",
                entry.timestamp(),
                entry.plan.profile.name(),
                entry.plan.max_down(),
                entry.plan.max_up(),
            )?;
        }
        staged.as_file().sync_all()?;
        staged.persist_noclobber(path).map_err(|e| e.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measurement::{Plan, Profile, Sample};

    fn sample(upload: bool) -> Reading {
        let plan = Plan {
            profile: Profile::Quick,
            upload,
        };
        Reading {
            plan,
            completed_utc: 1_700_000_000,
            latency_us: vec![10_000; 6],
            down: vec![
                Sample {
                    bytes: 1_000_000,
                    micros: 100_000
                };
                3
            ],
            up: if upload {
                vec![
                    Sample {
                        bytes: 250_000,
                        micros: 100_000
                    };
                    3
                ]
            } else {
                Vec::new()
            },
        }
    }

    #[test]
    fn comparisons_round_trip_export_skipped_uploads_and_never_replace_a_csv() -> io::Result<()> {
        let dir = tempfile::tempdir_in(".")?;
        let mut history = History::open(dir.path());
        let first = sample(true);
        let mut latest = sample(false);
        latest.completed_utc += 1;
        latest.down.iter_mut().for_each(|s| s.micros *= 2);
        latest.latency_us.fill(9_000);
        history.record(&first)?;
        history.record(&latest)?;
        let mut loaded = History::open(dir.path());
        assert_eq!(loaded.readings, [latest.clone(), first.clone()]);
        assert_eq!(Metric::Download.delta(&latest, &first), Some((-40., false)));
        assert_eq!(Metric::Latency.delta(&latest, &first), Some((-1., true)));
        assert_eq!(Metric::Upload.delta(&latest, &first), None);
        let path = dir.path().join("results.csv");
        loaded.export(&path)?;
        let csv = fs::read_to_string(&path)?;
        assert_eq!(csv.lines().count(), 3);
        assert!(csv.contains("2023-11-14 22:13:21,Quick,40.000,,9.000,0.000,3000000,0\r\n"));
        assert!(csv.contains("Quick,80.000,20.000,10.000,0.000,3000000,750000\r\n"));
        fs::write(&path, b"existing")?;
        assert!(loaded.export(&path).is_err());
        assert_eq!(fs::read(&path)?, b"existing");
        loaded.clear()?;
        assert!(History::open(dir.path()).readings.is_empty());
        Ok(())
    }

    #[test]
    fn keeps_newest_records_and_does_not_replace_invalid_or_unreadable_history() -> io::Result<()> {
        let dir = tempfile::tempdir_in(".")?;
        let latest = sample(true);
        let path = dir.path().join("history.json");
        let mut old = latest.clone();
        old.completed_utc -= 1;
        fs::write(&path, serde_json::to_vec(&vec![old; LIMIT])?)?;
        let mut history = History::open(dir.path());
        history.record(&latest)?;
        let reloaded = History::open(dir.path());
        assert_eq!(reloaded.readings.len(), LIMIT);
        assert_eq!(reloaded.readings[0], latest);
        let mut invalid = latest.clone();
        invalid.down[0].micros = 0;
        for bytes in [b"not history".to_vec(), serde_json::to_vec(&[invalid])?] {
            fs::write(&path, &bytes)?;
            let mut unavailable = History::open(dir.path());
            assert!(unavailable.problem.is_some());
            assert!(unavailable.record(&latest).is_err());
            assert!(unavailable.clear().is_err());
            assert_eq!(fs::read(&path)?, bytes);
        }
        Ok(())
    }
}
