//! Lighting a flat-coloured drawing (user request, 2026-12-09): a height field and surface
//! directions are made from a depth guess, the flats' own shapes puffed up into round forms, and
//! the parts the flats divide the drawing into; lights then shade it, with cast shadows marched
//! over the height field (an arm shading the body, the chin the neck, the figure the backdrop).
//!
//! Everything here works on a reduced "work" grid (row-major, `w` × `h`). [`Fields`] are smooth
//! values the caller enlarges to the page; [`finish`] turns them, pixel by pixel at full size,
//! into the amounts the output layers' masks hold, so hard shadow edges stay crisp however small
//! the work grid was.

use rayon::prelude::*;

/// The size of the puffed-up shapes: a stored roundness of 1 is this share of the page's long side.
pub const ROUND_UNIT: f32 = 0.04;
/// Depth strength 1 spreads the figure over this share of the page's long side.
pub const DEPTH_UNIT: f32 = 0.15;
/// The tallest a part is puffed up, as a share of the long side (wide parts would bulge further).
const ROUND_CAP: f32 = 0.03;
/// The widest a rim light's band gets, as a share of the long side.
pub const RIM_REACH: f32 = 0.03;

/// How a part takes light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    /// Shading leaves it alone (eyes, glowing things).
    pub ignore: bool,
    /// How far the shadow edge eases in (0 = as the style says, 1 = very soft).
    pub soft: f32,
    /// Highlight strength (0..=1) and tightness (Blinn–Phong exponent).
    pub shine: f32,
    pub shininess: f32,
}

impl Material {
    pub const MATTE: Material = Material { ignore: false, soft: 0.0, shine: 0.0, shininess: 8.0 };
    pub const SKIN: Material = Material { ignore: false, soft: 0.35, shine: 0.25, shininess: 12.0 };
    pub const SHINY: Material = Material { ignore: false, soft: 0.0, shine: 1.0, shininess: 60.0 };
    pub const IGNORE: Material = Material { ignore: true, soft: 0.0, shine: 0.0, shininess: 8.0 };
}

/// What [`scene`] is made from, all on the work grid.
pub struct SceneInput<'a> {
    pub w: usize,
    pub h: usize,
    /// The depth guess: 1 near, 0 far.
    pub depth: &'a [f32],
    /// Another depth guess the shadows are cast over instead (already rounded: no roundness is
    /// added to it).
    pub shadow_depth: Option<&'a [f32]>,
    /// The puffed-up parts, in units of [`ROUND_UNIT`] of the long side.
    pub roundness: &'a [f32],
    /// Surface directions from elsewhere (x right, y down, z toward the viewer).
    pub normals: Option<&'a [[f32; 3]]>,
    /// Which part each pixel is: 0 is the backdrop.
    pub part: &'a [u16],
    /// How deep the figure is (1 = [`DEPTH_UNIT`] of the long side), and how round its parts.
    pub depth_strength: f32,
    pub round_strength: f32,
    /// How far behind the figure the backdrop is, as a share of the long side.
    pub backdrop: f32,
    /// Fine relief from the surface directions ([`relief`], work px), added to the height at
    /// `relief_strength` (user request, 2026-12-09: the normal map as depth, for the small
    /// shadows and creases its detail makes).
    pub relief: Option<&'a [f32]>,
    pub relief_strength: f32,
}

/// The drawing as a height field.
pub struct Scene {
    pub w: usize,
    pub h: usize,
    pub part: Vec<u16>,
    /// Height toward the viewer, work pixels: what shadows are cast over.
    pub z: Vec<f32>,
    /// Unit surface directions: x right, y down, z toward the viewer.
    pub n: Vec<[f32; 3]>,
    /// The highest point, for ending shadow rays early.
    pub top: f32,
    /// The height has fine relief: creases are looked for close by too.
    pub fine: bool,
}

/// How a light fades with distance (user request, 2026-12-11: the lamp's shadows had depth the
/// sun's lacked, and a longer reach lost it). Apart from the reach, which only says where the light
/// ends: the fade is measured against `near`, so it keeps its depth however far the light reaches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    /// How strongly it fades: 0 not at all, 1 as the lamp did at its first reach.
    pub depth: f32,
    /// The distance from the light to the middle of the figure, work px.
    pub near: f32,
    /// The middle of the figure (work px, on the picture plane).
    pub aim: [f32; 3],
}

impl Fade {
    /// No fade.
    pub const NONE: Fade = Fade { depth: 0.0, near: 0.0, aim: [0.0; 3] };

    /// How much of a light at `from` reaches `p`: 1 a little nearer than the figure's middle,
    /// brighter nearer still (up to 2), darker further away, the far parts and what lies deeper
    /// in the picture alike.
    pub fn at(&self, from: [f32; 3], p: [f32; 3]) -> f32 {
        if self.depth <= 0.0 || self.near <= 0.0 {
            return 1.0;
        }
        (self.depth * (0.7 - distance(from, p) / self.near)).exp().min(2.0)
    }

    /// Where the sun stands for its fade: `near` from the figure's middle, toward it (`dir` unit).
    pub fn sun_at(&self, dir: [f32; 3]) -> [f32; 3] {
        [self.aim[0] + dir[0] * self.near, self.aim[1] + dir[1] * self.near, self.aim[2] + dir[2] * self.near]
    }
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// Where a lamp's light ends: full most of the way, out to nothing at `reach`.
pub fn reach_window(dist: f32, reach: f32) -> f32 {
    if reach <= 0.0 {
        return 1.0;
    }
    let u = (dist / reach).min(1.0);
    (1.0 - u.powi(8)).powi(2)
}

/// The direction toward a lamp at `pos` from `p` (unit), its rays spreading out from it
/// (`spread` 1), parallel along the way from the lamp to `aim` (0) or closing in (-1).
pub fn lamp_dir(pos: [f32; 3], spread: f32, aim: [f32; 3], p: [f32; 3]) -> [f32; 3] {
    let lp = normalized([pos[0] - p[0], pos[1] - p[1], pos[2] - p[2]]);
    if spread >= 1.0 {
        return lp;
    }
    let l0 = normalized([pos[0] - aim[0], pos[1] - aim[1], pos[2] - aim[2]]);
    let s = spread.clamp(-1.0, 1.0);
    normalized([l0[0] + s * (lp[0] - l0[0]), l0[1] + s * (lp[1] - l0[1]), l0[2] + s * (lp[2] - l0[2])])
}

/// A light, on the work grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Light {
    /// Light from far away: `dir` points toward it (x right, y down, z toward the viewer).
    Sun { dir: [f32; 3], softness: f32, shadows: bool, fade: Fade },
    /// A lamp at `pos` (z: height above the picture plane, px), lighting to `reach` px; `spread`
    /// as [`lamp_dir`] takes it, toward `fade.aim`.
    Lamp { pos: [f32; 3], reach: f32, softness: f32, shadows: bool, spread: f32, fade: Fade },
    /// Light from behind, catching the edges turned toward `angle` (radians, 0 = right, up positive).
    Rim { angle: f32 },
    /// Light from all round: a sky above and the ground below.
    Ambient,
}

/// One light's smooth values on the work grid.
#[derive(Clone, Debug, Default)]
pub struct LightField {
    /// How squarely surfaces face it: 1 = like a surface facing the viewer, 0 = edge-on, below 0
    /// turned away (rim lights: how much an edge faces it, 0..=1; ambient: 1 facing up, 0 down).
    pub form: Vec<f32>,
    /// 1 = in its light, 0 = in a cast shadow (always 1 for lights that cast none).
    pub cast: Vec<f32>,
    /// The highlight it makes (0..=1), material shine included.
    pub spec: Vec<f32>,
}

/// Every light's values, and the occlusion.
#[derive(Clone, Debug, Default)]
pub struct Fields {
    pub w: usize,
    pub h: usize,
    pub lights: Vec<LightField>,
    /// Ambient occlusion: how shut in each pixel is by what is around it (0..=1).
    pub occlusion: Vec<f32>,
}

fn blur(v: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if sigma < 0.5 || w == 0 || h == 0 {
        return v.to_vec();
    }
    let r = (sigma * 0.9).round().max(1.0) as usize;
    let mut a = v.to_vec();
    let mut tmp = vec![0.0f32; a.len()];
    for _ in 0..3 {
        box_rows(&a, &mut tmp, w, h, r);
        box_cols(&tmp, &mut a, w, h, r);
    }
    a
}

fn box_rows(src: &[f32], dst: &mut [f32], w: usize, _h: usize, r: usize) {
    dst.par_chunks_mut(w).zip(src.par_chunks(w)).for_each(|(d, s)| {
        let n = (2 * r + 1) as f32;
        let at = |i: isize| s[i.clamp(0, w as isize - 1) as usize];
        let mut sum: f32 = (-(r as isize)..=r as isize).map(at).sum();
        for (x, out) in d.iter_mut().enumerate() {
            *out = sum / n;
            sum += at(x as isize + r as isize + 1) - at(x as isize - r as isize);
        }
    });
}

fn box_cols(src: &[f32], dst: &mut [f32], w: usize, h: usize, r: usize) {
    let n = (2 * r + 1) as f32;
    let cols: Vec<Vec<f32>> = (0..w)
        .into_par_iter()
        .map(|x| {
            let at = |y: isize| src[y.clamp(0, h as isize - 1) as usize * w + x];
            let mut sum: f32 = (-(r as isize)..=r as isize).map(at).sum();
            let mut col = Vec::with_capacity(h);
            for y in 0..h {
                col.push(sum / n);
                sum += at(y as isize + r as isize + 1) - at(y as isize - r as isize);
            }
            col
        })
        .collect();
    for (x, col) in cols.iter().enumerate() {
        for (y, v) in col.iter().enumerate() {
            dst[y * w + x] = *v;
        }
    }
}

/// The value at the `q`-th fraction of the sorted `v` (0 when empty).
fn percentile(mut v: Vec<f32>, q: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let k = ((v.len() - 1) as f32 * q.clamp(0.0, 1.0)) as usize;
    v.select_nth_unstable_by(k, f32::total_cmp);
    v[k]
}

fn normalized(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 1e-9 { [v[0] / l, v[1] / l, v[2] / l] } else { [0.0, 0.0, 1.0] }
}

/// The drawing's height field and surface directions.
pub fn scene(i: &SceneInput<'_>) -> Scene {
    let (w, h) = (i.w, i.h);
    let n = w * h;
    let long = w.max(h) as f32;
    let ok = |v: &[f32]| v.len() == n;
    let zeros = vec![0.0f32; n];
    let depth = if ok(i.depth) { i.depth } else { &zeros };
    let round = if ok(i.roundness) { i.roundness } else { &zeros };
    let part: Vec<u16> = if i.part.len() == n { i.part.to_vec() } else { vec![1; n] };
    let figure: Vec<bool> = part.iter().map(|p| *p != 0).collect();
    let sd = i.depth_strength.max(0.0) * DEPTH_UNIT * long;
    let rd = i.round_strength.max(0.0) * ROUND_UNIT * long;
    let back = -i.backdrop.max(0.0) * long;
    let relief = i.relief.filter(|v| ok(v) && i.relief_strength > 0.0);
    let rs = i.relief_strength.max(0.0);
    let height = |d: &[f32], round_too: bool| -> Vec<f32> {
        let d = blur(d, w, h, long / 400.0);
        let base = percentile(d.iter().zip(&figure).filter(|(_, f)| **f).map(|(v, _)| *v).collect(), 0.02);
        let r = blur(round, w, h, long / 300.0);
        (0..n)
            .map(|k| {
                if !figure[k] {
                    return back;
                }
                let fine = relief.map_or(0.0, |v| rs * v[k]);
                sd * (d[k] - base).max(0.0) + if round_too { rd * r[k] } else { 0.0 } + fine
            })
            .collect()
    };
    let z_local = height(depth, true);
    let z = match i.shadow_depth.filter(|d| ok(d)) {
        Some(d) => height(d, false),
        None => z_local.clone(),
    };
    let nrm = match i.normals.filter(|v| v.len() == n) {
        Some(v) => v.iter().zip(&figure).map(|(v, f)| if *f { normalized(*v) } else { [0.0, 0.0, 1.0] }).collect(),
        None => {
            // A step between things (an arm before the body) isn't a slope: the round shape's own
            // slope stands in there.
            let r = blur(round, w, h, long / 300.0);
            let step = 2.5 * (long / 1500.0).max(0.5);
            (0..n)
                .into_par_iter()
                .map(|k| {
                    if !figure[k] {
                        return [0.0, 0.0, 1.0];
                    }
                    let (x, y) = (k % w, k / w);
                    let g = |v: &[f32]| {
                        let (x0, x1, y0, y1) = (x.saturating_sub(1), (x + 1).min(w - 1), y.saturating_sub(1), (y + 1).min(h - 1));
                        let gx = (v[y * w + x1] - v[y * w + x0]) / (x1 - x0).max(1) as f32;
                        let gy = (v[y1 * w + x] - v[y0 * w + x]) / (y1 - y0).max(1) as f32;
                        (gx, gy)
                    };
                    let (mut gx, mut gy) = g(&z_local);
                    if gx.hypot(gy) > step {
                        let (rx, ry) = g(&r);
                        (gx, gy) = (rx * rd, ry * rd);
                    }
                    normalized([-gx, -gy, 1.0])
                })
                .collect()
        }
    };
    let top = z.iter().copied().fold(back, f32::max);
    Scene { w, h, part, z, n: nrm, top, fine: relief.is_some() }
}

/// The fine relief in surface directions `n` (x right, y down, z toward the viewer) on a `w` ×
/// `h` grid, work px: each part's surface put together from its slopes, less its broad shape
/// (which the depth guess gives). Parts are put together apart: a step between things isn't in
/// the directions.
pub fn relief(n: &[[f32; 3]], part: &[u16], w: usize, h: usize) -> Vec<f32> {
    let len = w * h;
    if n.len() != len || part.len() != len || w < 2 || h < 2 {
        return vec![0.0; len];
    }
    // Edge-on surfaces (the outline) would be cliffs: slopes are kept to 2 px a px.
    let slope = |v: f32, z: f32| (-v / z.max(0.2)).clamp(-2.0, 2.0);
    let gx: Vec<f32> = n.iter().map(|v| slope(v[0], v[2])).collect();
    let gy: Vec<f32> = n.iter().map(|v| slope(v[1], v[2])).collect();
    let mut z = integrate(&gx, &gy, part, w, h);
    // Each part about level, then less what is broad.
    let parts = part.iter().copied().max().map_or(0, usize::from) + 1;
    let mut sum = vec![(0.0f64, 0usize); parts];
    for (k, p) in part.iter().enumerate() {
        let e = &mut sum[usize::from(*p)];
        *e = (e.0 + f64::from(z[k]), e.1 + 1);
    }
    for (k, p) in part.iter().enumerate() {
        let (t, c) = sum[usize::from(*p)];
        z[k] -= (t / c.max(1) as f64) as f32;
    }
    let figure: Vec<f32> = part.iter().map(|p| f32::from(u8::from(*p != 0))).collect();
    let zf: Vec<f32> = z.iter().zip(&figure).map(|(z, f)| z * f).collect();
    let sigma = w.max(h) as f32 / 40.0;
    let (bz, bf) = (blur(&zf, w, h, sigma), blur(&figure, w, h, sigma));
    (0..len).map(|k| if part[k] == 0 { 0.0 } else { z[k] - bz[k] / bf[k].max(1e-3) }).collect()
}

/// Heights whose differences between neighbours of one part follow the slopes `gx`, `gy` (px a
/// px), coarse to fine.
fn integrate(gx: &[f32], gy: &[f32], part: &[u16], w: usize, h: usize) -> Vec<f32> {
    let (mut z, rounds) = if w.min(h) > 40 {
        let (cw, chh) = (w.div_ceil(2), h.div_ceil(2));
        let mut cgx = vec![0.0f32; cw * chh];
        let mut cgy = vec![0.0f32; cw * chh];
        let mut cpart = vec![0u16; cw * chh];
        for cy in 0..chh {
            for cx in 0..cw {
                let mut n = 0.0f32;
                let c = cy * cw + cx;
                for (x, y) in [(2 * cx, 2 * cy), (2 * cx + 1, 2 * cy), (2 * cx, 2 * cy + 1), (2 * cx + 1, 2 * cy + 1)] {
                    if x < w && y < h {
                        let k = y * w + x;
                        if cpart[c] == 0 {
                            cpart[c] = part[k];
                        }
                        cgx[c] += gx[k];
                        cgy[c] += gy[k];
                        n += 1.0;
                    }
                }
                // A coarse pixel is two fine ones across.
                cgx[c] *= 2.0 / n.max(1.0);
                cgy[c] *= 2.0 / n.max(1.0);
            }
        }
        let zc = integrate(&cgx, &cgy, &cpart, cw, chh);
        ((0..w * h).map(|k| zc[(k / w / 2) * cw + (k % w) / 2]).collect::<Vec<f32>>(), 40)
    } else {
        (vec![0.0f32; w * h], 400)
    };
    let mut next = vec![0.0f32; w * h];
    for _ in 0..rounds {
        next.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, out) in row.iter_mut().enumerate() {
                let k = y * w + x;
                let p = part[k];
                if p == 0 {
                    *out = 0.0;
                    continue;
                }
                let (mut t, mut c) = (0.0f32, 0.0f32);
                let mut from = |q: usize, step: f32| {
                    if part[q] == p {
                        t += z[q] + step;
                        c += 1.0;
                    }
                };
                if x + 1 < w {
                    from(k + 1, -(gx[k] + gx[k + 1]) * 0.5);
                }
                if x > 0 {
                    from(k - 1, (gx[k] + gx[k - 1]) * 0.5);
                }
                if y + 1 < h {
                    from(k + w, -(gy[k] + gy[k + w]) * 0.5);
                }
                if y > 0 {
                    from(k - w, (gy[k] + gy[k - w]) * 0.5);
                }
                *out = if c > 0.0 { t / c } else { z[k] };
            }
        });
        std::mem::swap(&mut z, &mut next);
    }
    z
}

/// Bilinear height at (x, y), or `None` off the grid.
fn z_at(s: &Scene, x: f32, y: f32) -> Option<f32> {
    if x < 0.0 || y < 0.0 || x > (s.w - 1) as f32 || y > (s.h - 1) as f32 {
        return None;
    }
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(s.w - 1), (y0 + 1).min(s.h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let a = s.z[y0 * s.w + x0] * (1.0 - fx) + s.z[y0 * s.w + x1] * fx;
    let b = s.z[y1 * s.w + x0] * (1.0 - fx) + s.z[y1 * s.w + x1] * fx;
    Some(a * (1.0 - fy) + b * fy)
}

/// How much of a light reaches (x, y) from the direction (dx, dy) on the grid, rising `rise`
/// per pixel, over at most `far` px: a soft shadow whose edge widens with distance by `softness`.
fn visibility(s: &Scene, x: usize, y: usize, (dx, dy): (f32, f32), rise: f32, far: f32, softness: f32) -> f32 {
    let z0 = s.z[y * s.w + x] + 0.5;
    let k = 0.02 + softness.clamp(0.0, 1.0) * 0.5;
    let mut vis: f32 = 1.0;
    let mut t: f32 = 1.0;
    while t < far {
        let zr = z0 + rise * t;
        if zr > s.top {
            break;
        }
        let Some(zs) = z_at(s, x as f32 + dx * t, y as f32 + dy * t) else { break };
        let over = zs - zr;
        if over > 0.0 {
            vis = vis.min((1.0 - over / (k * t + 1.0)).max(0.0));
            if vis <= 0.0 {
                return 0.0;
            }
        }
        t += 1.0 + t * 0.015;
    }
    vis
}

/// Ambient occlusion (user request, 2026-12-10, in place of the creases): how far each pixel
/// lies below the surface around it, blurred at `sigma` px, so hollows, folds and what lies under
/// something nearer are shut in and a plain slope is not (a slope's blur is itself).
fn occlusion(s: &Scene, sigma: f32) -> Vec<f32> {
    let around = blur(&s.z, s.w, s.h, sigma);
    // Easing in: a deep step between two parts (a chin over a neck) shades without a hard white
    // band along it.
    let scale = 1.0 / (1.5 * sigma.max(1.0));
    (0..s.w * s.h).map(|k| if s.part[k] == 0 { 0.0 } else { 1.0 - (-(around[k] - s.z[k]).max(0.0) * scale).exp() }).collect()
}

/// Every light's values over the scene. `materials[p]` is part `p`'s (the backdrop's is index 0);
/// `cancelled` is asked between lights.
pub fn fields(s: &Scene, lights: &[Light], materials: &[Material], cancelled: &dyn Fn() -> bool) -> Option<Fields> {
    let long = s.w.max(s.h) as f32;
    let mat = |p: u16| materials.get(usize::from(p)).copied().unwrap_or(Material::MATTE);
    let mut out = Fields { w: s.w, h: s.h, lights: Vec::with_capacity(lights.len()), occlusion: Vec::new() };
    for light in lights {
        if cancelled() {
            return None;
        }
        let f: Vec<(f32, f32, f32)> = (0..s.w * s.h)
            .into_par_iter()
            .map(|k| {
                let nn = s.n[k];
                let (x, y) = (k % s.w, k / s.w);
                match *light {
                    Light::Sun { dir, softness, shadows, fade } => {
                        let l = normalized(dir);
                        let lam = nn[0] * l[0] + nn[1] * l[1] + nn[2] * l[2];
                        let fall = fade.at(fade.sun_at(l), [x as f32, y as f32, s.z[k]]);
                        let form = lam / l[2].max(0.2) * fall;
                        let flat = l[0].hypot(l[1]);
                        // From behind (below the horizon) it casts as a light from the side does,
                        // along its way across the picture (user request, 2026-12-10: past the
                        // ring the shadows went).
                        let cast = if shadows && flat > 1e-3 && lam > -0.3 {
                            visibility(s, x, y, (l[0] / flat, l[1] / flat), (l[2] / flat).max(0.0), 2.0 * long, softness)
                        } else {
                            1.0
                        };
                        (form, cast, spec(nn, l, mat(s.part[k])) * cast * fall)
                    }
                    Light::Lamp { pos, reach, softness, shadows, spread, fade } => {
                        let p = [x as f32, y as f32, s.z[k]];
                        let d = [pos[0] - p[0], pos[1] - p[1], pos[2] - p[2]];
                        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                        let fall = reach_window(dist, reach) * fade.at(pos, p);
                        let l = lamp_dir(pos, spread, fade.aim, p);
                        let lam = nn[0] * l[0] + nn[1] * l[1] + nn[2] * l[2];
                        let form = lam / l[2].max(0.2) * fall;
                        let cast = if !shadows || fall <= 0.0 || lam <= -0.3 {
                            1.0
                        } else if spread >= 1.0 {
                            // Out from the lamp: shadows reach it and no further.
                            let flat = d[0].hypot(d[1]);
                            if flat > 1.0 { visibility(s, x, y, (d[0] / flat, d[1] / flat), d[2] / flat, flat, softness) } else { 1.0 }
                        } else {
                            let flat = l[0].hypot(l[1]);
                            if flat > 1e-3 { visibility(s, x, y, (l[0] / flat, l[1] / flat), (l[2] / flat).max(0.0), 2.0 * long, softness) } else { 1.0 }
                        };
                        (form, cast, spec(nn, l, mat(s.part[k])) * cast * fall)
                    }
                    Light::Rim { angle } => {
                        // How close the figure's edge on the light's side is: a band along the
                        // outline (or along a step down to what is behind), widest where the
                        // surface turns toward the light.
                        if s.part[k] == 0 {
                            return (0.0, 1.0, 0.0);
                        }
                        let (sy, sx) = angle.sin_cos();
                        let (dx, dy) = (sx, -sy);
                        let reach = RIM_REACH * long;
                        let drop = 0.01 * long;
                        let z0 = s.z[k];
                        let mut t = 1.0f32;
                        let mut near = 0.0;
                        while t <= reach {
                            let (qx, qy) = (x as f32 + dx * t, y as f32 + dy * t);
                            let Some(zq) = z_at(s, qx, qy) else { break };
                            let q = (qy.round() as usize).min(s.h - 1) * s.w + (qx.round() as usize).min(s.w - 1);
                            if s.part[q] == 0 || zq < z0 - drop {
                                near = 1.0 - t / reach;
                                break;
                            }
                            t += 1.0;
                        }
                        let side = (nn[0] * dx + nn[1] * dy).max(0.0) / nn[0].hypot(nn[1]).max(1e-3);
                        (near * (0.6 + 0.4 * side), 1.0, 0.0)
                    }
                    Light::Ambient => (0.5 - 0.5 * nn[1], 1.0, 0.0),
                }
            })
            .collect();
        let mut lf = LightField { form: Vec::with_capacity(f.len()), cast: Vec::with_capacity(f.len()), spec: Vec::with_capacity(f.len()) };
        for (a, b, c) in f {
            lf.form.push(a);
            lf.cast.push(b);
            lf.spec.push(c);
        }
        // The march samples a pixel grid: a touch of blur takes its steps off the shadow's edge.
        lf.cast = blur(&lf.cast, s.w, s.h, 0.8);
        out.lights.push(lf);
    }
    if cancelled() {
        return None;
    }
    // Broad occlusion (under a chin, between an arm and the body), and the folds and dents of the
    // fine relief when there is one.
    let mut c = occlusion(s, 0.025 * long);
    if s.fine {
        for (c, f) in c.iter_mut().zip(occlusion(s, 0.006 * long)) {
            *c = 1.0 - (1.0 - *c) * (1.0 - f);
        }
    }
    out.occlusion = blur(&c, s.w, s.h, 1.0);
    Some(out)
}

/// The highlight on a surface facing `n` from a light toward `l` (both unit).
pub fn spec(n: [f32; 3], l: [f32; 3], m: Material) -> f32 {
    if m.shine <= 0.0 || m.ignore {
        return 0.0;
    }
    let hv = normalized([l[0], l[1], l[2] + 1.0]);
    let nh = (n[0] * hv[0] + n[1] * hv[1] + n[2] * hv[2]).max(0.0);
    (nh.powf(m.shininess) * m.shine).clamp(0.0, 1.0)
}

/// The shading style.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// Hard (cel) edges, or soft shading.
    pub hard: bool,
    /// How far the shadow side reaches across a form (0..=1; 0.5 is the default).
    pub shadow_size: f32,
    /// How soft hard edges are (0..=1).
    pub edge: f32,
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Style {
    /// Where a hard edge sits on the form value, and half its width.
    fn edge_at(&self, soft: f32) -> (f32, f32) {
        let at = 0.02 + self.shadow_size.clamp(0.0, 1.0) * 0.6;
        (at, 0.01 + self.edge.clamp(0.0, 1.0) * 0.25 + soft * 0.25)
    }

    /// How lit a surface is (0..=1) from its form value and cast-shadow visibility.
    pub fn lit(&self, form: f32, cast: f32, m: Material) -> f32 {
        if self.hard {
            let (at, half) = self.edge_at(m.soft);
            smooth(at - half, at + half, form) * smooth(0.5 - half, 0.5 + half, cast)
        } else {
            let shift = (self.shadow_size - 0.5) * 0.6;
            ((form - shift) / (1.0 - shift).max(0.1)).clamp(0.0, 1.0).powf(1.2) * cast
        }
    }

    /// How much is in the deeper second shadow tone: the far part of the shadow side.
    pub fn deep(&self, form: f32, m: Material) -> f32 {
        let (at, half) = self.edge_at(m.soft);
        if self.hard {
            let deep_at = at * 0.45;
            1.0 - smooth(deep_at - half, deep_at + half, form)
        } else {
            1.0 - smooth(0.0, at + 0.1, form)
        }
    }

    /// A highlight's coverage from its smooth value.
    pub fn highlight(&self, spec: f32) -> f32 {
        if self.hard {
            let half = 0.02 + self.edge * 0.2;
            smooth(0.5 - half, 0.5 + half, spec)
        } else {
            spec
        }
    }

    /// A rim's coverage from its smooth value and the rim's width (0..=1 of [`RIM_REACH`]).
    pub fn rim(&self, v: f32, width: f32) -> f32 {
        let at = 1.0 - width.clamp(0.02, 1.0);
        let half = if self.hard { 0.01 + self.edge * 0.1 } else { 0.15 };
        smooth(at - half, at + half, v)
    }
}

/// `field` (`w` × `h`) enlarged to `big_w` wide, row `y` of `big_h` rows (bilinear).
pub fn enlarged_row(field: &[f32], (w, h): (usize, usize), (big_w, big_h): (usize, usize), y: usize, out: &mut Vec<f32>) {
    out.clear();
    if w == 0 || h == 0 || field.len() != w * h {
        out.resize(big_w, 0.0);
        return;
    }
    let fy = ((y as f32 + 0.5) * h as f32 / big_h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let (y0, ty) = (fy as usize, fy.fract());
    let y1 = (y0 + 1).min(h - 1);
    let (r0, r1) = (&field[y0 * w..y0 * w + w], &field[y1 * w..y1 * w + w]);
    let sx = w as f32 / big_w as f32;
    out.extend((0..big_w).map(|x| {
        let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (w - 1) as f32);
        let (x0, tx) = (fx as usize, fx.fract());
        let x1 = (x0 + 1).min(w - 1);
        let a = r0[x0] + (r0[x1] - r0[x0]) * tx;
        let b = r1[x0] + (r1[x1] - r1[x0]) * tx;
        a + (b - a) * ty
    }));
}

/// `v` (`w` × `h`) shrunk to `sw` × `sh` by averaging (box), for making the work grid.
pub fn shrink(v: &[f32], (w, h): (usize, usize), (sw, sh): (usize, usize)) -> Vec<f32> {
    if w == 0 || h == 0 || sw == 0 || sh == 0 || v.len() != w * h {
        return vec![0.0; sw * sh];
    }
    (0..sw * sh)
        .into_par_iter()
        .map(|k| {
            let (x, y) = (k % sw, k / sw);
            let (x0, x1) = (x * w / sw, ((x + 1) * w / sw).max(x * w / sw + 1).min(w));
            let (y0, y1) = (y * h / sh, ((y + 1) * h / sh).max(y * h / sh + 1).min(h));
            let mut sum = 0.0;
            for yy in y0..y1 {
                sum += v[yy * w + x0..yy * w + x1].iter().sum::<f32>();
            }
            sum / ((x1 - x0) * (y1 - y0)) as f32
        })
        .collect()
}

/// `v` (`w` × `h` labels) shrunk by taking each cell's middle pixel.
pub fn shrink_labels(v: &[u16], (w, h): (usize, usize), (sw, sh): (usize, usize)) -> Vec<u16> {
    if w == 0 || h == 0 || v.len() != w * h {
        return vec![0; sw * sh];
    }
    (0..sw * sh).map(|k| v[(((k / sw) * 2 + 1) * h / (2 * sh)).min(h - 1) * w + (((k % sw) * 2 + 1) * w / (2 * sw)).min(w - 1)]).collect()
}

/// The parts puffed up into round forms: each part rises from its outline like a pillow, as tall
/// as it is wide up to [`ROUND_CAP`] of the long side, in units of [`ROUND_UNIT`] of it. Worked on
/// a grid of at most `side` on its long side and given back at `w` × `h`.
pub fn roundness(part: &[u16], (w, h): (usize, usize), side: usize, cancelled: &dyn Fn() -> bool) -> Option<Vec<f32>> {
    if w == 0 || h == 0 || part.len() != w * h {
        return Some(vec![0.0; w * h]);
    }
    let k = (w.max(h) as f32 / side.max(16) as f32).max(1.0);
    let (sw, sh) = (((w as f32 / k).round() as usize).max(2), ((h as f32 / k).round() as usize).max(2));
    let p = shrink_labels(part, (w, h), (sw, sh));
    // Inside a part and not on its outline: those pixels are solved for.
    let inside: Vec<bool> = (0..sw * sh)
        .map(|i| {
            let (x, y) = (i % sw, i / sw);
            p[i] != 0 && x > 0 && y > 0 && x + 1 < sw && y + 1 < sh && p[i - 1] == p[i] && p[i + 1] == p[i] && p[i - sw] == p[i] && p[i + sw] == p[i]
        })
        .collect();
    // Δu = −4 (grid units) with u = 0 on the outline: u = R² − r² in a disc, so √u is a dome as
    // tall as the disc is wide. Red–black over-relaxation.
    let mut u = vec![0.0f32; sw * sh];
    let omega = 1.9;
    for it in 0..1500 {
        if it % 100 == 0 && cancelled() {
            return None;
        }
        let mut change: f32 = 0.0;
        for colour in 0..2 {
            for y in 1..sh - 1 {
                let start = 1 + (y + colour) % 2;
                for x in (start..sw - 1).step_by(2) {
                    let i = y * sw + x;
                    if !inside[i] {
                        continue;
                    }
                    let target = (u[i - 1] + u[i + 1] + u[i - sw] + u[i + sw] + 4.0) * 0.25;
                    let d = omega * (target - u[i]);
                    u[i] += d;
                    change = change.max(d.abs());
                }
            }
        }
        if change < 1e-3 {
            break;
        }
    }
    let long = w.max(h) as f32;
    let cap = ROUND_CAP * long;
    let small: Vec<f32> = u
        .iter()
        .map(|v| {
            let px = v.max(0.0).sqrt() * k;
            cap * (px / cap).tanh() / (ROUND_UNIT * long)
        })
        .collect();
    let mut out = Vec::with_capacity(w * h);
    let mut row = Vec::new();
    for y in 0..h {
        enlarged_row(&small, (sw, sh), (w, h), y, &mut row);
        out.extend_from_slice(&row);
    }
    Some(out)
}

/// Pixels of no part that the page's edge can't reach (through gaps wider than a few pixels) join
/// the part nearest them: under solid black in the line art there is often no fill. The rest is
/// the backdrop (0). `ink` (0..=1) also counts as part of the figure.
pub fn close_parts(part: &mut [u16], ink: &[f32], (w, h): (usize, usize)) {
    if w == 0 || h == 0 || part.len() != w * h {
        return;
    }
    let open: Vec<bool> = (0..w * h).map(|i| part[i] == 0 && ink.get(i).is_none_or(|v| *v < 0.5)).collect();
    // Shrink the open area by a few pixels so thin gaps between parts don't let the outside in.
    let grow = |m: &[bool], n: usize| -> Vec<bool> {
        let mut m = m.to_vec();
        for _ in 0..n {
            let prev = m.clone();
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    if prev[i] {
                        continue;
                    }
                    m[i] = (x > 0 && prev[i - 1]) || (x + 1 < w && prev[i + 1]) || (y > 0 && prev[i - w]) || (y + 1 < h && prev[i + w]);
                }
            }
        }
        m
    };
    let r = (w.max(h) / 400).clamp(1, 6);
    let closed: Vec<bool> = grow(&open.iter().map(|o| !o).collect::<Vec<_>>(), r).iter().map(|c| !c).collect();
    let mut outside = vec![false; w * h];
    let mut stack: Vec<usize> = Vec::new();
    for x in 0..w {
        stack.push(x);
        stack.push((h - 1) * w + x);
    }
    for y in 0..h {
        stack.push(y * w);
        stack.push(y * w + w - 1);
    }
    while let Some(i) = stack.pop() {
        if outside[i] || !closed[i] {
            continue;
        }
        outside[i] = true;
        let (x, y) = (i % w, i / w);
        if x > 0 {
            stack.push(i - 1);
        }
        if x + 1 < w {
            stack.push(i + 1);
        }
        if y > 0 {
            stack.push(i - w);
        }
        if y + 1 < h {
            stack.push(i + w);
        }
    }
    let outside = grow(&outside, r + 1);
    // Breadth-first from every part into the enclosed holes.
    let mut queue: std::collections::VecDeque<usize> = (0..w * h).filter(|i| part[*i] != 0).collect();
    while let Some(i) = queue.pop_front() {
        let (x, y) = (i % w, i / w);
        let from = part[i];
        let mut take = |j: usize| {
            if part[j] == 0 && !(outside[j] && open[j]) {
                part[j] = from;
                queue.push_back(j);
            }
        };
        if x > 0 {
            take(i - 1);
        }
        if x + 1 < w {
            take(i + 1);
        }
        if y > 0 {
            take(i - w);
        }
        if y + 1 < h {
            take(i + w);
        }
    }
}

#[cfg(test)]
mod tests;
