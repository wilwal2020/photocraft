//! Generative Fill's progress window (user request, 2026-12-03: the plain bar was "boring to
//! watch"). The window's own border is the progress bar: it lights up clockwise from the top
//! centre, accent to a violet a little further round the colour wheel, with a soft glow, a light
//! pulse running along the lit part and a bright tip; a full lap is done. While nothing is
//! reported yet (the model loading) a glowing streak circles the window. The status line follows
//! the stage and cross-fades when it changes; the prompt and the elapsed time sit under it.
//!
//! Everything is painted with meshes from the window's rect each frame (a few hundred vertices);
//! the job keeps the app repainting at display rate anyway ([`super::keep_polling`]).

use egui::{Color32, Mesh, Pos2, Rect, RichText, Sense, Shape, Vec2, pos2, vec2};
use photocraft_engine::jobs::JobInfo;

use crate::theme::Tokens;

/// Width of the lit border, in points.
const LINE: f32 = 2.5;
/// Points between samples along the border.
const STEP: f32 = 2.5;
/// How long a status line takes to fade into the next, in seconds.
const FADE_S: f64 = 0.35;

/// The second colour of the gradient: the accent turned a little towards violet, so every theme's
/// accent gives its own pair.
pub(super) fn violet_of(accent: Color32) -> Color32 {
    let mut h = egui::ecolor::Hsva::from(accent);
    h.h = (h.h + 0.11).fract();
    Color32::from(h)
}

/// The status line for the job as it stands.
pub(super) fn hint(j: &JobInfo) -> String {
    if j.message.contains("loading the model") {
        return tl!("Loading the model (the first time takes up to a minute)").to_string();
    }
    if !j.message.is_empty() && j.message != j.label {
        return j.message.clone();
    }
    match j.progress {
        p if p <= 0.0 => tl!("Getting ready…"),
        p if p < 0.12 => tl!("Looking at what's around the selection"),
        p if p < 0.45 => tl!("Sketching the layout"),
        p if p < 0.8 => tl!("Adding detail"),
        _ => tl!("Blending it into the picture"),
    }
    .to_string()
}

/// A status line fading into the next.
#[derive(Clone, Default)]
struct Fade {
    now: String,
    before: String,
    since: f64,
}

/// The window. Returns true when Cancel was clicked.
pub(super) fn show(ctx: &egui::Context, j: &JobInfo, prompt: Option<&str>) -> bool {
    let t = Tokens::get(ctx);
    let violet = violet_of(t.accent);
    let time = ctx.input(|i| i.time);
    let shown = (j.progress > 0.0).then(|| ctx.animate_value_with_time(egui::Id::unique(("generative-progress", j.id.0)), j.progress.clamp(0.0, 1.0), 0.3));
    let frame = egui::Frame::popup(&ctx.global_style());
    let outset = frame.inner_margin.left as f32 + frame.stroke.width;
    let radius = frame.corner_radius.nw as f32;
    let mut cancel_it = false;
    // Photoshop doesn't dim the window behind its progress dialog either.
    egui::Modal::new(egui::Id::unique("job-progress")).backdrop_color(Color32::from_black_alpha(36)).frame(frame).show(ctx, |ui| {
        ui.set_width(360.0);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            sparkle(ui.painter(), r.center(), time as f32, t.accent, violet);
            ui.label(RichText::new(tl!(&j.label)).font(crate::theme::semibold(15.0)));
            if let Some(f) = shown {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(super::whole_percent(f)).font(crate::theme::semibold(15.0)).color(t.text));
                });
            }
        });
        ui.add_space(4.0);
        crate::widgets::hairline(ui);
        ui.add_space(10.0);
        status_line(ui, j, time, &t);
        ui.add_space(4.0);
        let prompt_text = match prompt {
            Some(p) => format!("“{p}”"),
            None => tl!("No prompt: it fills in what fits").to_string(),
        };
        ui.add(egui::Label::new(RichText::new(prompt_text).color(t.text_faint).size(11.5)).truncate());
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(super::elapsed_and_left(j)).color(t.text_faint).size(11.5));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                cancel_it = crate::widgets::secondary_button(ui, tl!("Cancel"), 84.0).clicked();
                ui.label(RichText::new(tl!("Esc to cancel")).color(t.text_faint).size(11.0));
            });
        });
        // The border, drawn last so it lies over the window's own edge; its glow spills outside.
        let window = ui.min_rect().expand(outset).shrink(0.5);
        let painter = ui.painter().with_clip_rect(ui.ctx().content_rect());
        painter.add(edge_trace(window, radius, shown, time as f32, t.accent, violet));
    });
    ctx.request_repaint();
    cancel_it
}

/// The status line, cross-fading from the last one when it changes.
fn status_line(ui: &mut egui::Ui, j: &JobInfo, time: f64, t: &Tokens) {
    let id = egui::Id::unique(("generative-hint", j.id.0));
    let text = hint(j);
    let mut fade: Fade = ui.ctx().data(|d| d.get_temp(id)).unwrap_or_default();
    if fade.now != text {
        fade = Fade { before: std::mem::take(&mut fade.now), now: text, since: time };
        ui.ctx().data_mut(|d| d.insert_temp(id, fade.clone()));
    }
    let a = (((time - fade.since) / FADE_S) as f32).clamp(0.0, 1.0);
    let font = egui::FontId::proportional(12.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 15.0), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    for (s, alpha) in [(&fade.before, 1.0 - a), (&fade.now, a)] {
        if !s.is_empty() && alpha > 0.0 {
            painter.text(rect.left_center(), egui::Align2::LEFT_CENTER, s, font.clone(), t.text_dim.gamma_multiply(alpha));
        }
    }
    let resp = ui.interact(rect, id, Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &fade.now));
}

/// One stretch of an outline: its length and the point a fraction of the way along it.
type Piece = (f32, Box<dyn Fn(f32) -> Pos2>);

/// Points along `rect`'s rounded outline, clockwise from the top centre, about [`STEP`] apart;
/// the last is the first again.
pub(super) fn outline(rect: Rect, radius: f32) -> Vec<Pos2> {
    let (w, h) = (rect.width(), rect.height());
    // An empty or unbounded rect (no window laid out yet) has no outline to follow.
    if !rect.is_finite() || !(w > 0.0 && h > 0.0) {
        return vec![rect.center_top(); 2];
    }
    let r = radius.max(0.0).min(w.min(h) / 2.0);
    let q = std::f32::consts::FRAC_PI_2;
    let arc = |c: Pos2, from: f32| move |u: f32| c + Vec2::angled(from + u * q) * r;
    let line = |a: Pos2, b: Pos2| move |u: f32| a.lerp(b, u);
    let (min, max) = (rect.min, rect.max);
    let pieces: [Piece; 9] = [
        (w / 2.0 - r, Box::new(line(pos2(rect.center().x, min.y), pos2(max.x - r, min.y)))),
        (q * r, Box::new(arc(pos2(max.x - r, min.y + r), -q))),
        (h - 2.0 * r, Box::new(line(pos2(max.x, min.y + r), pos2(max.x, max.y - r)))),
        (q * r, Box::new(arc(pos2(max.x - r, max.y - r), 0.0))),
        (w - 2.0 * r, Box::new(line(pos2(max.x - r, max.y), pos2(min.x + r, max.y)))),
        (q * r, Box::new(arc(pos2(min.x + r, max.y - r), q))),
        (h - 2.0 * r, Box::new(line(pos2(min.x, max.y - r), pos2(min.x, min.y + r)))),
        (q * r, Box::new(arc(pos2(min.x + r, min.y + r), 2.0 * q))),
        (w / 2.0 - r, Box::new(line(pos2(min.x + r, min.y), pos2(rect.center().x, min.y)))),
    ];
    let total: f32 = pieces.iter().map(|p| p.0.max(0.0)).sum();
    if !total.is_finite() || total <= 0.0 {
        return vec![rect.center_top(); 2];
    }
    let n = ((total / STEP).ceil() as usize).clamp(8, 4096);
    (0..=n)
        .map(|i| {
            let mut s = total * i as f32 / n as f32;
            for (len, at) in &pieces {
                let len = len.max(0.0);
                if s <= len + 1e-3 {
                    return at(if len > 0.0 { (s / len).min(1.0) } else { 0.0 });
                }
                s -= len;
            }
            rect.center_top()
        })
        .collect()
}

/// The lit border: from the top centre round to `frac` of the way, or (`None`) a streak going
/// round.
fn edge_trace(rect: Rect, radius: f32, frac: Option<f32>, time: f32, accent: Color32, violet: Color32) -> Shape {
    let pts = outline(rect, radius);
    let n = pts.len().saturating_sub(1).max(1);
    let at = |i: usize| pts.get(i % n).copied().unwrap_or(rect.center_top());
    let (a, b) = match frac {
        Some(f) => (0, ((f.clamp(0.0, 1.0) * n as f32).round() as usize).max(1)),
        None => {
            let len = (n as f32 * 0.18) as usize;
            let a = ((time * 0.22).fract() * n as f32) as usize;
            (a, a + len.max(2))
        }
    };
    let lit: Vec<Pos2> = (a..=b).map(at).collect();
    let span = (b - a).max(1) as f32;
    // Colour along the lit part: by position round the window while filling (the gradient stays
    // put as it grows), from tail to head for the streak, whose tail also fades in.
    let colour = |k: usize| match frac {
        Some(_) => accent.lerp_to_gamma(violet, ((a + k) % n) as f32 / n as f32),
        None => accent.lerp_to_gamma(violet, k as f32 / span).gamma_multiply((k as f32 / (span * 0.7)).min(1.0)),
    };
    let mut mesh = Mesh::default();
    ribbon(&mut mesh, &lit, |k| colour(k).gamma_multiply(0.35), 0.0, LINE + 5.0);
    ribbon(&mut mesh, &lit, colour, LINE / 2.0, 1.0);
    // A light pulse running from the start to the head while filling.
    if frac.is_some() && lit.len() > 8 {
        let c = (time * 0.55).fract() * span;
        let half = 14.0;
        let from = (c - half).max(0.0) as usize;
        let to = ((c + half) as usize).min(lit.len() - 1);
        if let Some(part) = lit.get(from..=to) {
            ribbon(&mut mesh, part, |k| Color32::WHITE.gamma_multiply(0.5 * (1.0 - ((from + k) as f32 - c).abs() / half).max(0.0)), LINE / 2.0, 1.0);
        }
    }
    let head = lit.last().copied().unwrap_or(rect.center_top());
    let pulse = 0.75 + 0.25 * (time * 6.0).sin();
    glow_dot(&mut mesh, head, 9.0, violet.lerp_to_gamma(Color32::WHITE, 0.7).gamma_multiply(0.95 * pulse));
    Shape::mesh(mesh)
}

/// A strip along `pts`: `half` either side at full colour, fading to nothing over `feather` more.
fn ribbon(mesh: &mut Mesh, pts: &[Pos2], colour: impl Fn(usize) -> Color32, half: f32, feather: f32) {
    if pts.len() < 2 {
        return;
    }
    let last = pts.len() - 1;
    let start = mesh.vertices.len() as u32;
    for (k, p) in pts.iter().enumerate() {
        let prev = pts[k.saturating_sub(1)];
        let next = pts[(k + 1).min(last)];
        let d = (next - prev).normalized();
        let nrm = vec2(-d.y, d.x);
        let c = colour(k);
        mesh.colored_vertex(*p + nrm * (half + feather), Color32::TRANSPARENT);
        mesh.colored_vertex(*p + nrm * half, c);
        mesh.colored_vertex(*p - nrm * half, c);
        mesh.colored_vertex(*p - nrm * (half + feather), Color32::TRANSPARENT);
    }
    for k in 0..last as u32 {
        let (s, e) = (start + k * 4, start + (k + 1) * 4);
        for row in 0..3 {
            mesh.add_triangle(s + row, s + row + 1, e + row);
            mesh.add_triangle(s + row + 1, e + row + 1, e + row);
        }
    }
}

/// A soft round glow: `colour` at the centre, nothing at `radius`.
fn glow_dot(mesh: &mut Mesh, c: Pos2, radius: f32, colour: Color32) {
    let start = mesh.vertices.len() as u32;
    mesh.colored_vertex(c, colour);
    const SIDES: u32 = 20;
    for i in 0..SIDES {
        let a = i as f32 / SIDES as f32 * std::f32::consts::TAU;
        mesh.colored_vertex(c + Vec2::angled(a) * radius, Color32::TRANSPARENT);
    }
    for i in 0..SIDES {
        mesh.add_triangle(start, start + 1 + i, start + 1 + (i + 1) % SIDES);
    }
}

/// A four-pointed sparkle, gently pulsing and turning while the work goes on.
fn sparkle(painter: &egui::Painter, c: Pos2, time: f32, accent: Color32, violet: Color32) {
    let s = 1.0 + 0.12 * (time * 3.0).sin();
    let turn = (time * 0.9).sin() * 0.25;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(c, accent.lerp_to_gamma(Color32::WHITE, 0.6));
    for i in 0..8u32 {
        let r = if i % 2 == 0 { 8.5 } else { 2.2 } * s;
        let a = turn + i as f32 * std::f32::consts::FRAC_PI_4 - std::f32::consts::FRAC_PI_2;
        mesh.colored_vertex(c + Vec2::angled(a) * r, accent.lerp_to_gamma(violet, i as f32 / 7.0));
    }
    for i in 0..8u32 {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % 8);
    }
    painter.add(Shape::mesh(mesh));
    let glint = 0.5 + 0.4 * (time * 3.0).sin();
    painter.circle_filled(c + vec2(6.0, -6.0), 1.2, Color32::WHITE.gamma_multiply(glint));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outline_starts_at_the_top_centre_and_goes_clockwise_round_the_window() {
        let r = Rect::from_min_size(pos2(10.0, 20.0), vec2(200.0, 100.0));
        let pts = outline(r, 6.0);
        assert!((pts[0] - r.center_top()).length() < 0.01);
        assert!((pts[pts.len() - 1] - r.center_top()).length() < 0.01);
        // A quarter of the way round is on the right edge, half way on the bottom.
        let quarter = pts[pts.len() / 4];
        assert!((quarter.x - r.right()).abs() < 1.0 && quarter.y > r.top(), "{quarter:?}");
        let half = pts[pts.len() / 2];
        assert!((half.y - r.bottom()).abs() < 1.0, "{half:?}");
        // Evenly spaced, about STEP apart, and never outside the window.
        for w in pts.windows(2) {
            assert!((w[1] - w[0]).length() < STEP * 1.2);
        }
        assert!(pts.iter().all(|p| r.expand(0.01).contains(*p)));
    }

    #[test]
    fn a_degenerate_window_still_gives_points() {
        assert!(outline(Rect::NOTHING, 6.0).len() >= 2);
        assert!(outline(Rect::from_min_size(Pos2::ZERO, Vec2::ZERO), 6.0).len() >= 2);
        let _ = edge_trace(Rect::NOTHING, 6.0, Some(f32::NAN), 0.0, Color32::BLUE, Color32::RED);
        let _ = edge_trace(Rect::from_min_size(Pos2::ZERO, vec2(1.0, 1.0)), 6.0, None, 1e9, Color32::BLUE, Color32::RED);
    }

    fn job() -> JobInfo {
        JobInfo {
            id: photocraft_engine::jobs::JobId(1),
            command: "edit.generativeFill".into(),
            label: "Generative Fill".into(),
            document: None,
            state: "running",
            progress: 0.0,
            message: String::new(),
            elapsed_ms: 0.0,
            left_ms: None,
            result: None,
            error: None,
            error_kind: None,
        }
    }

    #[test]
    fn the_status_line_follows_the_stage() {
        let mut j = job();
        j.message = "Generative Fill: loading the model (the first time takes up to a minute)".into();
        assert!(hint(&j).starts_with("Loading the model"));
        j.message = "Generative Fill".into();
        assert_eq!(hint(&j), "Getting ready…");
        j.progress = 0.3;
        assert_eq!(hint(&j), "Sketching the layout");
        j.progress = 0.9;
        assert_eq!(hint(&j), "Blending it into the picture");
    }

    #[test]
    fn the_time_left_is_told_in_steps() {
        let mut j = job();
        j.elapsed_ms = 7300.0;
        assert_eq!(super::super::elapsed_and_left(&j), "7.3 s", "not timed: only how long it has taken");
        for (ms, text) in [(900.0, "A few seconds left"), (31_000.0, "About 35 s left"), (66_000.0, "About 70 s left"), (172_000.0, "About 3 min left")] {
            j.left_ms = Some(ms);
            assert_eq!(super::super::elapsed_and_left(&j), format!("7.3 s  ·  {text}"));
        }
        j.left_ms = Some(f64::NAN);
        assert_eq!(super::super::elapsed_and_left(&j), "7.3 s");
    }

    /// Run explicitly to look at the window: waiting, part way and nearly done, in Pro (Dark).
    #[test]
    #[ignore = "offscreen visual inspection; writes PNGs to PHOTOCRAFT_GENFILL_IMAGES or the temp directory"]
    fn render_the_window_for_visual_inspection() {
        let out = std::env::var_os("PHOTOCRAFT_GENFILL_IMAGES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("photocraft-genfill-progress"));
        std::fs::create_dir_all(&out).unwrap();
        for (name, progress, message, prompt) in [
            ("1-loading", 0.0, "Generative Fill: loading the model (the first time takes up to a minute)", Some("a red barn with a white door")),
            ("2-early", 0.2, "Generative Fill", Some("a red barn with a white door")),
            ("3-half", 0.56, "Generative Fill", None),
            ("4-nearly", 0.92, "Generative Fill", Some("a red barn with a white door")),
        ] {
            let mut j = job();
            j.progress = progress;
            j.message = message.into();
            j.elapsed_ms = 7300.0;
            j.left_ms = (progress > 0.0).then(|| 7300.0 / f64::from(progress) - 7300.0);
            let mut h = egui_kittest::Harness::builder()
                .with_size(vec2(520.0, 300.0))
                .with_context_setup(|ctx| crate::PhotocraftApp::setup_context(ctx, crate::theme::ThemeKind::Pro))
                .wgpu()
                .build_ui(move |ui| {
                    ui.painter().rect_filled(ui.max_rect(), 0.0, Tokens::get(ui.ctx()).canvas);
                    let _ = show(ui.ctx(), &j, prompt);
                });
            h.run_steps(30);
            h.render().unwrap().save(out.join(format!("{name}.png"))).unwrap();
        }
    }

    #[test]
    fn the_second_colour_is_the_accent_turned_towards_violet() {
        let v = violet_of(Color32::from_rgb(55, 142, 240));
        assert!(v.b() > v.g() && v.r() > 55, "{v:?}");
    }
}
