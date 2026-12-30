use crate::measurement::{Metric, Reading};
use pulse_ui::{self as ui, Palette, egui::*};
use std::f32::consts::PI;

pub fn number(value: f64) -> String {
    if value > 0. && value < 0.01 {
        "<0.01".into()
    } else if value < 10. {
        format!("{value:.2}")
    } else if value < 1_000. {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    }
}

pub fn value(metric: Metric, reading: &Reading) -> String {
    if metric == Metric::Upload && !reading.plan.upload {
        "Off".into()
    } else {
        metric
            .value(reading)
            .map(number)
            .unwrap_or_else(|| "—".into())
    }
}

fn ceiling(peak: f64) -> f64 {
    if peak <= 0. {
        return 100.;
    }
    let base = 10_f64.powf(peak.log10().floor());
    [1., 2., 5., 10.]
        .into_iter()
        .map(|n| n * base)
        .find(|n| *n >= peak)
        .unwrap_or(peak)
}

fn gauge(ui: &mut Ui, t: Palette, reading: &Reading, metric: Metric, h: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let paint = ui.painter_at(rect);
    let speed = metric.value(reading).unwrap_or_default();
    let max = ceiling(speed);
    let text = value(metric, reading);
    let color = if metric == Metric::Upload {
        t.series[1]
    } else {
        t.accent
    };
    let r = ((h - 40.) / 1.5).min(rect.width() * 0.5 - 20.);
    let center = pos2(rect.center().x, rect.top() + 15. + r);
    let at = |fraction: f32, radius: f32| {
        let angle = PI * (5. / 6. + fraction * 4. / 3.);
        center + Vec2::angled(angle) * radius
    };
    let arc = |progress: f32, tint| {
        let points = (0..=96).map(|i| at(progress * i as f32 / 96., r)).collect();
        paint.line(points, Stroke::new(10_f32, tint));
        for fraction in [0., progress] {
            paint.circle_filled(at(fraction, r), 5., tint);
        }
    };
    arc(1., t.line);
    for i in 0..=20 {
        let f = i as f32 / 20.;
        let tick = if i % 5 == 0 { 14. } else { 10. };
        paint.line_segment([at(f, r + 8.), at(f, r + tick)], Stroke::new(1_f32, t.sub));
    }
    if speed > 0. {
        let fraction = (speed / max) as f32;
        arc(fraction, color);
        paint.circle_filled(at(fraction, r), 6., color);
        paint.circle_filled(at(fraction, r), 2.5, t.panel);
    }
    let mut font = (r * 0.49).min(46.);
    if text.len() > 6 {
        font *= 0.76;
    }
    for (offset, label, size, tint) in [
        (-0.52, metric.name(), ui::CAPTION, color),
        (-0.10, &text, font, t.ink),
        (0.29, "Mbps", ui::CAPTION, t.sub),
    ] {
        paint.text(
            center + vec2(0., offset * r),
            Align2::CENTER_CENTER,
            label,
            ui::bold(size),
            tint,
        );
    }
    for (f, label) in [(0., "0".to_owned()), (1., max.to_string())] {
        paint.text(
            pos2(at(f, r).x, rect.bottom()),
            Align2::CENTER_BOTTOM,
            label,
            ui::bold(12.),
            t.sub,
        );
    }
    response.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Label,
            true,
            format!("{}: {text} Mbps", metric.name()),
        )
    });
}

fn graph(ui: &mut Ui, t: Palette, reading: &Reading, h: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let paint = ui.painter_at(rect);
    let plot = Rect::from_min_max(rect.min + vec2(48., 35.), rect.max - vec2(10., 26.));
    let caption = FontId::proportional(12.);
    let rounds = reading.plan.rounds();
    let peak = reading
        .down
        .iter()
        .chain(&reading.up)
        .map(|s| s.mbps())
        .fold(0_f64, f64::max);
    let max = ceiling(peak);
    paint.text(
        rect.min,
        Align2::LEFT_TOP,
        "Mbps per request",
        ui::bold(13.),
        t.sub,
    );
    let x = |i: usize| plot.left() + plot.width() * i as f32 / (rounds - 1) as f32;
    let y = |value: f64| plot.bottom() - plot.height() * (value / max) as f32;
    for rate in [0., max / 2., max] {
        paint.hline(plot.x_range(), y(rate), Stroke::new(1_f32, t.line));
        if peak > 0. {
            paint.text(
                pos2(plot.left() - 9., y(rate)),
                Align2::RIGHT_CENTER,
                rate,
                caption.clone(),
                t.sub,
            );
        }
    }
    for i in 0..rounds {
        paint.text(
            pos2(x(i), rect.bottom()),
            Align2::CENTER_BOTTOM,
            i + 1,
            caption.clone(),
            t.sub,
        );
    }
    for (samples, color, label, dx) in [
        (&reading.down, t.accent, "Down", 110.),
        (&reading.up, t.series[1], "Up", 42.),
    ] {
        if label == "Up" && !reading.plan.upload {
            continue;
        }
        let anchor = pos2(rect.right() - dx, rect.top() + 8.);
        paint.circle_filled(anchor, 4., color);
        paint.text(
            anchor + vec2(9., 0.),
            Align2::LEFT_CENTER,
            label,
            ui::bold(12.),
            color,
        );
        let mut previous = None;
        for (i, sample) in samples.iter().enumerate() {
            let point = pos2(x(i), y(sample.mbps()));
            if let Some(prev) = previous {
                paint.line_segment([prev, point], Stroke::new(2.5_f32, color));
            }
            paint.circle_filled(point, 4., color);
            paint.circle_filled(point, 1.7, t.panel);
            previous = Some(point);
        }
    }
    if peak == 0. {
        let message = Rect::from_center_size(plot.center(), vec2(plot.width() - 10., 28.));
        paint.rect_filled(message, ui::RADIUS, t.panel);
        paint.text(
            plot.center(),
            Align2::CENTER_CENTER,
            "Waiting for samples",
            caption,
            t.sub,
        );
    } else if let Some(pos) = response.hover_pos() {
        let fraction = ((pos.x - plot.left()) / plot.width()).clamp(0., 1.);
        let i = (fraction * (rounds - 1) as f32).round() as usize;
        let mut tooltip = format!("Request {}", i + 1);
        for (label, data) in [("Download", &reading.down), ("Upload", &reading.up)] {
            if let Some(sample) = data.get(i) {
                tooltip.push_str(&format!("\n{label}: {} Mbps", number(sample.mbps())));
            }
        }
        response.on_hover_text(tooltip);
    }
}

pub fn dashboard(ui: &mut Ui, t: Palette, reading: &Reading, focus: Metric) {
    ui::panel(ui, t, |ui| {
        let h = (ui.ctx().content_rect().height() * 0.28).clamp(145., 235.);
        ui.columns(2, |cols| {
            gauge(&mut cols[0], t, reading, focus, h);
            graph(&mut cols[1], t, reading, h);
        });
    });
}

pub fn metrics(ui: &mut Ui, t: Palette, reading: &Reading, baseline: Option<&Reading>) {
    ui::panel(ui, t, |ui| {
        ui.spacing_mut().item_spacing.y = 3.;
        ui.columns(4, |cols| {
            for (col, metric) in cols.iter_mut().zip(Metric::ALL) {
                col.label(ui::small(
                    t,
                    format!("{}  ·  {}", metric.name(), metric.unit()),
                ));
                let color = match metric {
                    Metric::Download => t.accent,
                    Metric::Upload => t.series[1],
                    _ => t.ink,
                };
                col.label(
                    RichText::new(value(metric, reading))
                        .font(ui::bold(24.))
                        .color(color),
                );
                if let Some(base) = baseline {
                    if let Some((diff, improved)) = metric.delta(reading, base) {
                        let color = if diff.abs() < 0.005 {
                            t.sub
                        } else if improved {
                            t.series[0]
                        } else {
                            t.warning
                        };
                        col.label(
                            ui::small(t, format!("{diff:+.2} {}", metric.unit())).color(color),
                        );
                    } else {
                        col.label(ui::small(t, "No comparison"));
                    }
                }
            }
        });
    });
}
