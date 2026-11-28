use crate::ipc::{LearnedPointSummary, StatusSnapshot};
use gtk4::prelude::*;
use gtk4::DrawingArea;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

const MAX_SAMPLES: usize = 120;

#[derive(Clone, Debug)]
pub struct TelemetrySample {
    pub als: f64,
    pub luma: Option<f64>,
    pub brightness: Option<f64>,
}

pub struct TelemetryHistory {
    pub samples: VecDeque<TelemetrySample>,
}

impl TelemetryHistory {
    pub fn new() -> Self {
        Self {
            samples: VecDeque::with_capacity(MAX_SAMPLES),
        }
    }

    pub fn push_from_snapshot(&mut self, snapshot: &StatusSnapshot, selected_output: Option<&str>) {
        let output = selected_output
            .and_then(|name| snapshot.outputs.iter().find(|o| o.name == name))
            .or_else(|| {
                snapshot
                    .outputs
                    .iter()
                    .find(|o| o.kind != "keyboard")
                    .or_else(|| snapshot.outputs.first())
            });
        let als_val = snapshot.als.value.unwrap_or(0) as f64;
        // Compress wide lux ranges logarithmically into 0..100 for display
        let als_norm = if snapshot.als.kind == "time" || snapshot.als.kind == "webcam" {
            als_val.clamp(0.0, 100.0)
        } else {
            ((als_val + 1.0).log10() / 3.0 * 100.0).clamp(0.0, 100.0)
        };
        let sample = TelemetrySample {
            als: als_norm,
            luma: output.and_then(|o| o.luma.map(|v| v as f64)),
            brightness: output.and_then(|o| o.brightness.map(|v| v as f64)),
        };
        if self.samples.len() >= MAX_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }
}

pub fn build_telemetry_chart(history: Rc<RefCell<TelemetryHistory>>) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_height(170);
    area.set_hexpand(true);
    area.set_draw_func(move |_, cr, width, height| {
        let w = width as f64;
        let h = height as f64;
        let pad_left = 36.0;
        let pad_right = 12.0;
        let pad_top = 24.0;
        let pad_bottom = 22.0;
        let plot_w = (w - pad_left - pad_right).max(10.0);
        let plot_h = (h - pad_top - pad_bottom).max(10.0);

        // Background
        cr.set_source_rgba(0.12, 0.13, 0.16, 0.35);
        cr.rectangle(0.0, 0.0, w, h);
        let _ = cr.fill();

        // Gridlines & Y labels
        cr.set_line_width(1.0);
        cr.set_font_size(10.0);
        for pct in [0, 25, 50, 75, 100] {
            let y = pad_top + plot_h * (1.0 - pct as f64 / 100.0);
            cr.set_source_rgba(0.6, 0.6, 0.65, 0.22);
            cr.move_to(pad_left, y);
            cr.line_to(pad_left + plot_w, y);
            let _ = cr.stroke();

            cr.set_source_rgba(0.75, 0.75, 0.8, 0.8);
            cr.move_to(4.0, y + 3.5);
            let _ = cr.show_text(&format!("{pct}%"));
        }

        // Legend
        let legend = [
            ("Brightness", (0.98, 0.76, 0.22)),
            ("Screen Luma", (0.36, 0.72, 0.98)),
            ("ALS (scaled)", (0.45, 0.86, 0.54)),
        ];
        let mut lx = pad_left;
        for (label, (r, g, b)) in legend {
            cr.set_source_rgb(r, g, b);
            cr.rectangle(lx, 7.0, 10.0, 10.0);
            let _ = cr.fill();
            cr.set_source_rgba(0.85, 0.87, 0.9, 0.95);
            cr.move_to(lx + 14.0, 16.0);
            let _ = cr.show_text(label);
            lx += 105.0;
        }

        let hist = history.borrow();
        let n = hist.samples.len();
        if n < 2 {
            cr.set_source_rgba(0.7, 0.7, 0.75, 0.75);
            cr.move_to(pad_left + 12.0, pad_top + plot_h / 2.0);
            let _ = cr.show_text("Waiting for live telemetry samples...");
            return;
        }

        let x_at = |idx: usize| -> f64 {
            pad_left + plot_w * (idx as f64 / (MAX_SAMPLES.saturating_sub(1)).max(1) as f64)
                + plot_w * ((MAX_SAMPLES.saturating_sub(n)) as f64 / MAX_SAMPLES as f64)
        };
        let y_at = |val: f64| -> f64 { pad_top + plot_h * (1.0 - val.clamp(0.0, 100.0) / 100.0) };

        // Plot ALS
        draw_series(
            cr,
            &hist.samples,
            |s| Some(s.als),
            &x_at,
            &y_at,
            (0.45, 0.86, 0.54),
        );
        // Plot Luma
        draw_series(
            cr,
            &hist.samples,
            |s| s.luma,
            &x_at,
            &y_at,
            (0.36, 0.72, 0.98),
        );
        // Plot Brightness
        draw_series(
            cr,
            &hist.samples,
            |s| s.brightness,
            &x_at,
            &y_at,
            (0.98, 0.76, 0.22),
        );
    });
    area
}

fn draw_series(
    cr: &gtk4::cairo::Context,
    samples: &VecDeque<TelemetrySample>,
    extract: impl Fn(&TelemetrySample) -> Option<f64>,
    x_at: &impl Fn(usize) -> f64,
    y_at: &impl Fn(f64) -> f64,
    color: (f64, f64, f64),
) {
    cr.set_source_rgba(color.0, color.1, color.2, 0.95);
    cr.set_line_width(2.0);
    let mut started = false;
    for (idx, sample) in samples.iter().enumerate() {
        if let Some(val) = extract(sample) {
            let x = x_at(idx);
            let y = y_at(val);
            if !started {
                cr.move_to(x, y);
                started = true;
            } else {
                cr.line_to(x, y);
            }
        } else {
            started = false;
        }
    }
    if started {
        let _ = cr.stroke();
    }
}

pub fn build_learned_scatter_chart(points: Rc<RefCell<Vec<LearnedPointSummary>>>) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_height(190);
    area.set_hexpand(true);
    area.set_draw_func(move |_, cr, width, height| {
        let w = width as f64;
        let h = height as f64;
        let pad_left = 40.0;
        let pad_right = 16.0;
        let pad_top = 24.0;
        let pad_bottom = 26.0;
        let plot_w = (w - pad_left - pad_right).max(10.0);
        let plot_h = (h - pad_top - pad_bottom).max(10.0);

        cr.set_source_rgba(0.12, 0.13, 0.16, 0.35);
        cr.rectangle(0.0, 0.0, w, h);
        let _ = cr.fill();

        cr.set_font_size(10.0);
        for pct in [0, 25, 50, 75, 100] {
            let y = pad_top + plot_h * (1.0 - pct as f64 / 100.0);
            cr.set_source_rgba(0.6, 0.6, 0.65, 0.2);
            cr.move_to(pad_left, y);
            cr.line_to(pad_left + plot_w, y);
            let _ = cr.stroke();
            cr.set_source_rgba(0.75, 0.75, 0.8, 0.8);
            cr.move_to(4.0, y + 3.5);
            let _ = cr.show_text(&format!("{pct}%"));
        }

        let pts = points.borrow();
        if pts.is_empty() {
            cr.set_source_rgba(0.75, 0.75, 0.8, 0.8);
            cr.move_to(pad_left + 12.0, pad_top + plot_h / 2.0);
            let _ = cr.show_text("No learned points yet for this output/channel.");
            return;
        }

        let max_als = pts.iter().map(|p| p.als).max().unwrap_or(100).max(1) as f64;
        cr.set_source_rgba(0.75, 0.75, 0.8, 0.85);
        cr.move_to(pad_left, h - 6.0);
        let _ = cr.show_text("ALS: 0");
        cr.move_to(pad_left + plot_w - 58.0, h - 6.0);
        let _ = cr.show_text(&format!("ALS: {}", max_als as u64));
        cr.move_to(pad_left, 15.0);
        let _ = cr.show_text("Learned Value vs ALS (color = Screen Luma: blue=dark -> amber=bright)");

        for pt in pts.iter() {
            let x = pad_left + plot_w * (pt.als as f64 / max_als).clamp(0.0, 1.0);
            let val_pct = if let Some(max_v) = pt.max_value.filter(|&m| m > 0) {
                (pt.value as f64 / max_v as f64) * 100.0
            } else {
                pt.value as f64
            };
            let y = pad_top + plot_h * (1.0 - (val_pct / 100.0).clamp(0.0, 1.0));
            let t = (pt.luma as f64 / 100.0).clamp(0.0, 1.0);
            cr.set_source_rgba(0.25 + 0.73 * t, 0.65 - 0.15 * t, 0.95 - 0.75 * t, 0.9);
            cr.arc(x, y, 5.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        }
    });
    area
}
