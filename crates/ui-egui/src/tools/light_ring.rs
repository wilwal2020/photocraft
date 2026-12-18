//! The lighting ring on the canvas (Layer › New Lighting, user request 2026-12-09): with a
//! Lighting group selected and the Move tool, a ring round the figure aims its lights. A light's
//! dot in the middle lights it from the front, on the ring from the side, out in the dashed band
//! from behind (it still casts shadows, as from the side: user request, 2026-12-10). Lamps are dots at their place with their reach dashed round them (Shift-drag up and
//! down: higher or lower). The ring's middle square moves it; its edge resizes it. Right-click a
//! dot: whether it casts shadows, on or off; the shadow side stays (user request, 2026-12-10, in
//! place of the band outside the ring, where a light came from behind and cast no shadows).
//!
//! Dragging redraws the light coarsely as it moves; letting go draws it finely, one history step.

use std::cell::{Cell, RefCell};

use egui::{Color32, Pos2, Stroke, pos2, vec2};
use photocraft_doc::lighting::{LightKind, LightRig, RigLight};
use photocraft_engine::lighting_cmds::SET_ID;
use serde_json::{Value, json};

use crate::PhotocraftApp;
use crate::canvas::{ToolEvent, ViewXform};
use crate::state::Tool;

/// How far out the "from behind" band reaches, a share of the ring's radius.
const BEHIND: f32 = 0.35;
/// Grab distance, screen pixels.
const GRAB: f32 = 9.0;

#[derive(Clone, Copy, Debug)]
enum Grab {
    /// A sun's or rim's dot.
    Dot(u32),
    /// A lamp: moved, or (Shift) raised and lowered.
    Lamp { id: u32, height: bool, from: [f32; 2], start: f32 },
    /// The ring's middle.
    Middle { from: [f32; 2], ring: [f32; 3] },
    /// The ring's edge.
    Edge,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    layer: u64,
    grab: Grab,
    gesture: u64,
    moved: bool,
}

thread_local! {
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
    static GESTURE: Cell<u64> = const { Cell::new(0) };
    static SELECTED: RefCell<Vec<(u64, u32)>> = const { RefCell::new(Vec::new()) };
}

/// The light the panel and the ring have chosen in group `layer`: the one picked, else the first.
pub fn selected(layer: u64, rig: &LightRig) -> Option<u32> {
    let picked = SELECTED.with(|s| s.borrow().iter().find(|(l, _)| *l == layer).map(|(_, id)| *id));
    picked.filter(|id| rig.lights.iter().any(|l| l.id == *id)).or_else(|| rig.lights.first().map(|l| l.id))
}

pub fn select(layer: u64, light: u32) {
    SELECTED.with(|s| {
        let mut s = s.borrow_mut();
        s.retain(|(l, _)| *l != layer);
        s.push((layer, light));
    });
}

/// The active Lighting group's id and settings, when the ring is shown (Move tool).
fn active(app: &PhotocraftApp, tool: Tool) -> Option<(u64, LightRig)> {
    if tool != Tool::Move {
        return None;
    }
    let d = app.session.active()?;
    let l = d.doc.layer(d.active_layer?)?;
    Some((l.id.0, l.lighting.as_deref()?.clone()))
}

/// The ring in document pixels: centre and radius (a ring that was never placed sits round the
/// canvas).
fn ring(app: &PhotocraftApp, rig: &LightRig) -> ([f32; 2], f32) {
    if rig.ring[2] > 0.0 {
        return ([rig.ring[0], rig.ring[1]], rig.ring[2]);
    }
    let (w, h) = app.session.active().map_or((1000.0, 1000.0), |d| (d.doc.bounds().width() as f32, d.doc.bounds().height() as f32));
    ([w / 2.0, h / 2.0], w.min(h) * 0.45)
}

/// Where a sun or rim light's dot is.
fn dot(c: [f32; 2], r: f32, l: &RigLight) -> [f32; 2] {
    let d = if l.height >= 0.0 { r * (1.0 - l.height / 90.0) } else { r * (1.0 + BEHIND * (-l.height / 89.0).min(1.0)) };
    let a = l.angle.to_radians();
    [c[0] + d * a.cos(), c[1] - d * a.sin()]
}

/// The angle and height a dot at `p` means.
fn aim_of(c: [f32; 2], r: f32, p: [f32; 2]) -> (f32, f32) {
    let (dx, dy) = (p[0] - c[0], p[1] - c[1]);
    let d = (dx * dx + dy * dy).sqrt() / r.max(1.0);
    let angle = (-dy).atan2(dx).to_degrees();
    let height = if d <= 1.0 { 90.0 * (1.0 - d) } else { -89.0 * ((d - 1.0) / BEHIND).min(1.0) };
    (angle, height)
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// What is under document point `p`; `tol` is the grab distance in document pixels.
fn hit(rig: &LightRig, c: [f32; 2], r: f32, p: [f32; 2], tol: f32, chosen: Option<u32>, shift: bool) -> Option<Grab> {
    let mut lights: Vec<&RigLight> = rig.lights.iter().filter(|l| l.kind != LightKind::Ambient).collect();
    // The chosen light first, so it wins when dots overlap.
    lights.sort_by_key(|l| Some(l.id) != chosen);
    for l in lights {
        if l.kind == LightKind::Lamp {
            if dist([l.x, l.y], p) <= tol {
                return Some(Grab::Lamp { id: l.id, height: shift, from: p, start: l.lamp_height });
            }
        } else if dist(dot(c, r, l), p) <= tol {
            return Some(Grab::Dot(l.id));
        }
    }
    if dist(c, p) <= tol * 1.2 {
        return Some(Grab::Middle { from: p, ring: [c[0], c[1], r] });
    }
    if (dist(c, p) - r).abs() <= tol * 0.7 {
        return Some(Grab::Edge);
    }
    None
}

fn send(app: &mut PhotocraftApp, d: &Drag, mut p: Value, preview: bool) {
    p["layer"] = json!(d.layer);
    p["coalesce"] = json!(format!("lightring:{}:{}", d.layer, d.gesture));
    p["preview"] = json!(preview);
    if let Err(e) = app.run(SET_ID, p) {
        app.ui.status = e;
        app.ui.status_error = true;
    }
}

/// The change a drag to `p` makes.
fn change(app: &PhotocraftApp, rig: &LightRig, g: Grab, p: [f32; 2]) -> Option<Value> {
    let (c, r) = ring(app, rig);
    Some(match g {
        Grab::Dot(id) => {
            let (angle, height) = aim_of(c, r, p);
            json!({"light": {"id": id, "angle": angle, "height": height}})
        }
        Grab::Lamp { id, height: false, .. } => json!({"light": {"id": id, "x": p[0], "y": p[1]}}),
        Grab::Lamp { id, height: true, from, start } => json!({"light": {"id": id, "lampHeight": (start + (from[1] - p[1]) * 2.0).max(0.0)}}),
        Grab::Middle { from, ring } => json!({"ring": [ring[0] + p[0] - from[0], ring[1] + p[1] - from[1], ring[2]]}),
        Grab::Edge => json!({"ring": [c[0], c[1], dist(c, p).max(8.0)]}),
    })
}

/// Whether the ring has the Move tool to itself: a Lighting group is the active layer. The Move
/// tool's own moving, auto-select and transform controls then stay out of the way of the lights
/// (user request, 2026-12-10: they got in the way of moving a light).
pub fn owns_move(app: &PhotocraftApp) -> bool {
    app.active_tool() == Tool::Move && active(app, Tool::Move).is_some()
}

/// Canvas pointer events; true when the ring took them (with the Move tool on a Lighting group,
/// every one: [`owns_move`]).
pub fn pointer(app: &mut PhotocraftApp, ev: ToolEvent, mods: egui::Modifiers) -> bool {
    let tool = crate::canvas::event_tool(app, mods);
    let drag = DRAG.with(Cell::get);
    let Some((layer, rig)) = active(app, if drag.is_some() { Tool::Move } else { tool }) else {
        DRAG.with(|d| d.set(None));
        return false;
    };
    let zoom = app.point_zoom().max(0.01);
    match ev {
        ToolEvent::Down { x, y, .. } => {
            let p = [x as f32, y as f32];
            let (c, r) = ring(app, &rig);
            // A press on none of the ring's handles does nothing else of the Move tool's.
            let Some(grab) = hit(&rig, c, r, p, GRAB / zoom, selected(layer, &rig), mods.shift) else { return true };
            if let Grab::Dot(id) | Grab::Lamp { id, .. } = grab {
                select(layer, id);
            }
            let gesture = GESTURE.with(|g| {
                g.set(g.get().wrapping_add(1));
                g.get()
            });
            DRAG.with(|d| d.set(Some(Drag { layer, grab, gesture, moved: false })));
            true
        }
        ToolEvent::Move { x, y, .. } => {
            let Some(mut d) = drag.filter(|d| d.layer == layer) else { return true };
            if let Some(p) = change(app, &rig, d.grab, [x as f32, y as f32]) {
                d.moved = true;
                DRAG.with(|c| c.set(Some(d)));
                send(app, &d, p, true);
            }
            true
        }
        ToolEvent::Up { x, y } => {
            let Some(d) = drag.filter(|d| d.layer == layer) else { return true };
            DRAG.with(|c| c.set(None));
            if d.moved
                && let Some(p) = change(app, &rig, d.grab, [x as f32, y as f32])
            {
                send(app, &d, p, false);
            }
            true
        }
    }
}

/// A right-click at document point `p`: on a sun's or lamp's dot, whether it casts shadows, on or
/// off (its shadow side stays). True when it was on one.
pub fn right_click(app: &mut PhotocraftApp, p: [f32; 2], mods: egui::Modifiers) -> bool {
    let Some((layer, rig)) = active(app, crate::canvas::event_tool(app, mods)) else { return false };
    let (c, r) = ring(app, &rig);
    let tol = GRAB / app.point_zoom().max(0.01);
    let Some(Grab::Dot(id) | Grab::Lamp { id, .. }) = hit(&rig, c, r, p, tol, selected(layer, &rig), false) else { return false };
    let Some(l) = rig.lights.iter().find(|l| l.id == id).filter(|l| l.kind != LightKind::Rim) else { return false };
    select(layer, id);
    let name = l.name.clone();
    let casts = !l.shadows;
    if let Err(e) = app.run(SET_ID, json!({"layer": layer, "light": {"id": id, "shadows": casts}})) {
        app.ui.status = e;
        app.ui.status_error = true;
    } else {
        app.ui.status = format!("{name}: casts shadows {}", if casts { "on" } else { "off" });
        app.ui.status_error = false;
    }
    true
}

fn light_color(l: &RigLight) -> Color32 {
    let c = l.color.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgb(c[0], c[1], c[2])
}

fn dashed_circle(painter: &egui::Painter, c: Pos2, r: f32, stroke: Stroke) {
    let n = ((r * 0.5) as usize).clamp(24, 240);
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    painter.extend(egui::Shape::dashed_line(&pts, stroke, 6.0, 5.0));
}

/// The ring, its dots and the lamps.
pub fn draw_overlay(app: &PhotocraftApp, painter: &egui::Painter, xf: &ViewXform) {
    let Some((layer, rig)) = active(app, app.active_tool()) else { return };
    let (c, r) = ring(app, &rig);
    let sp = |p: [f32; 2]| xf.to_screen(p[0], p[1]);
    let sc = sp(c);
    let sr = sc.distance(sp([c[0] + r, c[1]]));
    let shadow = Stroke::new(3.0, Color32::from_black_alpha(90));
    let white = Stroke::new(1.5, Color32::WHITE);
    painter.circle_stroke(sc, sr, shadow);
    painter.circle_stroke(sc, sr, white);
    dashed_circle(painter, sc, sr * (1.0 + BEHIND), Stroke::new(1.0, Color32::from_white_alpha(170)));
    // The middle: a small square to move the ring by.
    let m = egui::Rect::from_center_size(sc, vec2(7.0, 7.0));
    painter.rect_stroke(m, 0.0, shadow, egui::StrokeKind::Middle);
    painter.rect_stroke(m, 0.0, white, egui::StrokeKind::Middle);
    let chosen = selected(layer, &rig);
    for l in rig.lights.iter().filter(|l| l.kind != LightKind::Ambient) {
        let at = if l.kind == LightKind::Lamp { [l.x, l.y] } else { dot(c, r, l) };
        let p = sp(at);
        let mine = Some(l.id) == chosen;
        if l.kind == LightKind::Lamp {
            let reach = p.distance(sp([l.x + l.reach, l.y]));
            dashed_circle(painter, p, reach, Stroke::new(1.0, light_color(l).gamma_multiply(if l.on { 0.8 } else { 0.3 })));
        } else if mine {
            painter.line_segment([sc, p], Stroke::new(1.0, Color32::from_white_alpha(140)));
        }
        let radius = if mine { 7.0 } else { 5.0 };
        let fill = if l.on { light_color(l) } else { Color32::from_gray(90) };
        painter.circle_filled(p, radius + 1.5, Color32::from_black_alpha(120));
        painter.circle_filled(p, radius, fill);
        painter.circle_stroke(p, radius, Stroke::new(if mine { 2.0 } else { 1.0 }, Color32::WHITE));
        // Casts no shadows: a slash across the dot.
        if !l.shadows && l.kind != LightKind::Rim {
            let d = vec2(radius, -radius) * 0.75;
            painter.line_segment([p - d, p + d], Stroke::new(2.0, Color32::from_black_alpha(200)));
        }
        if l.kind == LightKind::Rim {
            painter.circle_stroke(p, radius + 3.0, Stroke::new(1.0, Color32::from_white_alpha(160)));
        }
        if mine {
            painter.text(p + vec2(radius + 4.0, -radius - 2.0), egui::Align2::LEFT_BOTTOM, &l.name, egui::FontId::proportional(11.0), Color32::WHITE);
        }
    }
    let _ = pos2;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dot_and_its_aim_agree() {
        let c = [100.0, 100.0];
        for (angle, height) in [(0.0, 90.0), (135.0, 40.0), (-60.0, 0.0), (20.0, -30.0), (170.0, -89.0)] {
            let l = RigLight { angle, height, ..RigLight::default() };
            let (a, h) = aim_of(c, 50.0, dot(c, 50.0, &l));
            assert!((h - height).abs() < 0.5, "{height} → {h}");
            if height < 89.0 {
                assert!(((a - angle + 540.0) % 360.0 - 180.0).abs() < 0.5, "{angle} → {a}");
            }
        }
    }
}
