//! Flat colours under line art: a picture of solid shapes (an AI model's, so slightly noisy and a
//! few pixels off) separated into one mask per colour that fits the drawing.
//!
//! 1. Shapes: connected smooth areas of the picture. Working by shape rather than by pixel keeps a
//!    face whole when its colour lies between two others.
//! 2. Colours: shapes of nearly the same colour become one flat. A thin leftover line of a colour
//!    nothing else has is dropped; soft edges join the neighbour they resemble most.
//! 3. Fit (user request, 2026-12-13: the flats were ragged where the picture was smooth): the
//!    picture's own soft edges are read back as how much of each colour a pixel has ([`mixes`]),
//!    and the borders move under the lines beside them by a smooth field ([`drift`]), so they keep
//!    the picture's clean shapes. Without a line they stay where they were.
//! 4. Masks: each flat reaching under every flat above it that touches it (user request,
//!    2026-12-09: erasing part of an upper flat then shows the one beneath, not paper), short of
//!    the outer edge of what is above by [`SHRINK`] so nothing of it shows past them. Every pixel
//!    is then under the lowest flat near it, so nothing shows through the seams.

use crate::photo_util::par_map;
use crate::segment::slic::rgb_to_lab;

/// Neighbouring pixels at most this different (ΔE) are one shape.
const SMOOTH: f32 = 2.5;
/// Smallest shape kept, in pixels of the picture.
const MIN_SHAPE: usize = 10;
/// A shape this thin (pixels, without its soft edge) of a colour of its own is a leftover line.
const THIN: f32 = 2.2;
/// A shape's pixels are at most this far (ΔE) from its mean, so two close colours don't run
/// together through the soft border between them (user's picture, 2026-12-13: a magenta top in red
/// hair).
const DRIFT: f32 = 6.0;
/// Past this (ΔE) a colour left over resembles none, and goes to the nearest: a drawn panel frame,
/// black, took the skin's colour all the way round the page.
const FAR_OFF: f32 = 60.0;
/// A shape thinner than this, or smaller than [`SMALL`], may be the soft border of two others.
const THIN_BLEND: f32 = 5.0;
const SMALL: usize = 1500;
/// A spot smaller than a shape ([`spots`]) has this many pixels, all at most this far (ΔE) from its
/// colour, the nearest this near.
const SPOT: usize = 4;
const SPOT_NEAR: f32 = 14.0;
const SPOT_SURE: f32 = 8.0;
/// How far (sRGB, 0..=1) a soft edge's pixel may lie from the straight line between its two sides.
const BLEND_OFF: f32 = 0.09;
/// How far short of the outer edge of the flats above a flat beneath them stops, in pixels of
/// the page.
const SHRINK: usize = 3;
/// Flats at most this far apart (pixels of the page) touch: only a flat touching it reaches under
/// another (user request, 2026-12-11: the skin reached under the pupils inside the eye whites).
const TOUCH: usize = 4;
/// Most flats made; smaller colours beyond it join their nearest one.
const MAX_FLATS: usize = 250;
const NONE: u16 = u16::MAX;

/// Where the page lies on the picture: page pixel centre `x` is at `x · scale + dx`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub scale: f64,
    pub dx: f64,
    pub dy: f64,
}

/// One colour and where it goes.
#[derive(Clone, Debug)]
pub struct Flat {
    /// sRGB, 0..=1.
    pub rgb: [f32; 3],
    /// The mask's place on the page: left, top, width, height.
    pub rect: [usize; 4],
    /// Coverage in `rect`, row by row.
    pub mask: Vec<u8>,
}

/// What else a pixel of the page shows at an edge: `share` (0..=255) of it is its own flat, the rest
/// the flat `other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mix {
    pub other: u16,
    pub share: u8,
}

impl Mix {
    pub const WHOLE: Self = Self { other: NONE, share: u8::MAX };
}

/// The flats of `picture` (interleaved sRGB, `pw` × `ph`) for a page whose darkness (0 paper, 255
/// ink) is `ink` (`w` × `h`), bottom to top: the largest first. Shapes at most `alike` (ΔE) apart
/// share a flat, and so do touching shades of one hue at most `kin` apart. A flat reaches under those above
/// it at most `under` pixels from its own (`None`: everywhere). `None` when `stop` says so; empty
/// when a size doesn't fit its data.
#[allow(clippy::too_many_arguments)]
pub fn separate(
    picture: &[f32],
    (pw, ph): (usize, usize),
    fit: Fit,
    ink: &[u8],
    (w, h): (usize, usize),
    alike: f32,
    kin: f32,
    under: Option<usize>,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<Flat>> {
    if pw == 0 || ph == 0 || w == 0 || h == 0 || picture.len() != 3 * pw * ph || ink.len() != w * h {
        return Some(Vec::new());
    }
    let lab = smoothed(picture, pw, ph);
    if stop() {
        return None;
    }
    let (labels, colours) = colours(&lab, pw, ph, alike);
    let (labels, colours) = kin_joined(labels, colours, pw, ph, kin);
    if colours.is_empty() || stop() {
        return if colours.is_empty() { Some(Vec::new()) } else { None };
    }
    let mixed = mixes(picture, &labels, pw, ph);
    if stop() {
        return None;
    }
    let (page, _) = onto_page(&labels, &mixed, (pw, ph), fit, (w, h), None);
    if stop() {
        return None;
    }
    // How far off the picture may be: about 0.2 % of the page.
    let reach = ((w.max(h) as f32) * 0.0022).round().clamp(3.0, 12.0);
    let field = drift(&page, ink, w, h, reach);
    if stop() {
        return None;
    }
    let (page, mixed) = onto_page(&labels, &mixed, (pw, ph), fit, (w, h), Some(&field));
    if stop() {
        return None;
    }
    masks(page, mixed, &colours, w, h, under, stop)
}

/// The 3 × 3 median per channel, in Lab: the model answers in JPEG.
fn smoothed(picture: &[f32], w: usize, h: usize) -> Vec<[f32; 3]> {
    par_map(h, |y| {
        (0..w)
            .map(|x| {
                let mut v = [[0.0f32; 9]; 3];
                for (k, (dx, dy)) in (0..9).map(|k| (k, (k % 3, k / 3))) {
                    let (sx, sy) = ((x + dx).saturating_sub(1).min(w - 1), (y + dy).saturating_sub(1).min(h - 1));
                    let p = 3 * (sy * w + sx);
                    for (c, v) in v.iter_mut().enumerate() {
                        v[k] = picture[p + c];
                    }
                }
                rgb_to_lab(v.map(|mut c| {
                    c.sort_unstable_by(f32::total_cmp);
                    c[4]
                }))
            })
            .collect::<Vec<_>>()
    })
    .concat()
}

fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[derive(Clone, Copy, Default)]
struct Shape {
    sum: [f64; 3],
    area: usize,
    /// Pixel sides facing something else.
    edge: usize,
}

impl Shape {
    fn lab(&self) -> [f32; 3] {
        self.sum.map(|s| (s / self.area.max(1) as f64) as f32)
    }

    /// About how wide it is, if it is long.
    fn thick(&self) -> f32 {
        2.0 * self.area as f32 / self.edge.max(1) as f32
    }
}

/// Whether a shape is only the soft border between two others: at most of its pixels (`at`, a few
/// of them) the picture goes from one colour to another with the shape's own, `c`, on the way. The
/// pupil in an eye or a thin cigarette has one colour on both sides.
fn crossing(lab: &[[f32; 3]], at: &[u32], c: [f32; 3], w: usize, h: usize) -> bool {
    3 * at.iter().filter(|k| between(lab, **k, c, 6.0, w, h)).count() > 2 * at.len()
}

/// Whether the picture goes through `c` (at most `far` ΔE off) from one colour to another at pixel
/// `k`, in any direction.
fn between(lab: &[[f32; 3]], k: u32, c: [f32; 3], far: f32, w: usize, h: usize) -> bool {
    let (x, y) = ((k as usize % w) as i64, (k as usize / w) as i64);
    [(1i64, 0i64), (0, 1), (1, 1), (1, -1)].iter().any(|(dx, dy)| {
        [3i64, 6, 9].iter().any(|r| {
            let see = |r: i64| lab[(y + dy * r).clamp(0, h as i64 - 1) as usize * w + (x + dx * r).clamp(0, w as i64 - 1) as usize];
            let (a, b) = (see(-r), see(*r));
            let (t, off) = along(a, b, c);
            (0.1..=0.9).contains(&t) && off < far && apart(a, c) > 3.0 && apart(b, c) > 3.0
        })
    })
}

/// Whether pixel `k` is itself a mix of the colours on its two sides. A soft edge is mixed in
/// sRGB, where its colours lie in a straight line (magenta into blue goes through a purple the
/// same test in Lab takes for a colour of its own).
fn blended(rgb: &[[f32; 3]], k: usize, w: usize, h: usize) -> bool {
    let (x, y, c) = ((k % w) as i64, (k / w) as i64, rgb[k]);
    [(1i64, 0i64), (0, 1), (1, 1), (1, -1)].iter().any(|(dx, dy)| {
        [2i64, 3, 4, 6, 9].iter().any(|r| {
            let see = |r: i64| rgb[(y + dy * r).clamp(0, h as i64 - 1) as usize * w + (x + dx * r).clamp(0, w as i64 - 1) as usize];
            let (a, b) = (see(-r), see(*r));
            let (t, off) = along(a, b, c);
            (0.15..=0.85).contains(&t) && off < BLEND_OFF && apart(a, c).min(apart(b, c)) > 0.08
        })
    })
}

/// Spots too small or too soft to be shapes, of a colour the picture has elsewhere, labelled with it
/// (user report, 2026-12-13: the corner of an eye's white beyond the iris, a few pixels wide,
/// became skin). One beside a shape of its colour, or that is only the soft border between two
/// others, is left to [`grow`].
fn spots(labels: &mut [u16], lab: &[[f32; 3]], colours: &[[f32; 3]], w: usize, h: usize) {
    let rgb: Vec<[f32; 3]> = par_map(w * h, |k| lab_to_rgb(lab[k]));
    let near: Vec<u16> = par_map(w * h, |k| {
        if labels[k] != NONE {
            return NONE;
        }
        let (l, d) = colours.iter().map(|c| apart(*c, lab[k])).enumerate().fold((0, f32::MAX), |m, v| if v.1 < m.1 { v } else { m });
        if d < SPOT_NEAR && !between(lab, k as u32, colours[l], 12.0, w, h) && !blended(&rgb, k, w, h) { l as u16 } else { NONE }
    });
    let mut seen = vec![false; w * h];
    let (mut open, mut spot): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
    for start in 0..w * h {
        let l = near[start];
        if l == NONE || seen[start] {
            continue;
        }
        seen[start] = true;
        spot.clear();
        open.push(start);
        let (mut own, mut surest) = (false, f32::MAX);
        while let Some(k) = open.pop() {
            spot.push(k);
            surest = surest.min(apart(lab[k], colours[usize::from(l)]));
            for n in around(k % w, k / w, w, h) {
                own |= labels[n] == l;
                if near[n] == l && !seen[n] {
                    seen[n] = true;
                    open.push(n);
                }
            }
        }
        if !own && spot.len() >= SPOT && surest < SPOT_SURE {
            spot.iter().for_each(|k| labels[*k] = l);
        }
    }
}

/// How far from `a` (0) to `b` (1) `c` lies, and how far off that way.
fn along(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> (f32, f32) {
    let (u, v) = ([0, 1, 2].map(|k| b[k] - a[k]), [0, 1, 2].map(|k| c[k] - a[k]));
    let dot = |p: [f32; 3], q: [f32; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
    let t = (dot(u, v) / dot(u, u).max(1e-6)).clamp(0.0, 1.0);
    (t, apart(v, u.map(|x| x * t)))
}

/// Steps 1 and 2: each pixel's colour number, and the colours (Lab), largest first.
fn colours(lab: &[[f32; 3]], w: usize, h: usize, alike: f32) -> (Vec<u16>, Vec<[f32; 3]>) {
    let inside: Vec<bool> = par_map(h, |y| {
        (0..w)
            .map(|x| {
                let me = lab[y * w + x];
                around(x, y, w, h).all(|k| apart(me, lab[k]) < SMOOTH)
            })
            .collect::<Vec<_>>()
    })
    .concat();
    // Shapes: connected `inside` pixels.
    let mut shape_of = vec![u32::MAX; w * h];
    let mut shapes: Vec<Shape> = Vec::new();
    let mut open = Vec::new();
    for start in 0..w * h {
        if !inside[start] || shape_of[start] != u32::MAX {
            continue;
        }
        let id = shapes.len() as u32;
        let mut s = Shape::default();
        shape_of[start] = id;
        open.push(start);
        while let Some(k) = open.pop() {
            let mean = if s.area == 0 { lab[start] } else { s.lab() };
            s.area += 1;
            for (sum, v) in s.sum.iter_mut().zip(lab[k]) {
                *sum += f64::from(v);
            }
            for n in around(k % w, k / w, w, h) {
                if !inside[n] || apart(lab[n], mean) > DRIFT {
                    s.edge += usize::from(shape_of[n] != id);
                } else if shape_of[n] == u32::MAX {
                    shape_of[n] = id;
                    open.push(n);
                }
            }
        }
        shapes.push(s);
    }
    // A few pixels of each, evenly through it.
    let mut samples: Vec<Vec<u32>> = vec![Vec::new(); shapes.len()];
    let mut seen = vec![0usize; shapes.len()];
    for (k, s) in shape_of.iter().enumerate() {
        let i = *s as usize;
        if i < shapes.len() && shapes[i].area >= MIN_SHAPE {
            if seen[i].is_multiple_of(shapes[i].area.div_ceil(48)) {
                samples[i].push(k as u32);
            }
            seen[i] += 1;
        }
    }
    // Colours: founded by their largest shape.
    let mut order: Vec<usize> = (0..shapes.len()).filter(|i| shapes[*i].area >= MIN_SHAPE).collect();
    order.sort_by_key(|i| std::cmp::Reverse(shapes[*i].area));
    let mut found: Vec<([f32; 3], Shape)> = Vec::new();
    let mut colour_of = vec![NONE; shapes.len()];
    for i in order {
        let (s, c) = (shapes[i], shapes[i].lab());
        let near = found.iter().map(|f| apart(f.0, c)).enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
        let join = match near {
            Some((k, d)) if d < alike || found.len() >= MAX_FLATS => k,
            _ if s.thick() < THIN => continue,
            _ if (s.thick() < THIN_BLEND || s.area < SMALL) && crossing(lab, &samples[i], c, w, h) => continue,
            _ => {
                found.push((c, Shape::default()));
                found.len() - 1
            }
        };
        colour_of[i] = join as u16;
        let f = &mut found[join].1;
        f.area += s.area;
        for (a, b) in f.sum.iter_mut().zip(s.sum) {
            *a += b;
        }
    }
    let colours: Vec<[f32; 3]> = found.iter().map(|f| f.1.lab()).collect();
    // The rest (soft edges, specks, leftover lines): from the shapes outward, closest colour first.
    let mut labels: Vec<u16> = shape_of.iter().map(|s| colour_of.get(*s as usize).copied().unwrap_or(NONE)).collect();
    if !colours.is_empty() {
        spots(&mut labels, lab, &colours, w, h);
        grow(&mut labels, w, h, |k, c| apart(lab[k], colours[c as usize]).min(FAR_OFF) as u8);
    }
    (labels, colours)
}

/// Whether two colours are a lighter and a darker of one hue, as a fold or a shadow is drawn, rather
/// than two things (the user's picture, 2026-12-13: a magenta top beside red hair ΔE 16 away). In
/// OKLab, where a blue keeps its hue as it darkens; a step as large as 0.11 was two things (a boy's
/// hair against the man behind him).
fn shades(a: [f32; 3], b: [f32; 3]) -> bool {
    let (a, b) = (oklab(a), oklab(b));
    let chroma = |v: [f32; 3]| v[1].hypot(v[2]);
    let (d, dl, dc) = (apart(a, b), a[0] - b[0], chroma(a) - chroma(b));
    let hue = (d * d - dl * dl - dc * dc).max(0.0).sqrt();
    // White paper is no shade of pale skin.
    let grey = |v| chroma(v) < 0.02;
    grey(a) == grey(b) && d <= 0.11 && hue <= 0.18 * d
}

/// OKLab of a CIELAB colour.
fn oklab(c: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = lab_to_rgb(c).map(|v| if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
    let l = (0.412_221_5 * r + 0.536_332_5 * g + 0.051_446 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_397 * b).cbrt();
    let s = (0.088_302_5 * r + 0.281_718_8 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_3 * l + 0.793_617_8 * m - 0.004_072 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904 * l + 0.782_771_8 * m - 0.808_675_8 * s,
    ]
}

/// Touching colours shorter borders than this (pixel sides) stay apart.
const KIN_BORDER: usize = 40;

/// Step 2b (user's akebi page, 2026-12-09: a jacket's folds drawn in blues ΔE 18 apart, kept as
/// two flats): the model is asked for distinct colours, neighbours least of all, so touching
/// [`shades`] at most `kin` apart are one thing. Each joins the larger, if that one's colour
/// is near too; the colours stay largest first.
fn kin_joined(mut labels: Vec<u16>, colours: Vec<[f32; 3]>, w: usize, h: usize, kin: f32) -> (Vec<u16>, Vec<[f32; 3]>) {
    let n = colours.len();
    if n < 2 || kin <= 0.0 {
        return (labels, colours);
    }
    let mut area = vec![0usize; n];
    let mut border: std::collections::HashMap<(u16, u16), usize> = std::collections::HashMap::new();
    for y in 0..h {
        for x in 0..w {
            let k = y * w + x;
            let a = labels[k];
            if usize::from(a) >= n {
                continue;
            }
            area[usize::from(a)] += 1;
            for q in [(x + 1 < w).then_some(k + 1), (y + 1 < h).then_some(k + w)].into_iter().flatten() {
                let b = labels[q];
                if a != b && usize::from(b) < n {
                    *border.entry((a.min(b), a.max(b))).or_default() += 1;
                }
            }
        }
    }
    let mut pairs: Vec<(f32, u16, u16)> = border
        .into_iter()
        .filter(|(_, len)| *len >= KIN_BORDER)
        .map(|((a, b), _)| (apart(colours[usize::from(a)], colours[usize::from(b)]), a, b))
        .filter(|(d, a, b)| *d <= kin && shades(colours[usize::from(*a)], colours[usize::from(*b)]))
        .collect();
    if pairs.is_empty() {
        return (labels, colours);
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut root: Vec<u16> = (0..n as u16).collect();
    let top = |root: &[u16], mut a: u16| {
        while root[usize::from(a)] != a {
            a = root[usize::from(a)];
        }
        a
    };
    for (_, a, b) in pairs {
        let (ra, rb) = (top(&root, a), top(&root, b));
        if ra == rb {
            continue;
        }
        let (big, small) = if area[usize::from(ra)] >= area[usize::from(rb)] { (ra, rb) } else { (rb, ra) };
        // No chains of shades: the one kept must be near the one joining.
        let (keep, join) = (colours[usize::from(big)], colours[usize::from(small)]);
        if apart(keep, join) > kin || !shades(keep, join) {
            continue;
        }
        root[usize::from(small)] = big;
        area[usize::from(big)] += area[usize::from(small)];
    }
    let mut kept: Vec<u16> = (0..n as u16).filter(|a| root[usize::from(*a)] == *a).collect();
    kept.sort_by_key(|a| std::cmp::Reverse(area[usize::from(*a)]));
    let mut new_of = vec![NONE; n];
    for (i, a) in kept.iter().enumerate() {
        new_of[usize::from(*a)] = i as u16;
    }
    let to: Vec<u16> = (0..n as u16).map(|a| new_of[usize::from(top(&root, a))]).collect();
    labels.iter_mut().for_each(|l| {
        if let Some(t) = to.get(usize::from(*l)) {
            *l = *t;
        }
    });
    (labels, kept.iter().map(|a| colours[usize::from(*a)]).collect())
}

fn around(x: usize, y: usize, w: usize, h: usize) -> impl Iterator<Item = usize> {
    let k = y * w + x;
    [(x > 0).then(|| k - 1), (x + 1 < w).then_some(k + 1), (y > 0).then(|| k - w), (y + 1 < h).then_some(k + w)].into_iter().flatten()
}

/// Every unlabelled pixel joins a labelled neighbour, the lowest `cost(pixel, label)` (below 128)
/// first and the nearest first among equals (a watershed).
fn grow(labels: &mut [u16], w: usize, h: usize, cost: impl Fn(usize, u16) -> u8) {
    let mut queues: Vec<std::collections::VecDeque<(u32, u16)>> = vec![Default::default(); 128];
    let offer = |queues: &mut Vec<std::collections::VecDeque<(u32, u16)>>, labels: &[u16], k: usize, at: usize| {
        let l = labels[k];
        for n in around(k % w, k / w, w, h).filter(|n| labels[*n] == NONE) {
            queues[usize::from(cost(n, l).min(127)).max(at)].push_back((n as u32, l));
        }
    };
    for k in 0..labels.len() {
        if labels[k] != NONE {
            offer(&mut queues, labels, k, 0);
        }
    }
    let mut at = 0;
    while at < queues.len() {
        let Some((k, l)) = queues[at].pop_front() else {
            at += 1;
            continue;
        };
        let k = k as usize;
        if labels[k] == NONE {
            labels[k] = l;
            offer(&mut queues, labels, k, at);
        }
    }
}

/// How much of each pixel of the picture is its own colour, and which the rest is: its soft edges
/// read back as coverage, each between the clean colours on its two sides.
fn mixes(picture: &[f32], labels: &[u16], w: usize, h: usize) -> Vec<Mix> {
    const FAR: usize = 4;
    let at = |k: usize| [picture[3 * k], picture[3 * k + 1], picture[3 * k + 2]];
    let box_of = |x: usize, y: usize, r: usize| (x.saturating_sub(r)..=(x + r).min(w - 1), y.saturating_sub(r)..=(y + r).min(h - 1));
    par_map(h, |y| {
        (0..w)
            .map(|x| {
                let k = y * w + x;
                let me = labels[k];
                let (xs, ys) = box_of(x, y, 1);
                let mut others = [NONE; 8];
                let mut found = 0;
                for l in ys.flat_map(|j| xs.clone().map(move |i| j * w + i)).map(|n| labels[n]) {
                    if l != me && l != NONE && !others[..found].contains(&l) {
                        others[found] = l;
                        found += 1;
                    }
                }
                if found == 0 {
                    return Mix::WHOLE;
                }
                // A colour's clean value near here: from its pixels with only its own around them,
                // the rest counting only when it has none.
                let clean = |l: u16| {
                    let (mut sum, mut all) = ([0.0f32; 3], 0.0f32);
                    let (xs, ys) = box_of(x, y, FAR);
                    for (i, j) in ys.flat_map(|j| xs.clone().map(move |i| (i, j))) {
                        let n = j * w + i;
                        if labels[n] == l {
                            let g = if around(i, j, w, h).all(|n| labels[n] == l) { 1.0 } else { 0.02 };
                            sum.iter_mut().zip(at(n)).for_each(|(s, v)| *s += v * g);
                            all += g;
                        }
                    }
                    sum.map(|s| s / all.max(1e-6))
                };
                let own = clean(me);
                let mut best = (f32::MAX, Mix::WHOLE);
                for l in &others[..found] {
                    let (t, off) = along(own, clean(*l), at(k));
                    if off < best.0 {
                        best = (off, Mix { other: *l, share: ((1.0 - t) * 255.0).round() as u8 });
                    }
                }
                best.1
            })
            .collect::<Vec<_>>()
    })
    .concat()
}

/// The colour numbers on the page, each pixel's edge with them: the picture's coverage around its
/// place, moved by the `field`.
fn onto_page(labels: &[u16], mixes: &[Mix], (pw, ph): (usize, usize), fit: Fit, (w, h): (usize, usize), field: Option<&Field>) -> (Vec<u16>, Vec<Mix>) {
    // Half a page pixel, at least enough to even out the picture's own steps.
    let sigma = (0.5 * fit.scale).max(0.6);
    let r = (sigma * 2.5).ceil() as i64;
    // The picture's edges are a few of its pixels soft: steeper, to about one of the page's.
    let steep = 2.0 * fit.scale.recip().max(0.8);
    let one = |x: usize, y: usize| {
        let [dx, dy] = field.map_or([0.0; 2], |f| f.at(x, y));
        let (fx, fy) = ((x as f64 - f64::from(dx)) * fit.scale + fit.dx, (y as f64 - f64::from(dy)) * fit.scale + fit.dy);
        let (cx, cy) = (fx.round() as i64, fy.round() as i64);
        let at = |i: i64, j: i64| (cy + j).clamp(0, ph as i64 - 1) as usize * pw + (cx + i).clamp(0, pw as i64 - 1) as usize;
        let cells = || (-r..=r).flat_map(|j| (-r..=r).map(move |i| (i, j)));
        let first = labels[at(0, 0)];
        if cells().all(|(i, j)| labels[at(i, j)] == first && mixes[at(i, j)].share == u8::MAX) {
            return (first, Mix::WHOLE);
        }
        let mut seen = [(NONE, 0.0f64); 12];
        let mut add = |l: u16, v: f64| {
            if let Some(s) = seen.iter_mut().find(|s| s.0 == l || s.0 == NONE) {
                *s = (l, s.1 + v);
            }
        };
        for (i, j) in cells() {
            let k = at(i, j);
            let weight = (-(((cx + i) as f64 - fx).powi(2) + ((cy + j) as f64 - fy).powi(2)) / (2.0 * sigma * sigma)).exp();
            let share = f64::from(mixes[k].share) / 255.0;
            add(labels[k], weight * share);
            if share < 1.0 {
                add(mixes[k].other, weight * (1.0 - share));
            }
        }
        seen.sort_by(|a, b| b.1.total_cmp(&a.1));
        let [(l, a), (other, b), ..] = seen;
        if other == NONE || b <= 0.0 {
            return (l, Mix::WHOLE);
        }
        let share = ((a / (a + b) - 0.5) * steep + 0.5).clamp(0.5, 1.0);
        (l, Mix { other, share: (share * 255.0).round() as u8 })
    };
    par_map(h, |y| (0..w).map(|x| one(x, y)).collect::<Vec<_>>()).concat().into_iter().unzip()
}

/// A smooth movement of the page, kept for squares of `cell` pixels.
struct Field {
    cell: usize,
    cw: usize,
    ch: usize,
    by: Vec<[f32; 2]>,
}

impl Field {
    /// How far the page pixel moves (right, down).
    fn at(&self, x: usize, y: usize) -> [f32; 2] {
        let place = |v: usize, n: usize| {
            let f = ((v as f32 + 0.5) / self.cell as f32 - 0.5).clamp(0.0, (n - 1) as f32);
            let a = f as usize;
            (a, (a + 1).min(n - 1), f - a as f32)
        };
        let ((x0, x1, u), (y0, y1, v)) = (place(x, self.cw), place(y, self.ch));
        let p = |x: usize, y: usize| self.by[y * self.cw + x];
        [0, 1].map(|c| (p(x0, y0)[c] * (1.0 - u) + p(x1, y0)[c] * u) * (1.0 - v) + (p(x0, y1)[c] * (1.0 - u) + p(x1, y1)[c] * u) * v)
    }
}

/// How far each border (`labels`) should move, at most `reach` pixels, to lie under the line beside
/// it. Every border pixel looks for the darkest place straight across the border; the moves are then
/// evened out along it, the surest counting most, so sketchy lines and hatching don't pull the
/// border back and forth.
fn drift(labels: &[u16], ink: &[u8], w: usize, h: usize, reach: f32) -> Field {
    // Ink lost for each pixel of moving, and half the width that should be dark.
    const COST: f32 = 0.03;
    const HALF: i32 = 3;
    // Places are counted in half pixels across the border.
    let m = (2.0 * reach) as i32;
    let dark = |x: f32, y: f32| {
        let (x, y) = (x.clamp(0.0, (w - 1) as f32), y.clamp(0.0, (h - 1) as f32));
        let (a, b) = (x as usize, y as usize);
        let (a1, b1, u, v) = ((a + 1).min(w - 1), (b + 1).min(h - 1), x - a as f32, y - b as f32);
        let p = |a: usize, b: usize| f32::from(ink[b * w + a]);
        ((p(a, b) * (1.0 - u) + p(a1, b) * u) * (1.0 - v) + (p(a, b1) * (1.0 - u) + p(a1, b1) * u) * v) / 255.0
    };
    let find = |x: usize, y: usize| {
        let me = labels[y * w + x];
        if around(x, y, w, h).all(|n| labels[n] == me) {
            return None;
        }
        // Straight out of the flat.
        let (mut nx, mut ny) = (0.0f32, 0.0f32);
        for j in y.saturating_sub(4)..=(y + 4).min(h - 1) {
            for i in x.saturating_sub(4)..=(x + 4).min(w - 1) {
                let (dx, dy) = (i as f32 - x as f32, j as f32 - y as f32);
                if dx * dx + dy * dy <= 18.0 && labels[j * w + i] != me {
                    nx += dx;
                    ny += dy;
                }
            }
        }
        let n = nx.hypot(ny);
        if n < 4.0 {
            return None;
        }
        let (nx, ny) = (nx / n, ny / n);
        // The border is half a pixel out; the ink is evened along it.
        let (bx, by) = (x as f32 + 0.5 * nx, y as f32 + 0.5 * ny);
        let across: Vec<f32> = (-m - HALF..=m + HALF)
            .map(|s| {
                let s = s as f32 / 2.0;
                [-4.0f32, -2.0, 0.0, 2.0, 4.0].iter().map(|t| dark(bx + nx * s - ny * t, by + ny * s + nx * t)).sum::<f32>() / 5.0
            })
            .collect();
        let (mut best, mut to, mut sure) = (f32::MIN, 0.0f32, 0.0f32);
        for (s, part) in (-m..=m).zip(across.windows(2 * HALF as usize + 1)) {
            let (off, v) = (s as f32 / 2.0, part.iter().sum::<f32>() / part.len() as f32);
            if v - COST * off.abs() > best {
                (best, to, sure) = (v - COST * off.abs(), off, v);
            }
        }
        // A border with no line near it keeps its place, with a little weight.
        let weight = sure * sure + 0.02;
        Some([nx * to * weight, ny * to * weight, weight])
    };
    let cell = (reach / 3.0).round().max(1.0) as usize;
    let (cw, ch) = (w.div_ceil(cell), h.div_ceil(cell));
    let mut sums: Vec<[f32; 3]> = par_map(ch, |cy| {
        let mut row = vec![[0.0f32; 3]; cw];
        for y in cy * cell..((cy + 1) * cell).min(h) {
            for x in 0..w {
                if let Some(v) = find(x, y) {
                    row[x / cell].iter_mut().zip(v).for_each(|(s, v)| *s += v);
                }
            }
        }
        row
    })
    .concat();
    blur(&mut sums, cw, ch, (1.4 * reach).max(5.0) / cell as f32);
    Field { cell, cw, ch, by: sums.into_iter().map(|[x, y, t]| if t > 1e-5 { [x / t, y / t] } else { [0.0; 2] }).collect() }
}

/// A Gaussian blur, each way.
fn blur(v: &mut Vec<[f32; 3]>, w: usize, h: usize, sigma: f32) {
    let r = (sigma * 2.5).ceil() as usize;
    let g: Vec<f32> = (0..=r).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let add = |o: &mut [f32; 3], p: [f32; 3], g: f32| o.iter_mut().zip(p).for_each(|(o, p)| *o += p * g);
    for along_x in [true, false] {
        *v = par_map(h, |y| {
            let mut out = vec![[0.0f32; 3]; w];
            for (x, o) in out.iter_mut().enumerate() {
                let (at, n) = if along_x { (x, w) } else { (y, h) };
                for i in at.saturating_sub(r)..=(at + r).min(n - 1) {
                    add(o, if along_x { v[y * w + i] } else { v[i * w + x] }, g[i.abs_diff(at)]);
                }
            }
            out
        })
        .concat();
    }
}

/// The lowest label within `r` pixels (a square) of each pixel.
fn lowest_near(labels: &[u16], w: usize, h: usize, r: usize) -> Vec<u16> {
    let rows: Vec<u16> = par_map(w * h, |k| {
        let (x, y) = (k % w, k / w);
        labels[y * w + x.saturating_sub(r)..=y * w + (x + r).min(w - 1)].iter().copied().min().unwrap_or(NONE)
    });
    par_map(w * h, |k| {
        let (x, y) = (k % w, k / w);
        (y.saturating_sub(r)..=(y + r).min(h - 1)).map(|yy| rows[yy * w + x]).min().unwrap_or(NONE)
    })
}

/// Step 4.
fn masks(
    mut labels: Vec<u16>,
    mut mixes: Vec<Mix>,
    colours: &[[f32; 3]],
    w: usize,
    h: usize,
    reach: Option<usize>,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<Flat>> {
    // Renumber bottom first, touching flats together (`stacking`); a flat left with next to
    // nothing is dropped.
    let mut area = vec![0usize; colours.len()];
    labels.iter().for_each(|l| area[usize::from(*l)] += 1);
    let order = stacking(&labels, &area, w, h);
    let mut rank = vec![NONE; colours.len()];
    order.iter().enumerate().for_each(|(r, i)| rank[*i] = r as u16);
    labels.iter_mut().for_each(|l| *l = rank[usize::from(*l)]);
    for m in &mut mixes {
        // The other one may be nowhere the main one.
        *m = match rank.get(usize::from(m.other)) {
            Some(r) if *r != NONE => Mix { other: *r, ..*m },
            _ => Mix::WHOLE,
        };
    }
    let built = stacked(&labels, &mixes, order.len(), w, h, reach, stop)?;
    Some(built.into_iter().zip(order).map(|((rect, mask), i)| Flat { rgb: lab_to_rgb(colours[i]), rect, mask }).collect())
}

/// The masks of a stack of `n` flats, bottom first, from which one is seen at each pixel
/// (`labels`: 0 the bottom one; `n` or more none) and what else shows there at an edge (`mixes`).
/// Each covers its own pixels and reaches under
/// those of the flats above it, stopping [`SHRINK`] short of any lower one, so erasing a flat shows
/// the one beneath; at most `reach` pixels from its own (user request, 2026-12-10: the background
/// shouldn't lie under the whole page), `None` everywhere. Each: its place (left, top, width, height; all 0 for one with no pixels) and
/// coverage row by row. `None` when `stop` says so.
#[allow(clippy::type_complexity)]
pub fn stacked(labels: &[u16], mixes: &[Mix], n: usize, w: usize, h: usize, reach: Option<usize>, stop: &dyn Fn() -> bool) -> Option<Vec<([usize; 4], Vec<u8>)>> {
    if labels.len() != w * h || mixes.len() != w * h {
        return Some(vec![([0; 4], Vec::new()); n]);
    }
    let mut bounds = vec![[usize::MAX, usize::MAX, 0, 0]; n];
    for (y, row) in labels.chunks_exact(w.max(1)).enumerate() {
        for (x, l) in row.iter().enumerate() {
            if let Some(b) = bounds.get_mut(usize::from(*l)) {
                *b = [b[0].min(x), b[1].min(y), b[2].max(x + 1), b[3].max(y + 1)];
            }
        }
    }
    let own = bounds.clone();
    let touch = touching(labels, n, w, h, TOUCH);
    // A flat reaches under those above it that touch it: its bounds take in theirs, or as far as
    // it reaches.
    for r in 0..n {
        for l in r + 1..n {
            let (a, b) = (bounds[r], own[l]);
            if touch[r * n + l] && b[0] != usize::MAX {
                bounds[r] = [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
            }
        }
    }
    if let Some(d) = reach {
        for (b, o) in bounds.iter_mut().zip(&own) {
            if o[0] != usize::MAX {
                *b = [b[0].max(o[0].saturating_sub(d)), b[1].max(o[1].saturating_sub(d)), b[2].min(o[2] + d), b[3].min(o[3] + d)];
            }
        }
    }
    // The lowest flat within SHRINK of each pixel: flat r reaches under a pixel of a flat above
    // it when nothing lower than r is that close.
    let lowest = lowest_near(labels, w, h, SHRINK);
    let top = u16::try_from(n).unwrap_or(NONE);
    let build = |r: usize| -> ([usize; 4], Vec<u8>) {
        let b = bounds[r];
        if own[r][0] == usize::MAX {
            return ([0; 4], Vec::new());
        }
        let margin = 3;
        let (x0, y0) = (b[0].saturating_sub(margin), b[1].saturating_sub(margin));
        let (bw, bh) = ((b[2] + margin).min(w) - x0, (b[3] + margin).min(h) - y0);
        let r16 = r as u16;
        let near = reach.map(|d| near_own(labels, r16, w, [x0, y0, bw, bh], d));
        let touches = &touch[r * n..(r + 1) * n];
        let v_of = |k: usize| {
            let at = (y0 + k / bw) * w + x0 + k % bw;
            let close = near.as_ref().is_none_or(|n| n[k]);
            let covers = |l: u16| {
                let above = l > r16 && l < top && touches.get(usize::from(l)).copied().unwrap_or(false);
                l == r16 || (above && lowest[at] >= r16 && close)
            };
            let Mix { other, share } = mixes[at];
            // Under a soft edge between two flats the lower one is whole, however thin it is there:
            // what lies below both doesn't show through (a grey line round an iris).
            if share < u8::MAX && r16 == labels[at].min(other) && labels[at].max(other) < top {
                return u8::MAX;
            }
            match (covers(labels[at]), share == u8::MAX || covers(other)) {
                (true, true) => u8::MAX,
                (true, false) => share,
                (false, true) if share < u8::MAX => u8::MAX - share,
                _ => 0,
            }
        };
        ([x0, y0, bw, bh], par_map(bw * bh, v_of))
    };
    // A few flats at once (2026-12-18: their distances to their own pixels are worked out one
    // pixel after another), looking at `stop` between them.
    const AT_ONCE: usize = 4;
    let mut out = Vec::with_capacity(n);
    for first in (0..n).step_by(AT_ONCE) {
        if stop() {
            return None;
        }
        out.extend(par_map((n - first).min(AT_ONCE), |i| build(first + i)));
    }
    Some(out)
}

/// The order of the flats with any `area`, bottom first (user request, 2026-12-11: the eye's
/// white lay near the top and the skin round it far below). Each flat sits just above the larger
/// one it shares the most border with, its own such flats above it before the next: skin, the eye
/// white, the iris, the pupil, then whatever else lies on the skin. Larger first among flats on
/// the same one, and among those touching no larger one, so the largest stays at the bottom.
fn stacking(labels: &[u16], area: &[usize], w: usize, h: usize) -> Vec<usize> {
    let n = area.len();
    let contact = contacts(labels, n, w, h, TOUCH);
    let live: Vec<usize> = (0..n).filter(|i| area[*i] > 0).collect();
    // Larger, or as large and numbered lower.
    let above = |j: usize, i: usize| (area[j], std::cmp::Reverse(j)) > (area[i], std::cmp::Reverse(i));
    let mut on: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut roots = Vec::new();
    for &i in &live {
        let parent = live.iter().copied().filter(|&j| above(j, i) && contact[i * n + j] > 0).max_by_key(|&j| (contact[i * n + j], area[j], std::cmp::Reverse(j)));
        match parent {
            Some(j) => on[j].push(i),
            None => roots.push(i),
        }
    }
    let by_size = |v: &mut Vec<usize>| v.sort_by_key(|&i| (std::cmp::Reverse(area[i]), i));
    by_size(&mut roots);
    on.iter_mut().for_each(by_size);
    let mut order = Vec::with_capacity(live.len());
    let mut todo: Vec<usize> = roots.into_iter().rev().collect();
    while let Some(i) = todo.pop() {
        order.push(i);
        todo.extend(on[i].iter().rev());
    }
    order
}

/// Which of the `n` flats (`labels`) lie at most `gap` pixels apart, row-major `n` × `n` and
/// symmetric.
fn touching(labels: &[u16], n: usize, w: usize, h: usize, gap: usize) -> Vec<bool> {
    contacts(labels, n, w, h, gap).into_iter().map(|c| c > 0).collect()
}

/// How much of each pair of the `n` flats (`labels`) lies at most `gap` pixels apart (a measure of
/// their shared border), row-major `n` × `n` and symmetric: right, down and both diagonals down
/// from each pixel, so each pair is counted from one side.
fn contacts(labels: &[u16], n: usize, w: usize, h: usize, gap: usize) -> Vec<u32> {
    use rayon::prelude::*;
    let none = || vec![0u32; n * n];
    if labels.len() != w * h || n == 0 {
        return none();
    }
    (0..h)
        .into_par_iter()
        .fold(none, |mut t, y| {
            for x in 0..w {
                let a = usize::from(labels[y * w + x]);
                if a >= n {
                    continue;
                }
                for d in 1..=gap {
                    let mut see = |xx: usize, yy: usize| {
                        let b = usize::from(labels[yy * w + xx]);
                        if b < n && b != a {
                            t[a * n + b] = t[a * n + b].saturating_add(1);
                            t[b * n + a] = t[b * n + a].saturating_add(1);
                        }
                    };
                    if x + d < w {
                        see(x + d, y);
                    }
                    if y + d < h {
                        see(x, y + d);
                        if x + d < w {
                            see(x + d, y + d);
                        }
                        if x >= d {
                            see(x - d, y + d);
                        }
                    }
                }
            }
            t
        })
        .reduce(none, |mut a, b| {
            a.iter_mut().zip(b).for_each(|(a, b)| *a = a.saturating_add(b));
            a
        })
}

/// Which pixels of the box (left, top, width, height) lie at most `d` pixels from one labelled
/// `r` (a 3-4 chamfer distance).
fn near_own(labels: &[u16], r: u16, w: usize, [x0, y0, bw, bh]: [usize; 4], d: usize) -> Vec<bool> {
    let far = u32::MAX / 2;
    let mut dist: Vec<u32> = Vec::with_capacity(bw * bh);
    for y in y0..y0 + bh {
        dist.extend(labels[y * w + x0..y * w + x0 + bw].iter().map(|l| if *l == r { 0 } else { far }));
    }
    // Row by row, without a division per pixel (2026-12-18: this was most of a merge's flats).
    for y in 0..bh {
        let (above, row) = dist.split_at_mut(y * bw);
        let above = above.get(above.len().saturating_sub(bw)..).unwrap_or(&[]);
        for x in 0..bw {
            let mut best = row[x];
            if x > 0 {
                best = best.min(row[x - 1] + 3);
            }
            if let Some(a) = above.get(x) {
                best = best.min(a + 3);
                if x > 0 {
                    best = best.min(above[x - 1] + 4);
                }
                if let Some(a) = above.get(x + 1) {
                    best = best.min(a + 4);
                }
            }
            row[x] = best;
        }
    }
    for y in (0..bh).rev() {
        let (row, below) = dist.split_at_mut((y + 1) * bw);
        let row = &mut row[y * bw..];
        let below = below.get(..bw).unwrap_or(&[]);
        for x in (0..bw).rev() {
            let mut best = row[x];
            if x + 1 < bw {
                best = best.min(row[x + 1] + 3);
            }
            if let Some(b) = below.get(x) {
                best = best.min(b + 3);
                if let Some(b) = below.get(x + 1) {
                    best = best.min(b + 4);
                }
                if x > 0 {
                    best = best.min(below[x - 1] + 4);
                }
            }
            row[x] = best;
        }
    }
    let limit = u32::try_from(d).unwrap_or(u32::MAX / 8).saturating_mul(3);
    dist.into_iter().map(|v| v <= limit).collect()
}

/// Gives every flat a colour at least `apart` (ΔE) from every other's (user request,
/// 2026-12-11: with Distinct colours each should be unique, so a mistake shows). The largest first,
/// a flat keeps its colour unless a larger one's is too close; then it takes the colour nearest
/// its own that is `apart` from all kept so far, or failing that the one farthest from
/// them. Colours come from an even spread over sRGB, neither too dark (it would hide the line art)
/// nor too light (the paper).
pub fn unique_colours(flats: &mut [Flat], apart: f32) {
    let d = |a: [f32; 3], b: [f32; 3]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
    let steps = 16;
    let candidates: Vec<([f32; 3], [f32; 3])> = (0..steps * steps * steps)
        .map(|k| [k % steps, k / steps % steps, k / (steps * steps)].map(|v| v as f32 / (steps - 1) as f32))
        .map(|c| (c, rgb_to_lab(c)))
        .filter(|(_, lab)| (30.0..=92.0).contains(&lab[0]))
        .collect();
    let mut kept: Vec<[f32; 3]> = Vec::with_capacity(flats.len());
    let size = |f: &Flat| f.mask.iter().map(|v| u64::from(*v)).sum::<u64>();
    let mut order: Vec<(u64, usize)> = flats.iter().map(size).zip(0..).collect();
    order.sort_by_key(|(size, i)| (std::cmp::Reverse(*size), *i));
    for (_, i) in order {
        let f = &mut flats[i];
        let own = rgb_to_lab(f.rgb);
        let nearest = |lab: [f32; 3], kept: &[[f32; 3]]| kept.iter().map(|k| d(lab, *k)).fold(f32::INFINITY, f32::min);
        if nearest(own, &kept) < apart {
            let free = candidates.iter().filter(|(_, lab)| nearest(*lab, &kept) >= apart).min_by(|a, b| d(a.1, own).total_cmp(&d(b.1, own)));
            let pick = free.or_else(|| candidates.iter().max_by(|a, b| nearest(a.1, &kept).total_cmp(&nearest(b.1, &kept))));
            if let Some((rgb, _)) = pick {
                f.rgb = *rgb;
            }
        }
        kept.push(rgb_to_lab(f.rgb));
    }
}

/// The inverse of [`rgb_to_lab`], within sRGB.
fn lab_to_rgb(c: [f32; 3]) -> [f32; 3] {
    let fy = (c[0] + 16.0) / 116.0;
    let f = |t: f32| if t > 0.206_893 { t * t * t } else { (t - 16.0 / 116.0) / 7.787 };
    let (x, y, z) = (f(fy + c[1] / 500.0) * 0.950_47, f(fy), f(fy - c[2] / 200.0) * 1.088_83);
    [3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z, -0.969_266 * x + 1.876_010_8 * y + 0.041_556 * z, 0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z].map(
        |v| {
            let v = v.clamp(0.0, 1.0);
            if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 120;
    const H: usize = 90;
    const ONE: Fit = Fit { scale: 1.0, dx: 0.0, dy: 0.0 };

    fn picture(colour: impl Fn(usize, usize) -> [f32; 3]) -> Vec<f32> {
        (0..W * H).flat_map(|k| colour(k % W, k / W)).collect()
    }

    fn run(p: &[f32], ink: &[u8]) -> Vec<Flat> {
        separate(p, (W, H), ONE, ink, (W, H), 8.0, 0.0, None, &|| false).unwrap()
    }

    fn at(f: &Flat, x: usize, y: usize) -> u8 {
        let [x0, y0, w, h] = f.rect;
        if x < x0 || y < y0 || x >= x0 + w || y >= y0 + h { 0 } else { f.mask[(y - y0) * w + x - x0] }
    }

    #[test]
    fn touching_shades_join_and_a_far_twin_stays() {
        // A jacket in #0225ff and #1c44fe (ΔE 18) on yellow; a patch ΔE 19 from the second blue,
        // not touching it.
        let (b1, b2, b3) = ([0.008, 0.145, 1.0], [0.11, 0.267, 0.996], [0.0, 0.3, 0.9]);
        // The yellow is the largest, so the bottom one, under everything.
        let p = picture(|x, y| if x < 40 && y < 50 { b1 } else if x < 40 { b2 } else if x > 100 && y > 70 { b3 } else { [1.0, 0.9, 0.1] });
        let none = vec![0; W * H];
        assert_eq!(run(&p, &none).len(), 4, "the yellow, three blues");
        let f = separate(&p, (W, H), ONE, &none, (W, H), 8.0, 20.0, None, &|| false).unwrap();
        assert_eq!(f.len(), 3, "the yellow, the jacket, the patch");
        let jacket = f.iter().find(|f| f.rgb[2] > 0.9 && f.rgb[1] < 0.2).expect("the jacket, in the larger blue");
        assert_eq!((at(jacket, 10, 80), at(jacket, 70, 45)), (255, 0));
        assert!(f.iter().any(|f| (f.rgb[2] - b3[2]).abs() < 0.02 && at(f, 110, 85) == 255), "the patch is its own");
        // Far apart colours stay apart even when touching.
        let p = picture(|x, _| if x < 60 { b1 } else { [1.0, 0.9, 0.1] });
        assert_eq!(separate(&p, (W, H), ONE, &none, (W, H), 8.0, 20.0, None, &|| false).unwrap().len(), 2);
    }

    #[test]
    fn a_flat_reaches_under_others_only_as_far_as_asked() {
        // Green on the left, purple (smaller, above it) on the right.
        let p = picture(|x, _| if x < 70 { [0.1, 0.7, 0.3] } else { [0.6, 0.1, 0.8] });
        let none = vec![0; W * H];
        let green = |reach| separate(&p, (W, H), ONE, &none, (W, H), 8.0, 0.0, reach, &|| false).unwrap().remove(0);
        let all = green(None);
        assert_eq!((at(&all, 74, 10), at(&all, 110, 10)), (255, 255));
        let near = green(Some(10));
        assert_eq!((at(&near, 74, 10), at(&near, 110, 10), at(&near, 10, 10)), (255, 0, 255));
        assert!(near.rect[2] < 90, "the mask is no larger than it reaches: {:?}", near.rect);
        let own = green(Some(0));
        assert_eq!((at(&own, 60, 10), at(&own, 80, 10)), (255, 0));
    }

    #[test]
    fn colours_meet_inside_the_line_between_them() {
        // The picture's border is at 63, the drawn line at 58..61.
        let p = picture(|x, _| if x < 63 { [1.0, 0.2, 0.1] } else { [0.1, 0.4, 1.0] });
        let ink: Vec<u8> = (0..W * H).map(|k| if (58..61).contains(&(k % W)) { 255 } else { 0 }).collect();
        let f = run(&p, &ink);
        assert_eq!(f.len(), 2);
        let (red, blue) = if f[0].rgb[0] > 0.5 { (&f[0], &f[1]) } else { (&f[1], &f[0]) };
        assert_eq!((at(red, 56, 40), at(red, 40, 40), at(blue, 62, 40), at(blue, 80, 40)), (255, 255, 255, 255));
        assert_eq!(at(blue, 56, 40), 0);
        assert!((red.rgb[0] - 1.0).abs() < 0.02 && (red.rgb[1] - 0.2).abs() < 0.02, "{:?}", red.rgb);
        // Without the line they meet where the picture has them.
        let f = run(&p, &vec![0; W * H]);
        let blue = f.iter().find(|f| f.rgb[2] > 0.5).unwrap();
        assert!(at(blue, 60, 40) == 0 && at(blue, 65, 40) == 255);
    }

    /// User's picture, 2026-12-13: sketchy lines and hatching made the borders ragged.
    #[test]
    fn a_sketchy_line_leaves_the_border_smooth() {
        // A slanted border, two pixels off a line whose width jumps about, with hatching beside it.
        let edge = |y: usize| 50.0 + y as f32 * 0.2;
        let p = picture(|x, y| {
            let t = (x as f32 - edge(y) + 0.5).clamp(0.0, 1.0);
            [1.0 - 0.9 * t, 0.2 + 0.2 * t, 0.1 + 0.9 * t]
        });
        let ink: Vec<u8> = (0..W * H)
            .map(|k| {
                let (x, y) = (k % W, k / W);
                let d = x as f32 - edge(y) - 2.0;
                let wide = [1.0, 2.5, 0.8, 3.0, 1.5][(y * 7 + y / 3) % 5];
                if d.abs() < wide || (d > 0.0 && d < 12.0 && (x + y) % 6 == 0) { 255 } else { 0 }
            })
            .collect();
        let f = run(&p, &ink);
        let blue = f.iter().find(|f| f.rgb[2] > 0.5).unwrap();
        // Where it starts in each row: near the line, and even from row to row.
        let start: Vec<f32> = (10..H - 10).map(|y| W as f32 - (0..W).map(|x| f32::from(at(blue, x, y)) / 255.0).sum::<f32>()).collect();
        for (i, s) in start.iter().enumerate() {
            let off = s - edge(i + 10);
            assert!((0.3..=4.0).contains(&off), "row {}: {off} from the picture's border", i + 10);
        }
        let jump = start.windows(3).map(|v| (v[0] - 2.0 * v[1] + v[2]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.35, "a jump of {jump}");
    }

    /// User's picture, 2026-12-13: a magenta top became red hair, though only its shade of a fold
    /// should; and small parts with one colour round them stay.
    #[test]
    fn two_close_hues_stay_apart_and_small_parts_stay() {
        let (hair, top, dark) = ([0.996, 0.106, 0.392], [0.902, 0.0, 0.435], [0.85, 0.09, 0.335]);
        let soft = |x: usize, a: [f32; 3], b: [f32; 3]| {
            let t = ((x as f32 - 57.0) / 6.0).clamp(0.0, 1.0);
            [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t)
        };
        let go = |p: &[f32]| separate(p, (W, H), ONE, &vec![0; W * H], (W, H), 8.0, 20.0, None, &|| false).unwrap();
        assert_eq!(go(&picture(|x, _| soft(x, hair, top))).len(), 2, "the top and the hair");
        assert_eq!(go(&picture(|x, _| soft(x, hair, dark))).len(), 1, "a fold of the hair");
        // Pale skin on paper, with a pupil in an eye and a thin cigarette.
        let p = picture(|x, y| match (x, y) {
            (70..77, 29..36) => [0.0, 0.45, 0.4],
            (62..84, 26..39) => [1.0; 3],
            (60..90, 60..65) => [1.0, 0.2, 0.7],
            (50.., _) => [0.996, 0.882, 0.78],
            _ => [1.0; 3],
        });
        let f = go(&p);
        assert_eq!(f.len(), 4, "{:?}", f.iter().map(|f| f.rgb).collect::<Vec<_>>());
    }

    /// User report, 2026-12-13: the corner of the eye's white between the iris and the hair, a few
    /// pixels wide, became skin, and the hair showed as a grey line round the iris.
    #[test]
    fn the_small_corner_of_an_eye_stays_white() {
        let (skin, hair, white, iris) = ([1.0, 0.62, 0.48], [0.996, 0.106, 0.392], [0.56, 1.0, 0.81], [0.99, 0.835, 0.01]);
        let sharp = picture(|x, y| match (x, y) {
            (90.., _) => hair,
            (60..84, 30..56) => iris,
            (30..60, 30..56) | (84..90, 44..56) => white,
            // The lash under the iris.
            (62..82, 56..60) => hair,
            _ => skin,
        });
        // As soft as the model's edges.
        let p = (0..2).fold(sharp, |p, _| {
            (0..W * H * 3)
                .map(|i| {
                    let (x, y, c) = (i / 3 % W, i / 3 / W, i % 3);
                    let near = (0..9).map(|k| ((x + k % 3).clamp(1, W) - 1, (y + k / 3).clamp(1, H) - 1));
                    near.map(|(x, y)| p[3 * (y * W + x) + c]).sum::<f32>() / 9.0
                })
                .collect()
        });
        let f = separate(&p, (W, H), ONE, &vec![0; W * H], (W, H), 8.0, 20.0, None, &|| false).unwrap();
        let seen = |x: usize, y: usize| {
            f.iter().fold([1.0f32; 3], |c, f| {
                let v = f32::from(at(f, x, y)) / 255.0;
                [0, 1, 2].map(|k| c[k] + (f.rgb[k] - c[k]) * v)
            })
        };
        let like = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.06);
        assert_eq!(f.len(), 4);
        assert!(like(seen(87, 50), white), "the corner: {:?}", seen(87, 50));
        assert!(like(seen(72, 58), hair), "the lash: {:?}", seen(72, 58));
        // Iris, one soft pixel, white: none of the hair below them.
        let labels: Vec<u16> = (0..W * H).map(|k| [0u16, 1, 2][usize::from(k % W > 50) + usize::from(k % W > 52)]).collect();
        let mixes: Vec<Mix> = (0..W * H).map(|k| if k % W == 53 { Mix { other: 1, share: 150 } } else { Mix::WHOLE }).collect();
        let built = stacked(&labels, &mixes, 3, W, H, None, &|| false).unwrap();
        let ([x0, y0, w, _], white) = &built[1];
        assert_eq!(white[(40 - y0) * w + 53 - x0], 255, "the white is whole under the iris's soft edge");
    }

    #[test]
    fn nothing_shows_through_the_seams() {
        let p = picture(|x, y| if (x as i32 - 60).pow(2) + (y as i32 - 45).pow(2) < 900 { [0.9, 0.8, 0.1] } else if x + y < 100 { [0.1, 0.7, 0.3] } else { [0.6, 0.1, 0.8] });
        let f = run(&p, &vec![0; W * H]);
        assert_eq!(f.len(), 3);
        for k in 0..W * H {
            let open: f32 = f.iter().map(|f| 1.0 - f32::from(at(f, k % W, k / W)) / 255.0).product();
            assert!(open < 0.13, "{open} of the paper shows at {}, {}", k % W, k / W);
        }
    }

    #[test]
    fn a_flat_reaches_under_those_above_it_but_not_past_their_edge() {
        // Green on the left, purple on the right, a yellow disc across the border between them.
        let disc = |x: usize, y: usize| (x as i32 - 70).pow(2) + (y as i32 - 45).pow(2) < 225;
        let p = picture(|x, y| if disc(x, y) { [0.95, 0.85, 0.1] } else if x < 70 { [0.1, 0.7, 0.3] } else { [0.6, 0.1, 0.8] });
        let f = run(&p, &vec![0; W * H]);
        assert_eq!(f.len(), 3);
        let (green, purple) = (f.iter().find(|f| f.rgb[1] > 0.5 && f.rgb[0] < 0.5).unwrap(), f.iter().find(|f| f.rgb[2] > 0.5).unwrap());
        // The lowest (green, the largest) is under everything.
        assert_eq!((at(green, 100, 45), at(green, 75, 45), at(green, 10, 10)), (255, 255, 255));
        // Purple is under the disc, even on the green side, but stops short of the disc's edge
        // where green is beneath, and never takes green's own place.
        assert_eq!((at(purple, 75, 45), at(purple, 62, 45)), (255, 255));
        assert_eq!((at(purple, 56, 45), at(purple, 50, 45), at(purple, 40, 70)), (0, 0, 0));
    }

    /// User request, 2026-12-11: a flat reaches only under those above it that touch it; the skin
    /// round an eye reaches under the eye's white but not under the pupil inside it.
    #[test]
    fn a_flat_reaches_only_under_flats_that_touch_it() {
        // Skin (labels 0) round an eye white (1, x 30..90) with a pupil (2, x 50..70) inside it.
        let labels: Vec<u16> = (0..W * H)
            .map(|k| match (k % W, k / W) {
                (50..70, 35..55) => 2,
                (30..90, 25..65) => 1,
                _ => 0,
            })
            .collect();
        let built = stacked(&labels, &[Mix::WHOLE; W * H], 3, W, H, Some(60), &|| false).unwrap();
        let cover = |f: usize, x: usize, y: usize| {
            let ([x0, y0, bw, bh], m) = &built[f];
            if (*x0..x0 + bw).contains(&x) && (*y0..y0 + bh).contains(&y) { m[(y - y0) * bw + x - x0] } else { 0 }
        };
        assert_eq!(cover(0, 40, 45), 255, "the skin lies under the white it touches");
        assert_eq!(cover(0, 60, 45), 0, "but not under the pupil, which doesn't touch it");
        assert_eq!(cover(1, 60, 45), 255, "the white lies under its pupil");
        assert_eq!(touching(&labels, 3, W, H, TOUCH), vec![false, true, false, true, false, true, false, true, false]);
    }

    /// User request, 2026-12-11: touching flats sit together in the stack, each over the larger
    /// one it shares the most border with, not simply by size.
    #[test]
    fn touching_flats_are_stacked_together() {
        // Paper (0); hair (1) and skin (2) on it; an eye white (3) on the skin with a pupil (4) in
        // it; a sleeve (5) on the paper, larger than the eye white but smaller than the skin.
        let labels: Vec<u16> = (0..W * H)
            .map(|k| match (k % W, k / W) {
                (26..34, 26..34) => 4,
                (20..40, 20..40) => 3,
                (10..60, 10..80) => 2,
                (62..118, 2..40) => 1,
                (70..100, 50..80) => 5,
                _ => 0,
            })
            .collect();
        let mut area = vec![0usize; 6];
        labels.iter().for_each(|l| area[usize::from(*l)] += 1);
        assert_eq!(stacking(&labels, &area, W, H), vec![0, 2, 3, 4, 1, 5]);
        // By size alone the sleeve came between the skin and the eye white.
        let mut by_size: Vec<usize> = (0..6).collect();
        by_size.sort_by_key(|i| std::cmp::Reverse(area[*i]));
        assert_eq!(by_size, vec![0, 2, 1, 5, 3, 4]);
    }

    /// User request, 2026-12-11: with Distinct colours every flat's colour is its own.
    #[test]
    fn every_flat_gets_a_colour_of_its_own() {
        let flat = |rgb: [f32; 3]| Flat { rgb, rect: [0; 4], mask: Vec::new() };
        // Two near-identical reds, an identical blue, and a green that is fine as it is.
        let mut f = vec![flat([0.9, 0.2, 0.2]), flat([0.88, 0.22, 0.2]), flat([0.2, 0.3, 0.9]), flat([0.2, 0.3, 0.9]), flat([0.2, 0.8, 0.3])];
        unique_colours(&mut f, 20.0);
        let lab: Vec<[f32; 3]> = f.iter().map(|f| rgb_to_lab(f.rgb)).collect();
        for i in 0..lab.len() {
            for j in 0..i {
                let d = ((lab[i][0] - lab[j][0]).powi(2) + (lab[i][1] - lab[j][1]).powi(2) + (lab[i][2] - lab[j][2]).powi(2)).sqrt();
                assert!(d >= 20.0, "flats {j} and {i} are {d} apart: {:?} {:?}", f[j].rgb, f[i].rgb);
            }
        }
        // The first of each pair (they are as large), and the green, keep theirs.
        assert_eq!((f[0].rgb, f[2].rgb, f[4].rgb), ([0.9, 0.2, 0.2], [0.2, 0.3, 0.9], [0.2, 0.8, 0.3]));
        // A changed one stays near its own colour when it can: the second red is still reddish.
        assert!(f[1].rgb[0] > f[1].rgb[2], "{:?}", f[1].rgb);
        // Many flats of one colour all come out different.
        let mut many: Vec<Flat> = (0..60).map(|_| flat([0.5, 0.5, 0.5])).collect();
        unique_colours(&mut many, 20.0);
        let mut seen: Vec<[u32; 3]> = many.iter().map(|f| f.rgb.map(|v| (v * 1000.0) as u32)).collect();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), 60);
    }

    #[test]
    fn pieces_of_one_colour_share_a_flat_and_leftover_lines_go() {
        let p = picture(|x, y| match (x, y) {
            (10..30, 10..30) => [0.95, 0.3, 0.3],
            (70..90, 50..80) => [0.94, 0.31, 0.3],
            // A thin darker line across the paper.
            (_, 40..43) => [0.6, 0.6, 0.7],
            _ => [0.9, 0.9, 1.0],
        });
        let f = run(&p, &vec![0; W * H]);
        assert_eq!(f.len(), 2, "{:?}", f.iter().map(|f| f.rgb).collect::<Vec<_>>());
        assert!(at(&f[1], 20, 20) == 255 && at(&f[1], 80, 60) == 255 && at(&f[1], 50, 41) == 0);
    }

    #[test]
    fn a_small_picture_fits_a_larger_page_and_bad_sizes_give_nothing() {
        let p = picture(|x, _| if x < 60 { [1.0; 3] } else { [0.1, 0.4, 1.0] });
        let fit = Fit { scale: 0.5, dx: -0.25, dy: -0.25 };
        let f = separate(&p, (W, H), fit, &vec![0; 4 * W * H], (2 * W, 2 * H), 8.0, 0.0, None, &|| false).unwrap();
        let blue = f.iter().find(|f| f.rgb[0] < 0.5).unwrap();
        assert!(at(blue, 115, 100) == 0 && at(blue, 125, 100) == 255);
        assert!(separate(&p, (W, H), ONE, &[0; 3], (W, H), 8.0, 0.0, None, &|| false).unwrap().is_empty());
        assert!(separate(&p, (W, H), ONE, &vec![0; W * H], (W, H), 8.0, 0.0, None, &|| true).is_none());
    }
}
