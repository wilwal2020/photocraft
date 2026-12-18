//! Light balls (user request 2026-12-09, after Clip Studio Paint's): with a Lighting group
//! selected, a shaded ball on the canvas for each sun and rim light, lit the way the light falls.
//! Left-drag on the ball aims the light at that spot of it; out in the dashed band round it, from
//! behind. Right-drag moves the ball out of the way. The small button turns on rotation rings:
//! the outer ring turns the light round the view, the flat one left and right, the upright one
//! up and down (round the back too). The slider above sets the height (behind to front).
//!
//! Dragging redraws the light coarsely as it moves; letting go draws it finely, one history step.

use std::cell::{Cell, RefCell};

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2, pos2, vec2};
use photocraft_doc::lighting::{LightKind, LightRig, RigLight};
use photocraft_engine::lighting_cmds::SET_ID;
use serde_json::{Value, json};

use crate::PhotocraftApp;
use crate::canvas::ViewXform;

/// The ball's radius, screen pixels.
const R: f32 = 36.0;
/// How far out the "from behind" band reaches, a share of the radius.
const BEHIND: f32 = 0.35;
/// The rings' size, a share of the radius.
const RINGS: f32 = 1.12;
/// How flat the flat and upright rings are drawn.
const SQUASH: f32 = 0.32;
/// Room round the ball: the slider above, the name below.
const TOP: f32 = 24.0;
const BOTTOM: f32 = 18.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Axis {
    /// The outer ring: round the view.
    Roll,
    /// The flat ring: left and right.
    Yaw,
    /// The upright ring: up and down.
    Pitch,
}

#[derive(Clone, Copy, Debug)]
enum What {
    Aim,
    Move { from: Vec2 },
    Turn { axis: Axis, start: [f32; 3], from: Pos2 },
    Height,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    layer: u64,
    light: u32,
    what: What,
    gesture: u64,
    /// The last change sent while dragging, sent again finely on letting go.
    last: Option<(f32, f32)>,
}

#[derive(Clone, Copy, Debug)]
struct Ball {
    layer: u64,
    light: u32,
    /// The ball's middle, from the canvas's top right corner (screen px).
    at: Vec2,
    rings: bool,
}

thread_local! {
    static BALLS: RefCell<Vec<Ball>> = const { RefCell::new(Vec::new()) };
    static SHOWN: Cell<bool> = const { Cell::new(true) };
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
    static GESTURE: Cell<u64> = const { Cell::new(0) };
}

/// Whether the balls are on the canvas (the Lights section's checkbox).
pub fn shown() -> bool {
    SHOWN.with(Cell::get)
}

pub fn set_shown(v: bool) {
    SHOWN.with(|s| s.set(v));
}

fn ball(layer: u64, light: u32, index: usize) -> Ball {
    BALLS.with(|b| {
        let mut b = b.borrow_mut();
        if let Some(x) = b.iter().find(|x| x.layer == layer && x.light == light) {
            return *x;
        }
        // New balls stand down the canvas's right side.
        let x = Ball { layer, light, at: vec2(-(R + 30.0), R + TOP + 16.0 + index as f32 * (2.0 * R + TOP + BOTTOM + 14.0)), rings: false };
        b.push(x);
        x
    })
}

fn put(x: Ball) {
    BALLS.with(|b| {
        let mut b = b.borrow_mut();
        b.retain(|o| !(o.layer == x.layer && o.light == x.light));
        b.push(x);
    });
}

/// The way light `l` comes from, in view terms: x right, y up, z toward the viewer.
fn toward(angle: f32, height: f32) -> [f32; 3] {
    let (a, e) = (angle.to_radians(), height.to_radians());
    [e.cos() * a.cos(), e.cos() * a.sin(), e.sin()]
}

/// The angle and height of direction `v` (view terms).
fn angles(v: [f32; 3]) -> (f32, f32) {
    let z = v[2].clamp(-1.0, 1.0);
    let angle = v[1].atan2(v[0]).to_degrees();
    (angle, z.asin().to_degrees().clamp(-89.0, 90.0))
}

/// Where a light's spot is drawn, from the ball's middle (screen px, y down): on the ball where
/// it faces the light, out in the band when it is from behind.
fn spot(angle: f32, height: f32) -> Vec2 {
    let a = angle.to_radians();
    let d = if height >= 0.0 { R * height.to_radians().cos() } else { R * (1.0 + BEHIND * (-height / 89.0).min(1.0)) };
    vec2(a.cos(), -a.sin()) * d
}

/// The angle and height a spot at `p` (from the middle, screen px) means.
fn aim_at(p: Vec2) -> (f32, f32) {
    let u = vec2(p.x, -p.y) / R;
    let rho = u.length();
    let angle = u.y.atan2(u.x).to_degrees();
    if rho <= 1.0 { (angle, (1.0 - rho * rho).max(0.0).sqrt().asin().to_degrees()) } else { (angle, -89.0 * ((rho - 1.0) / BEHIND).min(1.0)) }
}

/// `v` turned round `axis` by `t` radians.
fn turned(v: [f32; 3], axis: Axis, t: f32) -> [f32; 3] {
    let (s, c) = t.sin_cos();
    match axis {
        Axis::Roll => [v[0] * c - v[1] * s, v[0] * s + v[1] * c, v[2]],
        Axis::Yaw => [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c],
        Axis::Pitch => [v[0], v[1] * c - v[2] * s, v[1] * s + v[2] * c],
    }
}

/// The ring under `p` (from the middle, screen px), within `tol`.
fn ring_at(p: Vec2, tol: f32) -> Option<Axis> {
    let r = R * RINGS;
    let on_ellipse = |rx: f32, ry: f32| {
        (0..96).any(|i| {
            let a = i as f32 / 96.0 * std::f32::consts::TAU;
            (vec2(a.cos() * rx, a.sin() * ry) - p).length() <= tol
        })
    };
    if (p.length() - r).abs() <= tol {
        Some(Axis::Roll)
    } else if on_ellipse(r, r * SQUASH) {
        Some(Axis::Yaw)
    } else if on_ellipse(r * SQUASH, r) {
        Some(Axis::Pitch)
    } else {
        None
    }
}

fn send(app: &mut PhotocraftApp, d: &Drag, angle: f32, height: f32, preview: bool) {
    let p = json!({
        "layer": d.layer,
        "light": {"id": d.light, "angle": angle, "height": height},
        "coalesce": format!("lightball:{}:{}", d.layer, d.gesture),
        "preview": preview,
    });
    if let Err(e) = app.run(SET_ID, p) {
        app.ui.status = e;
        app.ui.status_error = true;
    }
}

/// The selected Lighting group's id and settings.
fn active(app: &PhotocraftApp) -> Option<(u64, LightRig)> {
    if !shown() || app.ui.transform.is_some() || !app.ui.dialogs.is_empty() {
        return None;
    }
    let d = app.session.active()?;
    let l = d.doc.layer(d.active_layer?)?;
    Some((l.id.0, l.lighting.as_deref()?.clone()))
}

/// The ball, shaded as `rig` shades with light `l`.
fn paint_ball(painter: &egui::Painter, c: Pos2, l: &RigLight, rig: &LightRig) {
    let v = toward(l.angle, l.height);
    let lc = l.color.map(|x| x.clamp(0.0, 1.0));
    let on = |lam: f32| -> Color32 {
        let lit = if !l.on {
            0.0
        } else if rig.hard {
            let at = 0.02 + rig.shadow_size.clamp(0.0, 1.0) * 0.6;
            let half = 0.02 + rig.edge.clamp(0.0, 1.0) * 0.2;
            ((lam - (at - half)) / (2.0 * half)).clamp(0.0, 1.0)
        } else {
            lam.clamp(0.0, 1.0)
        };
        let (dark, base) = ([0.22, 0.2, 0.28], [0.78, 0.76, 0.74]);
        let px = |i: usize| ((dark[i] + (base[i] * (0.55 + 0.45 * lc[i]) - dark[i]) * lit) * 255.0).round() as u8;
        Color32::from_rgb(px(0), px(1), px(2))
    };
    let (rings, segs) = (18usize, 64usize);
    let mut mesh = egui::Mesh::default();
    let vert = |rho: f32, a: f32| {
        let (x, y) = (rho * a.cos(), rho * a.sin());
        let n = [x, -y, (1.0 - rho * rho).max(0.0).sqrt()];
        let lam = n[0] * v[0] + n[1] * v[1] + n[2] * v[2];
        let form = if l.kind == LightKind::Rim { 0.0 } else { lam / v[2].max(0.2) };
        (c + vec2(x, y) * R, on(form))
    };
    mesh.colored_vertex(c, vert(0.0, 0.0).1);
    for ri in 1..=rings {
        let rho = ri as f32 / rings as f32;
        for si in 0..segs {
            let (p, col) = vert(rho, si as f32 / segs as f32 * std::f32::consts::TAU);
            mesh.colored_vertex(p, col);
        }
    }
    let idx = |ri: usize, si: usize| if ri == 0 { 0 } else { (1 + (ri - 1) * segs + si % segs) as u32 };
    for ri in 0..rings {
        for si in 0..segs {
            if ri == 0 {
                mesh.add_triangle(0, idx(1, si), idx(1, si + 1));
            } else {
                mesh.add_triangle(idx(ri, si), idx(ri + 1, si), idx(ri + 1, si + 1));
                mesh.add_triangle(idx(ri, si), idx(ri + 1, si + 1), idx(ri, si + 1));
            }
        }
    }
    painter.add(egui::Shape::mesh(mesh));
    if l.kind == LightKind::Rim {
        // A rim light: the edge toward it glows.
        let a = l.angle.to_radians();
        let pts: Vec<Pos2> = (0..=24)
            .map(|i| {
                let t = a - 1.0 + i as f32 / 24.0 * 2.0;
                c + vec2(t.cos(), -t.sin()) * (R - 2.0)
            })
            .collect();
        painter.add(egui::Shape::line(pts, Stroke::new(3.0, if l.on { on(1.0) } else { Color32::GRAY })));
    }
    painter.circle_stroke(c, R, Stroke::new(1.0, Color32::from_black_alpha(160)));
}

fn dashed_circle(painter: &egui::Painter, c: Pos2, r: f32, stroke: Stroke) {
    let pts: Vec<Pos2> = (0..=96).map(|i| c + Vec2::angled(i as f32 / 96.0 * std::f32::consts::TAU) * r).collect();
    painter.extend(egui::Shape::dashed_line(&pts, stroke, 4.0, 4.0));
}

fn ellipse(painter: &egui::Painter, c: Pos2, rx: f32, ry: f32, stroke: Stroke) {
    let pts: Vec<Pos2> = (0..=96)
        .map(|i| {
            let a = i as f32 / 96.0 * std::f32::consts::TAU;
            c + vec2(a.cos() * rx, a.sin() * ry)
        })
        .collect();
    painter.add(egui::Shape::line(pts, stroke));
}

/// The balls of the selected Lighting group, over the canvas `xf.rect`.
pub fn show(app: &mut PhotocraftApp, ui: &mut egui::Ui, xf: &ViewXform) {
    let Some((layer, rig)) = active(app) else {
        DRAG.with(|d| d.set(None));
        return;
    };
    let ctx = ui.ctx().clone();
    let lights: Vec<RigLight> = rig.lights.iter().filter(|l| matches!(l.kind, LightKind::Sun | LightKind::Rim)).cloned().collect();
    let size = vec2(2.0 * R * (1.0 + BEHIND) + 8.0, 2.0 * R * (1.0 + BEHIND) + TOP + BOTTOM);
    let chosen = crate::light_ring::selected(layer, &rig);
    for (i, l) in lights.iter().enumerate() {
        let mut b = ball(layer, l.id, i);
        let corner = xf.rect.right_top();
        let mid = (corner + b.at).clamp(xf.rect.min + vec2(R, R + TOP), (xf.rect.max - vec2(R, R + BOTTOM)).max(xf.rect.min + vec2(R, R + TOP)));
        let top_left = mid - vec2(size.x / 2.0, R * (1.0 + BEHIND) + TOP);
        egui::Area::new(egui::Id::unique(("light-ball", layer, l.id))).order(egui::Order::Middle).fixed_pos(top_left).show(&ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
            let c = pos2(rect.center().x, rect.top() + TOP + R * (1.0 + BEHIND));
            let painter = ui.painter_at(rect.expand(2.0));
            let mine = chosen == Some(l.id);
            // The height slider.
            let track = Rect::from_center_size(pos2(c.x, rect.top() + 9.0), vec2(2.0 * R, 4.0));
            let button = Rect::from_center_size(c + vec2(R * 0.95, R * 0.95), vec2(16.0, 16.0));
            let pointer = ctx.input(|i| i.pointer.interact_pos());
            if resp.drag_started() || resp.clicked() || resp.secondary_clicked() {
                crate::light_ring::select(layer, l.id);
            }
            if resp.clicked() && pointer.is_some_and(|p| button.contains(p)) {
                b.rings = !b.rings;
                put(b);
            } else if resp.drag_started()
                && let Some(p) = pointer
            {
                let what = if resp.dragged_by(egui::PointerButton::Secondary) || ctx.input(|i| i.pointer.secondary_down()) {
                    What::Move { from: b.at - (p - corner) }
                } else if p.y < track.bottom() + 6.0 {
                    What::Height
                } else if let Some(axis) = b.rings.then(|| ring_at(p - c, 5.0)).flatten() {
                    What::Turn { axis, start: toward(l.angle, l.height), from: p }
                } else {
                    What::Aim
                };
                let gesture = GESTURE.with(|g| {
                    g.set(g.get().wrapping_add(1));
                    g.get()
                });
                DRAG.with(|d| d.set(Some(Drag { layer, light: l.id, what, gesture, last: None })));
            }
            let drag = DRAG.with(Cell::get).filter(|d| d.layer == layer && d.light == l.id);
            if let (Some(mut d), Some(p)) = (drag, pointer)
                && resp.dragged()
            {
                let aim = match d.what {
                    What::Move { from } => {
                        b.at = p - corner + from;
                        put(b);
                        None
                    }
                    What::Aim => Some(aim_at(p - c)),
                    What::Height => Some((l.angle, (((p.x - track.left()) / track.width()).clamp(0.0, 1.0) * 179.0 - 89.0).round())),
                    What::Turn { axis, start, from } => {
                        let t = match axis {
                            Axis::Roll => {
                                let (a, b0) = (p - c, from - c);
                                (-a.y).atan2(a.x) - (-b0.y).atan2(b0.x)
                            }
                            Axis::Yaw => (p.x - from.x) / R,
                            Axis::Pitch => (p.y - from.y) / R,
                        };
                        Some(angles(turned(start, axis, t)))
                    }
                };
                if let Some((a, h)) = aim
                    && d.last != Some((a, h))
                {
                    d.last = Some((a, h));
                    send(app, &d, a, h, true);
                }
                DRAG.with(|x| x.set(Some(d)));
            }
            if resp.drag_stopped()
                && let Some(d) = drag
            {
                DRAG.with(|x| x.set(None));
                if let Some((a, h)) = d.last {
                    send(app, &d, a, h, false);
                }
            }
            // Drawing.
            painter.rect_filled(rect.shrink(1.0), 8.0, Color32::from_black_alpha(if resp.hovered() || mine { 70 } else { 40 }));
            dashed_circle(&painter, c, R * (1.0 + BEHIND), Stroke::new(1.0, Color32::from_white_alpha(110)));
            paint_ball(&painter, c, l, &rig);
            let s = c + spot(l.angle, l.height);
            let col = Color32::from_rgb(
                (l.color[0].clamp(0.0, 1.0) * 255.0) as u8,
                (l.color[1].clamp(0.0, 1.0) * 255.0) as u8,
                (l.color[2].clamp(0.0, 1.0) * 255.0) as u8,
            );
            painter.circle_filled(s, 6.0, Color32::from_black_alpha(120));
            if l.height >= 0.0 {
                painter.circle_filled(s, 4.5, col);
            }
            painter.circle_stroke(s, 4.5, Stroke::new(1.5, Color32::WHITE));
            if b.rings {
                let r = R * RINGS;
                let w = 2.0;
                painter.circle_stroke(c, r, Stroke::new(w, Color32::from_rgb(235, 90, 110)));
                ellipse(&painter, c, r, r * SQUASH, Stroke::new(w, Color32::from_rgb(80, 140, 235)));
                ellipse(&painter, c, r * SQUASH, r, Stroke::new(w, Color32::from_rgb(130, 210, 60)));
            }
            // The rings button.
            painter.circle_filled(button.center(), 8.0, if b.rings { Color32::from_rgb(80, 140, 235) } else { Color32::from_gray(60) });
            ellipse(&painter, button.center(), 5.0, 2.0, Stroke::new(1.0, Color32::WHITE));
            ellipse(&painter, button.center(), 2.0, 5.0, Stroke::new(1.0, Color32::WHITE));
            // The height slider: behind on the left, front on the right.
            painter.rect_filled(track, 2.0, Color32::from_white_alpha(70));
            let kx = track.left() + (l.height + 89.0) / 179.0 * track.width();
            painter.circle_filled(pos2(kx, track.center().y), 5.0, Color32::WHITE);
            painter.text(
                pos2(track.right() + 4.0, track.center().y),
                egui::Align2::LEFT_CENTER,
                format!("{:.0}°", l.height),
                egui::FontId::proportional(10.0),
                Color32::WHITE,
            );
            painter.text(
                pos2(c.x, rect.bottom() - 3.0),
                egui::Align2::CENTER_BOTTOM,
                &l.name,
                egui::FontId::proportional(11.0),
                if mine { Color32::WHITE } else { Color32::from_gray(200) },
            );
            let tip = if b.rings {
                "Drag a ring to turn the light (outer: round, blue: left/right, green: up/down); drag the ball to aim it; right-drag to move the ball"
            } else {
                "Drag on the ball to aim the light (the dashed band: from behind); right-drag to move the ball; the button shows rings to turn it"
            };
            resp.on_hover_text(tip);
        });
    }
    let _ = Value::Null;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spot_and_its_aim_agree() {
        for (angle, height) in [(0.0f32, 80.0f32), (135.0, 40.0), (-60.0, 5.0), (20.0, -30.0), (170.0, -89.0)] {
            let (a, h) = aim_at(spot(angle, height));
            assert!((h - height).abs() < 0.5, "{height} → {h}");
            assert!(((a - angle + 540.0) % 360.0 - 180.0).abs() < 0.5, "{angle} → {a}");
        }
    }

    #[test]
    fn turning_round_the_upright_ring_goes_over_the_top_to_behind() {
        // From the front, half a turn up and over ends up behind.
        let v = turned(toward(0.0, 90.0), Axis::Pitch, -std::f32::consts::PI * 0.75);
        let (a, h) = angles(v);
        assert!(h < -40.0 && (a - 90.0).abs() < 1.0, "{a} {h}");
        // The flat ring: front to the right side.
        let (a, h) = angles(turned(toward(0.0, 90.0), Axis::Yaw, std::f32::consts::FRAC_PI_2));
        assert!(h.abs() < 1.0 && a.abs() < 1.0, "{a} {h}");
        // The outer ring keeps the height.
        let (a, h) = angles(turned(toward(30.0, 40.0), Axis::Roll, 0.5));
        assert!((h - 40.0).abs() < 0.1 && (a - 30.0 - 0.5f32.to_degrees()).abs() < 0.1, "{a} {h}");
    }
}
