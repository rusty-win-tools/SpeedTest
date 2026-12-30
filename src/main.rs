#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod charts;
mod consent;
mod history;
mod measurement;
mod network;

use consent::{Confirmed, Decision};
use history::History;
use measurement::{Live, Metric, ORIGIN, Plan, Profile, Reading, Stage, mb};
use network::Failure;
use pulse_ui::{self as ui, Latest, Shell, eframe, egui::*};
use std::{
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

fn main() {
    ui::run("SpeedTest", |_, shell| SpeedTest::new(shell));
}

struct Worker {
    sender: Option<oneshot::Sender<()>>,
    updates: Arc<Latest<Live>>,
    live: Live,
    handle: JoinHandle<Result<Reading, Failure>>,
    started: Instant,
    remember: bool,
}

impl Worker {
    fn cancel(&mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(());
        }
    }
}

struct ResultView {
    reading: Reading,
    saved: bool,
    failure: Option<Failure>,
}

#[derive(Clone, Copy)]
enum Dialog {
    Review,
    Clear,
}

struct SpeedTest {
    shell: Shell,
    page: usize,
    dialog: Option<Dialog>,
    plan: Plan,
    remember: bool,
    worker: Option<Worker>,
    closing: bool,
    result: Option<ResultView>,
    focus: Metric,
    history: History,
    selected: usize,
    baseline: Option<usize>,
    issue: Option<String>,
}

impl SpeedTest {
    fn new(shell: Shell) -> Self {
        let history = History::open(&shell.dir);
        Self {
            shell,
            page: 0,
            dialog: None,
            plan: Plan::default(),
            remember: true,
            worker: None,
            closing: false,
            result: None,
            focus: Metric::Download,
            history,
            selected: 0,
            baseline: None,
            issue: None,
        }
    }

    fn start(&mut self, ctx: &Context, confirmed: Confirmed) {
        if self.worker.is_some() || self.closing {
            return;
        }
        let live = Live::new(confirmed.plan());
        let (sender, stop) = oneshot::channel();
        let updates = Latest::new(ctx);
        let publish = updates.clone();
        let handle = thread::Builder::new()
            .name("Speed test".into())
            .spawn(move || network::run(confirmed, stop, |live| publish.post(live)));
        match handle {
            Ok(handle) => {
                self.page = 0;
                self.issue = None;
                self.result = None;
                self.focus = Metric::Download;
                self.worker = Some(Worker {
                    sender: Some(sender),
                    updates,
                    live,
                    handle,
                    started: Instant::now(),
                    remember: self.remember && self.history.problem.is_none(),
                });
                ctx.request_repaint();
            }
            Err(e) => self.issue = Some(format!("Can't start a test worker: {e}")),
        }
    }

    fn save_result(&mut self) {
        if let Some(report) = &mut self.result
            && !report.saved
            && report.failure.is_none()
        {
            match self.history.record(&report.reading) {
                Ok(()) => {
                    report.saved = true;
                    self.selected = 0;
                    self.baseline = None;
                    self.issue = None;
                }
                Err(e) => {
                    self.issue = Some(format!(
                        "Result shown but not saved: {e} Check free space and permissions, then choose Save locally."
                    ))
                }
            }
        }
    }

    fn poll(&mut self, ctx: &Context) {
        let Some(worker) = &mut self.worker else {
            return;
        };
        if ctx.input(|i| i.viewport().close_requested()) {
            self.closing = true;
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            worker.cancel();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            worker.cancel();
        }
        if let Some(update) = worker.updates.take() {
            worker.live = update;
        }
        if !worker.handle.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let worker = self.worker.take().unwrap();
        let outcome = worker.handle.join().unwrap_or(Err(Failure::Interrupted));
        if self.closing {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        let (reading, failure) = match outcome {
            _ if worker.sender.is_none() => (worker.live.reading, Some(Failure::Canceled)),
            Ok(reading) => (reading, None),
            Err(e) => (worker.live.reading, Some(e)),
        };
        self.result = Some(ResultView {
            reading,
            saved: false,
            failure,
        });
        if worker.remember {
            self.save_result();
        }
        if self.page != 0 {
            self.shell
                .notice("Test ended. Open Test to review the result.");
        }
    }

    fn export(&mut self) {
        if self.history.readings.is_empty() {
            self.shell.notice("No saved tests to export.");
            return;
        }
        let Some(mut path) = rfd::FileDialog::new()
            .set_title("Export history to a new CSV file")
            .add_filter("CSV", &["csv"])
            .set_file_name("Rusty Speed Test.csv")
            .save_file()
        else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("csv");
        }
        match self.history.export(&path) {
            Ok(()) => {
                self.issue = None;
                self.shell.notice(format!("Exported to {}", path.display()));
            }
            Err(e) => {
                self.issue = Some(format!(
                    "Export failed: {e} Choose a new CSV name in a writable folder."
                ))
            }
        }
    }

    fn shortcuts(&mut self, ctx: &Context) {
        if self.dialog.is_some() || self.closing {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::H)) {
            self.page = 1;
        }
        if self.worker.is_some() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter)) {
            self.page = 0;
            self.dialog = Some(Dialog::Review);
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::E)) {
            self.export();
        }
    }

    fn dialogs(&mut self, ctx: &Context) {
        let t = self.shell.t;
        match self.dialog {
            Some(Dialog::Review) => {
                let response = consent::review(
                    ctx,
                    t,
                    &mut self.plan,
                    &mut self.remember,
                    self.history.problem.is_none(),
                );
                match response {
                    Decision::Waiting => {}
                    Decision::Back => self.dialog = None,
                    Decision::Start(confirmed) => {
                        self.dialog = None;
                        self.start(ctx, confirmed);
                    }
                }
            }
            Some(Dialog::Clear) => {
                let mut clear = false;
                if ui::dialog(ctx, t, "Clear local history?", |ui| {
                    ui.label(format!("Remove {} saved tests and dismiss the result on Test? This can't be undone. Exported files are not changed.", self.history.readings.len()));
                    ui.horizontal(|ui| {
                        let back = ui.button("Cancel").clicked();
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            clear = ui
                                .button(RichText::new("Clear history").color(t.danger))
                                .clicked();
                        });
                        back || clear
                    })
                    .inner
                }) {
                    self.dialog = None;
                    if clear {
                        match self.history.clear() {
                            Ok(()) => {
                                self.result = None;
                                self.issue = None;
                                self.selected = 0;
                                self.baseline = None;
                                self.shell.notice("Local history cleared.");
                            }
                            Err(e) => self.issue = Some(format!("Couldn't clear history: {e}")),
                        }
                    }
                }
            }
            None => {}
        }
    }

    fn progress(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let Some(worker) = &mut self.worker else {
            return;
        };
        ui::panel(ui, t, |ui| {
            let p = &worker.live;
            let stage = if worker.sender.is_none() {
                "Canceling…"
            } else {
                p.stage.name()
            };
            let cancel = ui
                .horizontal(|ui| {
                    ui.spinner();
                    ui.label(ui::section(stage));
                    ui.label(ui::small(
                        t,
                        format!(
                            "Request {} of {}    ·    {} s",
                            p.completed + 1,
                            p.reading.plan.requests(),
                            worker.started.elapsed().as_secs()
                        ),
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled(worker.sender.is_some(), Button::new("Cancel"))
                            .on_hover_text("Esc")
                            .clicked()
                    })
                    .inner
                })
                .inner;
            ui::meter(
                ui,
                t,
                p.progress(),
                if p.stage == Stage::Upload {
                    t.series[1]
                } else {
                    t.accent
                },
            );
            ui.label(ui::small(
                t,
                format!(
                    "speed.cloudflare.com    ·    {} received    ·    {} upload confirmed",
                    mb(p.down_bytes()),
                    mb(p.up_bytes())
                ),
            ));
            if cancel {
                worker.cancel();
            }
        });
    }

    fn setup(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        ui::header(ui, "Speed test", |ui| {
            if ui::primary(ui, t, "Review test…")
                .on_hover_text("Review limits and confirm  (Ctrl+Enter)")
                .clicked()
            {
                self.dialog = Some(Dialog::Review);
            }
            ui::badge(ui, t, "No active test");
        });
        ui::panel(ui, t, |ui| {
            ui.horizontal_wrapped(|ui| {
                for profile in Profile::ALL {
                    ui.selectable_value(&mut self.plan.profile, profile, profile.name());
                }
                ui.separator();
                ui.checkbox(&mut self.plan.upload, "Include upload");
                if self.history.problem.is_none() {
                    ui.checkbox(&mut self.remember, "Save locally")
                        .on_hover_text("Keep the latest 100 completed tests in History");
                } else if ui.button("History unavailable").clicked() {
                    self.page = 1;
                }
            });
            ui.label(format!(
                "Next test  ·  {ORIGIN}  ·  Up to {} down / {} up",
                mb(self.plan.max_down()),
                mb(self.plan.max_up())
            ));
            ui.label(ui::small(t, "No connection until you confirm. Cloudflare sees your IP. Overhead and data charges may apply."));
        });
    }

    fn test(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        if self.worker.is_none() {
            self.setup(ui);
        }
        let mut save = false;
        if let Some(result) = &self.result {
            if let Some(error) = &result.failure {
                ui::panel(ui, t, |ui| {
                    ui.label(ui::section("Incomplete test  ·  Not saved").color(t.warning));
                    ui.label(error.to_string());
                    ui.label(ui::small(
                        t,
                        "Only completed samples are shown. Choose Review test to try again.",
                    ));
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label(ui::small(
                        t,
                        format!(
                            "{}  ·  {} UTC  ·  {}",
                            result.reading.plan.profile.name(),
                            result.reading.timestamp(),
                            if result.saved {
                                "Saved locally"
                            } else {
                                "Not saved"
                            }
                        ),
                    ));
                    if !result.saved && self.history.problem.is_none() {
                        save = ui.button("Save locally").clicked();
                    }
                    if result.reading.plan.upload {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.selectable_value(&mut self.focus, Metric::Upload, "Upload");
                            ui.selectable_value(&mut self.focus, Metric::Download, "Download");
                        });
                    }
                });
            }
        }
        if save {
            self.save_result();
        }
        let empty = Reading::empty(self.plan);
        let (reading, metric) = if let Some(worker) = &self.worker {
            let metric = if worker.live.stage == Stage::Upload {
                Metric::Upload
            } else {
                Metric::Download
            };
            (&worker.live.reading, metric)
        } else if let Some(result) = &self.result {
            (&result.reading, self.focus)
        } else {
            (&empty, Metric::Download)
        };
        charts::dashboard(ui, t, reading, metric);
        charts::metrics(ui, t, reading, None);
        ui.label(ui::small(t, "Single-stream HTTPS estimate. Hover over the graph for individual requests. See Method for details."));
    }

    fn history(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        ui::header(ui, "Test history", |ui| {
            ui.add_enabled_ui(
                self.worker.is_none() && !self.history.readings.is_empty(),
                |ui| {
                    if ui::primary(ui, t, "Export CSV")
                        .on_hover_text("Export all saved tests  (Ctrl+E)")
                        .clicked()
                    {
                        self.export();
                    }
                    if ui.button("Clear all").clicked() {
                        self.dialog = Some(Dialog::Clear);
                    }
                },
            );
        });
        if let Some(message) = self.history.problem.clone() {
            ui::panel(ui, t, |ui| {
                ui.label(ui::section("Local history unavailable").color(t.warning));
                ui.label(message);
                ui.horizontal(|ui| {
                    if ui.button("Show folder").clicked()
                        && let Err(e) = ui::native::reveal(&self.shell.dir)
                    {
                        self.shell.notice(format!("Can't show the folder: {e}"));
                    }
                    if ui.button("Retry").clicked() {
                        self.history = History::open(&self.shell.dir);
                    }
                });
            });
            return;
        }
        let rows = &self.history.readings;
        if rows.is_empty() {
            ui::empty(
                ui,
                t,
                "\u{e81c}",
                "No saved tests",
                "Enable Save locally on Test to remember completed results. The newest 100 are kept on this PC.",
            );
            if ui.button("Go to Test").clicked() {
                self.page = 0;
            }
            return;
        }
        let selected = &rows[self.selected];
        ui.horizontal_wrapped(|ui| {
            ui.label(ui::section(format!(
                "{}  ·  {} UTC",
                selected.plan.profile.name(),
                selected.timestamp()
            )));
            if ui
                .add_enabled(
                    rows.len() > 1 && self.baseline != Some(self.selected),
                    Button::new("Set as baseline"),
                )
                .clicked()
            {
                self.baseline = Some(self.selected);
            }
            if self.baseline.is_some() && ui.button("Unpin").clicked() {
                self.baseline = None;
            }
        });
        let base = self
            .baseline
            .filter(|&i| i != self.selected)
            .and_then(|i| rows.get(i));
        if let Some(reference) = base {
            ui.label(ui::small(
                t,
                format!(
                    "Change from {}  ·  {} UTC. Higher rates and lower delays are better.",
                    reference.plan.profile.name(),
                    reference.timestamp()
                ),
            ));
            if selected.plan != reference.plan {
                ui.label(ui::small(t, "These tests used different settings. Compare like profiles for a fairer result.").color(t.warning));
            }
        } else if self.baseline.is_some() {
            ui.label(ui::small(
                t,
                "Baseline pinned. Select another test below to compare.",
            ));
        } else {
            ui.label(ui::small(
                t,
                "Select a test and set it as the baseline. Then choose another row to compare.",
            ));
        }
        charts::metrics(ui, t, selected, base);
        ui.label(ui::small(
            t,
            format!(
                "{} of 100 local results   ·   Newest first   ·   Rates in Mbps, delays in ms",
                rows.len()
            ),
        ));
        history_row(
            ui,
            t,
            &[
                "Completed (UTC)",
                "Profile",
                "Down",
                "Up",
                "Latency",
                "Jitter",
            ],
            true,
            false,
        );
        let height = (ui.ctx().content_rect().height() - 390.).max(110.);
        ScrollArea::vertical()
            .id_salt("history-rows")
            .max_height(height)
            .show_rows(ui, ui::ROW, rows.len(), |ui, range| {
                for index in range {
                    let record = &rows[index];
                    let [down, up, latency, jitter] = Metric::ALL.map(|metric| charts::value(metric, record));
                    let timestamp = record.timestamp();
                    let values = [timestamp.as_str(), record.plan.profile.name(), &down, &up, &latency, &jitter];
                    if history_row(ui, t, &values, false, self.selected == index)
                        .on_hover_text(format!("{timestamp} UTC\nDown: {down} Mbps · Upload: {up}\nLatency: {latency} ms · Jitter: {jitter} ms"))
                        .clicked()
                    {
                        self.selected = index;
                    }
                }
            });
    }

    fn method(&self, ui: &mut Ui) {
        let t = self.shell.t;
        ui.heading("Method & privacy");
        ui::panel(ui, t, |ui| {
            ui.label(ui::section("One confirmed test at a time"));
            ui.label(format!("Every test requires confirmation. The only test host is Cloudflare at {ORIGIN}. There are no background tests, user-supplied servers, redirects, automatic retries, cookies or tracking IDs."));
            ui.label("Maximum synthetic payloads below exclude headers, small acknowledgments, DNS, TLS and retransmissions. Upload is optional. Data charges may apply.");
            for profile in Profile::ALL {
                let p = Plan {
                    profile,
                    upload: true,
                };
                ui::property(
                    ui,
                    t,
                    profile.name(),
                    &format!(
                        "{} rounds  ·  {} down  ·  {} up",
                        p.rounds(),
                        mb(p.max_down()),
                        mb(p.max_up())
                    ),
                );
            }
        });
        for (title, text) in [
            (
                "Latency and jitter",
                "One unscored zero-byte GET warms up the connection. Latency is the median elapsed time of six more zero-byte HTTPS GETs. Jitter is the mean absolute change between consecutive samples. These are application round trips in milliseconds, not ICMP ping.",
            ),
            (
                "Download and upload",
                "One HTTPS request at a time, downloads first. Each round transfers the same share of its direction’s total. Download counts checked response bytes. Upload counts generated bytes after a successful POST reply. Each rate is total bits divided by summed request times in decimal Mbps. Timing includes round trips and server work. The gauge shows the aggregate and the graph shows each request.",
            ),
            (
                "Getting a fair result",
                "Pause other transfers, use the same profile, and repeat under similar conditions. Quick uses less data. Extended can reduce the effect of latency on fast links. Wi-Fi, VPNs, network congestion and distance to Cloudflare all affect results. A single stream may not reach the speed of a multi-stream test.",
            ),
            (
                "Privacy",
                "Cloudflare sees your public IP and normal HTTPS traffic and may log requests. No files, device identifiers, location, account or history data are submitted. Save locally keeps the newest 100 completed results on this PC, including UTC time, settings and timings. Turn it off for a session-only result. Exported CSV files are separate and unencrypted.",
            ),
            (
                "If the test fails",
                "Direct HTTPS is required. Proxies and redirects aren't used. Limits: 8 s to connect, 12 s for a stalled read, 30 s per request and 120 s overall. Incomplete results aren't stored. Check your connection and network policy or try Quick with upload off.",
            ),
            (
                "Keyboard",
                "Ctrl+Enter  Review a test     ·     Esc  Cancel or dismiss\nCtrl+H  History     ·     Ctrl+E  Export CSV     ·     Ctrl+B  Toggle sidebar",
            ),
        ] {
            ui::panel(ui, t, |ui| {
                ui.label(ui::section(title));
                ui.add(Label::new(text).wrap());
            });
        }
    }
}

fn history_row(
    ui: &mut Ui,
    t: ui::Palette,
    values: &[&str; 6],
    header: bool,
    selected: bool,
) -> Response {
    let [when, profile, down, up, latency, jitter] = *values;
    ui::row(
        ui,
        t,
        &[
            (when, 0.29, Align::Min),
            (profile, 0.15, Align::Min),
            (down, 0.14, Align::Max),
            (up, 0.14, Align::Max),
            (latency, 0.15, Align::Max),
            (jitter, 0.13, Align::Max),
        ],
        header,
        selected,
    )
}

impl eframe::App for SpeedTest {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        if self.closing && self.worker.is_none() {
            return;
        }
        self.shell.nav(
            ctx,
            &mut self.page,
            &[
                ("\u{e9d9}", "Test"),
                ("\u{e81c}", "History"),
                ("\u{e946}", "Method"),
            ],
            "Ctrl+Enter   Review\nCtrl+H   History\nEsc   Cancel",
        );
        self.shortcuts(ctx);
        if ctx.input(|i| !i.raw.dropped_files.is_empty()) {
            self.shell
                .notice("Files are never used. Upload tests use generated bytes only.");
        }
        let t = self.shell.t;
        ui::body(t).show(ctx, |ui| {
            self.progress(ui);
            ScrollArea::vertical()
                .id_salt(("page", self.page))
                .show(ui, |ui| {
                    if let Some(message) = &self.issue {
                        let close = ui::panel(ui, t, |ui| {
                            ui.label(RichText::new(message).color(t.warning));
                            ui.button("Dismiss").clicked()
                        });
                        if close {
                            self.issue = None;
                        }
                    }
                    match self.page {
                        0 => self.test(ui),
                        1 => self.history(ui),
                        _ => self.method(ui),
                    }
                });
        });
        self.shell.finish(ctx);
        self.dialogs(ctx);
    }
}

impl Drop for SpeedTest {
    fn drop(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            worker.cancel();
            let _ = worker.handle.join();
        }
    }
}
