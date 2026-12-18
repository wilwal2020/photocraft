//! The Properties panel's Line Weight section, for a Line Weight layer (Layer › New Fill Layer ›
//! Line Weight): its settings, each change a `layer.lineWeight.set` (a slider drag one history
//! step), saved presets, the outer outline (round a selection of the flats), Unlink and Show
//! Detection.

use photocraft_doc::{Layer, LineWeight, WeightSide};
use serde_json::{Value, json};

use crate::theme::Tokens;
use crate::{PhotocraftApp, widgets};

/// One slider: its setting's key, label, range, unit and the value shown (times `scale`).
struct Row {
    key: &'static str,
    label: &'static str,
    max: f32,
    min: f32,
    unit: &'static str,
    scale: f32,
}

const fn row(key: &'static str, label: &'static str, min: f32, max: f32, unit: &'static str, scale: f32) -> Row {
    Row { key, label, max, min, unit, scale }
}

const WEIGHT: [Row; 7] = [
    row("strength", "Strength", 0.0, 400.0, "%", 100.0),
    row("maxAdd", "Most Added", 0.0, 20.0, "px", 1.0),
    row("joins", "Joins", 0.0, 100.0, "%", 100.0),
    row("joinReach", "Join Reach", 1.0, 100.0, "px", 1.0),
    row("curves", "Curves", 0.0, 100.0, "%", 100.0),
    row("smoothing", "Smoothing", 0.0, 100.0, "%", 100.0),
    row("straight", "Straight Lines", 0.0, 100.0, "%", 100.0),
];

const SHAPE: [Row; 3] = [
    row("sharpAngle", "Keep Points Sharper Than", 0.0, 180.0, "°", 1.0),
    row("pointTaper", "Taper into Points", 0.0, 100.0, "px", 1.0),
    row("endKeep", "Keep Line Ends", 0.0, 100.0, "px", 1.0),
];

const OUTLINE: [Row; 4] = [
    row("outline", "Outline Weight", 0.0, 20.0, "px", 1.0),
    row("outlineTaper", "Taper into Points", 0.0, 100.0, "px", 1.0),
    row("outlineInward", "Lines Into It", 0.0, 100.0, "%", 100.0),
    row("outlineReach", "Fading Over", 1.0, 200.0, "px", 1.0),
];

/// The outline's variation: heavier on the shadow side, swelling along it.
const OUTLINE_VARY: [Row; 4] = [
    row("outlineShade", "Heavier Away from Light", 0.0, 100.0, "%", 100.0),
    row("outlineLight", "Light From", -180.0, 180.0, "°", 1.0),
    row("outlineVary", "Swell and Thin", 0.0, 100.0, "%", 100.0),
    row("outlineVaryLength", "Swell Length", 4.0, 400.0, "px", 1.0),
];

const LEAVE: [Row; 3] = [
    row("hatchingSensitivity", "Hatching Sensitivity", 0.0, 100.0, "%", 100.0),
    row("solidWidth", "Solid Black Wider Than", 2.0, 100.0, "px", 1.0),
    row("minWidth", "Lines Thinner Than", 0.0, 20.0, "px", 1.0),
];

fn value_of(s: &LineWeight, key: &str) -> f32 {
    match key {
        "strength" => s.strength,
        "maxAdd" => s.max_add,
        "joins" => s.joins,
        "joinReach" => s.join_reach,
        "curves" => s.curves,
        "smoothing" => s.smoothing,
        "straight" => s.straight,
        "sharpAngle" => s.sharp_angle,
        "endKeep" => s.end_keep,
        "hatchingSensitivity" => s.hatching_sensitivity,
        "solidWidth" => s.solid_width,
        "minWidth" => s.min_width,
        "outline" => s.outline,
        "outlineInward" => s.outline_inward,
        "outlineReach" => s.outline_reach,
        "outlineTaper" => s.outline_taper,
        "outlineLight" => s.outline_light,
        "outlineShade" => s.outline_shade,
        "outlineVary" => s.outline_vary,
        "outlineVaryLength" => s.outline_vary_length,
        "pointTaper" => s.point_taper,
        _ => 0.0,
    }
}

fn side_name(s: WeightSide) -> &'static str {
    match s {
        WeightSide::Both => "both",
        WeightSide::Outward => "outward",
        WeightSide::Inward => "inward",
    }
}

/// Where the user's own presets are kept (Preferences, beside the adjustment presets).
const PRESET_KIND: &str = "lineWeight";

/// Longest preset name kept.
const NAME_MAX: usize = 64;

/// Built-in starting points: (name, the settings they change from the defaults).
const BUILTIN: [(&str, &str); 4] =
    [("Default", "{}"), ("Subtle", r#"{"strength":0.6}"#), ("Bold", r#"{"strength":1.6,"maxAdd":5}"#), ("Joins Only", r#"{"curves":0,"straight":0}"#)];

/// The settings as preset params: every setting but the line art layer, the outline's area and
/// whether it is drawn, and whether the weight takes the line art's colours (they belong to the
/// document).
fn preset_params(s: &LineWeight) -> Value {
    let mut v = serde_json::to_value(s).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.remove("source");
        o.remove("outlineArea");
        o.remove("outlineEnabled");
        o.remove("colorFromLineArt");
    }
    v
}

/// A preset's settings over the defaults, keeping only settings that still exist.
fn preset_full(set: &Value) -> Value {
    let mut v = preset_params(&LineWeight::default());
    if let (Some(o), Some(e)) = (v.as_object_mut(), set.as_object()) {
        for (k, x) in e {
            if o.contains_key(k) {
                o.insert(k.clone(), x.clone());
            }
        }
    }
    v
}

/// Whether two settings are the same (numbers within rounding).
pub(crate) fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => (x.as_f64().unwrap_or(f64::NAN) - y.as_f64().unwrap_or(f64::NAN)).abs() < 1e-3,
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, xv)| y.get(k).is_some_and(|yv| same(xv, yv))),
        _ => a == b,
    }
}

/// What the preset row asks the panel to do.
pub(crate) enum PresetAction {
    Save(String, Value),
    Delete(String),
}

impl PresetAction {
    /// Save or delete the preset in Preferences, kept under `kind`.
    pub(crate) fn apply(self, app: &mut PhotocraftApp, kind: &str) {
        match self {
            PresetAction::Save(name, params) => crate::dialog_memory::save_adjust_preset(app, kind, &name, params),
            PresetAction::Delete(name) => crate::dialog_memory::delete_adjust_preset(app, kind, &name),
        }
    }
}

/// The Preset row: built-in and saved presets (picking one sets all the settings, one history
/// step), Save… (names the current settings) and Delete (the saved preset shown).
fn preset_row(ui: &mut egui::Ui, s: &LineWeight, saved: &[(String, Value)], layer: u64, run: &mut Vec<(&'static str, Value)>) -> Option<PresetAction> {
    let builtin: Vec<(String, Value)> =
        BUILTIN.iter().map(|(n, set)| ((*n).to_string(), preset_full(&serde_json::from_str(set).unwrap_or(Value::Null)))).collect();
    let saved: Vec<(String, Value)> = saved.iter().map(|(n, p)| (n.clone(), preset_full(p))).collect();
    settings_preset_row(ui, preset_params(s), &builtin, &saved, photocraft_engine::line_weight_cmds::SET_ID, layer, run)
}

/// A Preset row for a layer's settings (Line Weight, Line Thinning): `now` the settings as preset
/// params, `builtin` and `saved` presets filled out to every setting; picking one runs `set_id`
/// on `layer` with it.
pub(crate) fn settings_preset_row(
    ui: &mut egui::Ui,
    now: Value,
    builtin: &[(String, Value)],
    saved: &[(String, Value)],
    set_id: &'static str,
    layer: u64,
    run: &mut Vec<(&'static str, Value)>,
) -> Option<PresetAction> {
    let t = Tokens::get(ui.ctx());
    let current_saved = saved.iter().find(|(_, p)| same(p, &now)).map(|(n, _)| n.clone());
    let current = current_saved.clone().or_else(|| builtin.iter().find(|(_, p)| same(p, &now)).map(|(n, _)| n.clone()));
    let naming_id = ui.scope_id().with("preset-naming");
    let mut naming: Option<String> = ui.data(|d| d.get_temp::<String>(naming_id));
    let mut pick: Option<Value> = None;
    let mut action = None;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Preset:").color(t.text_dim));
        let combo = craft_ui::ComboBox::from_id_salt(ui.scope_id().with("preset"))
            .selected_text(current.clone().unwrap_or_else(|| "Custom".into()))
            .width((ui.available_width() - 120.0).clamp(90.0, 160.0))
            .icon(widgets::chevron_icon)
            .show_ui(ui, |ui| {
                for (name, set) in builtin {
                    if ui.selectable_label(false, name).clicked() {
                        pick = Some(set.clone());
                    }
                }
                if !saved.is_empty() {
                    ui.separator();
                }
                for (name, set) in saved {
                    if ui.selectable_label(false, name).clicked() {
                        pick = Some(set.clone());
                    }
                }
            });
        let _ = combo.response.accessible_name("Preset:");
        if widgets::compact_button(ui, "Save…", 22.0).on_hover_text("Save the current settings as a preset").clicked() {
            naming = if naming.is_some() { None } else { Some(current_saved.clone().unwrap_or_default()) };
        }
        if let Some(name) = &current_saved
            && widgets::compact_button(ui, "Delete", 22.0).on_hover_text("Delete this saved preset").clicked()
        {
            action = Some(PresetAction::Delete(name.clone()));
        }
    });
    if let Some(set) = pick
        && !same(&set, &now)
    {
        let mut p = set;
        p["layer"] = json!(layer);
        run.push((set_id, p));
    }
    if let Some(name) = naming.as_mut() {
        let (mut save, mut cancel) = (false, false);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Name:").color(t.text_dim));
            let r =
                widgets::text_field_ex(ui, ui.scope_id().with("preset-name-field"), name, "Preset name", 150.0, false, Some(NAME_MAX)).accessible_name("Name:");
            if !r.has_focus() && !r.lost_focus() && name.is_empty() {
                r.request_focus();
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            cancel = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
            let ok = !name.trim().is_empty();
            save = ui.add_enabled_ui(ok, |ui| widgets::compact_button(ui, "Save", 22.0)).inner.clicked() || (enter && ok);
            cancel |= widgets::compact_button(ui, "Cancel", 22.0).clicked();
        });
        if save {
            action = Some(PresetAction::Save(name.trim().chars().take(NAME_MAX).collect(), now));
            naming = None;
        } else if cancel {
            naming = None;
        }
    }
    ui.data_mut(|d| match naming {
        Some(n) => {
            d.insert_temp(naming_id, n);
        }
        None => d.remove::<String>(naming_id),
    });
    action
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

fn sliders(ui: &mut egui::Ui, s: &LineWeight, rows: &[Row], layer: u64, g: u64, run: &mut Vec<(&'static str, Value)>) {
    for r in rows {
        let mut v = value_of(s, r.key) * r.scale;
        let resp = widgets::slider_row(ui, r.label, &mut v, r.min..=r.max, r.unit, None);
        if resp.changed() {
            let mut p = json!({"layer": layer, "coalesce": format!("lineWeight:{layer}:{}:{g}", r.key)});
            p[r.key] = json!(v / r.scale);
            run.push((photocraft_engine::line_weight_cmds::SET_ID, p));
        }
    }
}

fn check(ui: &mut egui::Ui, on: bool, key: &str, label: &str, layer: u64, run: &mut Vec<(&'static str, Value)>) {
    let mut v = on;
    if widgets::checkbox(ui, &mut v, label).changed() {
        let mut p = json!({"layer": layer});
        p[key] = json!(v);
        run.push((photocraft_engine::line_weight_cmds::SET_ID, p));
    }
}

fn side(ui: &mut egui::Ui, id: &str, label: &str, key: &str, now: WeightSide, layer: u64, run: &mut Vec<(&'static str, Value)>) {
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).color(t.text_dim));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut v = now;
            let options = [(WeightSide::Both, "Both Sides"), (WeightSide::Outward, "Outward"), (WeightSide::Inward, "Inward")];
            if widgets::dropdown(ui, id, label, &mut v, &options, 120.0) && v != now {
                let mut p = json!({"layer": layer});
                p[key] = json!(side_name(v));
                run.push((photocraft_engine::line_weight_cmds::SET_ID, p));
            }
        });
    });
}

/// The Line Weight section; `layer` has settings.
pub fn properties(app: &mut PhotocraftApp, ui: &mut egui::Ui, layer: &Layer) {
    let Some(s) = layer.line_weight.as_deref() else { return };
    let t = Tokens::get(ui.ctx());
    let id = layer.id.0;
    let source = app.session.active().and_then(|d| d.doc.layer(s.source)).map(|l| l.name.clone());
    let has_selection = app.session.active().is_some_and(|d| d.doc.selection.is_some());
    let area_kept = app.session.active().is_some_and(|d| s.outline_area.as_ref().is_some_and(|n| d.doc.channels.iter().any(|c| &c.name == n)));
    let saved = crate::dialog_memory::adjust_presets(app, PRESET_KIND);
    let mut run: Vec<(&'static str, Value)> = Vec::new();
    let mut preset = None;
    ui.push_id(("line-weight", id), |ui| {
        let g = gesture(ui);
        if crate::props_layout::section(ui, "line-weight", "Line Weight") {
            let note = match &source {
                Some(name) => format!("From “{name}”: made again when it changes."),
                None => "Its line art layer is gone: the weight stays as it is.".into(),
            };
            ui.label(egui::RichText::new(note).size(11.0).color(t.text_dim));
            ui.add_space(4.0);
            // User request: the weight takes the line art's colours, and paint clipped to the
            // line art colours it too.
            check(ui, s.color_from_line_art, "colorFromLineArt", "Color from the Line Art", id, &mut run);
            if s.color_from_line_art {
                ui.label(
                    egui::RichText::new("Each line's weight takes its colour, and layers clipped to the line art colour the weight too.")
                        .size(11.0)
                        .color(t.text_dim),
                );
            }
            ui.add_space(4.0);
            preset = preset_row(ui, s, &saved, id, &mut run);
            ui.add_space(4.0);
            sliders(ui, s, &WEIGHT, id, g, &mut run);
            side(ui, "lw-curve-side", "Curves Thicken", "curveSide", s.curve_side, id, &mut run);
            side(ui, "lw-grow", "Grow", "grow", s.grow, id, &mut run);
        }
        if crate::props_layout::section(ui, "line-weight-shape", "Points and Ends") {
            sliders(ui, s, &SHAPE, id, g, &mut run);
        }
        if crate::props_layout::section(ui, "line-weight-outline", "Outer Outline") {
            let note = match (&s.outline_area, area_kept) {
                (Some(name), true) => format!("Goes round “{name}” (an alpha channel): lines along its edge gain weight on the outside."),
                (Some(name), false) => format!("The channel “{name}” is gone: select the flats and set it again."),
                (None, _) => "Select the flats (what the outline goes round), then set the outline from the selection.".into(),
            };
            ui.label(egui::RichText::new(note).size(11.0).color(t.text_dim));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_enabled_ui(has_selection, |ui| {
                    let label = if area_kept { "Set Again from Selection" } else { "Set from Selection" };
                    if widgets::secondary_button(ui, label, 0.0)
                        .on_hover_text("The selection (the flats) is kept in an alpha channel as what the outer outline goes round")
                        .on_disabled_hover_text("Select the flats first")
                        .clicked()
                    {
                        run.push((photocraft_engine::line_weight_cmds::OUTLINE_ID, json!({"layer": id})));
                    }
                });
                if s.outline_area.is_some() && widgets::secondary_button(ui, "Remove", 0.0).on_hover_text("No outer outline (the channel stays)").clicked() {
                    run.push((photocraft_engine::line_weight_cmds::SET_ID, json!({"layer": id, "outlineArea": null})));
                }
            });
            if s.outline_area.is_some() {
                ui.add_space(4.0);
                check(ui, s.outline_enabled, "outlineEnabled", "Draw the Outline", id, &mut run);
                ui.add_enabled_ui(s.outline_enabled, |ui| {
                    sliders(ui, s, &OUTLINE, id, g, &mut run);
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("Variation").size(11.0).color(t.text_dim));
                    sliders(ui, s, &OUTLINE_VARY, id, g, &mut run);
                });
            }
        }
        if crate::props_layout::section(ui, "line-weight-leave", "Leave Alone") {
            check(ui, s.skip_hatching, "skipHatching", "Hatching", id, &mut run);
            check(ui, s.skip_cross_hatching, "skipCrossHatching", "Cross-Hatching", id, &mut run);
            check(ui, s.skip_tone, "skipTone", "Tone Dots and Specks", id, &mut run);
            check(ui, s.skip_solid, "skipSolid", "Solid Black", id, &mut run);
            ui.add_space(4.0);
            sliders(ui, s, &LEAVE, id, g, &mut run);
            ui.label(
                egui::RichText::new(
                    "To ease weight off part of the page, add a second mask to this layer and paint it: grey thins the added weight, black takes it off.",
                )
                .size(11.0)
                .color(t.text_dim),
            );
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if widgets::secondary_button(ui, "Show Detection", 0.0)
                .on_hover_text("A new layer showing what was taken for lines, hatching, tone and solid black")
                .clicked()
            {
                run.push((photocraft_engine::line_weight_cmds::DETECTION_ID, json!({"layer": id})));
            }
            if widgets::secondary_button(ui, "Unlink", 0.0)
                .on_hover_text("Keep the weight as an ordinary fill layer with a mask, to paint on by hand")
                .clicked()
            {
                run.push((photocraft_engine::line_weight_cmds::UNLINK_ID, json!({"layer": id})));
            }
        });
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
