//! The opening animation ("nine tails"; user request, 2026-12-01): about two and a half seconds,
//! played on the Home screen once the app has loaded, in its content area (the recent files'
//! side), so the rail's New file and Open… work at once (user request: drawn over the whole window
//! it only began once the window and graphics device were up, about 1.2 s in, and added its length
//! to the start). It draws no backdrop of its own (user request: a panel behind it showed its
//! edges); the recent files stay hidden until it fades out and fade in as it goes.
//!
//! Made from the app icon cut into parts (`assets/app-icon/splash/`): the blue tile, the fox's
//! body, and its five tail layers, each a layer at the icon's own size, so together at rest they
//! are the icon.
//!
//! | Time (s)    | What happens                                                               |
//! |-------------|----------------------------------------------------------------------------|
//! | 0.00 – 0.50 | the tile springs in from small and turned                                  |
//! | 0.10 – 0.65 | the fox rises up out of the tile's lower edge and lands with a squash      |
//! | 0.50 – 1.30 | the tails fan out from behind it one by one, bending from their roots     |
//! | 1.30 – 1.94 | "PhotoCraft" rises in under the tile, letter by letter                     |
//! | 1.50 – 1.90 | the brow diamond glints; a light sweeps across the tile                    |
//! | 2.20 – 2.60 | everything grows a little and fades, uncovering the recent files          |
//!
//! It never takes input: a click or key press only hurries it out (a quick fade), and the app
//! underneath works throughout. Home's "Opening animation" box and Preferences › Interface turn
//! it off. It plays once, the first time Home shows; a launch that opens a file skips it.

use egui::{Color32, Context, Mesh, Pos2, TextureHandle, TextureId, TextureOptions, Vec2, pos2, vec2};

/// The whole animation, in seconds (user request: at most three, 2.5 or so).
pub const DURATION: f64 = 2.6;
/// When the exit starts, and how long a hurried exit takes.
const EXIT_AT: f64 = 2.2;
const HURRIED_EXIT: f64 = 0.18;

const TILE_PNG: &[u8] = include_bytes!("../../../assets/app-icon/splash/tile-512.png");
const BODY_PNG: &[u8] = include_bytes!("../../../assets/app-icon/splash/body-768.png");
/// The tails, bottom to top (the order they come in), each with its root on the tile (where it
/// bends from, under the fox's haunch) and the bounds of its drawing (clear outside).
const TAILS: [(&[u8], Pos2, [f32; 4]); 5] = [
    (include_bytes!("../../../assets/app-icon/splash/tail8-768.png"), pos2(0.553, 0.742), [0.52, 0.62, 0.88, 0.96]),
    (include_bytes!("../../../assets/app-icon/splash/tail6-768.png"), pos2(0.547, 0.678), [0.50, 0.36, 0.93, 0.74]),
    (include_bytes!("../../../assets/app-icon/splash/tail2-768.png"), pos2(0.541, 0.627), [0.49, 0.09, 0.88, 0.68]),
    (include_bytes!("../../../assets/app-icon/splash/tail0-768.png"), pos2(0.533, 0.508), [0.38, 0.06, 0.67, 0.52]),
    (include_bytes!("../../../assets/app-icon/splash/tail7-768.png"), pos2(0.518, 0.610), [0.34, 0.38, 0.56, 0.65]),
];
/// The body's drawing, and its feet (it squashes about them as it lands).
const BODY_BOUNDS: [f32; 4] = [0.06, 0.08, 0.58, 0.96];
const FEET: Pos2 = pos2(0.293, 0.923);
/// The tile's corner radius (`rx` 112 of 512 in the icon's tile).
const CORNER: f32 = 112.0 / 512.0;

/// The brow diamond on the icon, as a fraction of the tile.
const DIAMOND: Pos2 = pos2(0.296, 0.262);

/// The animation's clock: when it started (the first frame it drew) and when an input hurried it.
#[derive(Clone, Debug, Default)]
pub struct Splash {
    start: Option<f64>,
    hurried: Option<f64>,
    /// The pass it last drew in.
    drawn: Option<u64>,
}

struct Textures {
    tile: TextureHandle,
    /// The tile's shape in white: light drawn through it stays inside the rounded tile.
    mask: TextureHandle,
    body: TextureHandle,
    tails: Vec<TextureHandle>,
}

fn decode(png: &[u8], white: bool) -> egui::ColorImage {
    use photocraft_codecs::{ChannelLayout, SampleType};
    let img = photocraft_codecs::decode(png).ok().map(|i| i.convert(ChannelLayout::Rgba, SampleType::U8));
    match img {
        Some(i) if i.data().len() == i.width() as usize * i.height() as usize * 4 => {
            let mut data = i.data().to_vec();
            if white {
                data.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[..3].copy_from_slice(&[255, 255, 255]));
            }
            egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &data)
        }
        _ => egui::ColorImage::filled([1, 1], Color32::TRANSPARENT),
    }
}

fn textures(ctx: &Context) -> std::sync::Arc<Textures> {
    let id = egui::Id::unique("photocraft-splash-textures");
    if let Some(t) = ctx.data(|d| d.get_temp::<std::sync::Arc<Textures>>(id)) {
        return t;
    }
    let opts = TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..TextureOptions::LINEAR };
    let t = std::sync::Arc::new(Textures {
        tile: ctx.load_texture("splash-tile", decode(TILE_PNG, false), opts),
        mask: ctx.load_texture("splash-mask", decode(TILE_PNG, true), opts),
        body: ctx.load_texture("splash-body", decode(BODY_PNG, false), opts),
        tails: TAILS.iter().enumerate().map(|(i, (png, ..))| ctx.load_texture(format!("splash-tail-{i}"), decode(png, false), opts)).collect(),
    });
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    t
}

// ------------------------------------------------------------------ easing

fn clamp01(x: f64) -> f32 {
    x.clamp(0.0, 1.0) as f32
}
/// Progress through `[a, b]` at `t`, 0..1.
fn span(t: f64, a: f64, b: f64) -> f32 {
    clamp01((t - a) / (b - a))
}
fn out_cubic(x: f32) -> f32 {
    1.0 - (1.0 - x).powi(3)
}
fn in_out_cubic(x: f32) -> f32 {
    if x < 0.5 { 4.0 * x * x * x } else { 1.0 - (-2.0 * x + 2.0).powi(3) / 2.0 }
}
/// Overshoots a little (by `c1`) before settling.
fn out_back_by(x: f32, c1: f32) -> f32 {
    let c3 = c1 + 1.0;
    1.0 + c3 * (x - 1.0).powi(3) + c1 * (x - 1.0).powi(2)
}
/// The tile's spring.
fn out_back(x: f32) -> f32 {
    out_back_by(x, 1.70158)
}
/// 0 → 1 → 0 over the span: a flash.
fn bump(x: f32) -> f32 {
    (x * std::f32::consts::PI).sin().max(0.0)
}
/// A released spring's offset `tau` seconds after letting go: 1, swinging through 0, settling.
fn spring(tau: f32, freq: f32, decay: f32) -> f32 {
    if tau <= 0.0 { 1.0 } else { (-tau / decay).exp() * (std::f32::consts::TAU * freq * tau).cos() }
}
fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

// ------------------------------------------------------------------ geometry

/// Where the tile is: its centre, side, turn and the overall opacity.
#[derive(Clone, Copy)]
struct Place {
    centre: Pos2,
    side: f32,
    angle: f32,
    alpha: f32,
}

impl Place {
    /// Screen position of `uv` (0..1 across the tile).
    fn at(&self, uv: Pos2) -> Pos2 {
        let v = (uv - pos2(0.5, 0.5)) * self.side;
        let (s, c) = self.angle.sin_cos();
        self.centre + vec2(v.x * c - v.y * s, v.x * s + v.y * c)
    }
}

/// `poly` (convex, in tile coordinates) cut to the side where `n · p <= d`.
fn clip(poly: &[Pos2], n: Vec2, d: f32) -> Vec<Pos2> {
    let both: Vec<(Pos2, Pos2)> = poly.iter().map(|&p| (p, p)).collect();
    clip_uv(&both, n, d).into_iter().map(|(p, _)| p).collect()
}

/// Like [`clip`], for corners that each carry a texture position along with their place on the
/// tile (the texture position of a cut point is interpolated like the point).
fn clip_uv(poly: &[(Pos2, Pos2)], n: Vec2, d: f32) -> Vec<(Pos2, Pos2)> {
    let mut out = Vec::with_capacity(poly.len() + 1);
    let side = |p: Pos2| n.x * p.x + n.y * p.y - d;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        let (da, db) = (side(a.0), side(b.0));
        if da <= 0.0 {
            out.push(a);
        }
        if (da <= 0.0) != (db <= 0.0) {
            let t = da / (da - db);
            out.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
        }
    }
    out
}

fn square() -> Vec<Pos2> {
    vec![pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)]
}

/// The part of the tile between `w0` and `w1` along `dir`.
fn band(dir: Vec2, w0: f32, w1: f32) -> Vec<Pos2> {
    clip(&clip(&square(), dir, w1), -dir, -w0)
}

/// The rounded tile as half-planes `(n, d)` (inside where `n · p <= d`): its four sides and
/// eight facets around each corner.
fn tile_edges() -> Vec<(Vec2, f32)> {
    let mut edges = vec![(vec2(1.0, 0.0), 1.0), (vec2(-1.0, 0.0), 0.0), (vec2(0.0, 1.0), 1.0), (vec2(0.0, -1.0), 0.0)];
    let r = CORNER;
    for (cx, cy, a0) in [(r, r, 180.0_f32), (1.0 - r, r, 270.0), (1.0 - r, 1.0 - r, 0.0), (r, 1.0 - r, 90.0)] {
        // Chords of the arc from a0 to a0 + 90°: each facet's outward normal is its mid-angle.
        for k in 0..8 {
            let (a, b) = ((a0 + 90.0 * k as f32 / 8.0).to_radians(), (a0 + 90.0 * (k + 1) as f32 / 8.0).to_radians());
            let m = (a + b) / 2.0;
            let n = vec2(m.cos(), m.sin());
            let p = pos2(cx + r * a.cos(), cy + r * a.sin());
            edges.push((n, n.x * p.x + n.y * p.y));
        }
    }
    edges
}

/// Whether `p` (tile coordinates) is on the rounded tile.
fn on_tile(p: Pos2) -> bool {
    let q = vec2((p.x - p.x.clamp(CORNER, 1.0 - CORNER)).abs(), (p.y - p.y.clamp(CORNER, 1.0 - CORNER)).abs());
    (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y) && q.length() <= CORNER * 0.98
}

/// `poly` of the tile textured with `tex`, placed by `p`, tinted `tint` (its alpha times the
/// overall opacity).
fn textured(tex: TextureId, poly: &[Pos2], p: &Place, tint: Color32) -> Mesh {
    let both: Vec<(Pos2, Pos2)> = poly.iter().map(|&q| (q, q)).collect();
    let mut mesh = Mesh::with_texture(tex);
    fan(&mut mesh, &both, p, tint.gamma_multiply(p.alpha));
    mesh
}

/// Add the convex `poly` (tile place, texture position) to `mesh` as a triangle fan.
fn fan(mesh: &mut Mesh, poly: &[(Pos2, Pos2)], p: &Place, color: Color32) {
    if poly.len() < 3 {
        return;
    }
    let base = mesh.vertices.len() as u32;
    for &(at, uv) in poly {
        mesh.vertices.push(egui::epaint::Vertex { pos: p.at(at), uv, color });
    }
    for i in 1..poly.len() as u32 - 1 {
        mesh.add_triangle(base, base + i, base + i + 1);
    }
}

/// One of the fox's parts, its texture covering the whole tile: the drawing within `bounds`
/// (texture coordinates) is cut into an `n`×`n` grid, each corner moved to `to(uv)` on the tile,
/// and whatever falls off the rounded tile is cut away.
fn part(tex: TextureId, bounds: [f32; 4], n: usize, to: impl Fn(Pos2) -> Pos2, p: &Place, color: Color32, edges: &[(Vec2, f32)]) -> Mesh {
    let mut mesh = Mesh::with_texture(tex);
    let [x0, y0, x1, y1] = bounds;
    let uv = |i: usize, j: usize| pos2(x0 + (x1 - x0) * i as f32 / n as f32, y0 + (y1 - y0) * j as f32 / n as f32);
    for j in 0..n {
        for i in 0..n {
            let mut cell: Vec<(Pos2, Pos2)> = [uv(i, j), uv(i + 1, j), uv(i + 1, j + 1), uv(i, j + 1)].iter().map(|&u| (to(u), u)).collect();
            if !cell.iter().all(|(at, _)| on_tile(*at)) {
                for &(nrm, d) in edges {
                    cell = clip_uv(&cell, nrm, d);
                    if cell.len() < 3 {
                        break;
                    }
                }
            }
            fan(&mut mesh, &cell, p, color);
        }
    }
    mesh
}

/// A soft round glow: bright at `c`, fading to nothing at `r`.
fn glow(c: Pos2, r: f32, color: Color32) -> Mesh {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(c, color);
    for i in 0..=40 {
        let a = i as f32 / 40.0 * std::f32::consts::TAU;
        mesh.colored_vertex(c + vec2(a.cos(), a.sin()) * r, Color32::TRANSPARENT);
    }
    for i in 1..=40 {
        mesh.add_triangle(0, i, i + 1);
    }
    mesh
}

/// A four-pointed star of radius `r`, turned by `angle`.
fn star(c: Pos2, r: f32, angle: f32, color: Color32) -> Mesh {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(c, color);
    for i in 0..=8 {
        let a = angle + i as f32 / 8.0 * std::f32::consts::TAU;
        let rr = if i % 2 == 0 { r } else { r * 0.22 };
        mesh.colored_vertex(c + vec2(a.cos(), a.sin()) * rr, color);
    }
    for i in 1..=8 {
        mesh.add_triangle(0, i, i + 1);
    }
    mesh
}

// ------------------------------------------------------------------ the frame

impl Splash {
    /// Whether it has finished (or never will draw again).
    pub fn done(&self, now: f64) -> bool {
        self.start.is_some_and(|s| self.exit_progress(now - s) >= 1.0)
    }

    /// The exit's progress at `t` seconds in: from [`EXIT_AT`], or faster from a hurry.
    fn exit_progress(&self, t: f64) -> f32 {
        let normal = span(t, EXIT_AT, DURATION);
        match self.hurried.zip(self.start) {
            Some((h, s)) => normal.max(span(t, h - s, h - s + HURRIED_EXIT)),
            None => normal,
        }
    }

    /// How much of what it covers shows at `now`: nothing while it plays, fading in as it exits.
    pub fn uncovered(&self, now: f64) -> f32 {
        self.start.map_or(0.0, |s| in_out_cubic(self.exit_progress(now - s)))
    }

    /// Whether this pass drew it (Home drops it when Home isn't up).
    pub fn drawn_in(&self, pass: u64) -> bool {
        self.drawn == Some(pass)
    }

    /// Whether it has begun (drawn at least once).
    pub fn started(&self) -> bool {
        self.start.is_some()
    }

    /// Hurry it out (its toggle was turned off).
    pub fn hurry(&mut self, now: f64) {
        self.hurried.get_or_insert(now);
    }

    /// Draw this frame of the animation over `area` with `painter`. Returns false once it is over.
    pub fn frame(&mut self, painter: &egui::Painter, area: egui::Rect) -> bool {
        let ctx = painter.ctx().clone();
        self.drawn = Some(ctx.cumulative_pass_nr());
        let now = ctx.input(|i| i.time);
        let start = *self.start.get_or_insert(now);
        let t = now - start;
        // A click or a key hurries it out; it never takes the input itself.
        if self.hurried.is_none()
            && t > 0.05
            && ctx.input(|i| i.pointer.any_pressed() || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. })))
        {
            self.hurried = Some(now);
        }
        let exit = in_out_cubic(self.exit_progress(t));
        if exit >= 1.0 {
            return false;
        }
        paint(&ctx, &painter.with_clip_rect(area.intersect(painter.clip_rect())), area, t, exit);
        ctx.request_repaint();
        true
    }
}

/// The picture at `t` seconds over `screen`, with the exit `exit` (0..1) of the way through.
fn paint(ctx: &Context, painter: &egui::Painter, screen: egui::Rect, t: f64, exit: f32) {
    let tex = textures(ctx);
    let fade = 1.0 - exit;
    let side = (screen.width().min(screen.height()) * 0.36).clamp(130.0, 360.0);
    let centre = screen.center() - vec2(0.0, side * 0.22);

    // A soft blue glow behind the tile, dying out well inside the area (no edge cuts it).
    let glow_in = out_cubic(span(t, 0.0, 0.6));
    let room = (centre.x - screen.left()).min(screen.right() - centre.x).min(centre.y - screen.top()).min(screen.bottom() - centre.y);
    let r = (side * (0.85 + 0.15 * glow_in)).min(room * 0.98);
    painter.add(glow(centre, r, Color32::from_rgba_unmultiplied(20, 110, 255, (80.0 * glow_in * fade) as u8)));

    // The tile springs in, turned a little, then settles; on the way out it grows.
    let pop = out_back(span(t, 0.0, 0.42));
    let place = Place {
        centre,
        side: side * (0.6 + 0.4 * pop) * (1.0 + 0.1 * exit),
        angle: (1.0 - out_cubic(span(t, 0.0, 0.5))) * -0.14,
        alpha: span(t, 0.0, 0.1) * fade,
    };
    painter.add(textured(tex.tile.id(), &square(), &place, Color32::WHITE));
    let edges = tile_edges();

    // The tails fan out from behind the fox one after another, each bending from its root (which
    // stays put under the haunch) and springing into place.
    for (i, ((_, root, bounds), img)) in TAILS.iter().zip(&tex.tails).enumerate() {
        let tau = (t - (0.50 + 0.1 * i as f64)) as f32;
        if tau <= 0.0 {
            continue;
        }
        let grow = 0.3 + 0.7 * out_back_by((tau / 0.34).min(1.0), 1.2);
        let turn = -(55.0 + 6.0 * i as f32).to_radians() * spring(tau, 2.1, 0.15);
        let root = *root;
        let to = move |uv: Pos2| {
            let v = uv - root;
            let a = turn * smoothstep((v.length() - 0.039) / 0.293);
            let (s, c) = a.sin_cos();
            root + vec2(v.x * c - v.y * s, v.x * s + v.y * c) * grow
        };
        let color = Color32::WHITE.gamma_multiply((tau / 0.02).min(1.0) * place.alpha);
        painter.add(part(img.id(), *bounds, 24, to, &place, color, &edges));
    }

    // The fox rises up out of the tile's lower edge and lands with a little squash.
    let rise = span(t, 0.10, 0.58);
    if rise > 0.0 {
        let dy = (1.0 - out_back_by(rise, 1.1)) * 0.62;
        let land = (t - 0.50) as f32;
        let sq = if land > 0.0 { 0.07 * spring(land, 2.6, 0.09) * (land / 0.03).min(1.0) } else { 0.0 };
        let to = move |uv: Pos2| FEET + vec2((uv.x - FEET.x) * (1.0 + 0.6 * sq), (uv.y - FEET.y) * (1.0 - sq) + dy);
        painter.add(part(tex.body.id(), BODY_BOUNDS, 1, to, &place, Color32::WHITE.gamma_multiply(place.alpha), &edges));
    }

    // The brow diamond glints as everything lands.
    let flare = bump(span(t, 1.50, 1.80));
    if flare > 0.0 {
        let c = place.at(DIAMOND);
        let s = place.side;
        let a = flare * fade;
        painter.add(glow(c, s * 0.2 * (0.6 + 0.4 * flare), Color32::from_rgba_unmultiplied(150, 210, 255, (150.0 * a) as u8)));
        painter.add(star(c, s * 0.12 * flare, place.angle + 0.6 * span(t, 1.50, 1.80), Color32::from_rgba_unmultiplied(255, 255, 255, (235.0 * a) as u8)));
    }

    // A light sweeps across the tile.
    let sweep = in_out_cubic(span(t, 1.55, 1.90));
    if sweep > 0.0 && sweep < 1.0 {
        let dir = vec2(1.0, 0.35).normalized();
        let w = -0.3 + 1.6 * sweep;
        painter.add(textured(tex.mask.id(), &band(dir, w - 0.16, w), &place, Color32::from_rgba_unmultiplied(255, 255, 255, 46)));
        painter.add(textured(tex.mask.id(), &band(dir, w - 0.05, w - 0.02), &place, Color32::from_rgba_unmultiplied(255, 255, 255, 56)));
    }

    // "PhotoCraft" rises in under the tile, letter by letter.
    wordmark(ctx, painter, place, side, t, fade);
}

fn wordmark(ctx: &Context, painter: &egui::Painter, place: Place, side: f32, t: f64, fade: f32) {
    const NAME: [(&str, bool); 2] = [("Photo", false), ("Craft", true)];
    let size = (side * 0.2).clamp(22.0, 64.0);
    let font = egui::FontId::proportional(size);
    let glyphs: Vec<(char, bool)> = NAME.iter().flat_map(|(w, accent)| w.chars().map(move |c| (c, *accent))).collect();
    let widths: Vec<f32> = glyphs.iter().map(|(c, _)| ctx.fonts_mut(|f| f.layout_no_wrap(c.to_string(), font.clone(), Color32::WHITE).size().x)).collect();
    let spacing = size * 0.02;
    let total: f32 = widths.iter().sum::<f32>() + spacing * (glyphs.len() as f32 - 1.0);
    let base = place.centre.y + side * 0.5 * (1.0 + 0.1 * (1.0 - fade)) + size * 0.5;
    let mut x = place.centre.x - total / 2.0;
    for (i, ((c, accent), w)) in glyphs.iter().zip(&widths).enumerate() {
        let k = out_cubic(span(t, 1.30 + 0.04 * i as f64, 1.58 + 0.04 * i as f64));
        if k > 0.0 {
            let color = if *accent { Color32::from_rgb(92, 176, 255) } else { Color32::from_rgb(245, 248, 255) };
            let pos = Pos2::new(x, base + (1.0 - k) * size * 0.45);
            painter.text(pos, egui::Align2::LEFT_TOP, c.to_string(), font.clone(), color.gamma_multiply(k * fade));
        }
        x += w + spacing;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use egui_kittest::kittest::Queryable;

    fn home_app(splash: bool) -> egui_kittest::Harness<'static, crate::PhotocraftApp> {
        let mut h = egui_kittest::Harness::builder().with_size(vec2(1280.0, 800.0)).with_step_dt(0.05).with_max_steps(200).build_eframe(move |cc| {
            crate::PhotocraftApp::setup_context(&cc.egui_ctx, Default::default());
            crate::PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default())
        });
        h.run_steps(2);
        // Started once the harness has settled: building it runs frames until nothing repaints,
        // which would play the whole animation first.
        if splash {
            h.state_mut().splash = Some(Splash::default());
        }
        h
    }

    /// User request (2026-12-01): it plays on Home, over the content area only, so the rail's
    /// New file works while it plays; then it ends by itself.
    #[test]
    fn it_plays_on_home_and_the_rail_still_works() {
        let mut h = home_app(true);
        h.run_steps(10);
        assert!(h.state().splash.is_some(), "playing half a second in");
        h.get_by_label("New file").click();
        h.run_steps(2);
        assert!(h.state().ui.dialogs.iter().any(|d| d.kind == crate::state::DialogKind::NewDocument), "the rail took the click");
        h.run_steps(60);
        assert!(h.state().splash.is_none(), "over by itself");
    }

    /// Home's box turns it off (and the preference with it); off, a launch plays nothing.
    #[test]
    fn homes_box_turns_it_off() {
        let mut h = home_app(true);
        h.run_steps(4);
        h.get_by_label("Opening animation").click();
        h.run_steps(8);
        assert!(!h.state().session.prefs().interface.opening_animation);
        assert!(h.state().splash.is_none(), "it faded out at once");
    }

    /// Home mid-animation for a look (PHOTOCRAFT_SHOTS=<dir>): home-splash.png.
    #[test]
    #[ignore = "pictures"]
    fn render_home_with_the_animation() {
        let Ok(dir) = std::env::var("PHOTOCRAFT_SHOTS") else { return };
        let mut h = home_app(true);
        h.run_steps(21);
        h.render().unwrap().save(format!("{dir}/home-splash.png")).unwrap();
    }

    /// Frames of the animation for a look (PHOTOCRAFT_SHOTS=<dir>): splash-<ms>.png.
    #[test]
    #[ignore = "pictures"]
    fn render_the_animation() {
        let Ok(dir) = std::env::var("PHOTOCRAFT_SHOTS") else { return };
        // PHOTOCRAFT_SPLASH_FPS=<n>: every frame at that rate instead of a dozen stills.
        let fps: Option<u32> = std::env::var("PHOTOCRAFT_SPLASH_FPS").ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0);
        let times: Vec<u32> = match fps {
            Some(n) => (0..=(DURATION * f64::from(n)) as u32).map(|i| i * 1000 / n).collect(),
            None => vec![100, 250, 400, 560, 640, 720, 820, 920, 1050, 1300, 1450, 1650, 2000, 2400],
        };
        for ms in times {
            let t = f64::from(ms) / 1000.0;
            let mut h = egui_kittest::Harness::builder().with_size(vec2(900.0, 600.0)).build_ui(move |ui| {
                ui.painter().rect_filled(ui.ctx().content_rect(), 0.0, Color32::from_rgb(50, 50, 54));
                let exit = in_out_cubic(span(t, EXIT_AT, DURATION));
                let area = ui.ctx().content_rect().shrink(30.0);
                paint(ui.ctx(), ui.painter(), area, t, exit);
            });
            h.run_steps(2);
            h.render().unwrap().save(format!("{dir}/splash-{ms:04}.png")).unwrap();
        }
    }

    #[test]
    fn the_layers_decode() {
        assert_eq!(decode(TILE_PNG, false).size, [512, 512]);
        for png in std::iter::once(BODY_PNG).chain(TAILS.iter().map(|(png, ..)| *png)) {
            assert_eq!(decode(png, false).size, [768, 768]);
        }
        let mask = decode(TILE_PNG, true);
        assert!(mask.pixels.iter().all(|p| p.a() == 0 || (p.r() == p.a() && p.g() == p.a() && p.b() == p.a())), "white, keeping the tile's shape");
    }

    /// The parts are cut to the rounded tile: what's on it stays, what's off it goes, and a cut
    /// point's texture position follows it.
    #[test]
    fn parts_are_cut_to_the_rounded_tile() {
        assert!(on_tile(pos2(0.5, 0.5)) && on_tile(pos2(0.5, 0.01)) && !on_tile(pos2(0.02, 0.02)) && !on_tile(pos2(0.5, 1.1)));
        let edges = tile_edges();
        let cut = |poly: Vec<(Pos2, Pos2)>| edges.iter().fold(poly, |p, &(n, d)| clip_uv(&p, n, d));
        let inside = vec![(pos2(0.4, 0.4), pos2(0.0, 0.0)), (pos2(0.6, 0.4), pos2(1.0, 0.0)), (pos2(0.6, 0.6), pos2(1.0, 1.0))];
        assert_eq!(cut(inside.clone()), inside);
        assert!(cut(vec![(pos2(1.1, 0.1), Pos2::ZERO), (pos2(1.3, 0.1), Pos2::ZERO), (pos2(1.2, 0.3), Pos2::ZERO)]).is_empty());
        // Half of a strip hanging off the bottom edge: cut at y = 1, its texture halfway down.
        let strip =
            cut(vec![(pos2(0.4, 0.8), pos2(0.0, 0.0)), (pos2(0.6, 0.8), pos2(1.0, 0.0)), (pos2(0.6, 1.2), pos2(1.0, 1.0)), (pos2(0.4, 1.2), pos2(0.0, 1.0))]);
        assert!(strip.iter().all(|(p, _)| p.y <= 1.0 + 1e-5));
        assert!(strip.iter().any(|(p, uv)| (p.y - 1.0).abs() < 1e-5 && (uv.y - 0.5).abs() < 1e-4));
        // The corner facets hug the arc: the tile's own corner point is off, its arc's middle on.
        let mid = pos2(CORNER, CORNER) + vec2(-1.0, -1.0).normalized() * CORNER * 0.99;
        assert!(edges.iter().all(|&(n, d)| n.x * mid.x + n.y * mid.y <= d + 1e-3));
        assert!(edges.iter().any(|&(n, d)| n.x * 0.005 + n.y * 0.005 > d));
    }

    /// Every tail has stopped swinging by the time the exit starts, so the fox it fades out on is
    /// the icon.
    #[test]
    fn the_tails_settle_before_the_exit() {
        let last = (EXIT_AT - (0.50 + 0.1 * (TAILS.len() - 1) as f64)) as f32;
        assert!((spring(last, 2.1, 0.15) * 61f32.to_radians()).abs() < 0.001);
        assert!((out_back_by(1.0, 1.2) - 1.0).abs() < 1e-6 && (out_back_by(1.0, 1.1) - 1.0).abs() < 1e-6);
    }

    /// The whole thing stays under three seconds (user request: about 2.5, three at most), ends
    /// by itself, and a key press hurries it out.
    #[test]
    fn it_ends_within_three_seconds_and_a_key_hurries_it() {
        const { assert!(DURATION <= 3.0) };
        let ctx = Context::default();
        let run = |s: &mut Splash, time: f64, key: bool| {
            let mut input = egui::RawInput { time: Some(time), ..Default::default() };
            if key {
                input.events.push(egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() });
            }
            let mut alive = true;
            let mut out = ctx.run_ui(input, |ui| alive = s.frame(ui.painter(), ui.max_rect()));
            out.textures_delta.clear();
            alive
        };
        let mut s = Splash::default();
        assert!(run(&mut s, 10.0, false), "starts on its first frame");
        assert!(run(&mut s, 12.0, false), "still going at 2 s");
        assert!(!run(&mut s, 10.0 + DURATION + 0.01, false), "over after {DURATION} s");
        let mut s = Splash::default();
        assert!(run(&mut s, 20.0, false));
        assert!(run(&mut s, 20.3, true), "a key starts a quick fade");
        assert!(!run(&mut s, 20.3 + HURRIED_EXIT + 0.01, false), "gone a moment later");
    }
}
