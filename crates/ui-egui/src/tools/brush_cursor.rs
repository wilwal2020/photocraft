//! The painting cursor for brushes with a tip shape: sampled tip outlines and rotated or
//! flattened round tips. Everything else falls back to the plain circle (`tool_cursor`).

use std::sync::Arc;

use egui::{CursorIcon, Painter, Pos2, Vec2};
use photocraft_paint::brush::{BrushSettings, TipShape};

/// Below this on-screen radius an outline is unreadable: show the crosshair instead.
const MIN_RADIUS: f32 = 3.0;

#[derive(Clone)]
struct Cached {
    key: Key,
    rings: Option<Arc<Vec<Vec<[f32; 2]>>>>,
}

/// The brush fields an outline depends on.
#[derive(Clone)]
struct Key {
    tip: TipShape,
    angle: f32,
    roundness: f32,
    hardness: f32,
    flip_x: bool,
    flip_y: bool,
    full: bool,
    /// The on-screen size step the outline was traced for ([`screen_step`]).
    screen: f32,
}

impl Key {
    fn of(b: &BrushSettings, full: bool, screen: f32) -> Self {
        Self { tip: b.tip.clone(), angle: b.angle, roundness: b.roundness, hardness: b.hardness, flip_x: b.flip_x, flip_y: b.flip_y, full, screen }
    }
    fn matches(&self, b: &BrushSettings, full: bool, screen: f32) -> bool {
        self.tip == b.tip
            && self.angle == b.angle
            && self.roundness == b.roundness
            && self.hardness == b.hardness
            && self.flip_x == b.flip_x
            && self.flip_y == b.flip_y
            && self.full == full
            && self.screen == screen
    }
}

/// The on-screen tip diameter an outline is traced for: `diameter` rounded up to a step of a
/// quarter more, so zooming or resizing retraces only now and then and the trace is never coarser
/// than the screen (user report, 2026-12-08: the cursor was less detailed than Photoshop's).
fn screen_step(diameter: f32) -> f32 {
    const STEP: f32 = 1.25;
    if !diameter.is_finite() || diameter <= 1.0 {
        return 1.0;
    }
    STEP.powf((diameter.ln() / STEP.ln()).ceil()).min(1e6)
}

/// The tip's diameter on screen along its longer axis, from [`tip_axes`] (or [`pen_axes`]).
fn screen_diameter(axes: [Vec2; 2]) -> f32 {
    2.0 * axes[0].length().max(axes[1].length())
}

/// The screen vectors of one tip radius (`size / 2` document pixels) along the document's x and
/// y axes: the view's zoom, rotation, flip and pixel aspect, which the outline follows as the
/// stroke does.
pub(crate) fn tip_axes(xf: &crate::canvas::ViewXform, size: f32) -> [Vec2; 2] {
    let r = if size.is_finite() { size.max(0.0) / 2.0 } else { 0.0 };
    [xf.map_vec(Vec2::new(r, 0.0)), xf.map_vec(Vec2::new(0.0, r))]
}

/// Brush › Turn Tip with View off (user request): the tip angle, in the document, that shows as
/// `angle` on screen in view `xf`: the screen direction of `angle` mapped back through the view's
/// rotation, flip and pixel aspect. `angle` itself when that isn't finite.
pub(crate) fn upright_angle(xf: &crate::canvas::ViewXform, angle: f32) -> f32 {
    let (s, c) = angle.to_radians().sin_cos();
    let d = xf.unmap_vec(Vec2::new(c, -s));
    let a = (-d.y).atan2(d.x).to_degrees();
    if a.is_finite() { a } else { angle }
}

/// Whether `tool`'s cursor shows the tip upright on screen in view `xf` (the Brush with Turn Tip
/// with View off, in a rotated or flipped view). Its strokes paint with the same angle
/// (`strokes::stroke_params`).
pub(crate) fn keeps_screen_angle(app: &crate::PhotocraftApp, tool: crate::state::Tool, xf: &crate::canvas::ViewXform) -> bool {
    tool == crate::state::Tool::Brush && !app.ui.tool_options.brush_tip_turns_with_view && (xf.rotation != 0.0 || xf.flip)
}

/// Apply pen orientation after the cached tip shape, in document space before the view.
/// Keeping this outside `rings` avoids retracing a sampled tip on every tablet sample.
pub(crate) fn pen_axes(xf: &crate::canvas::ViewXform, brush: &BrushSettings, pen: Option<crate::stylus::PenSample>) -> [Vec2; 2] {
    use photocraft_paint::brush::Control;
    use photocraft_paint::dynamics::{StepInput, apply_pose, control_angle};
    let axes = tip_axes(xf, brush.size);
    if !brush.shape_dynamics.enabled {
        return axes;
    }
    let Some(pen) = pen else { return axes };
    let pen = pen.sanitized();
    let point = apply_pose(
        brush,
        photocraft_paint::StrokePoint { pressure: pen.pressure, tilt_x: pen.tilt_x, tilt_y: pen.tilt_y, rotation: pen.rotation, ..Default::default() },
    );
    let sd = &brush.shape_dynamics;
    let step = StepInput { point, direction: 0.0, initial_direction: 0.0, step: 0 };
    let mut angle = match sd.angle.control {
        Control::PenTilt | Control::Rotation => control_angle(sd.angle.control, sd.angle.fade_steps, &step),
        _ => 0.0,
    };
    if sd.brush_projection {
        angle += point.rotation;
    }
    let (sn, cs) = angle.to_radians().sin_cos();
    let project = |v: Vec2| {
        if !sd.brush_projection {
            return v;
        }
        let tilt = point.tilt_x.hypot(point.tilt_y).clamp(0.0, 90.0);
        if tilt == 0.0 {
            return v;
        }
        let direction = Vec2::new(point.tilt_x, point.tilt_y).normalized();
        v + direction * v.dot(direction) * (tilt.to_radians().cos().max(0.05) - 1.0)
    };
    let x = project(Vec2::new(cs, -sn));
    let y = project(Vec2::new(sn, cs));
    [axes[0] * x.x + axes[1] * x.y, axes[0] * y.x + axes[1] * y.y]
}

/// Rings in radius units (document orientation) on screen, through [`tip_axes`].
fn on_screen(rings: &[Vec<[f32; 2]>], axes: [Vec2; 2]) -> Vec<Vec<Vec2>> {
    rings.iter().map(|r| r.iter().map(|p| axes[0] * p[0] + axes[1] * p[1]).collect()).collect()
}

/// The brush cursor at `at`. `radius` is the tip's screen radius (size / 2 at the current zoom),
/// for the plain circle; `axes` comes from [`tip_axes`], for a traced outline. `normal` is
/// Preferences › Cursors "Normal Brush Tip" (the 50 % contour, not the full tip).
pub(crate) fn cursor(painter: &Painter, at: Pos2, brush: &BrushSettings, radius: f32, axes: [Vec2; 2], normal: bool, centre: bool) -> CursorIcon {
    let anisotropic = (axes[0].length_sq() - axes[1].length_sq()).abs() > 0.001 || axes[0].dot(axes[1]).abs() > 0.001;
    let screen = screen_diameter(axes);
    let outline = rings(painter.ctx(), brush, !normal, screen).or_else(|| {
        // A round tip becomes an ellipse under projection (or a non-square pixel aspect).
        anisotropic.then(|| photocraft_paint::outline::tip_outline_at(brush, !normal, screen_step(screen)).map(Arc::new)).flatten()
    });
    if let Some(rings) = outline {
        let pts = on_screen(&rings, axes);
        let extent = pts.iter().flatten().fold(0.0f32, |m, p| m.max(p.length()));
        if extent < MIN_RADIUS {
            return crate::tool_cursor::crosshair(painter, at, 4.0, 0.0);
        }
        return crate::tool_cursor::outline(painter, at, pts, centre);
    }
    let r = if normal { photocraft_paint::half_coverage_radius(radius, brush.hardness).max(1.0) } else { radius };
    crate::tool_cursor::circle(painter, at, r, centre)
}

/// The tip outline in radius units, traced for a tip `screen` pixels across on screen and cached
/// across frames; `None` when the plain circle says it all (a plain round tip) or the tip has no
/// traceable shape.
pub(crate) fn rings(ctx: &egui::Context, brush: &BrushSettings, full: bool, screen: f32) -> Option<Arc<Vec<Vec<[f32; 2]>>>> {
    // A round tip at full roundness is a circle at any angle (Turn Tip with View off gives it one
    // in a rotated view): the exact circle, as unrotated (user report, 2026-11-25).
    if matches!(brush.tip, TipShape::Round) && brush.roundness >= 1.0 {
        return None;
    }
    let screen = screen_step(screen);
    let id = egui::Id::unique("photocraft-tip-outline");
    if let Some(c) = ctx.data(|d| d.get_temp::<Cached>(id))
        && c.key.matches(brush, full, screen)
    {
        return c.rings;
    }
    let traced = photocraft_paint::outline::tip_outline_at(brush, full, screen).map(Arc::new);
    ctx.data_mut(|d| d.insert_temp(id, Cached { key: Key::of(brush, full, screen), rings: traced.clone() }));
    traced
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::ViewXform;
    use egui::{Rect, pos2};

    fn view(rotation: f32, flip: bool, aspect: f32) -> ViewXform {
        ViewXform { rect: Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(400.0, 300.0)), zoom: 2.0, center: [50.0, 40.0], flip, rotation, aspect }
    }

    fn close(a: Vec2, b: Vec2) -> bool {
        (a - b).length() < 1e-4
    }

    /// Component timing only: outline transformation and OS bitmap generation, not presentation
    /// or tablet latency. Run explicitly in release mode on the same runner for both cases.
    #[test]
    #[ignore]
    fn pen_cursor_cost_probe() {
        let mut brush = BrushSettings { size: 60.0, roundness: 0.25, hardness: 1.0, ..Default::default() };
        brush.shape_dynamics.enabled = true;
        brush.shape_dynamics.angle.control = photocraft_paint::brush::Control::Rotation;
        let xf = view(0.0, false, 1.0);
        for dynamic in [false, true] {
            let ctx = egui::Context::default();
            for sample in 0..5 {
                let start = std::time::Instant::now();
                let _ = ctx.run_ui(Default::default(), |ui| {
                    for i in 0..360 {
                        let axes = if dynamic {
                            pen_axes(&xf, &brush, Some(crate::stylus::PenSample { rotation: i as f32, ..Default::default() }))
                        } else {
                            tip_axes(&xf, brush.size)
                        };
                        std::hint::black_box(cursor(ui.painter(), pos2(100.0, 100.0), &brush, 60.0, axes, false, false));
                    }
                });
                println!("PEN_CURSOR_COST dynamic={dynamic} sample={sample} us_per_update={:.3}", start.elapsed().as_secs_f64() * 1e6 / 360.0);
            }
        }
    }

    #[test]
    fn pen_orientation_preserves_mouse_and_disabled_dynamics() {
        let mut brush = BrushSettings::default();
        brush.shape_dynamics.angle.control = photocraft_paint::brush::Control::Rotation;
        let pen = crate::stylus::PenSample { rotation: 90.0, ..Default::default() };
        let xf = view(30.0, true, 2.0);
        assert_eq!(pen_axes(&xf, &brush, Some(pen)), tip_axes(&xf, brush.size));
        brush.shape_dynamics.enabled = true;
        assert_eq!(pen_axes(&xf, &brush, None), tip_axes(&xf, brush.size));
    }

    #[test]
    fn pen_pose_rotation_precedes_the_view_and_reuses_the_tip_cache() {
        let mut brush = BrushSettings { size: 20.0, roundness: 0.25, ..Default::default() };
        brush.shape_dynamics.enabled = true;
        brush.shape_dynamics.angle.control = photocraft_paint::brush::Control::Rotation;
        brush.pose.enabled = true;
        brush.pose.override_rotation = true;
        brush.pose.rotation = 90.0;
        let ctx = egui::Context::default();
        let cached = rings(&ctx, &brush, true, 40.0).unwrap();
        for (rotation, flip, aspect) in [(0.0, false, 1.0), (30.0, true, 2.0)] {
            let xf = view(rotation, flip, aspect);
            let axes = pen_axes(&xf, &brush, Some(crate::stylus::PenSample::default()));
            assert!(close(axes[0], xf.map_vec(Vec2::new(0.0, -10.0))));
            assert!(close(axes[1], xf.map_vec(Vec2::new(10.0, 0.0))));
            assert!(Arc::ptr_eq(&cached, &rings(&ctx, &brush, true, 40.0).unwrap()));
        }
    }

    #[test]
    fn brush_projection_shortens_the_tilt_axis() {
        let mut brush = BrushSettings { size: 20.0, ..Default::default() };
        brush.shape_dynamics.enabled = true;
        brush.shape_dynamics.brush_projection = true;
        let xf = view(0.0, false, 1.0);
        let axes = pen_axes(&xf, &brush, Some(crate::stylus::PenSample { tilt_x: 60.0, ..Default::default() }));
        assert!(close(axes[0], Vec2::new(10.0, 0.0)));
        assert!(close(axes[1], Vec2::new(0.0, 20.0)));
        assert_eq!(pen_axes(&xf, &brush, Some(crate::stylus::PenSample::default())), tip_axes(&xf, brush.size));
    }

    /// Turn Tip with View off (user request): with `upright_angle`, a flattened tip's outline is
    /// the same on screen in a rotated or flipped view as in an upright one.
    #[test]
    fn an_upright_tip_keeps_its_outline_on_screen() {
        let ctx = egui::Context::default();
        let outline = |xf: &ViewXform, angle: f32| {
            let brush = BrushSettings { size: 40.0, roundness: 0.3, angle, ..Default::default() };
            on_screen(&rings(&ctx, &brush, true, 80.0).unwrap(), tip_axes(xf, brush.size)).concat()
        };
        let near = |p: Vec2, set: &[Vec2]| set.iter().map(|q| (p - *q).length()).fold(f32::MAX, f32::min);
        for angle in [0.0f32, 30.0, -60.0] {
            let want = outline(&view(0.0, false, 1.0), angle);
            for (rotation, flip) in [(30.0, false), (-75.0, false), (120.0, true), (0.0, true)] {
                let xf = view(rotation, flip, 1.0);
                let got = outline(&xf, upright_angle(&xf, angle));
                let off = got.iter().map(|p| near(*p, &want)).chain(want.iter().map(|p| near(*p, &got))).fold(0.0, f32::max);
                assert!(off < 1.5, "angle {angle}, view {rotation}° flip {flip}: {off} pt off");
                // Turning with the view (the default) does move it.
                if rotation != 0.0 && angle == 0.0 {
                    let turned = outline(&xf, angle);
                    assert!(turned.iter().map(|p| near(*p, &want)).fold(0.0, f32::max) > 5.0);
                }
            }
        }
    }

    /// The axes are the screen offsets of the document points one radius right of and below the
    /// pointer, whatever the view does.
    #[test]
    fn tip_axes_follow_the_view_like_to_screen() {
        for (rotation, flip, aspect) in [(0.0, false, 1.0), (30.0, false, 1.0), (-90.0, true, 1.0), (45.0, true, 2.0), (200.0, false, 0.5)] {
            let xf = view(rotation, flip, aspect);
            let [ex, ey] = tip_axes(&xf, 20.0);
            let o = xf.to_screen(60.0, 30.0);
            assert!(close(ex, xf.to_screen(70.0, 30.0) - o), "x axis at {rotation}°, flip {flip}, aspect {aspect}");
            assert!(close(ey, xf.to_screen(60.0, 40.0) - o), "y axis at {rotation}°, flip {flip}, aspect {aspect}");
        }
    }

    /// An unrotated, unflipped view gives what upstream's radius scaling gave.
    #[test]
    fn a_plain_view_scales_the_outline_by_the_screen_radius() {
        let rings = vec![vec![[1.0, 0.0], [0.0, 0.5], [-1.0, 0.0]]];
        let pts = on_screen(&rings, tip_axes(&view(0.0, false, 1.0), 20.0));
        let want = [Vec2::new(20.0, 0.0), Vec2::new(0.0, 10.0), Vec2::new(-20.0, 0.0)];
        assert!(pts[0].iter().zip(want).all(|(a, b)| close(*a, b)), "{pts:?}");
    }

    /// A tip pointing along the document's x axis points down the screen in a view turned 90°,
    /// and left in a flipped one.
    #[test]
    fn the_outline_turns_and_flips_with_the_view() {
        let rings = vec![vec![[1.0, 0.0]]];
        let turned = on_screen(&rings, tip_axes(&view(90.0, false, 1.0), 20.0));
        assert!(close(turned[0][0], Vec2::new(0.0, 20.0)), "{turned:?}");
        let flipped = on_screen(&rings, tip_axes(&view(0.0, true, 1.0), 20.0));
        assert!(close(flipped[0][0], Vec2::new(-20.0, 0.0)), "{flipped:?}");
    }

    /// User report (2026-11-25): with the canvas rotated, a hard round brush's cursor was a
    /// tenth smaller than its dab. A round tip is the circle at any angle, and an ellipse's traced
    /// 50 % contour reaches as far as the circle's along its long axis.
    #[test]
    fn a_round_tip_keeps_the_circle_at_any_angle_and_its_outline_its_size() {
        let ctx = egui::Context::default();
        for angle in [0.0, 30.0, -112.0] {
            let b = BrushSettings { size: 300.0, hardness: 1.0, angle, ..BrushSettings::default() };
            assert!(rings(&ctx, &b, false, 600.0).is_none(), "angle {angle}: the plain circle");
        }
        for hardness in [1.0, 0.9, 0.5, 0.0] {
            let b = BrushSettings { size: 300.0, hardness, angle: 30.0, roundness: 0.6, ..BrushSettings::default() };
            let ring = photocraft_paint::outline::tip_outline(&b, false).unwrap().remove(0);
            let reach = ring.iter().map(|p| p[0].hypot(p[1])).fold(0.0f32, f32::max);
            let want = photocraft_paint::half_coverage_radius(150.0, hardness) / 150.0;
            assert!((reach - want).abs() < 0.01, "hardness {hardness}: {reach} vs {want}");
        }
    }

    /// User report (2026-12-08): the cursor was less detailed than Photoshop's. The outline is
    /// traced for the tip's size on screen, in steps of a quarter, never smaller than it shows.
    #[test]
    fn outlines_are_traced_for_their_size_on_screen() {
        for d in [2.0f32, 37.0, 100.0, 999.0, 5000.0] {
            let s = screen_step(d);
            assert!(s >= d && s < d * 1.26, "{d} -> {s}");
        }
        assert_eq!(screen_step(100.0), screen_step(101.0));
        for d in [f32::NAN, f32::INFINITY, -3.0, 0.0] {
            assert_eq!(screen_step(d), 1.0);
        }
        assert_eq!(screen_diameter([Vec2::new(30.0, 0.0), Vec2::new(0.0, -50.0)]), 100.0);
        let ctx = egui::Context::default();
        let brush = BrushSettings { size: 40.0, roundness: 0.3, ..Default::default() };
        let small = rings(&ctx, &brush, true, 20.0).unwrap();
        let big = rings(&ctx, &brush, true, 2000.0).unwrap();
        assert!(big[0].len() > small[0].len(), "{} vs {}", big[0].len(), small[0].len());
        assert!(Arc::ptr_eq(&big, &rings(&ctx, &brush, true, 1990.0).unwrap()), "same step, cached");
    }

    #[test]
    fn hostile_sizes_give_finite_axes() {
        for size in [f32::NAN, f32::INFINITY, -5.0, 0.0] {
            let [ex, ey] = tip_axes(&view(30.0, true, 1.0), size);
            assert!(ex.x.is_finite() && ex.y.is_finite() && ey.x.is_finite() && ey.y.is_finite(), "size {size}");
        }
    }
}
