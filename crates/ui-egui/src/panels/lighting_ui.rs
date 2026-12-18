//! The Properties panel's Lighting section, for a Lighting group (Layer › New Lighting, user
//! request 2026-12-09): the lights (on/off, colour, solo, add, duplicate, delete), the chosen
//! light's settings, presets, the shading style, how each part takes light, depth, the maps and
//! what Make Layers makes. Each change is a `layer.lighting.set` (a slider drag one history step,
//! drawn coarser while it moves).

use photocraft_color::BlendMode;
use photocraft_doc::Layer;
use photocraft_doc::lighting::{LightAs, LightKind, LightRig, MapSource, Material, RigLight, ShadowAs};
use photocraft_engine::lighting_cmds::{MAKE_LAYERS_ID, MAPS_ID, SET_ID};
use serde_json::{Value, json};

use crate::line_weight_ui::settings_preset_row;
use crate::theme::Tokens;
use crate::{PhotocraftApp, widgets};

/// Where the user's own presets are kept.
const PRESET_KIND: &str = "lighting";

/// Built-in light setups.
const BUILTIN: [(&str, &str); 6] = [
    ("Key + Rim", r#"[{"kind":"sun","name":"Sun","angle":135,"height":40},{"kind":"rim","name":"Rim","angle":-30},{"kind":"ambient","name":"Ambient"}]"#),
    (
        "Sunset",
        r#"[{"kind":"sun","name":"Sun","angle":165,"height":12,"color":[1.0,0.62,0.35],"strength":0.8},{"kind":"rim","name":"Rim","angle":15,"color":[1.0,0.5,0.35]},{"kind":"ambient","name":"Ambient","sky":[0.55,0.45,0.8],"ground":[0.45,0.3,0.25]}]"#,
    ),
    ("Top Light", r#"[{"kind":"sun","name":"Sun","angle":90,"height":65},{"kind":"ambient","name":"Ambient","strength":0.25}]"#),
    (
        "Under-lit Horror",
        r#"[{"kind":"sun","name":"Sun","angle":-90,"height":20,"color":[0.75,1.0,0.6],"strength":0.7},{"kind":"ambient","name":"Ambient","sky":[0.2,0.25,0.2],"ground":[0.4,0.6,0.35],"strength":0.5}]"#,
    ),
    (
        "Backlit",
        r#"[{"kind":"sun","name":"Sun","angle":100,"height":-35,"strength":0.4},{"kind":"rim","name":"Rim Left","angle":160},{"kind":"rim","name":"Rim Right","angle":20},{"kind":"ambient","name":"Ambient","strength":0.5}]"#,
    ),
    ("Flat Front", r#"[{"kind":"sun","name":"Sun","angle":90,"height":85}]"#),
];

/// A preset's lights filled out to every setting, numbered.
fn full_lights(lights: &Value) -> Value {
    let list = lights.as_array().cloned().unwrap_or_default();
    let out: Vec<Value> = list
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let kind: LightKind = l.get("kind").and_then(|k| serde_json::from_value(k.clone()).ok()).unwrap_or_default();
            let mut v = serde_json::to_value(RigLight::of(kind, i as u32 + 1)).unwrap_or(Value::Null);
            if let (Some(o), Some(e)) = (v.as_object_mut(), l.as_object()) {
                for (k, x) in e {
                    if o.contains_key(k) && k != "id" {
                        o.insert(k.clone(), x.clone());
                    }
                }
            }
            v
        })
        .collect();
    json!({"lights": out})
}

/// The current lights as preset params (ids renumbered, so a saved preset matches its own).
fn preset_now(rig: &LightRig) -> Value {
    full_lights(&serde_json::to_value(&rig.lights).unwrap_or(Value::Null))
}

/// What one frame of the panel asks for.
struct Out<'a> {
    layer: u64,
    gesture: u64,
    run: &'a mut Vec<(&'static str, Value)>,
}

impl Out<'_> {
    fn set(&mut self, mut p: Value) {
        p["layer"] = json!(self.layer);
        self.run.push((SET_ID, p));
    }

    /// A slider's change: one history step a drag, coarse while it moves.
    fn slid(&mut self, key: &str, resp: &egui::Response, p: Value) {
        if resp.changed() || resp.drag_stopped() {
            let mut p = p;
            p["coalesce"] = json!(format!("lighting:{}:{key}:{}", self.layer, self.gesture));
            p["preview"] = json!(resp.dragged() && !resp.drag_stopped());
            self.set(p);
        }
    }

    fn light(&mut self, id: u32, change: Value) {
        let mut c = change;
        c["id"] = json!(id);
        self.set(json!({"light": c}));
    }
}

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

/// A slider for a group setting `key`, shown times `scale`.
#[allow(clippy::too_many_arguments)]
fn slider(ui: &mut egui::Ui, o: &mut Out<'_>, label: &str, key: &str, now: f32, range: std::ops::RangeInclusive<f32>, unit: &str, scale: f32) {
    let mut v = now * scale;
    let resp = widgets::slider_row(ui, label, &mut v, range, unit, None);
    let mut p = json!({});
    p[key] = json!(v / scale);
    o.slid(key, &resp, p);
}

/// A slider for light `id`'s setting `key`.
#[allow(clippy::too_many_arguments)]
fn light_slider(ui: &mut egui::Ui, o: &mut Out<'_>, id: u32, label: &str, key: &str, now: f32, range: std::ops::RangeInclusive<f32>, unit: &str, scale: f32) {
    let mut v = now * scale;
    let resp = widgets::slider_row(ui, label, &mut v, range, unit, None);
    let mut c = json!({"id": id});
    c[key] = json!(v / scale);
    o.slid(&format!("{id}:{key}"), &resp, json!({"light": c}));
}

fn check(ui: &mut egui::Ui, on: bool, label: &str, change: impl FnOnce(bool) -> Value, o: &mut Out<'_>) {
    let mut v = on;
    if widgets::checkbox(ui, &mut v, label).changed() {
        o.set(change(v));
    }
}

/// A labelled dropdown; `Some` with the new choice.
fn pick<T: PartialEq + Clone>(ui: &mut egui::Ui, id: &str, label: &str, now: T, options: &[(T, &str)]) -> Option<T> {
    let t = Tokens::get(ui.ctx());
    let mut out = None;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).color(t.text_dim));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut v = now.clone();
            if widgets::dropdown(ui, id, label, &mut v, options, 140.0) && v != now {
                out = Some(v);
            }
        });
    });
    out
}

fn to_u8(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn from_u8(c: [u8; 3]) -> [f32; 3] {
    c.map(|v| f32::from(v) / 255.0)
}

/// A colour well; `Some` with the new sRGB colour.
fn color(ui: &mut egui::Ui, now: [f32; 3], title: &str) -> Option<[f32; 3]> {
    let mut c = to_u8(now);
    widgets::color_edit_button_srgb(ui, &mut c, title).changed().then(|| from_u8(c))
}

fn color_row(ui: &mut egui::Ui, label: &str, now: [f32; 3]) -> Option<[f32; 3]> {
    let t = Tokens::get(ui.ctx());
    let mut out = None;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).color(t.text_dim));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| out = color(ui, now, label));
    });
    out
}

fn note(ui: &mut egui::Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    ui.label(egui::RichText::new(text).size(11.0).color(t.text_dim));
}

const KINDS: [(LightKind, &str); 4] = [(LightKind::Sun, "Sun"), (LightKind::Lamp, "Lamp"), (LightKind::Rim, "Rim"), (LightKind::Ambient, "Ambient")];

fn kind_name(k: LightKind) -> &'static str {
    match k {
        LightKind::Sun => "sun",
        LightKind::Lamp => "lamp",
        LightKind::Rim => "rim",
        LightKind::Ambient => "ambient",
    }
}

/// The lights list: eye, colour, name and kind, Solo.
fn lights_list(ui: &mut egui::Ui, rig: &LightRig, chosen: Option<u32>, o: &mut Out<'_>) {
    let t = Tokens::get(ui.ctx());
    for l in &rig.lights {
        ui.push_id(("light", l.id), |ui| {
            ui.horizontal(|ui| {
                let mut on = l.on;
                if widgets::checkbox(ui, &mut on, "").on_hover_text("Turn this light on or off").changed() {
                    o.light(l.id, json!({"on": on}));
                }
                let shown = if l.kind == LightKind::Ambient { l.sky } else { l.color };
                if let Some(c) = color(ui, shown, &format!("{} Color", l.name)) {
                    let key = if l.kind == LightKind::Ambient { "sky" } else { "color" };
                    let mut ch = json!({});
                    ch[key] = json!(c);
                    o.light(l.id, ch);
                }
                let text = egui::RichText::new(format!("{}  ", l.name)).color(if l.on { t.text } else { t.text_dim });
                if ui.selectable_label(chosen == Some(l.id), text).clicked() {
                    crate::light_ring::select(o.layer, l.id);
                }
                ui.label(egui::RichText::new(l.kind.label()).size(11.0).color(t.text_dim));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let solo = l.on && rig.lights.iter().all(|x| x.id == l.id || !x.on);
                    let label = if solo { "Unsolo" } else { "Solo" };
                    if widgets::compact_button(ui, label, 20.0).on_hover_text("Show only this light (again: all of them)").clicked() {
                        let lights: Vec<Value> = rig
                            .lights
                            .iter()
                            .map(|x| {
                                let mut v = serde_json::to_value(x).unwrap_or(Value::Null);
                                v["on"] = json!(solo || x.id == l.id);
                                v
                            })
                            .collect();
                        o.set(json!({"lights": lights}));
                    }
                });
            });
        });
    }
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        for (k, label) in KINDS {
            if widgets::compact_button(ui, &format!("+ {label}"), 22.0).on_hover_text(format!("Add a {} light", label.to_lowercase())).clicked() {
                o.set(json!({"addLight": kind_name(k)}));
            }
        }
        if let Some(id) = chosen {
            if widgets::compact_button(ui, "Duplicate", 22.0).clicked() {
                o.set(json!({"duplicateLight": id}));
            }
            if widgets::compact_button(ui, "Delete", 22.0).clicked() {
                o.set(json!({"removeLight": id}));
            }
        }
    });
}

/// The chosen light's settings.
fn light_settings(ui: &mut egui::Ui, l: &RigLight, long: f32, o: &mut Out<'_>) {
    let id = l.id;
    let name_key = ui.scope_id().with(("light-name", id));
    let mut name = ui.data(|d| d.get_temp::<String>(name_key)).unwrap_or_else(|| l.name.clone());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Name").color(Tokens::get(ui.ctx()).text_dim));
        let r = widgets::text_field_ex(ui, name_key.with("field"), &mut name, "Light name", 160.0, false, Some(40));
        if r.lost_focus() {
            let n = name.trim().to_string();
            if !n.is_empty() && n != l.name {
                o.light(id, json!({"name": n}));
            }
            ui.data_mut(|d| d.remove::<String>(name_key));
        } else if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(name_key, name.clone()));
        }
    });
    if let Some(k) = pick(ui, &format!("lt-kind-{id}"), "Type", l.kind, &KINDS) {
        o.light(id, json!({"kind": kind_name(k)}));
    }
    if l.kind == LightKind::Ambient {
        if let Some(c) = color_row(ui, "Sky", l.sky) {
            o.light(id, json!({"sky": c}));
        }
        if let Some(c) = color_row(ui, "Ground", l.ground) {
            o.light(id, json!({"ground": c}));
        }
        light_slider(ui, o, id, "Strength", "strength", l.strength, 0.0..=200.0, "%", 100.0);
        note(ui, "Fills the shadows with the sky's colour on what faces up and the ground's on what faces down.");
        return;
    }
    if let Some(c) = color_row(ui, "Color", l.color) {
        o.light(id, json!({"color": c}));
    }
    light_slider(ui, o, id, "Strength", "strength", l.strength, 0.0..=200.0, "%", 100.0);
    match l.kind {
        LightKind::Lamp => {
            light_slider(ui, o, id, "X", "x", l.x, -long..=2.0 * long, "px", 1.0);
            light_slider(ui, o, id, "Y", "y", l.y, -long..=2.0 * long, "px", 1.0);
            light_slider(ui, o, id, "Height", "lampHeight", l.lamp_height, 0.0..=long, "px", 1.0);
            light_slider(ui, o, id, "Reach", "reach", l.reach, 1.0..=3.0 * long, "px", 1.0);
            light_slider(ui, o, id, "Depth", "depth", l.depth, 0.0..=200.0, "%", 100.0);
            light_slider(ui, o, id, "Spread", "spread", l.spread, -100.0..=100.0, "%", 100.0);
            note(
                ui,
                "Reach: where its light ends. Depth: how much darker the far parts and what lies deeper get, however far it reaches. Spread: 100% the rays spread out from the lamp, 0 they run parallel, below 0 they close in.",
            );
        }
        LightKind::Sun => {
            light_slider(ui, o, id, "Depth", "depth", l.depth, 0.0..=200.0, "%", 100.0);
            note(ui, "Depth: the sun fades as a lamp does, the far parts and what lies deeper darker. 0 is even light.");
        }
        // Suns and rims are aimed on the ring (user request, 2026-12-10: no From and Height here).
        _ => {}
    }
    if l.kind == LightKind::Rim {
        light_slider(ui, o, id, "Width", "width", l.width, 0.0..=100.0, "%", 100.0);
        return;
    }
    light_slider(ui, o, id, "Shadow Softness", "softness", l.softness, 0.0..=100.0, "%", 100.0);
    check(ui, l.shadows, "Casts Shadows", |v| json!({"light": {"id": id, "shadows": v}}), o);
    check(ui, l.shades, "Makes the Shadow Side", |v| json!({"light": {"id": id, "shades": v}}), o);
    check(ui, l.light_layer, "Its Own Light Layer", |v| json!({"light": {"id": id, "lightLayer": v}}), o);
}

const BLENDS_SHADOW: [(BlendMode, &str); 5] = [
    (BlendMode::Multiply, "Multiply"),
    (BlendMode::LinearBurn, "Linear Burn"),
    (BlendMode::ColorBurn, "Color Burn"),
    (BlendMode::Darken, "Darken"),
    (BlendMode::Normal, "Normal"),
];
const BLENDS_LIGHT: [(BlendMode, &str); 7] = [
    (BlendMode::ColorDodge, "Color Dodge"),
    (BlendMode::LinearDodge, "Linear Dodge (Add)"),
    (BlendMode::Screen, "Screen"),
    (BlendMode::Overlay, "Overlay"),
    (BlendMode::SoftLight, "Soft Light"),
    (BlendMode::Lighten, "Lighten"),
    (BlendMode::Normal, "Normal"),
];

fn blend(ui: &mut egui::Ui, id: &str, label: &str, now: BlendMode, options: &[(BlendMode, &str)], key: &str, o: &mut Out<'_>) {
    if let Some(b) = pick(ui, id, label, now, options) {
        let mut out = json!({});
        out[key] = serde_json::to_value(b).unwrap_or(Value::Null);
        o.set(json!({"outputs": out}));
    }
}

/// The Lighting section; `layer` is a Lighting group.
pub fn properties(app: &mut PhotocraftApp, ui: &mut egui::Ui, layer: &Layer) {
    let Some(rig) = layer.lighting.as_deref() else { return };
    let id = layer.id.0;
    let long = app.session.active().map_or(1000.0, |d| d.doc.bounds().width().max(d.doc.bounds().height()) as f32);
    let saved = crate::dialog_memory::adjust_presets(app, PRESET_KIND);
    // Reads the rate the prices below are shown in kroner at.
    let _ = crate::ai_funds_ui::Ledger::of(app);
    let maps = photocraft_engine::lighting_cmds::maps_group_of(layer).map(|l| (l.id.0, l.visible));
    let has_nb = |role: &str| photocraft_engine::lighting_cmds::has_map(layer, role);
    let mut run: Vec<(&'static str, Value)> = Vec::new();
    let mut preset = None;
    ui.push_id(("lighting", id), |ui| {
        let mut o = Out { layer: id, gesture: gesture(ui), run: &mut run };
        let chosen = crate::light_ring::selected(id, rig);
        if crate::props_layout::section(ui, "lighting", "Lights") {
            note(ui, "With the Move tool, drag the dots on the ring round the figure: the middle is light from the front, the ring from the side, the dashed band from behind.");
            let mut balls = crate::light_ball::shown();
            if widgets::checkbox(ui, &mut balls, "Light Balls on the Canvas").on_hover_text("A ball for each light: drag on it to aim the light, right-drag to move it out of the way").changed() {
                crate::light_ball::set_shown(balls);
            }
            ui.add_space(4.0);
            let builtin: Vec<(String, Value)> = BUILTIN.iter().map(|(n, l)| ((*n).to_string(), full_lights(&serde_json::from_str(l).unwrap_or(Value::Null)))).collect();
            let saved: Vec<(String, Value)> = saved.iter().map(|(n, p)| (n.clone(), full_lights(p.get("lights").unwrap_or(&Value::Null)))).collect();
            preset = settings_preset_row(ui, preset_now(rig), &builtin, &saved, SET_ID, id, o.run);
            ui.add_space(4.0);
            lights_list(ui, rig, chosen, &mut o);
            if let Some(l) = chosen.and_then(|c| rig.lights.iter().find(|l| l.id == c)) {
                ui.add_space(6.0);
                widgets::hairline(ui);
                ui.add_space(4.0);
                light_settings(ui, l, long, &mut o);
            }
        }
        if crate::props_layout::section(ui, "lighting-style", "Shading") {
            if let Some(s) = pick(ui, "lt-style", "Style", u8::from(rig.hard), &[(0, "Soft"), (1, "Hard")]) {
                o.set(json!({"hard": s > 0}));
            }
            slider(ui, &mut o, "Shadow Size", "shadowSize", rig.shadow_size, 0.0..=100.0, "%", 100.0);
            if rig.hard {
                slider(ui, &mut o, "Edge Softness", "edge", rig.edge, 0.0..=100.0, "%", 100.0);
            }
            slider(ui, &mut o, "Ambient Occlusion", "creases", rig.creases, 0.0..=100.0, "%", 100.0);
            check(ui, rig.tones >= 2, "Shadow Tones", |v| json!({"tones": if v { 2 } else { 1 }}), &mut o);
            if rig.tones >= 2 {
                note(ui, "One Shadow mask: the main shadow in grey, the deep shadow and occlusion on toward white.");
                slider(ui, &mut o, "Main Shadow", "shadowLevel", rig.shadow_level, 5.0..=100.0, "%", 100.0);
                slider(ui, &mut o, "Deep Shadow", "deep", rig.deep, 0.0..=100.0, "%", 100.0);
            }
            check(ui, rig.highlights, "Highlights", |v| json!({"highlights": v}), &mut o);
            slider(ui, &mut o, "Light on the Lines", "lightOnLines", rig.light_on_lines, 0.0..=100.0, "%", 100.0);
        }
        if !rig.parts.is_empty() && crate::props_layout::section(ui, "lighting-materials", "Materials") {
            note(ui, "How each part (from the flats) takes light.");
            let options = [(Material::Matte, "Matte"), (Material::Soft, "Soft (Skin)"), (Material::Shiny, "Shiny (Hair)"), (Material::Ignore, "Leave Alone"), (Material::Background, "Background")];
            for (i, p) in rig.parts.iter().enumerate() {
                ui.push_id(("part", i), |ui| {
                    ui.horizontal(|ui| {
                        let (r, painter) = ui.allocate_painter(egui::vec2(12.0, 12.0), egui::Sense::hover());
                        painter.rect_filled(r.rect, 2.0, egui::Color32::from_rgb(p.color[0], p.color[1], p.color[2]));
                        ui.label(&p.name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut m = p.material;
                            if widgets::dropdown(ui, &format!("lt-mat-{i}"), &p.name, &mut m, &options, 120.0) && m != p.material {
                                o.set(json!({"part": {"index": i, "material": m}}));
                            }
                        });
                    });
                });
            }
        }
        if crate::props_layout::section(ui, "lighting-depth", "Depth") {
            slider(ui, &mut o, "Depth", "depthStrength", rig.depth_strength, 0.0..=300.0, "%", 100.0);
            slider(ui, &mut o, "Backdrop Distance", "backdrop", rig.backdrop, 0.0..=50.0, "%", 100.0);
            check(ui, rig.backdrop_shadows, "Shadows on the Backdrop", |v| json!({"backdropShadows": v}), &mut o);
        }
        if crate::props_layout::section(ui, "lighting-maps", "Maps") {
            let src = [(MapSource::Local, "This Computer"), (MapSource::NanoBanana, "Nano Banana 3")];
            if let Some(s) = pick(ui, "lt-shapes", "Shapes From", rig.shapes, &src) {
                o.set(json!({"shapes": s}));
            }
            if let Some(s) = pick(ui, "lt-shadows", "Shadows From", rig.shadow_depth, &src) {
                o.set(json!({"shadowDepth": s}));
            }
            if let Some(s) = pick(ui, "lt-occlusion", "Occlusion From", rig.occlusion_from, &src) {
                o.set(json!({"occlusionFrom": s}));
            }
            let missing = (rig.shapes == MapSource::NanoBanana && !has_nb("map:nbNormals"))
                || (rig.shadow_depth == MapSource::NanoBanana && !has_nb("map:nbDepth"))
                || (rig.occlusion_from == MapSource::NanoBanana && !has_nb("map:nbOcclusion"));
            if missing {
                note(ui, &format!("Nano Banana's map isn't made yet: Refresh Maps asks for it (sent to Google, about {} a map). Until then this computer's is used.", crate::ai_funds_ui::price(0.07)));
            }
            let chosen = if rig.layers.is_empty() { "Line art and flats: found by themselves" } else { "Line art and flats: the layers chosen" };
            note(ui, chosen);
            ui.horizontal_wrapped(|ui| {
                if widgets::secondary_button(ui, "Layers…", 0.0).on_hover_text("Choose which layers are the line art, the flats and the background").clicked() {
                    crate::lighting_layers_ui::open_edit(id, &rig.layers);
                }
                if widgets::secondary_button(ui, "Refresh Maps", 0.0).on_hover_text("Measure the drawing again after changing the flats or line art").clicked() {
                    o.run.push((MAPS_ID, json!({"layer": id})));
                }
                let any_nb = [rig.shapes, rig.shadow_depth, rig.occlusion_from].contains(&MapSource::NanoBanana);
                if any_nb
                    && widgets::secondary_button(ui, "Ask Nano Banana Again", 0.0).on_hover_text(format!("New Nano Banana maps (about {} each)", crate::ai_funds_ui::price(0.07))).clicked()
                {
                    o.run.push((MAPS_ID, json!({"layer": id, "nanoBanana": true})));
                }
                if let Some((maps, shown)) = maps {
                    let label = if shown { "Hide Maps" } else { "View Maps" };
                    if widgets::secondary_button(ui, label, 0.0).on_hover_text("The maps are layers in the Lighting Maps group: paint on them to fix the shapes").clicked() {
                        o.run.push((if shown { "layer.hideLayers" } else { "layer.showLayers" }, json!({"layer": maps})));
                    }
                }
            });
        }
        if crate::props_layout::section(ui, "lighting-output", "Layers Made") {
            let out = &rig.outputs;
            if let Some(s) = pick(ui, "lt-shadow-as", "Shadows", out.shadow_as, &[(ShadowAs::Shading, "Shading Layer"), (ShadowAs::Solid, "Solid Color")]) {
                o.set(json!({"outputs": {"shadowAs": s}}));
            }
            match out.shadow_as {
                ShadowAs::Shading => note(ui, "The Shadow layer is a Shading adjustment: set its colours on the layer itself; they follow the light as it moves."),
                ShadowAs::Solid => {
                    blend(ui, "lt-shadow-blend", "Shadow Blend", out.shadow_blend, &BLENDS_SHADOW, "shadowBlend", &mut o);
                    if let Some(c) = color_row(ui, "Shadow Color", out.shadow_color) {
                        o.set(json!({"outputs": {"shadowColor": c}}));
                    }
                }
            }
            if let Some(s) = pick(ui, "lt-light-as", "Lights", out.light_as, &[(LightAs::Lighting, "Lighting Layer"), (LightAs::Solid, "Solid Color")]) {
                o.set(json!({"outputs": {"lightAs": s}}));
            }
            if out.light_as == LightAs::Solid {
                blend(ui, "lt-light-blend", "Light Blend", out.light_blend, &BLENDS_LIGHT, "lightBlend", &mut o);
                blend(ui, "lt-rim-blend", "Rim Blend", out.rim_blend, &BLENDS_LIGHT, "rimBlend", &mut o);
            }
            blend(ui, "lt-hl-blend", "Highlight Blend", out.highlight_blend, &BLENDS_LIGHT, "highlightBlend", &mut o);
            blend(ui, "lt-amb-blend", "Ambient Blend", out.ambient_blend, &BLENDS_LIGHT, "ambientBlend", &mut o);
        }
        ui.add_space(6.0);
        if widgets::secondary_button(ui, "Make Layers", 0.0)
            .on_hover_text("Keep the shadow and light layers as ordinary layers to paint on, and drop the settings and maps")
            .clicked()
        {
            o.run.push((MAKE_LAYERS_ID, json!({"layer": id})));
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
