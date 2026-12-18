//! What a [`Blur`] reads: the list of passes both compositors run (`compose.wgsl` `fs_blur` gets
//! the same taps), so they can't drift apart.
//!
//! A wide Gaussian or disc is two steps: a small Gaussian first, then taps spaced apart by about
//! its width. The two together are the wide blur (the spacing is fine enough that no ripple
//! shows), at a fraction of the reads.

use photocraft_doc::adjust::{Blur, BlurKind};
use photocraft_geom::Rect;

/// One read: its offset from the pixel and its weight.
pub type Tap = [f32; 3];

/// One pass over the weighted pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum BlurPass {
    /// A weighted sum of taps. `range` (Surface): a tap counts by `1 - difference × range`, the
    /// difference being the largest channel's, from the pixel's own colour.
    Taps { taps: Vec<Tap>, range: Option<f32> },
    /// An even streak through the pixel, read bilinearly.
    Streak(Streak),
}

/// A streak's geometry: `kind` is Motion, Spin or Zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Streak {
    pub kind: BlurKind,
    /// Its length in pixels (Spin and Zoom: at `corner` from the centre).
    pub length: f32,
    /// Motion's direction.
    pub dir: [f32; 2],
    /// Spin's and Zoom's centre, in document pixels.
    pub center: [f32; 2],
    /// The distance from the centre to the farthest canvas corner.
    pub corner: f32,
    /// Pixels between two reads.
    pub step: f32,
}

impl Streak {
    /// The streak's length at offset (`fx`, `fy`) from the centre, at strength `k`.
    pub fn length_at(&self, fx: f32, fy: f32, k: f32) -> f32 {
        match self.kind {
            BlurKind::Spin | BlurKind::Zoom => self.length * k * ((fx * fx + fy * fy).sqrt() / self.corner),
            _ => self.length * k,
        }
    }

    /// Where the streak through that pixel is at `t` (-0.5..=0.5), as an offset from the pixel.
    pub fn at(&self, fx: f32, fy: f32, k: f32, t: f32) -> (f32, f32) {
        match self.kind {
            BlurKind::Spin => {
                let a = self.length * k / self.corner * t;
                // cos a - 1 as -2 sin²(a/2): exact for the small angles far from the centre.
                let (s, h) = (a.sin(), (a * 0.5).sin());
                let c = -2.0 * h * h;
                (fx * c - fy * s, fx * s + fy * c)
            }
            BlurKind::Zoom => {
                let a = self.length * k / self.corner * t;
                (fx * a, fy * a)
            }
            _ => (self.dir[0] * self.length * k * t, self.dir[1] * self.length * k * t),
        }
    }
}

/// From this sigma a Gaussian is done in two steps.
const WIDE_SIGMA: f32 = 16.0;
/// The most taps a disc has (Lens, and while a setting is dragged; then Surface, the same).
const LENS_TAPS: [f32; 2] = [640.0, 160.0];
const SURFACE_TAPS: [f32; 2] = [400.0, 120.0];

/// The passes of `b` on `canvas`.
pub fn passes(b: &Blur, canvas: Rect) -> Vec<BlurPass> {
    let b = b.sanitized();
    if b.is_identity() {
        return Vec::new();
    }
    let [rx, ry] = b.radii();
    let taps = |taps| BlurPass::Taps { taps, range: None };
    match b.kind {
        BlurKind::Gaussian => line(rx, false).into_iter().chain(line(ry, true)).map(taps).collect(),
        BlurKind::Lens => {
            let (soft, disc) = disc(&b, rx, ry, LENS_TAPS[usize::from(b.draft)], Soften::Gaussian);
            soft.into_iter().chain([disc]).map(taps).collect()
        }
        BlurKind::Surface => {
            let round = Blur { blades: 0, ..b.clone() };
            let range = Some(255.0 / (2.5 * b.surface_threshold));
            let (soft, disc) = disc(&round, rx, ry, SURFACE_TAPS[usize::from(b.draft)], Soften::Cell);
            soft.into_iter().chain([disc]).map(|taps| BlurPass::Taps { taps, range }).collect()
        }
        BlurKind::Motion | BlurKind::Spin | BlurKind::Zoom => {
            let (w, h) = (canvas.width() as f32, canvas.height() as f32);
            let (cx, cy) = (b.center[0] * w, b.center[1] * h);
            let a = b.angle.to_radians();
            vec![BlurPass::Streak(Streak {
                kind: b.kind,
                length: b.distance,
                dir: [a.cos(), -a.sin()],
                center: [canvas.x0 as f32 + cx - 0.5, canvas.y0 as f32 + cy - 0.5],
                corner: cx.max(w - cx).hypot(cy.max(h - cy)).max(1.0),
                step: if b.draft { 3.0 } else { 1.0 },
            })]
        }
    }
}

/// How far the passes before the last one spread pixels past the canvas (the last one reads them
/// back in).
pub fn margin(passes: &[BlurPass]) -> i32 {
    let reach = |p: &BlurPass| match p {
        BlurPass::Taps { taps, .. } => taps.iter().fold(0.0f32, |m, t| m.max(t[0].abs()).max(t[1].abs())).ceil() as i32,
        BlurPass::Streak(_) => 0,
    };
    let before = passes.split_last().map_or(&[][..], |(_, b)| b);
    before.iter().map(reach).sum()
}

/// A Gaussian's taps `-radius..=radius` apart by `step` along a row (or a column), summing to 1.
fn gaussian(sigma: f32, n: i32, step: i32, down: bool) -> Vec<Tap> {
    let k: Vec<f32> = (-n..=n).map(|i| (-((i * step) as f32).powi(2) / (2.0 * sigma * sigma)).exp()).collect();
    let total: f32 = k.iter().sum();
    (-n..=n)
        .zip(k)
        .map(|(i, w)| {
            let t = (i * step) as f32;
            if down { [0.0, t, w / total] } else { [t, 0.0, w / total] }
        })
        .collect()
}

/// A Gaussian of `sigma` along a row (or a column): nothing for a tiny one, two steps for a wide
/// one. It reads three sigmas either way in all.
pub fn line(sigma: f32, down: bool) -> Vec<Vec<Tap>> {
    if sigma < Blur::MIN_RADIUS {
        return Vec::new();
    }
    let reach = (sigma * 3.0).ceil() as i32;
    if sigma < WIDE_SIGMA {
        return vec![gaussian(sigma, reach, 1, down)];
    }
    // Spacing s against a Gaussian of sigma s / 1.4 leaves a ripple of about 1 in 10 000.
    let first = sigma.sqrt() * 0.6;
    let step = ((first * 1.4).floor() as i32).max(1);
    let r = (first * 3.0).ceil() as i32;
    let second = (sigma * sigma - first * first).sqrt();
    vec![gaussian(first, r, 1, down), gaussian(second, (reach - r) / step, step, down)]
}

/// What smooths between a disc's spaced taps.
enum Soften {
    Gaussian,
    /// The grid's own cell (Surface, whose colour comparison isn't separable).
    Cell,
}

/// The aperture's edge at angle `a`, as a fraction of its radius: a polygon, rounded by the
/// curvature.
fn edge(b: &Blur, a: f32) -> f32 {
    if b.blades < 3 {
        return 1.0;
    }
    let side = std::f32::consts::TAU / b.blades as f32;
    let t = (a - b.blade_rotation.to_radians()).rem_euclid(side) - side * 0.5;
    let straight = (side * 0.5).cos() / t.cos();
    straight + (1.0 - straight) * b.blade_curvature
}

/// The aperture `rx` × `ry` in cells of `step` pixels, each weighted by how much of it is covered.
fn cells(b: &Blur, rx: f32, ry: f32, step: [i32; 2]) -> Vec<Tap> {
    const SUB: i32 = 4;
    let (rx, ry) = (rx.max(0.5), ry.max(0.5));
    let [sx, sy] = step.map(|s| s.max(1) as f32);
    let (nx, ny) = ((rx / sx).ceil() as i32, (ry / sy).ceil() as i32);
    let mut out = Vec::new();
    let mut total = 0.0;
    for y in -ny..=ny {
        for x in -nx..=nx {
            let mut hit = 0;
            for s in 0..SUB * SUB {
                let at = |v: i32, i: i32| v as f32 + (i as f32 + 0.5) / SUB as f32 - 0.5;
                let (u, v) = (at(x, s % SUB) * sx / rx, at(y, s / SUB) * sy / ry);
                hit += i32::from(u.hypot(v) <= edge(b, v.atan2(u)));
            }
            if hit > 0 {
                out.push([x as f32 * sx, y as f32 * sy, hit as f32]);
                total += hit as f32;
            }
        }
    }
    if total <= 0.0 {
        return vec![[0.0, 0.0, 1.0]];
    }
    out.iter_mut().for_each(|t| t[2] /= total);
    out
}

/// One `sx` × `sy` cell, every pixel of it (an even size takes half of the pixels on its edges).
fn cell(step: [i32; 2]) -> Vec<Tap> {
    let side = |s: i32| {
        let n = s / 2;
        (-n..=n).map(move |i| (i as f32, if s % 2 == 0 && i.abs() == n { 0.5 } else { 1.0 } / s as f32))
    };
    side(step[1]).flat_map(|(y, wy)| side(step[0]).map(move |(x, wx)| [x, y, wx * wy])).collect()
}

/// The aperture `rx` × `ry`: every pixel when it covers at most `most`, else about `most` taps on
/// a grid over it, with the passes that smooth between them first.
fn disc(b: &Blur, rx: f32, ry: f32, most: f32, soften: Soften) -> (Vec<Vec<Tap>>, Vec<Tap>) {
    // How much of the circle the polygon covers.
    let share = (0..360).map(|d| edge(b, (d as f32).to_radians()).powi(2)).sum::<f32>() / 360.0;
    let gap = (std::f32::consts::PI * share / most).sqrt();
    // At most `rx * ry * pi * share / (sx * sy) <= most` cells, and those the edge cuts.
    let step = if rx * gap * ry * gap <= 1.0 { [1, 1] } else { [rx, ry].map(|r| ((r * gap).ceil() as i32).max(1)) };
    let taps = cells(b, rx, ry, step);
    let soft = match soften {
        _ if step == [1, 1] => Vec::new(),
        Soften::Cell => vec![cell(step)],
        // Sigma 0.6 of the spacing leaves a ripple of under 1 in 100.
        Soften::Gaussian => [(step[0], false), (step[1], true)]
            .into_iter()
            .filter(|(s, _)| *s > 1)
            .map(|(s, down)| (s as f32 * 0.6, down))
            .map(|(s, down)| gaussian(s, (s * 2.5).ceil() as i32, 1, down))
            .collect(),
    };
    (soft, taps)
}

/// Fill Reach's small blur: the visible pixels spread `reach` pixels behind the mask's edge.
pub fn fill_passes(reach: f32) -> Vec<Vec<Tap>> {
    let n = reach.ceil() as i32;
    let sigma = (reach / 3.0).max(0.3);
    vec![gaussian(sigma, n, 1, false), gaussian(sigma, n, 1, true)]
}
