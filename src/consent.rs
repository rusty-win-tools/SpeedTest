use crate::measurement::{ORIGIN, Plan, mb};
use pulse_ui::{self as ui, Palette, egui::*};

// Only this dialog can issue the single-use permission required by the network worker.
pub struct Confirmed(Plan);

impl Confirmed {
    pub fn plan(&self) -> Plan {
        self.0
    }
}

pub enum Decision {
    Waiting,
    Back,
    Start(Confirmed),
}

pub fn review(
    ctx: &Context,
    t: Palette,
    plan: &mut Plan,
    save: &mut bool,
    history_available: bool,
) -> Decision {
    let mut accepted = false;
    let closed = ui::dialog(ctx, t, "Confirm internet test", |ui| {
        ui.label(format!("Cloudflare  ·  {ORIGIN}"));
        ui.checkbox(&mut plan.upload, "Include upload test");
        ui.label(ui::small(t, "Maximum synthetic payload for this test"));
        for (label, bytes) in [("Download", plan.max_down()), ("Upload", plan.max_up())] {
            ui::property(ui, t, label, &format!("{}  ({} bytes)", mb(bytes), bytes));
        }
        ui.label("Headers, replies, network overhead and retransmissions add traffic. Data charges may apply.");
        ui.label("Cloudflare sees your public IP, timing and traffic and may log requests. No files, device identifiers, accounts or history are submitted.");
        if history_available {
            ui.checkbox(save, "Keep this result on this PC (last 100)");
        } else {
            ui.label(ui::small(
                t,
                "Local history is unavailable. This result will not be saved.",
            ));
        }
        ui.horizontal(|ui| {
            let back = ui.button("Back").clicked();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                accepted = ui::primary(ui, t, "Connect and test").clicked();
            });
            back || accepted
        })
        .inner
    });
    if accepted {
        Decision::Start(Confirmed(*plan))
    } else if closed {
        Decision::Back
    } else {
        Decision::Waiting
    }
}
