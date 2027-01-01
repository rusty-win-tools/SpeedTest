use anyhow::{Context, Result, bail, ensure};
use rusty_speedtest_engine::{
    consent::{Confirmed, Gate},
    history::History,
    measurement::{Live, Metric, ORIGIN, Plan, Profile, Reading, Sample, Stage, mb},
    network::{self, Failure},
};
use serde_json::{Value, json};
use std::{
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::mpsc::{self, Receiver},
    thread::{self, JoinHandle},
    time::Instant,
};
use tokio::sync::oneshot;
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW};

struct Worker {
    cancel: Option<oneshot::Sender<()>>,
    live: Live,
    updates: Receiver<Live>,
    handle: JoinHandle<Result<Reading, Failure>>,
    started: Instant,
    save: bool,
}

impl Worker {
    fn start(confirmed: Confirmed, save: bool) -> Result<Self> {
        let live = Live::new(confirmed.plan());
        let (cancel, stop) = oneshot::channel();
        let (publish, updates) = mpsc::channel();
        let handle = thread::Builder::new()
            .name("HTTPS speed test".into())
            .spawn(move || {
                network::run(confirmed, stop, |value| {
                    let _ = publish.send(value);
                })
            })?;
        Ok(Self {
            cancel: Some(cancel),
            live,
            updates,
            handle,
            started: Instant::now(),
            save,
        })
    }

    fn cancel(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

struct ResultView {
    reading: Reading,
    failure: Option<Failure>,
    saved: bool,
    warning: Option<String>,
}

impl ResultView {
    fn save(&mut self) -> Result<()> {
        ensure!(
            self.failure.is_none() && self.reading.valid(),
            "Incomplete tests cannot be saved."
        );
        ensure!(!self.saved, "This result is already in history.");
        let mut history = open_history()?;
        if let Some(error) = history.problem {
            bail!(error);
        }
        history.record(&self.reading)?;
        self.saved = true;
        self.warning = None;
        Ok(())
    }
}

#[derive(Default)]
pub struct Engine {
    gate: Gate,
    lan: crate::lan::Lan,
    worker: Option<Worker>,
    result: Option<ResultView>,
    reviewed_history: Option<Vec<Reading>>,
}

fn open_history() -> Result<History> {
    Ok(History::open(&crate::data_dir()?))
}

pub(crate) fn export_path(folder: &Path, name: &str) -> Result<PathBuf> {
    let path = folder.join(name);
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_uppercase();
    let reserved = matches!(
        base.as_str(),
        "CON" | "AUX" | "PRN" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].into_iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|tail| {
            tail.chars().count() == 1
                && tail
                    .chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
        })
    });
    ensure!(
        !reserved
            && !name
                .chars()
                .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
            && name.len() <= 240
            && name.trim() == name
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
            && path.file_name().is_some_and(|leaf| leaf == name)
            && crate::store::local(&path)
            && !path.components().any(|part| part == Component::ParentDir),
        "Choose a new CSV name in a local folder."
    );
    let letter = folder.as_os_str().as_encoded_bytes()[0];
    let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    ensure!(
        matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3),
        "Choose a local fixed or removable drive."
    );
    for parent in folder.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let metadata = parent.symlink_metadata()?;
        ensure!(
            metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Choose a local folder without redirects or junctions."
        );
    }
    Ok(path)
}

fn plan_view(plan: Plan) -> Value {
    json!({
        "profile":plan.profile, "upload":plan.upload, "requests":plan.requests(), "rounds":plan.rounds(),
        "down":mb(plan.max_down()), "up":mb(plan.max_up()),
        "downBytes":plan.max_down(), "upBytes":plan.max_up()
    })
}

fn reading_view(reading: &Reading) -> Value {
    let metrics = Metric::ALL.map(|metric| {
        json!({
            "name":metric.name(), "unit":metric.unit(), "value":metric.value(reading)
        })
    });
    let rates = |samples: &[Sample]| {
        samples
            .iter()
            .map(|s| {
                json!({
                    "mbps":s.mbps(), "bytes":s.bytes, "milliseconds":s.micros as f64 / 1000.
                })
            })
            .collect::<Vec<_>>()
    };
    json!({
        "time":(reading.completed_utc > 0).then(|| reading.timestamp()),
        "plan":plan_view(reading.plan), "metrics":metrics, "down":rates(&reading.down),
        "up":rates(&reading.up), "latencies":reading.latency_us.iter().map(|us| *us as f64 / 1000.).collect::<Vec<_>>()
    })
}

impl Engine {
    fn require_review(&self, history: &History) -> Result<()> {
        ensure!(
            history.problem.is_none() && self.reviewed_history.as_ref() == Some(&history.readings),
            "History changed. Reload and review it again."
        );
        Ok(())
    }

    fn clear_history(&mut self, history: &mut History, confirmed: bool) -> Result<()> {
        ensure!(
            confirmed && self.worker.is_none(),
            "Finish the current test and confirm before clearing."
        );
        self.require_review(history)?;
        history.clear()?;
        self.result = None;
        self.reviewed_history = None;
        Ok(())
    }

    fn poll(&mut self) {
        let Some(worker) = &mut self.worker else {
            return;
        };
        if let Some(live) = worker.updates.try_iter().last() {
            worker.live = live;
        }
        if !worker.handle.is_finished() {
            return;
        }
        let Some(worker) = self.worker.take() else {
            return;
        };
        let result = worker.handle.join().unwrap_or(Err(Failure::Interrupted));
        let (reading, failure) = match result {
            _ if worker.cancel.is_none() => (worker.live.reading, Some(Failure::Canceled)),
            Ok(reading) if reading.valid() => (reading, None),
            Ok(_) => (worker.live.reading, Some(Failure::InvalidResponse)),
            Err(error) => (worker.live.reading, Some(error)),
        };
        let mut view = ResultView {
            reading,
            failure,
            saved: false,
            warning: None,
        };
        if worker.save
            && view.failure.is_none()
            && let Err(error) = view.save()
        {
            view.warning = Some(format!("Complete, but not saved: {error:#}"));
        }
        self.result = Some(view);
    }

    fn state(&self) -> Value {
        if let Some(w) = &self.worker {
            let live = &w.live;
            return json!({
                "running":true, "progress":live.progress(), "focusUpload":live.stage == Stage::Upload,
                "stage":if w.cancel.is_none() { "Cancelling" } else { live.stage.name() },
                "detail":format!("{} s  ·  {} of {} requests completed  ·  ↓ {}   ↑ {}",
                    w.started.elapsed().as_secs(), live.completed, live.reading.plan.requests(),
                    mb(live.down_bytes()), mb(live.up_bytes())),
                "reading":reading_view(&live.reading)
            });
        }
        if let Some(result) = &self.result {
            let success = result.failure.is_none();
            return json!({
                "running":false, "progress":if success {1} else {0},
                "stage":if success {"Complete"} else {"Incomplete"},
                "detail":result.failure.as_ref().map(|error| format!("{error} Only completed samples are shown. This test was not saved.")).unwrap_or_else(||
                    format!("{}   ·   {} UTC   ·   {}",result.reading.plan.profile.name(),result.reading.timestamp(),if result.saved {"Saved locally"} else {"Session only"})),
                "warning":result.warning, "canSave":success && !result.saved,
                "reading":reading_view(&result.reading)
            });
        }
        json!({"running":false, "stage":"Ready", "detail":"No test has run in this window."})
    }

    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        if request["op"]
            .as_str()
            .is_some_and(|op| op.starts_with("lan_"))
        {
            if request["op"] == "lan_open" {
                ensure!(self.worker.is_none(), "Finish the internet test first.");
                self.gate.dismiss();
            }
            return self.lan.handle(request);
        }
        if matches!(request["op"].as_str(), Some("review" | "start")) {
            ensure!(
                !self.lan.open(),
                "End the local session before testing the internet connection."
            );
        }
        match request["op"].as_str() {
            Some("plans") => {
                return Ok(json!(
                    Profile::ALL
                        .into_iter()
                        .flat_map(|profile| [false, true]
                            .map(|upload| plan_view(Plan { profile, upload })))
                        .collect::<Vec<_>>()
                ));
            }
            Some("review") => {
                ensure!(self.worker.is_none(), "A test is already running.");
                let plan: Plan = serde_json::from_value(request["plan"].clone())?;
                let save = request["save"]
                    .as_bool()
                    .context("Choose whether to save this test.")?;
                if save && let Some(error) = open_history()?.problem {
                    bail!("{error} Turn off Save locally for a session-only test.");
                }
                let id = self.gate.review(plan, save);
                return Ok(
                    json!({"review":id, "plan":plan_view(plan), "origin":ORIGIN, "save":save}),
                );
            }
            Some("start") => {
                ensure!(self.worker.is_none(), "A test is already running.");
                ensure!(
                    request["confirmed"] == true,
                    "Confirmation is required for each run."
                );
                let id = request["review"]
                    .as_u64()
                    .context("Review the test first.")?;
                let (permission, save) = self.gate.accept(id)?;
                self.worker = Some(Worker::start(permission, save)?);
                self.result = None;
            }
            Some("cancel") => {
                self.gate.dismiss();
                if let Some(worker) = &mut self.worker {
                    worker.cancel();
                }
            }
            Some("state") => self.poll(),
            Some("save") => self.result.as_mut().context("Run a test first.")?.save()?,
            Some("history_status") => return Ok(json!({"problem":open_history()?.problem})),
            Some("history_folder") => return Ok(json!(crate::data_dir()?)),
            Some(op @ ("history" | "clear" | "export")) => {
                let mut history = open_history()?;
                if op == "clear" {
                    self.clear_history(&mut history, request["confirmed"] == true)?;
                }
                if op == "export" {
                    ensure!(self.worker.is_none(), "Finish this test before exporting.");
                    self.require_review(&history)?;
                    let path = export_path(
                        Path::new(request["folder"].as_str().context("Choose a folder.")?),
                        request["name"]
                            .as_str()
                            .context("Choose a new CSV file name.")?,
                    )?;
                    history.export(&path)?;
                    return Ok(json!(path));
                }
                self.reviewed_history = history.problem.is_none().then(|| history.readings.clone());
                return Ok(json!({
                    "problem":history.problem, "entries":history.readings.iter().map(reading_view).collect::<Vec<_>>()
                }));
            }
            _ => bail!("Unknown speed test command."),
        }
        Ok(self.state())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.lan.shutdown();
        if let Some(mut worker) = self.worker.take() {
            worker.cancel();
            let _ = worker.handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_is_offline_and_rejects_custom_targets_or_missing_permission() {
        let mut engine = Engine::default();
        let mut request =
            json!({"op":"review","plan":{"profile":"Quick","upload":false},"save":false});
        let review = engine.handle(&request).unwrap();
        assert_eq!(review["plan"]["upBytes"], 0);
        assert_eq!(review["plan"]["downBytes"], 3_000_000);
        assert!(
            engine
                .handle(&json!({"op":"start","review":review["review"]}))
                .is_err()
        );
        engine.handle(&json!({"op":"cancel"})).unwrap();
        assert!(
            engine
                .handle(&json!({"op":"start","confirmed":true,"review":review["review"]}))
                .is_err()
        );
        request["plan"]["target"] = json!("not permitted");
        assert!(engine.handle(&request).is_err());
        assert!(engine.worker.is_none());
    }

    #[test]
    fn interrupted_measurements_never_claim_an_upload_or_allow_saving() {
        let mut partial = Reading::empty(Plan::default());
        partial.latency_us = vec![5_000, 7_000];
        let mut result = ResultView {
            reading: partial,
            failure: Some(Failure::Interrupted),
            saved: false,
            warning: None,
        };
        let metrics = reading_view(&result.reading);
        assert_eq!(metrics["metrics"][1]["value"], Value::Null);
        assert_eq!(metrics["metrics"][2]["value"], 6.);
        assert!(result.save().is_err());
    }

    #[test]
    fn graph_samples_retain_request_timings_and_weighted_rates() {
        let mut partial = Reading::empty(Plan::default());
        partial.down = vec![
            Sample {
                bytes: 5_000_000,
                micros: 500_000,
            },
            Sample {
                bytes: 5_000_000,
                micros: 1_500_000,
            },
        ];
        let view = reading_view(&partial);
        assert_eq!(view["down"][0]["mbps"], 80.);
        assert_eq!(view["down"][1]["milliseconds"], 1500.);
        assert_eq!(view["metrics"][0]["value"], 40.);
        assert_eq!(view["up"], json!([]));
    }

    #[test]
    fn history_clear_needs_current_review_and_removes_the_visible_result() -> Result<()> {
        let dir = tempfile::tempdir_in(std::env::current_dir()?)?;
        let mut history = History::open(dir.path());
        let mut reading = Reading::empty(Plan {
            profile: Profile::Quick,
            upload: false,
        });
        reading.completed_utc = 1_700_000_000;
        reading.latency_us = vec![16_000; 6];
        reading.down = vec![
            Sample {
                bytes: 1_000_000,
                micros: 100_000
            };
            3
        ];
        history.record(&reading)?;
        let mut engine = Engine {
            result: Some(ResultView {
                reading: reading.clone(),
                saved: true,
                warning: None,
                failure: None,
            }),
            reviewed_history: Some(history.readings.clone()),
            gate: Gate::default(),
            worker: None,
            lan: Default::default(),
        };
        assert!(engine.clear_history(&mut history, false).is_err());
        reading.completed_utc += 1;
        history.record(&reading)?;
        assert!(engine.require_review(&history).is_err());
        assert!(engine.clear_history(&mut history, true).is_err());
        assert!(engine.result.is_some());
        engine.reviewed_history = Some(history.readings.clone());
        engine.clear_history(&mut history, true)?;
        assert!(engine.result.is_none());
        assert!(History::open(dir.path()).readings.is_empty());
        Ok(())
    }

    #[test]
    fn csv_names_must_be_local_leaves() -> Result<()> {
        let dir = tempfile::tempdir_in(std::env::current_dir()?)?;
        assert_eq!(
            export_path(dir.path(), "Results.csv")?,
            dir.path().join("Results.csv")
        );
        for name in [
            "other.txt",
            r"..\unexpected.csv",
            "file:stream.csv",
            "AUX.csv",
            "lpt1.output.csv",
            r"F:\elsewhere.csv",
        ] {
            assert!(export_path(dir.path(), name).is_err());
        }
        assert!(export_path(Path::new("relative"), "Results.csv").is_err());
        Ok(())
    }
}
