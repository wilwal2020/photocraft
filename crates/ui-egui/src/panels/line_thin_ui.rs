//! The Properties panel's Line Thinning section, for a Line Thinning layer (Layer › New Fill
//! Layer › Line Thinning): its settings, each change a `layer.lineThinning.set` (a slider drag
//! one history step), presets (built-in and saved, as Line Weight's: user request) and a graph of
//! how much lines of each width lose. (No Unlink: unlinked, the
//! fill would no longer erase anything.)

use egui::{Stroke, pos2, vec2};
use photocraft_doc::{Layer, LineThin};
use photocraft_engine::line_thin_cmds::SET_ID;
use serde_json::{Value, json};

use crate::theme::Tokens;
use crate::{PhotocraftApp, widgets};

/// One slider: its setting's key, label, range, unit and the value shown (times `scale`).
struct Row {
    key: &'static str,
    label: &'static str,
    min: f32,
    max: f32,
    unit: &'static str,
    scale: f32,
}

const fn row(key: &'static str, label: &'static str, min: f32, max: f32, unit: &'static str, scale: f32) -> Row {
    Row { key, label, min, max, unit, scale }
}

const THIN: [Row; 2] = [row("amount", "Thinner By", 0.0, 20.0, "px", 1.0), row("most", "At Most", 0.0, 100.0, "%", 100.0)];

const WIDTHS: [Row; 3] = [
    row("minWidth", "Leave Lines Up To", 0.0, 20.0, "px", 1.0),
    row("fullWidth", "Full Effect From", 0.5, 40.0, "px", 1.0),
    row("curve", "Curve", -100.0, 100.0, "%", 100.0),
];

const ENDS: [Row; 2] = [row("endTaper", "Taper Length", 0.0, 150.0, "px", 1.0), row("endThin", "Tip Thinness", 0.0, 100.0, "%", 100.0)];

const JOINS: [Row; 3] = [
    row("keepJoins", "Keep Joins Heavy", 0.0, 100.0, "%", 100.0),
    row("joinReach", "Join Reach", 1.0, 100.0, "px", 1.0),
    row("smoothing", "Smoothing", 0.0, 100.0, "%", 100.0),
];

const LEAVE: [Row; 2] =
    [row("hatchingSensitivity", "Hatching Sensitivity", 0.0, 100.0, "%", 100.0), row("solidWidth", "Solid Black Wider Than", 2.0, 100.0, "px", 1.0)];

/// Where the user's own presets are kept (Preferences, beside Line Weight's).
const PRESET_KIND: &str = "lineThinning";

/// Built-in starting points: (name, the settings they change from the defaults).
const BUILTIN: [(&str, &str); 4] =
    [("Default", "{}"), ("Light", r#"{"amount":1}"#), ("Strong", r#"{"amount":4,"most":0.7}"#), ("Even", r#"{"endTaper":0,"keepJoins":0}"#)];

/// The settings as preset params: every setting but the line art layer (it belongs to the
/// document).
fn preset_params(s: &LineThin) -> Value {
    let mut v = serde_json::to_value(s).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.remove("source");
    }
    v
}

/// A preset's settings over the defaults, keeping only settings that still exist.
fn preset_full(set: &Value) -> Value {
    let mut v = preset_params(&LineThin::default());
    if let (Some(o), Some(e)) = (v.as_object_mut(), set.as_object()) {
        for (k, x) in e {
            if o.contains_key(k) {
                o.insert(k.clone(), x.clone());
            }
        }
    }
    v
}

fn value_of(s: &LineThin, key: &str) -> f32 {
    match key {
        "amount" => s.amount,
        "most" => s.most,
        "minWidth" => s.min_width,
        "fullWidth" => s.full_width,
        "curve" => s.curve,
        "endTaper" => s.end_taper,
        "endThin" => s.end_thin,
        "keepJoins" => s.keep_joins,
        "joinReach" => s.join_reach,
        "smoothing" => s.smoothing,
        "hatchingSensitivity" => s.hatching_sensitivity,
        "solidWidth" => s.solid_width,
        _ => 0.0,
    }
}

/// The gesture counter the sliders' `coalesce` keys carry: a new one at each press, so one drag
/// is one history step and the next drag another.
fn gesture(ui: &egui::Ui) -> u64 {
    let key = ui.scope_id().with("gesture");
    let pass = ui.ctx().cumulative_pass_nr();
    let pressed = ui.input(|i| i.pointer.any_pressed());
    ui.data_mut(|d| {
        let g = d.get_temp_mut_or_default::<(u64, u64)>(key);
        if pressed && g.1 != pass {
            g.0 = g.0.wrapping_add(1);
            g.1 = pass;
        }
        g.0
    })
}

fn sliders(ui: &mut egui::Ui, s: &LineThin, rows: &[Row], layer: u64, g: u64, run: &mut Vec<(&'static str, Value)>) {
    for r in rows {
        let mut v = value_of(s, r.key) * r.scale;
        if widgets::slider_row(ui, r.label, &mut v, r.min..=r.max, r.unit, None).changed() {
            let mut p = json!({"layer": layer, "coalesce": format!("lineThinning:{layer}:{}:{g}", r.key)});
            p[r.key] = json!(v / r.scale);
            run.push((SET_ID, p));
        }
    }
}

fn check(ui: &mut egui::Ui, on: bool, key: &str, label: &str, layer: u64, run: &mut Vec<(&'static str, Value)>) {
    let mut v = on;
    if widgets::checkbox(ui, &mut v, label).changed() {
        let mut p = json!({"layer": layer});
        p[key] = json!(v);
        run.push((SET_ID, p));
    }
}

/// The width a line ends up, px, for one drawn `width` px wide (as the thinning takes it away
/// along a line, away from its ends and joins).
pub fn thinned_width(s: &LineThin, width: f32) -> f32 {
    if width <= s.min_width {
        return width;
    }
    let hi = s.full_width.max(s.min_width + 0.01);
    let t = ((width - s.min_width) / (hi - s.min_width)).clamp(0.0, 1.0);
    let share = t.powf(3f32.powf(s.curve.clamp(-1.0, 1.0)));
    width - (s.amount * share).min(s.most.clamp(0.0, 1.0) * width)
}

/// A graph of drawn width (across) against the width left (up): the diagonal is no change, the
/// curve below it what the settings take.
fn curve_graph(ui: &mut egui::Ui, s: &LineThin) {
    let t = Tokens::get(ui.ctx());
    let w = ui.available_width().min(260.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 90.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0, t.text_faint.gamma_multiply(0.5)), egui::StrokeKind::Inside);
    let top = (s.full_width * 1.5).max(s.min_width + 4.0).max(4.0);
    let plot = rect.shrink(6.0);
    let at = |x: f32, y: f32| pos2(plot.left() + x / top * plot.width(), plot.bottom() - y / top * plot.height());
    painter.line_segment([at(0.0, 0.0), at(top, top)], Stroke::new(1.0, t.text_faint));
    for x in [s.min_width, s.full_width] {
        if x > 0.0 && x < top {
            painter.line_segment([at(x, 0.0), at(x, top)], Stroke::new(1.0, t.text_faint.gamma_multiply(0.4)));
        }
    }
    let steps = 64;
    let pts: Vec<egui::Pos2> = (0..=steps).map(|i| top * i as f32 / steps as f32).map(|x| at(x, thinned_width(s, x))).collect();
    painter.add(egui::Shape::line(pts, Stroke::new(1.5, t.accent)));
    let label = |p: egui::Pos2, text: &str, align: egui::Align2| {
        painter.text(p, align, text, egui::FontId::proportional(10.0), t.text_dim);
    };
    label(rect.left_bottom() + vec2(4.0, -2.0), "drawn width →", egui::Align2::LEFT_BOTTOM);
    label(rect.left_top() + vec2(4.0, 2.0), "↑ width left", egui::Align2::LEFT_TOP);
    resp.on_hover_text(format!(
        "Lines up to {:.1} px are left alone; from {:.1} px they lose all {:.1} px (never more than {:.0}% of their width).",
        s.min_width,
        s.full_width,
        s.amount,
        s.most * 100.0
    ));
}

/// The Line Thinning section; `layer` has settings.
pub fn properties(app: &mut PhotocraftApp, ui: &mut egui::Ui, layer: &Layer) {
    let Some(s) = layer.line_thin.as_deref() else { return };
    let t = Tokens::get(ui.ctx());
    let id = layer.id.0;
    let source = app.session.active().and_then(|d| d.doc.layer(s.source)).map(|l| l.name.clone());
    let mut run: Vec<(&'static str, Value)> = Vec::new();
    let saved: Vec<(String, Value)> = crate::dialog_memory::adjust_presets(app, PRESET_KIND).iter().map(|(n, p)| (n.clone(), preset_full(p))).collect();
    let builtin: Vec<(String, Value)> =
        BUILTIN.iter().map(|(n, set)| ((*n).to_string(), preset_full(&serde_json::from_str(set).unwrap_or(Value::Null)))).collect();
    let mut preset = None;
    ui.push_id(("line-thinning", id), |ui| {
        let g = gesture(ui);
        if crate::props_layout::section(ui, "line-thinning", "Line Thinning") {
            let note = match &source {
                Some(name) => format!("Thins “{name}”: made again when it changes. Line Weight layers on it work from the thinned lines."),
                None => "Its line art layer is gone: the thinning stays as it is.".into(),
            };
            ui.label(egui::RichText::new(note).size(11.0).color(t.text_dim));
            if !layer.clipped {
                ui.label(egui::RichText::new("Clip this layer to its line art for it to take effect.").size(11.0).color(t.warning));
            }
            ui.add_space(4.0);
            preset = crate::line_weight_ui::settings_preset_row(ui, preset_params(s), &builtin, &saved, SET_ID, id, &mut run);
            ui.add_space(4.0);
            sliders(ui, s, &THIN, id, g, &mut run);
        }
        if crate::props_layout::section(ui, "line-thinning-widths", "By Line Width") {
            curve_graph(ui, s);
            ui.add_space(4.0);
            sliders(ui, s, &WIDTHS, id, g, &mut run);
        }
        if crate::props_layout::section(ui, "line-thinning-ends", "Line Ends") {
            sliders(ui, s, &ENDS, id, g, &mut run);
        }
        if crate::props_layout::section(ui, "line-thinning-joins", "Joins") {
            sliders(ui, s, &JOINS, id, g, &mut run);
        }
        if crate::props_layout::section(ui, "line-thinning-leave", "Leave Alone") {
            check(ui, s.skip_hatching, "skipHatching", "Hatching", id, &mut run);
            check(ui, s.skip_cross_hatching, "skipCrossHatching", "Cross-Hatching", id, &mut run);
            check(ui, s.skip_tone, "skipTone", "Tone Dots and Specks", id, &mut run);
            check(ui, s.skip_solid, "skipSolid", "Solid Black", id, &mut run);
            ui.add_space(4.0);
            sliders(ui, s, &LEAVE, id, g, &mut run);
            ui.label(
                egui::RichText::new(
                    "To ease the thinning off part of the page, add a second mask to this layer and paint it: grey thins less, black not at all.",
                )
                .size(11.0)
                .color(t.text_dim),
            );
        }
        ui.add_space(6.0);
    });
    if let Some(a) = preset {
        a.apply(app, PRESET_KIND);
    }
    for (cmd, p) in run {
        if let Err(e) = app.run(cmd, p) {
            app.ui.status = e;
            app.ui.status_error = true;
        }
    }
}
