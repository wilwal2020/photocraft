//! Blur ([`Blur`]): the composite beneath blurred, its alpha kept (or blurred too).
//!
//! Like Chromatic Aberration it reads neighbouring pixels: the compositor renders every tile over
//! the rectangle grown by [`super::chromatic::stack_reach`], which counts this layer's reach too.
//!
//! The blur is normalized: every pixel weighs in by its alpha and, with Exclude Masked Areas, by
//! the layer's mask, and the result is the weighted colours over the weights. What the mask
//! hides, what is transparent and what lies outside the canvas (or the buffer) add nothing, so a
//! masked-out subject leaves no halo in a blurred background: the visible pixels fill in across
//! its edge instead (user request, 2026-12-08).
//!
//! The steps, the same on the GPU (`compose.wgsl` `fs_blur`):
//! 1. *prepare*: the colours (in linear light if asked, highlights boosted) × weight, and the weight;
//! 2. *fill* (Fill Reach): what the mask hides near its edge takes the visible colours next to it;
//! 3. the [`kernel::passes`], at each pixel's strength when the second mask sets it;
//! 4. *resolve*: colours over weights, the noise, the alpha.
//!
//! With a strength per pixel every offset is scaled by it, and a pixel that is itself sharper than
//! half the one being drawn counts less: what is in focus doesn't smear into a blurred background.

use photocraft_doc::adjust::{Blur, BlurKind};
use photocraft_geom::Rect;

use super::Transfer;
use crate::Buffer;

pub mod kernel;
use kernel::{BlurPass, Streak, Tap};

/// What the layer gives the blur besides its settings, over the buffer (one value per pixel).
#[derive(Clone, Copy, Debug, Default)]
pub struct Masks<'a> {
    /// The layer's mask (`None`: no mask).
    pub mask: Option<&'a [f32]>,
    /// The second mask, when it sets the strength.
    pub amount: Option<&'a [f32]>,
}

/// Below this total weight a pixel keeps its colour: nothing it may read is visible (deep inside
/// what the mask hides, where the mask also hides the result).
pub const WEIGHT_EPS: f32 = 1e-6;

/// How much what the edge threshold hides still counts, so a wide soft mask has no hard step
/// where the more visible pixels go out of reach.
pub const FAINT: f32 = 1e-3;

/// How many times brighter a full highlight boost counts a highlight, less one.
pub const BOOST: f32 = 9.0;

/// How much a mask value counts in the blur at edge threshold `t`.
pub fn mask_weight(m: f32, t: f32) -> f32 {
    let m = m.clamp(0.0, 1.0);
    if t <= 0.0 { m } else { ((m - t) / (1.0 - t).max(1e-3)).clamp(0.0, 1.0).max(FAINT * m) }
}

/// Whether `b` blurs in linear light with `transfer` (a linear document already is).
pub fn in_linear(b: &Blur, transfer: Transfer) -> bool {
    b.linear && b.kind != BlurKind::Surface && transfer != Transfer::Gamma(1.0)
}

/// A radius the blur has at full strength, in pixels: below one pixel of it the result eases into
/// the untouched picture.
pub fn full_size(b: &Blur) -> f32 {
    let s = b.sanitized();
    let [x, y] = s.radii();
    if s.kind.is_streak() { s.distance * 0.5 } else { x.max(y) }
}

/// The noise at a document pixel, channel `c`: about -0.5..=0.5 (uniform), or a Gaussian of sigma
/// 0.25.
pub fn noise(b: &Blur, x: i32, y: i32, c: u32) -> f32 {
    let h = super::channels::grain_hash(x, y, 101 + if b.noise_mono { 0 } else { c });
    if b.noise_gaussian {
        let sum = (h & 255) + ((h >> 8) & 255) + ((h >> 16) & 255) + (h >> 24);
        (sum as f32 - 510.0) * (0.25 / 147.8)
    } else {
        (h & 0xffff) as f32 / 65536.0 - 0.5
    }
}

/// Weighted pixels over `rect`; everything outside it is zero.
struct Field {
    rect: Rect,
    px: Vec<[f32; 4]>,
}

impl Field {
    fn new(rect: Rect) -> Self {
        Field { rect, px: vec![[0.0; 4]; rect.width() as usize * rect.height() as usize] }
    }
    fn width(&self) -> usize {
        self.rect.width() as usize
    }
    fn at(&self, x: i32, y: i32) -> [f32; 4] {
        let r = self.rect;
        if x < r.x0 || y < r.y0 || x >= r.x1 || y >= r.y1 {
            return [0.0; 4];
        }
        self.px.get((y - r.y0) as usize * self.width() + (x - r.x0) as usize).copied().unwrap_or_default()
    }
}

/// The strength at every pixel of `area` (outside it, its nearest pixel's).
struct Amount {
    area: Rect,
    v: Vec<f32>,
}

impl Amount {
    fn at(&self, x: i32, y: i32) -> f32 {
        let (x, y) = (x.clamp(self.area.x0, self.area.x1 - 1), y.clamp(self.area.y0, self.area.y1 - 1));
        self.v.get((y - self.area.y0) as usize * self.area.width() as usize + (x - self.area.x0) as usize).copied().unwrap_or(1.0)
    }
}

/// Steps of the amount curve's table (a GPU LUT row).
pub const CURVE: usize = 4096;

/// `table` at `v` (0..=1), between its steps (`lut` in compose.wgsl).
fn curve_at(table: &[f32], v: f32) -> f32 {
    let x = v.clamp(0.0, 1.0) * table.len().saturating_sub(1) as f32;
    let at = |i: usize| table.get(i).or(table.last()).copied().unwrap_or(v);
    let f = x - x.floor();
    at(x as usize) * (1.0 - f) + at(x as usize + 1) * f
}

/// How much a pixel of strength `q` counts for one of strength `k`.
fn relative(q: f32, k: f32) -> f32 {
    (2.0 * q / k).min(1.0)
}

/// Applies `b` to `buf`, whose pixels outside `canvas` are left alone and never read. `hdr`: a
/// 32-bit document, whose values aren't clipped at 1.
pub fn apply_blur(b: &Blur, buf: &mut Buffer, masks: Masks, canvas: Rect, transfer: Transfer, hdr: bool) {
    let rect = buf.rect;
    let area = rect.intersect(&canvas);
    let (w, h) = (rect.width() as usize, rect.height() as usize);
    if b.is_identity() || area.is_empty() || buf.px.len() != w * h {
        return;
    }
    let b = b.sanitized();
    let mask = masks.mask.filter(|m| m.len() == w * h && b.exclude_masked);
    let index = |x: i32, y: i32| (y - rect.y0) as usize * w + (x - rect.x0) as usize;
    let amount = masks.amount.filter(|m| m.len() == w * h).map(|m| {
        let curve = b.amount_table(CURVE);
        let shape = |v: f32| curve.as_ref().map_or(v, |c| curve_at(c, v));
        let v = (area.y0..area.y1).flat_map(|y| (area.x0..area.x1).map(move |x| (x, y))).map(|(x, y)| shape(b.amount(m[index(x, y)]))).collect();
        Amount { area, v }
    });
    let linear = in_linear(&b, transfer);
    let boost = if b.kind == BlurKind::Lens { b.highlight_boost * BOOST } else { 0.0 };
    let passes = kernel::passes(&b, canvas);
    let domain = area.inflate(kernel::margin(&passes));

    let weight = |i: usize| mask.map_or(1.0, |m| mask_weight(m[i], b.edge_threshold));
    // Fills `domain` with `f(buffer index)` inside the canvas.
    let field = |f: &dyn Fn(usize) -> [f32; 4]| {
        let mut out = Field::new(domain);
        let dw = out.width();
        for y in area.y0..area.y1 {
            for x in area.x0..area.x1 {
                out.px[(y - domain.y0) as usize * dw + (x - domain.x0) as usize] = f(index(x, y));
            }
        }
        out
    };
    let mut colour = field(&|i| {
        let p = buf.px[i];
        let k = p[3].clamp(0.0, 1.0) * weight(i);
        let mut c = [p[0], p[1], p[2]];
        let mut gain = k;
        if boost > 0.0 {
            let l = 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2];
            gain *= 1.0 + boost * ((l - b.highlight_threshold) / (1.0 - b.highlight_threshold).max(1e-3)).clamp(0.0, 1.0);
        }
        if linear {
            c = c.map(|v| transfer.decode(v));
        }
        [c[0] * gain, c[1] * gain, c[2] * gain, k]
    });
    if mask.is_some() && b.fill_reach > 0.0 {
        let mut near = Field { rect: colour.rect, px: colour.px.clone() };
        for taps in kernel::fill_passes(b.fill_reach) {
            near = gather(&near, &taps);
        }
        let dw = colour.width();
        for y in area.y0..area.y1 {
            for x in area.x0..area.x1 {
                let i = index(x, y);
                let d = (y - domain.y0) as usize * dw + (x - domain.x0) as usize;
                let f = near.px[d];
                if f[3] > WEIGHT_EPS {
                    let add = buf.px[i][3].clamp(0.0, 1.0) * (1.0 - weight(i)) * (f[3] * 20.0).min(1.0);
                    let k = add / f[3];
                    let s = &mut colour.px[d];
                    *s = [s[0] + f[0] * k, s[1] + f[1] * k, s[2] + f[2] * k, s[3] + add];
                }
            }
        }
    }
    let own = |x: i32, y: i32| if x >= area.x0 && y >= area.y0 && x < area.x1 && y < area.y1 { buf.px[index(x, y)] } else { [0.0; 4] };
    let run = |mut f: Field| {
        for p in &passes {
            f = match p {
                BlurPass::Taps { taps, range: None } if amount.is_none() => gather(&f, taps),
                BlurPass::Taps { taps, range } => gather_at(&f, taps, *range, amount.as_ref(), &own),
                BlurPass::Streak(s) => streak(&f, s, amount.as_ref()),
            };
        }
        f
    };
    let colour = run(colour);
    // Alpha has weights of its own: the mask's, whatever the alpha.
    let alpha = b.changes_alpha().then(|| run(field(&|i| [buf.px[i][3].clamp(0.0, 1.0) * weight(i), 0.0, 0.0, weight(i)])));

    let size = full_size(&b);
    for y in area.y0..area.y1 {
        for x in area.x0..area.x1 {
            let i = index(x, y);
            let p = buf.px[i];
            let ease = amount.as_ref().map_or(1.0, |a| (a.at(x, y) * size).min(1.0));
            if ease <= 0.0 || (p[3] <= 0.0 && alpha.is_none()) {
                continue;
            }
            let acc = colour.at(x, y);
            if acc[3] <= WEIGHT_EPS {
                continue;
            }
            let mut out = [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3], p[3]];
            for (c, v) in out.iter_mut().take(3).enumerate() {
                if linear {
                    *v = transfer.encode(*v);
                }
                if b.noise > 0.0 {
                    *v = (*v + noise(&b, x, y, c as u32) * b.noise).max(0.0);
                }
                // Boosted highlights and noise can pass white; a plain blur can't.
                if !hdr && (boost > 0.0 || b.noise > 0.0) {
                    *v = v.min(1.0);
                }
            }
            if let Some(a) = &alpha {
                let a = a.at(x, y);
                out[3] = if a[3] > WEIGHT_EPS { (a[0] / a[3]).clamp(0.0, 1.0) } else { p[3] };
            }
            buf.px[i] = if ease < 1.0 { mix_alpha(p, out, ease) } else { out };
        }
    }
}

/// `a` mixed towards `b` by `k`, premultiplied (plain while their alpha agrees).
pub fn mix_alpha(a: [f32; 4], b: [f32; 4], k: f32) -> [f32; 4] {
    let j = 1.0 - k;
    if a[3] == b[3] {
        return [a[0] * j + b[0] * k, a[1] * j + b[1] * k, a[2] * j + b[2] * k, a[3]];
    }
    let (wa, wb) = (a[3] * j, b[3] * k);
    let t = wa + wb;
    if t <= 0.0 {
        return [0.0; 4];
    }
    [(a[0] * wa + b[0] * wb) / t, (a[1] * wa + b[1] * wb) / t, (a[2] * wa + b[2] * wb) / t, t]
}

/// The taps summed at every pixel, a row of one tap at a time.
fn gather(src: &Field, taps: &[Tap]) -> Field {
    let mut out = Field::new(src.rect);
    let (w, h) = (src.width(), src.rect.height() as usize);
    if w == 0 {
        return out;
    }
    for (y, row) in out.px.chunks_exact_mut(w).enumerate() {
        for t in taps {
            let (dx, dy, k) = (t[0] as isize, t[1] as isize, t[2]);
            let sy = y as isize + dy;
            if sy < 0 || sy >= h as isize || dx.unsigned_abs() >= w {
                continue;
            }
            let line = &src.px[sy as usize * w..(sy as usize + 1) * w];
            let (to, from) =
                if dx >= 0 { (&mut row[..w - dx as usize], &line[dx as usize..]) } else { (&mut row[dx.unsigned_abs()..], &line[..w - dx.unsigned_abs()]) };
            for (o, s) in to.iter_mut().zip(from) {
                for c in 0..4 {
                    o[c] += k * s[c];
                }
            }
        }
    }
    out
}

/// [`gather`] with a strength per pixel and, for Surface, only of similar colours.
fn gather_at(src: &Field, taps: &[Tap], range: Option<f32>, amount: Option<&Amount>, own: &dyn Fn(i32, i32) -> [f32; 4]) -> Field {
    let mut out = Field::new(src.rect);
    let r = src.rect;
    let mut i = 0;
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let k = amount.map_or(1.0, |a| a.at(x, y));
            if k <= 0.0 {
                out.px[i] = src.px[i];
                i += 1;
                continue;
            }
            let me = if range.is_some() { own(x, y) } else { [0.0; 4] };
            let mut acc = [0.0f32; 4];
            for t in taps {
                // Strength spaces the taps by parts of a pixel: rounding them to pixels would
                // print a weave on bright dots. (Surface compares whole pixels.)
                let (ox, oy) = (t[0] * k, t[1] * k);
                let (bx, by, whole) = if range.is_some() { ((ox + 0.5).floor(), (oy + 0.5).floor(), true) } else { (ox.floor(), oy.floor(), false) };
                let (tx, ty) = if whole { (0.0, 0.0) } else { (ox - bx, oy - by) };
                for q in 0..4 {
                    let (ax, ay) = (q & 1, q >> 1);
                    let mut g = t[2] * if ax == 1 { tx } else { 1.0 - tx } * if ay == 1 { ty } else { 1.0 - ty };
                    if g <= 0.0 {
                        continue;
                    }
                    let (qx, qy) = (x + bx as i32 + ax, y + by as i32 + ay);
                    let s = src.at(qx, qy);
                    if s[3] <= 0.0 {
                        continue;
                    }
                    if let Some(a) = amount {
                        g *= relative(a.at(qx, qy), k);
                    }
                    if let Some(range) = range {
                        let d = (0..3).fold(0.0f32, |m, c| m.max((s[c] / s[3] - me[c]).abs()));
                        g *= (1.0 - d * range).max(0.0);
                    }
                    for c in 0..4 {
                        acc[c] += g * s[c];
                    }
                }
            }
            out.px[i] = acc;
            i += 1;
        }
    }
    out
}

/// An even streak through every pixel.
fn streak(src: &Field, s: &Streak, amount: Option<&Amount>) -> Field {
    let mut out = Field::new(src.rect);
    let r = src.rect;
    let mut i = 0;
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let k = amount.map_or(1.0, |a| a.at(x, y));
            let (fx, fy) = (x as f32 - s.center[0], y as f32 - s.center[1]);
            let n = (s.length_at(fx, fy, k) / s.step).ceil().max(1.0);
            if k > 0.0 {
                let mut acc = [0.0f32; 4];
                for j in 0..=n as i32 {
                    let (ox, oy) = s.at(fx, fy, k, j as f32 / n - 0.5);
                    let (bx, by) = (ox.floor(), oy.floor());
                    let (tx, ty) = (ox - bx, oy - by);
                    for q in 0..4 {
                        let (ax, ay) = (q & 1, q >> 1);
                        let g = if ax == 1 { tx } else { 1.0 - tx } * if ay == 1 { ty } else { 1.0 - ty };
                        let (qx, qy) = (x + bx as i32 + ax, y + by as i32 + ay);
                        let v = src.at(qx, qy);
                        let g = g * amount.map_or(1.0, |a| relative(a.at(qx, qy), k)) / (n + 1.0);
                        for c in 0..4 {
                            acc[c] += g * v[c];
                        }
                    }
                }
                out.px[i] = acc;
            } else {
                out.px[i] = src.px[i];
            }
            i += 1;
        }
    }
    out
}
