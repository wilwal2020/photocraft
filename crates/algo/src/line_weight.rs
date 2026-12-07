//! Line Weight: line art made thicker where an inker would add weight (user request,
//! 2026-12-05). Where lines meet (a join of three or more, or a corner of one line no sharper
//! than [`LineWeightOptions::sharp_angle`]) the lines get heavier on the side they meet, flaring
//! into the corner; round bends get more weight the tighter they bend (a corner is no bend),
//! straight lines a little; sharp points (a star's tips) and line ends keep their shape.
//! Hatching, cross-hatching, screentone dots and solid black are left alone.
//!
//! The ink is thresholded and thinned to centre lines (Zhang–Suen), which are traced into
//! branches between ends and joins. Each branch is sorted ([`Class`]) and its pixels get an
//! amount to add each side; the thicker line is drawn as spans across the centre line, so its
//! outline follows those amounts smoothly, and what that adds beyond the original ink is
//! returned as a mask, so the
//! original line, its soft edge and grain stay as they were on top.

use crate::selection::edt;
#[cfg(target_arch = "wasm32")]
use seq::*;
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;
use std::sync::{Arc, Mutex, PoisonError};

/// Which side of a line the added weight goes on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    /// Both sides alike.
    #[default]
    Both,
    /// For Grow: away from the shape the line encloses (toward the larger paper area beside it).
    /// For curves: the outside of the bend.
    Outward,
    /// For Grow: into the shape. For curves: the inside of the bend.
    Inward,
}

/// The settings (sizes in pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineWeightOptions {
    /// Everything added is scaled by this (0..=2).
    pub strength: f32,
    /// The most any point of a line grows by, px.
    pub max_add: f32,
    /// Weight where lines meet, 0..=1 of `max_add`.
    pub joins: f32,
    /// How far along the lines that weight fades out, px.
    pub join_reach: f32,
    /// Corners sharper than this (degrees) are points and stay sharp: no join weight.
    pub sharp_angle: f32,
    /// Weight on round bends, 0..=1 of `max_add` at the tightest.
    pub curves: f32,
    /// 0..=1: how much small wobbles and pixel steps are smoothed away, and how large a bend has
    /// to be to count as a curve.
    pub smoothing: f32,
    /// Weight on straight lines, 0..=1 of `max_add`.
    pub straight: f32,
    /// Which side of a bend its weight goes on.
    pub curve_side: Side,
    /// Which side of a line the rest goes on.
    pub grow: Side,
    /// Line ends keep their shape for this far, px.
    pub end_keep: f32,
    /// Leave hatching (short, parallel strokes) alone; how readily strokes count as hatching, 0..=1.
    pub skip_hatching: bool,
    pub hatching_sensitivity: f32,
    /// Leave cross-hatching (a tight grid of crossings) alone.
    pub skip_cross_hatching: bool,
    /// Leave screentone dots and specks alone.
    pub skip_tone: bool,
    /// Leave solid black (ink wider than `solid_width`) alone.
    pub skip_solid: bool,
    pub solid_width: f32,
    /// Lines thinner than this are left alone (speed lines, the finest hatching), px.
    pub min_width: f32,
    /// Weight on the outer outline, px (times `strength`; 0: none): lines along the edge of
    /// the inside given ([`line_weight_in`]'s `inside`, the flats) gain it on their outer side.
    pub outline: f32,
    /// 0..=1: how much of it lines leaving the outline for the inside start with, on both sides,
    /// fading out along them (so the heavy outline runs into the lighter lines inside).
    pub outline_inward: f32,
    /// How far along those lines it fades out, px.
    pub outline_reach: f32,
    /// The outline fades to nothing over this at free ends and sharp points, px (so a point
    /// stays a point rather than rounding off).
    pub outline_taper: f32,
    /// Where the light comes from, degrees (0 from the right, 90 from the top, as Photoshop's
    /// light angles).
    pub outline_light: f32,
    /// 0..=1: how much heavier the outline gets on the side away from the light, and lighter on
    /// the side toward it (0: the same all round).
    pub outline_shade: f32,
    /// 0..=1: how much the outline's weight swells and thins along it, as a hand-inked line does.
    pub outline_vary: f32,
    /// How long those swells are, px.
    pub outline_vary_length: f32,
    /// Weight fades to nothing over this before a sharp point (a corner sharper than
    /// `sharp_angle`, or lines meeting at one), px; 0: only just at the point.
    pub point_taper: f32,
}

impl Default for LineWeightOptions {
    fn default() -> Self {
        LineWeightOptions {
            strength: 1.0,
            max_add: 3.0,
            joins: 0.8,
            join_reach: 24.0,
            sharp_angle: 60.0,
            curves: 0.5,
            smoothing: 0.5,
            straight: 0.1,
            curve_side: Side::Inward,
            grow: Side::Both,
            end_keep: 10.0,
            skip_hatching: true,
            hatching_sensitivity: 0.5,
            skip_cross_hatching: true,
            skip_tone: true,
            skip_solid: true,
            solid_width: 18.0,
            min_width: 0.0,
            outline: 0.0,
            outline_inward: 0.5,
            outline_reach: 30.0,
            outline_taper: 12.0,
            outline_light: 120.0,
            outline_shade: 0.0,
            outline_vary: 0.0,
            outline_vary_length: 80.0,
            point_taper: 0.0,
        }
    }
}

/// What a stretch of ink was taken for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// A line: it gets weight.
    Line,
    Hatching,
    CrossHatching,
    /// Screentone dots and specks.
    Tone,
    Solid,
    /// Thinner than [`LineWeightOptions::min_width`].
    Thin,
}

impl Class {
    /// The detection view's colour for it.
    pub fn color(self) -> [u8; 4] {
        match self {
            Class::Line => [40, 190, 70, 255],
            Class::Hatching => [50, 110, 235, 255],
            Class::CrossHatching => [30, 200, 220, 255],
            Class::Tone => [235, 200, 30, 255],
            Class::Solid => [130, 130, 130, 255],
            Class::Thin => [190, 120, 230, 255],
        }
    }
}

/// Ink at or above this (of 255) is ink: low enough that faint grey lines count.
const INK: u8 = 64;
/// Thinning stops after this many passes past the solid width: what is left is solid black.
const EXTRA_PASSES: usize = 4;
/// A turn at least this sharp (degrees) is a corner of the line.
const CORNER_TURN: f32 = 35.0;
/// Corners wider than this (degrees) get no join weight.
const WIDEST_WEDGE: f32 = 165.0;
/// Components of ink up to this many pixels are dots or specks.
const SPECK_AREA: usize = 40;
/// Holes in the ink up to this many pixels are grain, filled before thinning.
const HOLE_AREA: usize = 12;
/// A line grows by at most this much of its own width.
const MOST_OF_WIDTH: f32 = 0.75;
/// Points adding less than this (px) are not drawn.
const LEAST_ADD: f32 = 0.05;
/// Spans across the line are drawn this far apart at most, px, and this thick (half), px: close
/// enough that they leave no seams.
const SPAN_STEP: f32 = 0.5;
const SPAN_HALF: f32 = 0.75;
/// Weight fades in over this many px past what solid black keeps clear.
const SOLID_FADE: f32 = 3.0;
/// Ink this many times Solid Width across is solid black that weight keeps off.
const SOLID_AREA: f32 = 1.5;
/// White areas inside ink up to this many px are grain or highlights in solid black.
const HIGHLIGHT_AREA: usize = 600;
/// Solid black is mostly ink: at least this share of the square round each of its pixels
/// ([`SOLID_AROUND`] Solid Widths across). The small white cells between a cuff's dense ridge
/// lines count as ink to the depth, so without it a band of them read as solid and kept weight
/// off the outline beside it (user report).
const SOLID_INK_SHARE: f32 = 0.65;
const SOLID_AROUND: f32 = 1.5;

/// A traced centre line between two nodes (or a closed loop).
#[derive(Clone)]
struct Branch {
    px: Vec<usize>,
    /// Smoothed positions, and arc length from the start.
    pos: Vec<(f32, f32)>,
    arc: Vec<f32>,
    start: Option<usize>,
    end: Option<usize>,
    closed: bool,
    /// Median ink width, px.
    width: f32,
    class: Class,
}

impl Branch {
    fn len(&self) -> f32 {
        self.arc.last().copied().unwrap_or(0.0)
    }
}

/// An end of a line or a join of three or more.
#[derive(Clone)]
struct Node {
    x: f32,
    y: f32,
    junction: bool,
    /// One of many crossings close together (cross-hatching).
    dense: bool,
}

/// The analysis behind both the mask and the detection view.
struct Analysis {
    w: usize,
    h: usize,
    /// The line art traced, as the settings don't change it.
    t: Arc<Traced>,
    branches: Vec<Branch>,
    nodes: Vec<Node>,
}

/// The line art thinned and traced to centre lines: all that only the line art and Solid Width
/// decide, kept for the next run (moving a slider redoes only the rest).
struct Traced {
    alpha: Vec<u8>,
    w: usize,
    passes: usize,
    /// Distance from each ink pixel to the paper.
    depth: Vec<f32>,
    /// The same with the small white areas inside ink (grain, highlights) counted as ink: how
    /// deep in solid black each pixel is.
    solid_depth: Vec<f32>,
    /// The ink's connected areas and their sizes (specks and dots).
    labels: Vec<u32>,
    sizes: Vec<usize>,
    /// Without positions or a class yet.
    branches: Vec<Branch>,
    nodes: Vec<Node>,
}

/// The last line art traced: two, as Line Thinning traces the line art and Line Weight the
/// thinned line art after it, and each would otherwise drop the other's.
static TRACED: Mutex<Vec<Arc<Traced>>> = Mutex::new(Vec::new());
/// How many traced line arts are kept.
const TRACED_KEPT: usize = 2;

/// The weight to add to `alpha` (line art coverage, row-major `w` × `h`): a mask (0..=255) of
/// the ink the thicker line has beyond the original, laid under it. `None` for a bad size.
pub fn line_weight(alpha: &[u8], w: usize, h: usize, o: &LineWeightOptions) -> Option<Vec<u8>> {
    line_weight_in(alpha, w, h, o, None, None)
}

/// [`line_weight`] with `amount` (row-major `w` × `h`, 0..=1, when given) scaling the weight
/// each line gains where it runs: at 0 a line stays as drawn, at 0.5 it gains half as much. A
/// soft mask thins the lines down into the line art rather than fading the weight to grey (user
/// request: masking a Line Weight layer with a soft brush only changed its opacity).
///
/// `inside` (the same size, 0..=1, over 0.5 inside) is what the outer outline goes round: the
/// flats, a selection of the figures. Lines along its edge gain [`LineWeightOptions::outline`]
/// on the side away from it (user request: an outer outline from a selection of the flats).
pub fn line_weight_in(alpha: &[u8], w: usize, h: usize, o: &LineWeightOptions, amount: Option<&[f32]>, inside: Option<&[f32]>) -> Option<Vec<u8>> {
    let a = analyse(alpha, w, h, o)?;
    let mut grown = vec![0f32; w * h];
    let filled = inside.filter(|v| v.len() == w * h).map(|v| fill_inside(alpha, v, w, h));
    let inside = filled.as_deref();
    // The outer outline runs on past solid black (a heavily hatched shape on the edge still
    // gets it; user report): drawn a second time on its own, and kept where the rest fades.
    let mut apart = (o.skip_solid && inside.is_some() && finite(o.outline, 64.0) > 0.0).then(|| vec![0f32; w * h]);
    draw_weight(&a, alpha, o, amount.filter(|v| v.len() == w * h), inside, &mut grown, apart.as_deref_mut());
    if o.skip_solid {
        keep_off_solid(&a, o, &mut grown);
    }
    if let Some(apart) = apart {
        grown.par_iter_mut().zip(apart.par_iter()).for_each(|(g, o)| *g = g.max(*o));
    }
    // What is added is as dark as the ink beside it: grey lines get grey weight, and the tone
    // runs on smoothly past joins.
    let reach = ((finite(o.max_add, 64.0) * finite(o.strength, 4.0)).ceil() as usize + 3).min(24);
    for (i, g) in grown.iter_mut().enumerate() {
        if *g > 0.0 {
            *g *= f32::from(nearest_ink(alpha, w, h, i, reach)) / 255.0;
        }
    }
    Some(
        grown
            .iter()
            .zip(alpha)
            .map(|(g, &a)| {
                let a = f32::from(a) / 255.0;
                if a >= 0.998 || *g <= a { 0 } else { (((g - a) / (1.0 - a)).clamp(0.0, 1.0) * 255.0).round() as u8 }
            })
            .collect(),
    )
}

/// What the outer outline goes round: the flats given, with the line art's own ink added and
/// the small pockets of paper they leave closed in filled (gaps in the flats between lines, under
/// hatching), so the inside runs right out to the lines' outer edges (user request).
fn fill_inside(alpha: &[u8], inside: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut v: Vec<f32> = inside.iter().zip(alpha).map(|(v, a)| if *a >= INK { 1.0 } else { *v }).collect();
    let out: Vec<bool> = v.iter().map(|v| *v <= 0.5).collect();
    let (labels, sizes) = crate::segment::components(&out, w, h);
    // Paper reaching the page's edge is outside, however small.
    let mut open = vec![false; sizes.len()];
    for x in 0..w {
        for y in [0, h.saturating_sub(1)] {
            if let Some(&l) = labels.get(y * w + x) {
                open[l as usize] = true;
            }
        }
    }
    for y in 0..h {
        for x in [0, w.saturating_sub(1)] {
            if let Some(&l) = labels.get(y * w + x) {
                open[l as usize] = true;
            }
        }
    }
    for (p, &l) in v.iter_mut().zip(&labels) {
        if l != 0 && !open[l as usize] && sizes[l as usize] <= OUTLINE_POCKET {
            *p = 1.0;
        }
    }
    v
}

/// Nothing is added to solid black or close around it: its ragged edge, the white highlights in
/// it and a thin gap between it and a line beside it stay as they are (the pieces of centre line
/// round them would otherwise count as lines). Solid here is ink half as wide again as Solid
/// Width, so a heavy stroke (a thick eyelid) still counts as a line; weight fades in past that
/// ink's own edge and what a line there could add.
fn keep_off_solid(a: &Analysis, o: &LineWeightOptions, grown: &mut [f32]) {
    let half = finite(o.solid_width, 200.0) * 0.5 * SOLID_AREA;
    let mut core: Vec<bool> = a.t.solid_depth.iter().map(|d| *d >= half).collect();
    if !core.contains(&true) {
        return;
    }
    let r = ((finite(o.solid_width, 200.0) * SOLID_AROUND * 0.5).round() as usize).max(2);
    let share = ink_share(&a.t.alpha, a.w, a.h, r);
    for (c, s) in core.iter_mut().zip(&share) {
        *c &= *s >= SOLID_INK_SHARE;
    }
    if !core.contains(&true) {
        return;
    }
    // Distance from each pixel to the solid core.
    let off = edt(&core, a.w, a.h);
    let clear = half + finite(o.max_add, 64.0) * finite(o.strength, 4.0) + 1.0;
    grown.par_iter_mut().zip(off.par_iter()).for_each(|(g, d)| {
        if *g > 0.0 {
            *g *= smoothstep((d - clear) / SOLID_FADE);
        }
    });
}

/// The share of ink (at least [`INK`]) in the square `2r + 1` across round each pixel (cut by the
/// page's edge).
fn ink_share(alpha: &[u8], w: usize, h: usize, r: usize) -> Vec<f32> {
    // Summed-area table, one row and column of zeros before.
    let (sw, sh) = (w + 1, h + 1);
    let mut sum = vec![0u32; sw * sh];
    for y in 0..h {
        let mut row = 0u32;
        for x in 0..w {
            row += u32::from(alpha[y * w + x] >= INK);
            sum[(y + 1) * sw + x + 1] = sum[y * sw + x + 1] + row;
        }
    }
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let (x0, y0, x1, y1) = (x.saturating_sub(r), y.saturating_sub(r), (x + r + 1).min(w), (y + r + 1).min(h));
            let n = sum[y1 * sw + x1] + sum[y0 * sw + x0] - sum[y0 * sw + x1] - sum[y1 * sw + x0];
            n as f32 / ((x1 - x0) * (y1 - y0)) as f32
        })
        .collect()
}

/// How dark the nearest ink to pixel `i` is: the darkest within a pixel of the nearest ring of
/// pixels (up to `reach` out) that has ink on it. Full ink when there is none.
fn nearest_ink(alpha: &[u8], w: usize, h: usize, i: usize, reach: usize) -> u8 {
    let (x, y) = ((i % w) as i64, (i / w) as i64);
    let ring_max = |r: i64| -> u8 {
        let mut most = 0u8;
        for yy in (y - r).max(0)..=(y + r).min(h as i64 - 1) {
            for xx in (x - r).max(0)..=(x + r).min(w as i64 - 1) {
                if let Some(&v) = alpha.get(yy as usize * w + xx as usize) {
                    most = most.max(v);
                }
            }
        }
        most
    };
    for r in 0..=reach as i64 {
        if ring_max(r) >= INK {
            return ring_max(r + 1);
        }
    }
    255
}

/// The detection view: each ink pixel in its [`Class`]'s colour, joins red, the corners that
/// fill orange and the sharp points kept magenta. Transparent off the ink.
pub fn line_weight_classes(alpha: &[u8], w: usize, h: usize, o: &LineWeightOptions) -> Option<Vec<[u8; 4]>> {
    let a = analyse(alpha, w, h, o)?;
    let mut out = vec![[0u8; 4]; w * h];
    // Each centre line's colour spreads out through its ink, nearest centre line first.
    let mut queue = std::collections::VecDeque::new();
    for b in &a.branches {
        let c = b.class.color();
        for &i in &b.px {
            if let Some(p) = out.get_mut(i) {
                *p = c;
                queue.push_back(i);
            }
        }
    }
    let on_ink = |i: usize| alpha.get(i).is_some_and(|&v| v >= INK / 2) || a.t.depth.get(i).is_some_and(|&d| d > 0.0);
    while let Some(i) = queue.pop_front() {
        let Some(&c) = out.get(i) else { continue };
        for j in neighbours8(i, w, h).into_iter().flatten() {
            if !on_ink(j) {
                continue;
            }
            if let Some(p) = out.get_mut(j).filter(|p| p[3] == 0) {
                *p = c;
                queue.push_back(j);
            }
        }
    }
    let dot = |out: &mut [[u8; 4]], x: f32, y: f32, c: [u8; 4]| disc(out, w, h, (x, y), 2.5, |p| *p = c);
    for n in &a.nodes {
        if n.junction && !n.dense {
            dot(&mut out, n.x, n.y, [230, 40, 40, 255]);
        }
    }
    for b in a.branches.iter().filter(|b| b.class == Class::Line) {
        for c in corners(b) {
            let col = if c.angle >= o.sharp_angle { [255, 140, 0, 255] } else { [230, 40, 200, 255] };
            if let Some(&(x, y)) = b.pos.get(c.at) {
                dot(&mut out, x, y, col);
            }
        }
    }
    Some(out)
}

fn analyse(alpha: &[u8], w: usize, h: usize, o: &LineWeightOptions) -> Option<Analysis> {
    let n = w.checked_mul(h)?;
    if n == 0 || alpha.len() != n {
        return None;
    }
    let passes = (finite(o.solid_width, 200.0).max(2.0) / 2.0).ceil() as usize + EXTRA_PASSES;
    let t = traced(alpha, w, h, passes)?;
    let (mut branches, mut nodes) = (t.branches.clone(), t.nodes.clone());
    let k = window(o);
    branches.par_iter_mut().for_each(|b| geometry(b, w, &t.depth, k));
    classify(&mut branches, &mut nodes, &t, w, h, o);
    Some(Analysis { w, h, t, branches, nodes })
}

/// The line art traced: the last one's again when it is the same.
fn traced(alpha: &[u8], w: usize, h: usize, passes: usize) -> Option<Arc<Traced>> {
    let last = TRACED.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|t| t.w == w && t.passes == passes && t.alpha == alpha).cloned();
    if let Some(t) = last {
        return Some(t);
    }
    let n = w.checked_mul(h)?;
    let mut ink: Vec<bool> = alpha.iter().map(|a| *a >= INK).collect();
    close_pinholes(&mut ink, w, h);
    let paper: Vec<bool> = ink.iter().map(|v| !v).collect();
    let depth = edt(&paper, w, h);
    if depth.len() != n {
        return None;
    }
    let mut skel = thin(&ink, w, h, passes);
    let (mut branches, mut nodes) = trace(&skel, w, h);
    // Pruning a spur can leave another (a point's spike in two pieces): until none is left.
    for _ in 0..4 {
        let (pruned, any) = prune_spurs(skel, &branches, &nodes, &depth);
        skel = pruned;
        if !any {
            break;
        }
        (branches, nodes) = trace(&skel, w, h);
    }
    let (labels, sizes) = crate::segment::components(&ink, w, h);
    let solid_depth = {
        let (holes, hole_sizes) = crate::segment::components(&paper, w, h);
        let open: Vec<bool> = holes.iter().map(|&l| l != 0 && hole_sizes.get(l as usize).is_none_or(|&s| s > HIGHLIGHT_AREA)).collect();
        edt(&open, w, h)
    };
    let t = Arc::new(Traced { alpha: alpha.to_vec(), w, passes, depth, solid_depth, labels, sizes, branches, nodes });
    let mut kept = TRACED.lock().unwrap_or_else(PoisonError::into_inner);
    kept.insert(0, t.clone());
    kept.truncate(TRACED_KEPT);
    Some(t)
}

fn finite(v: f32, max: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, max) } else { 0.0 }
}

/// Paper pixels nearly surrounded by ink, and holes of paper up to [`HOLE_AREA`] pixels (the
/// grain of a soft line), count as ink: each hole would be a loop of centre line with two joins.
fn close_pinholes(ink: &mut [bool], w: usize, h: usize) {
    let holes: Vec<usize> = {
        let ink: &[bool] = ink;
        (0..w * h).into_par_iter().filter(|&i| !ink[i] && code(ink, i, w, h).count_ones() >= 6).collect()
    };
    for i in holes {
        ink[i] = true;
    }
    let paper: Vec<bool> = ink.iter().map(|v| !v).collect();
    let (labels, sizes) = crate::segment::components(&paper, w, h);
    for (v, l) in ink.iter_mut().zip(&labels) {
        if *l != 0 && sizes.get(*l as usize).is_some_and(|&s| s <= HOLE_AREA) {
            *v = true;
        }
    }
}

/// The 8 neighbours P2..P9 of Zhang–Suen: N, NE, E, SE, S, SW, W, NW (None off the image).
fn neighbours8(i: usize, w: usize, h: usize) -> [Option<usize>; 8] {
    let (x, y) = ((i % w) as i64, (i / w) as i64);
    let at = |dx: i64, dy: i64| {
        let (nx, ny) = (x + dx, y + dy);
        (nx >= 0 && ny >= 0 && nx < w as i64 && ny < h as i64).then(|| ny as usize * w + nx as usize)
    };
    [at(0, -1), at(1, -1), at(1, 0), at(1, 1), at(0, 1), at(-1, 1), at(-1, 0), at(-1, -1)]
}

/// Which of pixel `i`'s 8 neighbours are on: bit k for [`neighbours8`]'s k-th (N, NE, E, SE, S,
/// SW, W, NW); off the image is off.
fn code(on: &[bool], i: usize, w: usize, h: usize) -> u8 {
    let (x, y) = (i % w, i / w);
    let (l, r, u, d) = (x > 0, x + 1 < w, y > 0, y + 1 < h);
    let at = |ok: bool, q: usize| ok && on.get(q).copied().unwrap_or(false);
    let (n, s) = (i.wrapping_sub(w), i.wrapping_add(w));
    let bits = [
        at(u, n),
        at(u && r, n.wrapping_add(1)),
        at(r, i.wrapping_add(1)),
        at(d && r, s.wrapping_add(1)),
        at(d, s),
        at(d && l, s.wrapping_sub(1)),
        at(l, i.wrapping_sub(1)),
        at(u && l, n.wrapping_sub(1)),
    ];
    bits.iter().enumerate().fold(0u8, |c, (k, &b)| c | u8::from(b) << k)
}

/// The 0→1 steps going round a neighbourhood [`code`].
fn transitions(c: u8) -> u32 {
    (!c & c.rotate_right(1)).count_ones()
}

/// Whether Zhang–Suen's sub-step `step` takes away a pixel whose neighbours are `c`.
fn removable(c: u8, step: usize) -> bool {
    let b = c.count_ones();
    if !(2..=6).contains(&b) || transitions(c) != 1 {
        return false;
    }
    let v = |k: u32| (c >> k) & 1 == 1;
    let (p2, p4, p6, p8) = (v(0), v(2), v(4), v(6));
    if step == 0 { !(p2 && p4 && p6) && !(p4 && p6 && p8) } else { !(p2 && p4 && p8) && !(p2 && p6 && p8) }
}

/// Zhang–Suen thinning of `ink` to 1 px centre lines, at most `passes` passes (what is still
/// thick after them is solid and keeps its leftover skeleton).
fn thin(ink: &[bool], w: usize, h: usize, passes: usize) -> Vec<bool> {
    let mut on = ink.to_vec();
    // Only ink with paper beside it can go: inside a solid area waits until its edge comes near.
    let mut live: Vec<usize> = (0..w * h).into_par_iter().filter(|&i| ink[i] && code(ink, i, w, h) != u8::MAX).collect();
    let mut listed = vec![false; w * h];
    for &i in &live {
        listed[i] = true;
    }
    for _ in 0..passes {
        let mut changed = false;
        for step in 0..2 {
            let gone: Vec<usize> = {
                let on: &[bool] = &on;
                live.par_iter().copied().filter(|&i| removable(code(on, i, w, h), step)).collect()
            };
            changed |= !gone.is_empty();
            for &i in &gone {
                on[i] = false;
            }
            for &i in &gone {
                for j in neighbours8(i, w, h).into_iter().flatten() {
                    if on[j] && !listed[j] {
                        listed[j] = true;
                        live.push(j);
                    }
                }
            }
            live.retain(|&i| on[i]);
        }
        if !changed {
            break;
        }
    }
    on
}

/// Neighbour count and 0→1 transitions round a skeleton pixel.
fn degree(skel: &[bool], i: usize, w: usize, h: usize) -> (usize, usize) {
    let c = code(skel, i, w, h);
    (c.count_ones() as usize, transitions(c) as usize)
}

/// Traces the skeleton into branches between nodes (ends and joins) and closed loops.
fn trace(skel: &[bool], w: usize, h: usize) -> (Vec<Branch>, Vec<Node>) {
    let n = w * h;
    let mut node_of = vec![u32::MAX; n];
    let mut nodes: Vec<Node> = Vec::new();
    // Joins: 3+ transitions; clustered (8-connected) into one node each.
    let junction: Vec<bool> = (0..n).into_par_iter().map(|i| skel[i] && degree(skel, i, w, h).1 >= 3).collect();
    for s in 0..n {
        if !junction[s] || node_of[s] != u32::MAX {
            continue;
        }
        let id = nodes.len() as u32;
        let (mut sx, mut sy, mut k) = (0.0, 0.0, 0.0);
        let mut stack = vec![s];
        node_of[s] = id;
        while let Some(i) = stack.pop() {
            sx += (i % w) as f32;
            sy += (i / w) as f32;
            k += 1.0;
            for j in neighbours8(i, w, h).into_iter().flatten() {
                if junction[j] && node_of[j] == u32::MAX {
                    node_of[j] = id;
                    stack.push(j);
                }
            }
        }
        nodes.push(Node { x: sx / k, y: sy / k, junction: true, dense: false });
    }
    // Ends: one neighbour (or a pair of touching ones).
    for i in 0..n {
        if skel[i] && node_of[i] == u32::MAX {
            let (b, a) = degree(skel, i, w, h);
            if b <= 1 || (b == 2 && a == 1) {
                node_of[i] = nodes.len() as u32;
                nodes.push(Node { x: (i % w) as f32, y: (i / w) as f32, junction: false, dense: false });
            }
        }
    }
    let mut visited = vec![false; n];
    let mut branches = Vec::new();
    let is_node = |i: usize| node_of[i] != u32::MAX;
    // Next step from `cur`: a node pixel (not of `from` unless the walk is long), else an
    // unvisited 4-neighbour, else a diagonal one.
    let step = |cur: usize, prev: usize, from: u32, len: usize, visited: &[bool]| -> Option<usize> {
        let nb = neighbours8(cur, w, h);
        let cand = |j: usize| skel[j] && j != prev;
        if let Some(j) = nb.into_iter().flatten().find(|&j| cand(j) && is_node(j) && (node_of[j] != from || len > 3)) {
            return Some(j);
        }
        let free = |j: usize| cand(j) && !visited[j] && !is_node(j);
        [nb[0], nb[2], nb[4], nb[6]].into_iter().flatten().find(|&j| free(j)).or_else(|| nb.into_iter().flatten().find(|&j| free(j)))
    };
    for s in 0..n {
        if !skel[s] || !is_node(s) {
            continue;
        }
        let from = node_of[s];
        for r in neighbours8(s, w, h).into_iter().flatten() {
            if !skel[r] || node_of[r] == from {
                continue;
            }
            if is_node(r) {
                // Two nodes side by side: a branch of no length, once.
                if from < node_of[r] {
                    branches.push(new_branch(vec![s, r], Some(from as usize), Some(node_of[r] as usize), false));
                }
                continue;
            }
            if visited[r] {
                continue;
            }
            let mut px = vec![s, r];
            visited[r] = true;
            let (mut prev, mut cur) = (s, r);
            let mut end = None;
            while let Some(next) = step(cur, prev, from, px.len(), &visited) {
                px.push(next);
                if is_node(next) {
                    end = Some(node_of[next] as usize);
                    break;
                }
                visited[next] = true;
                prev = cur;
                cur = next;
            }
            branches.push(new_branch(px, Some(from as usize), end, false));
        }
    }
    // Closed loops with no node on them.
    for s in 0..n {
        if !skel[s] || visited[s] || is_node(s) {
            continue;
        }
        let mut px = vec![s];
        visited[s] = true;
        let (mut prev, mut cur) = (s, s);
        while let Some(next) = step(cur, prev, u32::MAX, px.len(), &visited) {
            if is_node(next) {
                break;
            }
            visited[next] = true;
            px.push(next);
            prev = cur;
            cur = next;
        }
        if px.len() >= 4 {
            let closed = px.last().is_some_and(|&l| neighbours8(l, w, h).contains(&Some(s)));
            branches.push(new_branch(px, None, None, closed));
        }
    }
    (branches, nodes)
}

fn new_branch(px: Vec<usize>, start: Option<usize>, end: Option<usize>, closed: bool) -> Branch {
    Branch { px, pos: Vec::new(), arc: Vec::new(), start, end, closed, width: 0.0, class: Class::Line }
}

/// Drops short branches from a join to a free end no longer than the line is wide (bumps of a
/// grainy edge), so the joins and ends left are the drawing's.
fn prune_spurs(mut skel: Vec<bool>, branches: &[Branch], nodes: &[Node], depth: &[f32]) -> (Vec<bool>, bool) {
    let mut any = false;
    let free = |n: Option<usize>| n.and_then(|n| nodes.get(n)).is_some_and(|n| !n.junction);
    let join = |n: Option<usize>| n.and_then(|n| nodes.get(n)).is_some_and(|n| n.junction);
    for b in branches {
        let spur = (free(b.start) && join(b.end)) || (join(b.start) && free(b.end));
        if !spur {
            continue;
        }
        let width = b.px.iter().filter_map(|&i| depth.get(i)).fold(0f32, |m, d| m.max(*d)) * 2.0;
        if (b.px.len() as f32) <= (width * 1.5).max(4.0) {
            // Keep the join's own pixel.
            let keep = if join(b.start) { b.px.first() } else { b.px.last() };
            for &i in &b.px {
                if Some(&i) != keep && skel[i] {
                    skel[i] = false;
                    any = true;
                }
            }
        }
    }
    (skel, any)
}

/// Smoothed positions, arc length and width of a branch.
/// The half-width of the running means along a branch: wider with more smoothing.
fn window(o: &LineWeightOptions) -> usize {
    2 + (finite(o.smoothing, 1.0) * 8.0).round() as usize
}

fn geometry(b: &mut Branch, w: usize, depth: &[f32], k: usize) {
    let raw: Vec<(f32, f32)> = b.px.iter().map(|&i| ((i % w) as f32, (i / w) as f32)).collect();
    let m = raw.len();
    b.pos = (0..m)
        .map(|i| {
            // Ends of an open branch stay put (they sit on its nodes).
            if !b.closed && (i == 0 || i + 1 == m) {
                return raw[i];
            }
            let (mut sx, mut sy, mut c) = (0.0, 0.0, 0.0);
            for d in -(k as i64)..=(k as i64) {
                let j = i as i64 + d;
                let j = if b.closed { j.rem_euclid(m as i64) as usize } else if j < 0 || j >= m as i64 { continue } else { j as usize };
                sx += raw[j].0;
                sy += raw[j].1;
                c += 1.0;
            }
            (sx / c, sy / c)
        })
        .collect();
    b.arc = Vec::with_capacity(m);
    let mut s = 0.0;
    for i in 0..m {
        if i > 0 {
            s += dist(b.pos[i - 1], b.pos[i]);
        }
        b.arc.push(s);
    }
    // A line one pixel wide is 1 px from the paper at its centre: 2d - 1 across.
    let mut widths: Vec<f32> = b.px.iter().filter_map(|&i| depth.get(i)).map(|d| (d * 2.0 - 1.0).max(1.0)).collect();
    widths.sort_by(f32::total_cmp);
    b.width = widths.get(widths.len() / 2).copied().unwrap_or(1.0);
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The arm length for turning angles along a branch, px.
fn arm(b: &Branch) -> f32 {
    (b.width * 1.2).clamp(3.0, 8.0)
}

/// The index `d` px of arc before (`back`) or after `i`, wrapping round a closed branch; the
/// farthest one within reach on an open branch.
fn along(b: &Branch, i: usize, d: f32, back: bool) -> usize {
    let m = b.pos.len();
    if m == 0 {
        return 0;
    }
    let total = b.len();
    let mut j = i;
    let mut walked = 0.0;
    for _ in 0..m {
        let next = if back {
            if j == 0 {
                if b.closed { m - 1 } else { return j }
            } else {
                j - 1
            }
        } else if j + 1 >= m {
            if b.closed { 0 } else { return j }
        } else {
            j + 1
        };
        walked += dist(b.pos[j], b.pos[next]);
        j = next;
        if walked >= d || (b.closed && walked >= total) {
            break;
        }
    }
    j
}

/// The signed turn at `i` (degrees; positive turns left in image coordinates) over arms `l`.
fn turn(b: &Branch, i: usize, l: f32) -> f32 {
    let (j, k) = (along(b, i, l, true), along(b, i, l, false));
    if j == i || k == i {
        return 0.0;
    }
    let (p, q, r) = (b.pos[j], b.pos[i], b.pos[k]);
    let (u, v) = ((q.0 - p.0, q.1 - p.1), (r.0 - q.0, r.1 - q.1));
    let cross = u.0 * v.1 - u.1 * v.0;
    let dot = u.0 * v.0 + u.1 * v.1;
    cross.atan2(dot).to_degrees()
}

/// A corner of one line.
struct Corner {
    at: usize,
    /// The angle between its two arms, degrees.
    angle: f32,
    /// Which side its inside is on: 1 the left of the way the branch runs (`normal`), -1 the right.
    inside: f32,
}

fn corners(b: &Branch) -> Vec<Corner> {
    let m = b.pos.len();
    let l = arm(b);
    let turns: Vec<f32> = (0..m).map(|i| turn(b, i, l)).collect();
    let mut out = Vec::new();
    for i in 0..m {
        let t = turns[i].abs();
        if t < CORNER_TURN {
            continue;
        }
        // The sharpest within an arm either side.
        let (j, k) = (along(b, i, l, true), along(b, i, l, false));
        let mut best = true;
        let mut idx = j;
        while idx != k {
            if idx != i && (turns[idx].abs() > t || (turns[idx].abs() == t && idx < i)) {
                best = false;
                break;
            }
            idx = if idx + 1 >= m { if b.closed { 0 } else { break } } else { idx + 1 };
        }
        if best {
            out.push(Corner { at: i, angle: 0.0, inside: if turns[i] >= 0.0 { 1.0 } else { -1.0 } });
        }
    }
    // The angle over longer arms, each stopping short of the next corner: a thick line's centre
    // rounds a sharp point off over the first few pixels.
    let k = out.len();
    let ats: Vec<usize> = out.iter().map(|c| c.at).collect();
    for (n, c) in out.iter_mut().enumerate() {
        let gap = |other: Option<usize>| other.map_or(f32::MAX, |o| arc_between(b, c.at, o));
        let prev = if n > 0 { ats.get(n - 1).copied() } else if b.closed && k > 1 { ats.last().copied() } else { None };
        let next = if n + 1 < k { ats.get(n + 1).copied() } else if b.closed && k > 1 { ats.first().copied() } else { None };
        let reach = (l * 2.5).min(gap(prev) * 0.45).min(gap(next) * 0.45).max(l);
        // Each arm's direction from a third of the way out to its end, past the rounding.
        let arm_dir = |back: bool| {
            let (near, far) = (b.pos[along(b, c.at, reach / 3.0, back)], b.pos[along(b, c.at, reach, back)]);
            unit(far.0 - near.0, far.1 - near.1)
        };
        let (u1, u2) = (arm_dir(true), arm_dir(false));
        c.angle = (u1.0 * u2.0 + u1.1 * u2.1).clamp(-1.0, 1.0).acos().to_degrees();
    }
    out
}

fn classify(branches: &mut [Branch], nodes: &mut [Node], t: &Traced, w: usize, h: usize, o: &LineWeightOptions) {
    let (depth, labels, sizes) = (&t.depth, &t.labels, &t.sizes);
    // Cross-hatching: joins with several others close by.
    let typical = {
        let mut ws: Vec<f32> = branches.iter().filter(|b| b.len() > 20.0).map(|b| b.width).collect();
        ws.sort_by(f32::total_cmp);
        ws.get(ws.len() / 2).copied().unwrap_or(3.0).max(1.0)
    };
    let reach = typical * 4.0 + 6.0;
    let mut joins: Vec<(f32, f32)> = nodes.iter().filter(|n| n.junction).map(|n| (n.x, n.y)).collect();
    joins.sort_by(|p, q| p.0.total_cmp(&q.0));
    // How many short links to other joins leave each node: in a grid of crossings most do; where
    // hatching runs into an outline the hatching's own ends are free, so they don't count.
    let mut short = vec![0usize; nodes.len()];
    let is_join = |n: Option<usize>| n.and_then(|n| nodes.get(n)).is_some_and(|n| n.junction);
    for b in branches.iter() {
        if b.len() <= reach * 1.5 && is_join(b.start) && is_join(b.end) {
            for n in [b.start, b.end].into_iter().flatten() {
                if let Some(c) = short.get_mut(n) {
                    *c += 1;
                }
            }
        }
    }
    // Strokes cross in cross-hatching: a join of four or more, or two joins a stroke's width
    // apart (the centre lines split a crossing in two). A ladder of strokes ending on a line (a
    // cuff's ridges, the folds of a sleeve) only has T joins, so isn't (user report).
    let mut ends = vec![0usize; nodes.len()];
    let mut crossing = vec![false; nodes.len()];
    for b in branches.iter() {
        for n in [b.start, b.end].into_iter().flatten() {
            if let Some(c) = ends.get_mut(n) {
                *c += 1;
            }
        }
        if b.len() <= typical * 1.5 + 2.0 && is_join(b.start) && is_join(b.end) && b.start != b.end {
            for n in [b.start, b.end].into_iter().flatten() {
                if let Some(c) = crossing.get_mut(n) {
                    *c = true;
                }
            }
        }
    }
    for (c, e) in crossing.iter_mut().zip(&ends) {
        *c |= *e >= 4;
    }
    for (k, nd) in nodes.iter_mut().enumerate() {
        if nd.junction && crossing.get(k).is_some_and(|&c| c) {
            // The joins in reach, from those within it across (sorted by x).
            let from = joins.partition_point(|p| p.0 < nd.x - reach);
            let near = joins.get(from..).unwrap_or_default().iter().take_while(|p| p.0 <= nd.x + reach).filter(|p| dist(**p, (nd.x, nd.y)) <= reach).count();
            nd.dense = near >= 4 && short.get(k).is_some_and(|&c| c >= 3);
        }
    }
    // Which branch owns each skeleton pixel (for the parallel test), and its direction there.
    let mut owner = vec![u32::MAX; w * h];
    for (bi, b) in branches.iter().enumerate() {
        for &i in &b.px {
            if let Some(o) = owner.get_mut(i) {
                *o = bi as u32;
            }
        }
    }
    let dirs: Vec<f32> = branches.iter().map(|b| direction(b, b.pos.len() / 2)).collect();
    let hatch_len = (60.0 + typical * 25.0).min(300.0) * (0.5 + finite(o.hatching_sensitivity, 1.0));
    let spacing = typical * 5.0 + 4.0;
    let node = |n: Option<usize>| n.and_then(|n| nodes.get(n));
    let mut class = vec![Class::Line; branches.len()];
    for (bi, b) in branches.iter().enumerate() {
        let speck = b.px.first().and_then(|&i| labels.get(i)).and_then(|&l| sizes.get(l as usize)).is_some_and(|&s| s <= SPECK_AREA);
        let solid = b.px.iter().filter(|&&i| depth.get(i).is_some_and(|d| d * 2.0 > o.solid_width)).count() * 2 > b.px.len();
        let free_end = node(b.start).is_some_and(|n| !n.junction) || node(b.end).is_some_and(|n| !n.junction);
        let dense_ends = [b.start, b.end].iter().filter(|n| node(**n).is_some_and(|n| n.junction && n.dense)).count();
        class[bi] = if o.skip_tone && speck {
            Class::Tone
        } else if o.skip_solid && solid {
            Class::Solid
        } else if b.width < o.min_width {
            Class::Thin
        } else if o.skip_cross_hatching && dense_ends >= 1 && b.len() <= reach * if dense_ends == 2 { 3.0 } else { 2.0 } {
            // Only the short strokes of the grid: a long line that hatching runs into stays a line.
            Class::CrossHatching
        } else if o.skip_hatching && !b.closed && free_end && b.len() < hatch_len && b.width <= typical * 1.5 && parallel(b, bi, branches, &owner, &dirs, w, h, spacing, o) {
            Class::Hatching
        } else {
            Class::Line
        };
    }
    for (b, c) in branches.iter_mut().zip(class) {
        b.class = c;
    }
}

/// The direction (radians, folded to 0..π) of a branch at `i`.
fn direction(b: &Branch, i: usize) -> f32 {
    let l = arm(b);
    let (j, k) = (along(b, i, l, true), along(b, i, l, false));
    let (p, q) = (b.pos.get(j).copied().unwrap_or((0.0, 0.0)), b.pos.get(k).copied().unwrap_or((0.0, 0.0)));
    (q.1 - p.1).atan2(q.0 - p.0).rem_euclid(std::f32::consts::PI)
}

/// Whether another stroke runs alongside `b` (within `spacing`, within 25°) at its middle (and,
/// at low sensitivity, at its quarters too).
#[allow(clippy::too_many_arguments)]
fn parallel(b: &Branch, bi: usize, branches: &[Branch], owner: &[u32], dirs: &[f32], w: usize, h: usize, spacing: f32, o: &LineWeightOptions) -> bool {
    let m = b.pos.len();
    if m < 3 {
        return false;
    }
    let samples: &[f32] = if o.hatching_sensitivity >= 0.5 { &[0.5] } else { &[0.3, 0.5, 0.7] };
    samples.iter().all(|&f| {
        let i = ((m as f32 - 1.0) * f) as usize;
        let a = direction(b, i);
        let (x, y) = b.pos[i];
        let (nx, ny) = (-a.sin(), a.cos());
        [-1.0f32, 1.0].iter().any(|&s| {
            let mut d = b.width * 0.5 + 1.5;
            while d <= spacing {
                let (px, py) = ((x + s * nx * d).round(), (y + s * ny * d).round());
                if px >= 0.0 && py >= 0.0 && (px as usize) < w && (py as usize) < h {
                    let q = py as usize * w + px as usize;
                    if let Some(&ob) = owner.get(q)
                        && ob != u32::MAX
                        && ob as usize != bi
                    {
                        let other = dirs.get(ob as usize).copied().unwrap_or(a);
                        let diff = (other - a).abs();
                        let diff = diff.min(std::f32::consts::PI - diff);
                        let short = branches.get(ob as usize).is_some_and(|o| o.len() < b.len() * 3.0 + 20.0);
                        return diff.to_degrees() <= 25.0 && short;
                    }
                }
                d += 1.0;
            }
            false
        })
    })
}

/// `t` in 0..=1 eased: 1 at 0 falling to 0 at 1.
fn falloff(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    (1.0 - t) * (1.0 - t)
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One line leaving a join.
struct Arm {
    branch: usize,
    /// It leaves from its branch's start (else its end).
    at_start: bool,
    /// Its angle leaving the join, radians.
    angle: f32,
}

/// The lines leaving join `ni` that weight cares about (lines, and lines too thin for weight of
/// their own, which still make a corner), sorted by angle. None at cross-hatching.
/// `ends` lists the (branch, at its start) ending at the join, in branch order.
fn arms(a: &Analysis, ni: usize, ends: &[(usize, bool)]) -> Vec<Arm> {
    let Some(nd) = a.nodes.get(ni).filter(|n| n.junction && !n.dense) else { return Vec::new() };
    let mut out = Vec::new();
    for &(bi, at_start) in ends {
        let Some(b) = a.branches.get(bi) else { continue };
        if !matches!(b.class, Class::Line | Class::Thin) || b.pos.len() < 2 || b.len() < 2.0 {
            continue;
        }
        let l = arm(b) * 2.0;
        let p = if at_start { b.pos[along(b, 0, l, false)] } else { b.pos[along(b, b.pos.len() - 1, l, true)] };
        out.push(Arm { branch: bi, at_start, angle: (p.1 - nd.y).atan2(p.0 - nd.x) });
    }
    out.sort_by(|x, y| x.angle.total_cmp(&y.angle));
    out
}

/// How much a corner of `angle` degrees between two lines fills: fully at a right angle or
/// sharper, fading out toward [`WIDEST_WEDGE`].
fn concave(angle: f32) -> f32 {
    smoothstep((WIDEST_WEDGE - angle) / (WIDEST_WEDGE - 90.0))
}

/// The left-hand normal of the way a branch runs at `i` (left in the maths sense: the side its
/// angle grows toward).
fn normal(b: &Branch, i: usize, l: f32) -> (f32, f32) {
    let (p, q) = (b.pos[along(b, i, l, true)], b.pos[along(b, i, l, false)]);
    let t = unit(q.0 - p.0, q.1 - p.1);
    (-t.1, t.0)
}

/// The corners either side of a branch at its start and its end joins: (left, right) of the way it
/// runs, degrees.
type Wedges = [Option<(f32, f32)>; 2];

/// A point, the unit direction in front of it and how far round it this holds (px): what grows
/// near the point stays in front.
type Clip = ((f32, f32), (f32, f32), f32);

/// At each join, how wide the corner is on either side of each line leaving it (weight goes only
/// into the corners, so a T's bar thickens under it and not on top).
fn join_wedges(a: &Analysis) -> Vec<Wedges> {
    let mut wedges: Vec<Wedges> = vec![[None, None]; a.branches.len()];
    // The branch ends at each node.
    let mut ends: Vec<Vec<(usize, bool)>> = vec![Vec::new(); a.nodes.len()];
    for (bi, b) in a.branches.iter().enumerate() {
        for (at_start, here) in [(true, b.start), (false, b.end)] {
            if let Some(e) = here.and_then(|n| ends.get_mut(n)) {
                e.push((bi, at_start));
            }
        }
    }
    for (ni, ends) in ends.iter().enumerate() {
        let arms = arms(a, ni, ends);
        let k = arms.len();
        if k < 2 {
            continue;
        }
        for (j, arm) in arms.iter().enumerate() {
            let next = (arms[(j + 1) % k].angle - arm.angle).rem_euclid(std::f32::consts::TAU).to_degrees();
            let prev = (arm.angle - arms[(j + k - 1) % k].angle).rem_euclid(std::f32::consts::TAU).to_degrees();
            // Leaving the join, the line's left faces the next arm; arriving, the previous.
            let (left, right) = if arm.at_start { (next, prev) } else { (prev, next) };
            if let Some(slot) = wedges.get_mut(arm.branch) {
                slot[usize::from(!arm.at_start)] = Some((left, right));
            }
        }
    }
    wedges
}

/// Where a branch's growth stops at its joins: nothing grows back past a join's centre (over the
/// line it meets, a bump on a T's top), less half the branch's width so the lines through the
/// join stay whole. Only within `near` px of the join: a line that hooks just before it (a
/// fingertip) has its last few pixels pointing away from the rest of it, and the whole line, all
/// "behind" the join, got no weight (user report, 2026-12-06).
fn join_clips(a: &Analysis, b: &Branch, wedges: Wedges, near: f32) -> Vec<Clip> {
    let m = b.pos.len();
    let l = arm(b);
    let mut clips = Vec::new();
    for (wedge, node, from) in [(wedges[0], b.start, 0usize), (wedges[1], b.end, m.saturating_sub(1))] {
        if let (Some(_), Some(nd)) = (wedge, node.and_then(|n| a.nodes.get(n))) {
            let p = b.pos[along(b, from, l * 2.0, from != 0)];
            let u = unit(p.0 - nd.x, p.1 - nd.y);
            let back = (b.width * 0.5 - 0.5).max(0.5);
            clips.push(((nd.x - u.0 * back, nd.y - u.1 * back), u, near));
        }
    }
    clips
}

/// Splits `v` to the left (`side` > 0), the right (< 0) or both (0).
fn share(side: f32, v: f32) -> (f32, f32) {
    if side > 0.0 {
        (v, 0.0)
    } else if side < 0.0 {
        (0.0, v)
    } else {
        (v, v)
    }
}

/// What [`into_corners`] finds at one point of a line.
struct AtCorners {
    /// Join weight into the corners on its left and right, px.
    jl: f32,
    jr: f32,
    /// How far it is to the nearest sharp point (`f32::MAX`: none).
    point: f32,
    /// How far it is to the nearest point sticking out on its left and right (a corner sharper
    /// than [`OUTLINE_POINT`] or `sharp` whose outside is that side): where the outer outline
    /// tapers.
    tip: (f32, f32),
}

/// Join weight (px, of `join` at most) at arc `s` of `b` into the corners on its (left, right),
/// from the joins at its ends and its own corners no sharper than `sharp`; and how far it is to
/// the nearest sharp point: one of its own corners, or a join where it meets another line at
/// a sharp angle.
#[allow(clippy::too_many_arguments)]
fn into_corners(b: &Branch, i: usize, wedges: Wedges, cs: &[Corner], corner_reach: &[f32], reach: f32, sharp: f32, join: f32) -> AtCorners {
    let s = b.arc.get(i).copied().unwrap_or(0.0);
    let tip_angle = sharp.max(OUTLINE_POINT);
    let (mut jl, mut jr) = (0f32, 0f32);
    let mut point = f32::MAX;
    let (mut tl, mut tr) = (f32::MAX, f32::MAX);
    for (wedge, d) in [(wedges[0], s), (wedges[1], b.len() - s)] {
        if let Some((wl, wr)) = wedge {
            let f = falloff(d / reach) * join;
            jl = jl.max((f * concave(wl)).min(in_wedge(d, wl)));
            jr = jr.max((f * concave(wr)).min(in_wedge(d, wr)));
            if wl.min(wr) < sharp {
                point = point.min(d);
            }
            // A sharp corner on one side is a point sticking out on the other, where that other
            // side goes nearly all the way round. Where a third line runs on from the join (two
            // lines merging into one, a Y) the other side runs straight on into it, and the
            // outline tapering there left a square step where it came back on the line beyond
            // (user report, outertest 2).
            if wl > 360.0 - tip_angle {
                tl = tl.min(d);
            }
            if wr > 360.0 - tip_angle {
                tr = tr.min(d);
            }
        }
    }
    for (c, cr) in cs.iter().zip(corner_reach) {
        let d = arc_between(b, c.at, i);
        if c.angle >= sharp {
            let f = (falloff(d / cr) * concave(c.angle) * join).min(in_wedge(d, c.angle));
            if c.inside > 0.0 {
                jl = jl.max(f);
            } else {
                jr = jr.max(f);
            }
        } else {
            point = point.min(d);
        }
        if c.angle < tip_angle {
            if c.inside > 0.0 {
                tr = tr.min(d);
            } else {
                tl = tl.min(d);
            }
        }
    }
    AtCorners { jl, jr, point, tip: (tl, tr) }
}

/// How far a corner `angle` degrees wide reaches across from a line `d` px from its tip: weight
/// into it stays inside it (straight out from near the tip of a narrow corner it stood out past
/// the other line as a spike).
fn in_wedge(d: f32, angle: f32) -> f32 {
    if angle >= 89.0 { f32::MAX } else { d.max(0.0) * angle.max(0.0).to_radians().tan() }
}

/// Join weight `add` (px) from the line at `p` (`inner` px from its edge) toward `n`, cut to the
/// paper across it: a corner fills up to the line across it and never grows on past that line. Where a line
/// splits round a sliver of paper (a strand drawn as two strokes, a gap in grainy ink), the two
/// sides meet at a sharp corner; near it they are one stroke, and the weight of one side went
/// through the other and stood out past it as a spike (user report, 2026-12-05).
fn open_across(a: &Analysis, p: (f32, f32), n: (f32, f32), inner: f32, add: f32) -> f32 {
    if add <= LEAST_ADD {
        return add;
    }
    let (w, h) = (a.w, a.h);
    let on_ink = |s: f32| {
        let (x, y) = (p.0 + n.0 * s, p.1 + n.1 * s);
        x >= 0.0 && y >= 0.0 && (x as usize) < w && (y as usize) < h && a.t.depth.get(y as usize * w + x as usize).is_some_and(|d| *d > 0.0)
    };
    // Out of the line's own ink, then across the paper to the next.
    let mut s = 0.0;
    while s < ACROSS_MAX && on_ink(s) {
        s += ACROSS_STEP;
    }
    let edge = s;
    // Ink running on past the line's own edge is another line it meets: stay inside that, a
    // pixel short of its far edge (the weight's soft rim would show past it). The line's own
    // half-width is the deepest ink right round `p`: the centre line is off the middle by up to a
    // pixel at each step of a slanting line, so the depth at one pixel took the line's own far
    // edge for another line's and cut the weight to a pixel there (slits in the outer outline:
    // user report, outertest 2).
    let inner = inner.max(ridge(a, p));
    if edge > inner + ACROSS_MERGED {
        return add.min((edge - inner - 1.0).max(0.0));
    }
    while s - edge <= add {
        if on_ink(s) {
            return add.min(s - edge);
        }
        s += ACROSS_STEP;
    }
    add
}


/// The deepest ink within a pixel of `p` (its line's half-width there), px.
fn ridge(a: &Analysis, p: (f32, f32)) -> f32 {
    let (cx, cy) = (p.0.round() as i64, p.1.round() as i64);
    let mut most = 0f32;
    for y in cy - 1..=cy + 1 {
        for x in cx - 1..=cx + 1 {
            if x >= 0 && y >= 0 && (x as usize) < a.w && (y as usize) < a.h
                && let Some(d) = a.t.depth.get(y as usize * a.w + x as usize)
            {
                most = most.max(*d);
            }
        }
    }
    most
}

/// How far `open_across` looks for the line's edge, px, and its step.
const ACROSS_MAX: f32 = 64.0;
const ACROSS_STEP: f32 = 0.5;
/// How far past a line's width and weight its join clips hold, px.
const CLIP_MARGIN: f32 = 4.0;
/// Ink this much past a line's half-width (px) is another line's.
/// How far past a line's edge the outer outline looks for the inside, px.
const OUTLINE_LOOK: f32 = 3.0;
/// The least window (points each way) the outline's sides are smoothed over.
const OUTLINE_BLEND: usize = 4;
/// A line runs along the outline when this share of it does.
const OUTLINE_SHARE: f32 = 0.5;
/// How far out from a line's edge the outline looks for the paper outside the inside, px: the
/// flats may run on past the line or stop short of it.
const OUTLINE_FAR: f32 = 16.0;
/// Paper closed in by the flats and the line art up to this many pixels counts as inside.
const OUTLINE_POCKET: usize = 600;
/// Corners sharper than this (degrees) are points the outline tapers into, whatever the Sharp
/// Corners setting (offset outward, it would round them off).
const OUTLINE_POINT: f32 = 75.0;
const ACROSS_MERGED: f32 = 1.5;

/// Draws the thicker lines into `grown` (coverage 0..=1 times the line's
/// tone), and, into `apart` when given, the outer outline alone.
fn draw_weight(a: &Analysis, alpha: &[u8], o: &LineWeightOptions, amount: Option<&[f32]>, inside: Option<&[f32]>, grown: &mut [f32], apart: Option<&mut [f32]>) {
    let (w, h) = (a.w, a.h);
    let strength = finite(o.strength, 4.0);
    let max_add = finite(o.max_add, 64.0) * strength;
    let outline = if inside.is_some() { finite(o.outline, 64.0) * strength } else { 0.0 };
    if max_add <= 0.0 && outline <= 0.0 {
        return;
    }
    let reach = finite(o.join_reach, 500.0).max(1.0);
    let end_keep = finite(o.end_keep, 500.0);
    let sharp = finite(o.sharp_angle, 180.0);
    let k = window(o);
    // A bend is measured over arms this long: pixel steps and small wobbles don't count.
    let scale = 10.0 + finite(o.smoothing, 1.0) * 30.0;
    // Paper areas, to tell a line's outside from its inside.
    let paper: Vec<bool> = a.t.depth.iter().map(|d| *d <= 0.0).collect();
    let (labels, sizes) = if o.grow == Side::Both { (Vec::new(), Vec::new()) } else { crate::segment::components(&paper, w, h) };
    let mut c = Ctx {
        a,
        alpha,
        o,
        strength,
        max_add,
        reach,
        end_keep,
        sharp,
        k,
        scale,
        labels,
        sizes,
        wedges: join_wedges(a),
        amount,
        inside: inside.filter(|_| outline > 0.0),
        outline,
        on_outline: Vec::new(),
        outline_nodes: Vec::new(),
        inside_lines: Vec::new(),
        outline_apart: outline > 0.0 && apart.is_some(),
    };
    if c.inside.is_some() {
        // How much of each line runs along the outline, and the joins on it.
        c.on_outline = a.branches.par_iter().map(|b| outline_share(&c, b)).collect();
        let mut nodes = vec![false; a.nodes.len()];
        for (b, share) in a.branches.iter().zip(&c.on_outline) {
            if *share >= OUTLINE_SHARE {
                for n in [b.start, b.end].into_iter().flatten() {
                    if let Some(v) = nodes.get_mut(n) {
                        *v = true;
                    }
                }
            }
        }
        c.outline_nodes = nodes;
        c.inside_lines = a.branches.par_iter().map(|b| runs_inside(&c, b)).collect();
    }
    // Each line's spans (worked out side by side), then drawn a band of rows at a time.
    let lines: Vec<Spans> = a.branches.par_iter().enumerate().filter_map(|(bi, b)| line_spans(&c, bi, b)).collect();
    paint(w, h, lines.iter().map(|(s, _, c)| (s.as_slice(), c.as_slice())).collect(), grown);
    if let Some(apart) = apart {
        paint(w, h, lines.iter().map(|(_, s, c)| (s.as_slice(), c.as_slice())).collect(), apart);
    }
}

/// Draws each line's spans (stopping at its clips) into `grown`, a band of rows at a time.
fn paint(w: usize, h: usize, lines: Vec<(&[Seg], &[Clip])>, grown: &mut [f32]) {
    let mut bands: Vec<Vec<(u32, u32)>> = vec![Vec::new(); h.div_ceil(BAND)];
    for (li, (segs, _)) in lines.iter().enumerate() {
        for (si, seg) in segs.iter().enumerate() {
            if let Some(rows) = span_rows(w, h, seg.0, seg.1) {
                for band in bands.iter_mut().take(rows.end() / BAND + 1).skip(rows.start() / BAND) {
                    band.push((li as u32, si as u32));
                }
            }
        }
    }
    grown.par_chunks_mut(w.max(1) * BAND).zip(&bands).enumerate().for_each(|(bn, (rows, list))| {
        for &(li, si) in list {
            if let Some((segs, clips)) = lines.get(li as usize)
                && let Some(seg) = segs.get(si as usize)
            {
                span(rows, w, h, bn * BAND, seg.0, seg.1, clips);
            }
        }
    });
}

/// The rows a span from `a` to `b` covers; `None` for one that draws nothing.
fn span_rows(w: usize, h: usize, a: (f32, f32), b: (f32, f32)) -> Option<std::ops::RangeInclusive<usize>> {
    if w == 0 || h == 0 || !(a.0.is_finite() && a.1.is_finite() && b.0.is_finite() && b.1.is_finite()) {
        return None;
    }
    let pad = SPAN_HALF + 1.0;
    let (x0, x1) = ((a.0.min(b.0) - pad).floor().max(0.0) as usize, ((a.0.max(b.0) + pad).ceil().max(0.0) as usize).min(w - 1));
    let (y0, y1) = ((a.1.min(b.1) - pad).floor().max(0.0) as usize, ((a.1.max(b.1) + pad).ceil().max(0.0) as usize).min(h - 1));
    if x1.saturating_sub(x0) > 1024 || y1.saturating_sub(y0) > 1024 || y0 > y1 {
        return None;
    }
    Some(y0..=y1)
}

/// What drawing the lines needs, alike for each.
struct Ctx<'a> {
    a: &'a Analysis,
    alpha: &'a [u8],
    o: &'a LineWeightOptions,
    strength: f32,
    max_add: f32,
    reach: f32,
    end_keep: f32,
    sharp: f32,
    k: usize,
    scale: f32,
    labels: Vec<u32>,
    sizes: Vec<usize>,
    wedges: Vec<Wedges>,
    /// How much of the weight each pixel's lines gain, 0..=1 (`None`: all of it).
    amount: Option<&'a [f32]>,
    /// The inside the outer outline goes round (`None`: no outline).
    inside: Option<&'a [f32]>,
    /// The outline's weight, px.
    outline: f32,
    /// Each branch's share of points along the outline.
    on_outline: Vec<f32>,
    /// The nodes an outline branch ends at.
    outline_nodes: Vec<bool>,
    /// Each branch runs mostly inside (a line leaving the outline into the middle, not out).
    inside_lines: Vec<bool>,
    /// The outline is drawn a second time on its own, where solid black doesn't hold it back.
    outline_apart: bool,
}

impl Ctx<'_> {
    /// The size of the paper area at (x, y): `usize::MAX` off the image, 0 on ink.
    fn area_at(&self, x: f32, y: f32) -> usize {
        let (w, h) = (self.a.w, self.a.h);
        if x < 0.0 || y < 0.0 || x as usize >= w || y as usize >= h {
            return usize::MAX;
        }
        self.labels.get(y as usize * w + x as usize).and_then(|&l| if l == 0 { None } else { self.sizes.get(l as usize) }).copied().unwrap_or(0)
    }
}

/// One span across a thicker line: its left and right edge.
type Seg = ((f32, f32), (f32, f32));

/// Rows of `grown` drawn by one worker.
const BAND: usize = 32;

/// Which side(s) of each point of `b` face out of the inside the outer outline goes round
/// (1 left / right, 0 not), smoothed along the line so the outline comes and goes gently;
/// `None` without an outline. Only a line with the inside close by on one side and the outside
/// on the other is on the outline (a line out on the paper, both sides outside, is not). The
/// flats needn't meet the line exactly: they may stop a few pixels short of it or run on past
/// it (user report: parts of the outline got none).
fn outer_sides(c: &Ctx, b: &Branch, normals: &[(f32, f32)]) -> Option<(Vec<f32>, Vec<f32>)> {
    let inside = c.inside?;
    let m = b.pos.len();
    let (mut l, mut r) = (vec![0f32; m], vec![0f32; m]);
    for i in 0..m {
        let Sides { near: (nl, nr), far: (fl, fr) } = sides(c, inside, b, i, normals[i]);
        // One side reaches the paper, the other side is inside close by.
        if fl >= 0.5 && nr <= 0.5 && fl - fr >= 0.5 {
            l[i] = 1.0;
        } else if fr >= 0.5 && nl <= 0.5 && fr - fl >= 0.5 {
            r[i] = 1.0;
        }
    }
    let k = c.k.max(OUTLINE_BLEND);
    smooth(&mut l, b.closed, k);
    smooth(&mut r, b.closed, k);
    Some((l, r))
}

/// The share of each side (left, right) of point `i` of `b` that is outside `inside`: just past
/// the line's edge (`near`: is the inside there?) and on out to [`OUTLINE_FAR`] (`far`: is the
/// paper there?), up to the next ink (across a narrow point, the line on its other side).
fn sides(c: &Ctx, inside: &[f32], b: &Branch, i: usize, n: (f32, f32)) -> Sides {
    let (w, h) = (c.a.w, c.a.h);
    let (x, y) = b.pos[i];
    let depth = b.px.get(i).and_then(|&q| c.a.t.depth.get(q)).copied().unwrap_or(1.0);
    let ink_at = |d: f32| {
        let (px, py) = (x + n.0 * d, y + n.1 * d);
        px >= 0.0 && py >= 0.0 && (px as usize) < w && (py as usize) < h && c.a.t.depth.get(py as usize * w + px as usize).is_some_and(|v| *v > 0.0)
    };
    // Each side's own edge, stepped out to: the centre line runs up to a pixel off the middle of
    // the line, so the depth at its pixel fell short on the far side, the look started on the
    // line's own ink and found no paper, and the outline dropped there for a stretch (it pulled
    // in near joins and came back square: user report, outertest 2). No further than a little
    // past the line's half-width: through a heavy shape beside it, the paper beyond would look
    // like this side's.
    let reach = depth.max(ridge(c.a, (x, y))) + 1.5;
    let edge = |sign: f32| {
        let mut s = depth;
        while s < reach && ink_at(s * sign) {
            s += 0.5;
        }
        s
    };
    let outside = |sign: f32, from: f32, to: f32| -> f32 {
        let (mut out, mut all) = (0usize, 0usize);
        let mut d = from;
        while d <= to {
            let (px, py) = (x + n.0 * d * sign, y + n.1 * d * sign);
            let on = px >= 0.0 && py >= 0.0 && (px as usize) < w && (py as usize) < h;
            let q = if on { py as usize * w + px as usize } else { usize::MAX };
            if c.a.t.depth.get(q).is_some_and(|v| *v > 0.0) {
                break;
            }
            all += 1;
            // Off the image counts as outside.
            out += usize::from(inside.get(q).is_none_or(|v| *v <= 0.5));
            d += 1.0;
        }
        out as f32 / all.max(1) as f32
    };
    let near = |sign: f32| outside(sign, edge(sign) + 0.5, edge(sign) + OUTLINE_LOOK * 2.0);
    let far = |sign: f32| outside(sign, edge(sign) + 1.0, edge(sign) + OUTLINE_FAR);
    Sides { near: (near(1.0), near(-1.0)), far: (far(1.0), far(-1.0)) }
}

/// What [`sides`] finds.
struct Sides {
    near: (f32, f32),
    far: (f32, f32),
}

/// The outer outline's weight at point `i` of branch `bi` (left, right): on its outer side
/// (`outer`, from [`outer_sides`]), heavier away from the light and swelling along the line as
/// asked, and on a line leaving it into the inside, both sides, fading along it. Tapers into
/// free ends and points (`tip`: how far each side's nearest is). Stops at the ink across it,
/// as join weight does.
#[allow(clippy::too_many_arguments)]
fn outline_at(c: &Ctx, bi: usize, b: &Branch, i: usize, outer: Option<&(Vec<f32>, Vec<f32>)>, n: (f32, f32), inner: f32, tip: (f32, f32)) -> OutlineAt {
    let mut at = OutlineAt::default();
    if c.outline <= 0.0 {
        return at;
    }
    let o = c.o;
    let p = b.pos[i];
    let (mut ol, mut or) = outer.map_or((0.0, 0.0), |(ol, or)| (ol[i] * c.outline, or[i] * c.outline));
    if ol > 0.0 || or > 0.0 {
        // Heavier on the side away from the light.
        let shade = finite(o.outline_shade, 1.0).clamp(0.0, 1.0);
        if shade > 0.0 {
            let a = if o.outline_light.is_finite() { o.outline_light.to_radians() } else { 0.0 };
            let toward = n.0 * a.cos() - n.1 * a.sin();
            ol *= (1.0 - shade * toward).max(0.0);
            or *= (1.0 + shade * toward).max(0.0);
        }
        // Swelling and thinning along the line (by where it is, so it runs on across joins).
        let vary = finite(o.outline_vary, 1.0).clamp(0.0, 1.0);
        if vary > 0.0 {
            let len = finite(o.outline_vary_length, 5000.0).max(4.0);
            let f = (1.0 + vary * swell(p.0 / len, p.1 / len)).max(0.0);
            ol *= f;
            or *= f;
        }
    }
    let (outer_l, outer_r) = (ol, or);
    let along = c.on_outline.get(bi).is_some_and(|s| *s >= OUTLINE_SHARE);
    let inward = finite(c.o.outline_inward, 1.0).clamp(0.0, 1.0) * c.outline;
    if !along && inward > 0.0 && c.inside_lines.get(bi).copied().unwrap_or(false) {
        let reach = finite(c.o.outline_reach, 2000.0).max(1.0);
        let at_outline = |n: Option<usize>| n.and_then(|n| c.outline_nodes.get(n)).copied().unwrap_or(false);
        let s = b.arc.get(i).copied().unwrap_or(0.0);
        let mut f = 0f32;
        if at_outline(b.start) {
            f = f.max(falloff(s / reach));
        }
        if at_outline(b.end) {
            f = f.max(falloff((b.len() - s) / reach));
        }
        ol += inward * f;
        or += inward * f;
    }
    // Into points and free ends it tapers to nothing, straight-sided.
    let taper = finite(o.outline_taper, 500.0);
    let (fl, fr) = if taper > 0.0 { ((tip.0 / taper).clamp(0.0, 1.0), (tip.1 / taper).clamp(0.0, 1.0)) } else { (1.0, 1.0) };
    (ol, or) = (ol * fl, or * fr);
    // On the outer side, ink running on past the line's own edge is the outline's own (a line
    // drawn along a hatched or heavy shape: the centre line runs through the two together): the
    // outline goes on round its outer edge, as heavy, rather than stopping in it (user report,
    // outertest 2: it pulled in under a hatched sleeve).
    let side = |v: f32, n: (f32, f32), outer: bool| -> (f32, f32) {
        if v <= 0.0 {
            (0.0, 0.0)
        } else if outer {
            past_own_ink(c.a, p, n, inner, v)
        } else {
            (open_across(c.a, p, n, inner, v), 0.0)
        }
    };
    let ((al, xl), (ar, xr)) = (side(ol, n, outer_l > 0.0), side(or, (-n.0, -n.1), outer_r > 0.0));
    at.all = (al + xl, ar + xr);
    at.outer = ((outer_l * fl).min(al) + xl, (outer_r * fr).min(ar) + xr);
    at.cut = (al < ol, ar < or);
    at
}

/// Outline weight `add` (px) from the line at `p` (`inner` px from its edge) toward `n`, on the
/// outline's outer side: (what is added past the ink, how much further out the ink there runs
/// than the line's own edge). Stops at the ink across the paper, as [`open_across`].
fn past_own_ink(a: &Analysis, p: (f32, f32), n: (f32, f32), inner: f32, add: f32) -> (f32, f32) {
    let (w, h) = (a.w, a.h);
    let on_ink = |s: f32| {
        let (x, y) = (p.0 + n.0 * s, p.1 + n.1 * s);
        x >= 0.0 && y >= 0.0 && (x as usize) < w && (y as usize) < h && a.t.depth.get(y as usize * w + x as usize).is_some_and(|d| *d > 0.0)
    };
    let mut s = 0.0;
    while s < ACROSS_MAX && on_ink(s) {
        s += ACROSS_STEP;
    }
    let edge = s;
    let inner = inner.max(ridge(a, p));
    let mut extra = 0.0;
    if edge > inner + ACROSS_MERGED {
        // Ink about a line's width more is the shape the line runs along; more than that is
        // another line leaving it (a T's stem): stay inside that, as join weight does.
        if edge - inner > (inner * 2.0).max(4.0) {
            return (add.min((edge - inner - 1.0).max(0.0)), 0.0);
        }
        extra = edge - inner;
    }
    while s - edge <= add {
        if on_ink(s) {
            return (add.min(s - edge), extra);
        }
        s += ACROSS_STEP;
    }
    (add, extra)
}

/// The outer outline's weight at one point of a line, (left, right) px.
#[derive(Default)]
struct OutlineAt {
    /// All of it.
    all: (f32, f32),
    /// Only what goes round the outside (not lines leaving it for the inside): this runs on
    /// past solid black.
    outer: (f32, f32),
    /// Where it was cut short by the ink across it.
    cut: (bool, bool),
}

/// Smooth value noise, -1..=1, changing over about one unit.
fn swell(x: f32, y: f32) -> f32 {
    let at = |x: f32, y: f32| -> f32 {
        let (xi, yi) = (x.floor(), y.floor());
        let (fx, fy) = (smoothstep(x - xi), smoothstep(y - yi));
        let corner = |dx: f32, dy: f32| -> f32 {
            let mut v = ((xi + dx) as i32 as u32).wrapping_mul(0x9E37_79B1) ^ ((yi + dy) as i32 as u32).wrapping_mul(0x85EB_CA77);
            v ^= v >> 15;
            v = v.wrapping_mul(0x2C1B_3C6D);
            v ^= v >> 12;
            (v & 0xFFFF) as f32 / 32767.5 - 1.0
        };
        let top = corner(0.0, 0.0) + (corner(1.0, 0.0) - corner(0.0, 0.0)) * fx;
        let bottom = corner(0.0, 1.0) + (corner(1.0, 1.0) - corner(0.0, 1.0)) * fx;
        top + (bottom - top) * fy
    };
    ((at(x, y) + at(x * 2.3 + 17.0, y * 2.3 + 5.0) * 0.5) / 1.5).clamp(-1.0, 1.0)
}

/// Whether most of `b` runs through the outline's area with the inside on both sides (a line
/// leaving the outline for the middle; not the outline's own ink running out to a point).
fn runs_inside(c: &Ctx, b: &Branch) -> bool {
    let Some(inside) = c.inside else { return false };
    if b.pos.is_empty() {
        return false;
    }
    let l = arm(b);
    let n = (0..b.pos.len())
        .filter(|&i| {
            let Sides { far: (fl, fr), .. } = sides(c, inside, b, i, normal(b, i, l));
            fl < 0.5 && fr < 0.5
        })
        .count();
    n * 2 > b.pos.len()
}

/// The share of `b`'s points on the outer outline (0 for anything but a line).
fn outline_share(c: &Ctx, b: &Branch) -> f32 {
    if b.class != Class::Line || b.pos.is_empty() {
        return 0.0;
    }
    let l = arm(b);
    let normals: Vec<(f32, f32)> = (0..b.pos.len()).map(|i| normal(b, i, l)).collect();
    outer_sides(c, b, &normals).map_or(0.0, |(l, r)| l.iter().zip(&r).filter(|(a, b)| a.max(**b) >= 0.5).count() as f32 / b.pos.len() as f32)
}

/// The spans that draw line `b` (branch `bi`) thicker; those that draw its outer outline alone
/// (only when [`Ctx::outline_apart`]); and where they stop at its joins. `None` for a branch
/// that isn't a line.
fn line_spans(c: &Ctx, bi: usize, b: &Branch) -> Option<Spans> {
    let Ctx { a, alpha, o, strength, max_add, reach, end_keep, sharp, k, scale, .. } = *c;
    let (w, h) = (a.w, a.h);
    let wedges = &c.wedges;
    let area_at = |x: f32, y: f32| c.area_at(x, y);
    if b.class != Class::Line {
        return None;
    }
    let m = b.pos.len();
    if m == 0 {
        return None;
    }
    let l = arm(b);
    let total = b.len();
    let cs = corners(b);
    // A corner's weight fades out before the next corner along (a small star's sides would
    // otherwise thicken all along).
    let corner_reach: Vec<f32> = cs
        .iter()
        .map(|c| cs.iter().filter(|o| o.at != c.at).map(|o| arc_between(b, c.at, o.at) * 0.8).fold(reach, f32::min).max(1.0))
        .collect();
    let free = |n: Option<usize>| n.and_then(|n| a.nodes.get(n)).is_some_and(|n| !n.junction);
    let ends = wedges.get(bi).copied().unwrap_or([None, None]);
    // A thin line doesn't grow into a heavy one.
    let most = max_add.min((b.width * MOST_OF_WIDTH).max(1.0) * strength);
    let clips = join_clips(a, b, ends, b.width + most + CLIP_MARGIN);
    let mut left = vec![0f32; m];
    let mut right = vec![0f32; m];
    // The outer outline's share of them.
    let (mut oleft, mut oright) = (vec![0f32; m], vec![0f32; m]);
    let normals: Vec<(f32, f32)> = (0..m).map(|i| normal(b, i, l)).collect();
    // The outer outline: each point's outer side(s).
    let outer = outer_sides(c, b, &normals);
    // Where join weight was cut short by the ink across it, the most added there (smoothing must
    // not carry its neighbours' weight back over that line).
    let mut cut = vec![(f32::MAX, f32::MAX); m];
    let mut ocut = vec![(f32::MAX, f32::MAX); m];
    let point_taper = finite(o.point_taper, 500.0);
    for i in 0..m {
        let s = b.arc[i];
        let n = normals[i];
        // Joins at the branch's ends, and its own corners: into the corner only.
        let join = finite(o.joins, 1.0) * max_add;
        let AtCorners { jl: wl, jr: wr, point, tip } = into_corners(b, i, ends, &cs, &corner_reach, reach, sharp, join);
        // Into the corner and no further: stops at the ink across it.
        let inner = b.px.get(i).and_then(|&q| a.t.depth.get(q)).copied().unwrap_or(1.0);
        let (jl, jr) = (open_across(a, b.pos[i], n, inner, wl), open_across(a, b.pos[i], (-n.0, -n.1), inner, wr));
        let near_point = if point == f32::MAX {
            1.0
        } else {
            let pt = if point_taper > 0.0 { (point / point_taper).clamp(0.0, 1.0) } else { 1.0 };
            smoothstep(point / (l * 3.0)).min(pt)
        };
        // Straight lines: on the side Grow says.
        let straight = finite(o.straight, 1.0) * max_add * near_point;
        let (x, y) = b.pos[i];
        let grow_side = match o.grow {
            Side::Both => 0.0,
            g => {
                let r = (b.px.get(i).and_then(|&q| a.t.depth.get(q)).copied().unwrap_or(1.0) - 0.5).max(0.5);
                let off = r + 2.0;
                let (pl, pr) = (area_at(x + n.0 * off, y + n.1 * off), area_at(x - n.0 * off, y - n.1 * off));
                let toward_larger = if pl >= pr { 1.0 } else { -1.0 };
                if pl == pr { 0.0 } else if g == Side::Outward { toward_larger } else { -toward_larger }
            }
        };
        // Curves: the turn over long arms, where it is spread along them (a round bend, not a
        // corner: a third of the arms turns about a third as much); not near a sharp point.
        let long = scale.max(l * 3.0);
        let t = turn(b, i, long);
        let part = turn(b, i, long / 3.0);
        let round = if t.abs() < 1.0 { 0.0 } else { (1.5 * (1.0 - part / t)).clamp(0.0, 1.0) };
        let bend = finite(o.curves, 1.0) * max_add * (t.abs() / 60.0).clamp(0.0, 1.0) * round * near_point;
        let inside = if t >= 0.0 { 1.0 } else { -1.0 };
        let bend_side = match o.curve_side {
            Side::Both => 0.0,
            Side::Inward => inside,
            Side::Outward => -inside,
        };
        let (sl, sr) = share(grow_side, straight);
        let (bl, br) = share(bend_side, bend);
        // Ends keep their shape.
        let mut keep = 1.0f32;
        if end_keep > 0.0 {
            if free(b.start) {
                keep = keep.min(smoothstep(s / end_keep));
            }
            if free(b.end) {
                keep = keep.min(smoothstep((total - s) / end_keep));
            }
        }
        // The outline has its own taper into ends and points.
        let free_at = |end: Option<usize>, d: f32| if free(end) { d } else { f32::MAX };
        let ends_at = free_at(b.start, s).min(free_at(b.end, total - s));
        let OutlineAt { all: (ol, or), outer: (oo_l, oo_r), cut: (cl, cr) } = outline_at(c, bi, b, i, outer.as_ref(), n, inner, (tip.0.min(ends_at), tip.1.min(ends_at)));
        left[i] = (sl + bl + jl).min(most) * keep + ol;
        right[i] = (sr + br + jr).min(most) * keep + or;
        (oleft[i], oright[i]) = (oo_l, oo_r);
        cut[i] = (if jl < wl || cl { left[i] } else { f32::MAX }, if jr < wr || cr { right[i] } else { f32::MAX });
        ocut[i] = (if cl { oo_l } else { f32::MAX }, if cr { oo_r } else { f32::MAX });
    }
    let settle = |left: &mut [f32], right: &mut [f32], cut: &[(f32, f32)]| {
        smooth(left, b.closed, k);
        smooth(right, b.closed, k);
        for ((l, r), c) in left.iter_mut().zip(right.iter_mut()).zip(cut) {
            *l = l.min(c.0);
            *r = r.min(c.1);
        }
        if let Some(amount) = c.amount {
            for (i, p) in b.pos.iter().enumerate() {
                let (x, y) = (p.0.round().clamp(0.0, (w - 1) as f32) as usize, p.1.round().clamp(0.0, (h - 1) as f32) as usize);
                let f = amount.get(y * w + x).copied().filter(|v| v.is_finite()).unwrap_or(1.0).clamp(0.0, 1.0);
                left[i] *= f;
                right[i] *= f;
            }
        }
    };
    settle(&mut left, &mut right, &cut);
    let apart = c.outline_apart && oleft.iter().chain(&oright).any(|v| *v > LEAST_ADD);
    if apart {
        settle(&mut oleft, &mut oright, &ocut);
    }
    // The line's own half-width, smoothed too (the distance to the paper steps by pixels).
    // Half the line's true width (its ink summed across it, so its soft edge counts as it
    // covers), smoothed; never wider than the ink there, so a round end's spans stay inside
    // its cap. Where nothing is added the outline lands on the line's own edge.
    let deep: Vec<f32> = b.px.iter().map(|&q| a.t.depth.get(q).copied().unwrap_or(1.0)).collect();
    let mut half: Vec<f32> = (0..m).map(|i| across(alpha, w, h, b.pos[i], normals[i], deep[i] + 1.5) * 0.5).collect();
    smooth(&mut half, b.closed, k);
    for (r, d) in half.iter_mut().zip(&deep) {
        *r = r.min(*d).max(0.25);
    }

    let segs = |left: &[f32], right: &[f32]| -> Vec<Seg> {
        // The outline each side, one point per centre-line point.
        let edge = |i: usize| -> ((f32, f32), (f32, f32)) {
            let (p, n, r) = (b.pos[i], normals[i], half.get(i).copied().unwrap_or(0.5));
            // Less the spans' own thickness, so the outline lands where it should. Weight on one
            // side only starts a pixel inside that side's edge (the line's own ink covers the
            // rest): where two lines run together into a point the centre line crosses the
            // sliver between them, and filling it would blunt the point.
            let out = |v: f32| (r + v - SPAN_HALF).max(0.0);
            let within = -(r - 1.0).max(0.0);
            let (gl, gr) = match (left[i] > LEAST_ADD, right[i] > LEAST_ADD) {
                (true, false) => (out(left[i]), within),
                (false, true) => (within, out(right[i])),
                _ => (out(left[i]), out(right[i])),
            };
            ((p.0 + n.0 * gl, p.1 + n.1 * gl), (p.0 - n.0 * gr, p.1 - n.1 * gr))
        };
        let grows = |i: usize| left[i] + right[i] > LEAST_ADD;
        let steps = if b.closed { m } else { m - 1 };
        let mut segs = Vec::new();
        for i in 0..steps.max(1) {
            let j = (i + 1) % m;
            if !grows(i) && !grows(j) {
                continue;
            }
            let ((l0, r0), (l1, r1)) = (edge(i), edge(j));
            // Spans across the line close enough together to leave no gaps.
            let n = (dist(l0, l1).max(dist(r0, r1)) / SPAN_STEP).ceil().clamp(1.0, 64.0) as usize;
            for s in 0..n {
                let t = s as f32 / n as f32;
                let lerp = |a: (f32, f32), b: (f32, f32)| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                segs.push((lerp(l0, l1), lerp(r0, r1)));
            }
            if j == m - 1 && !b.closed {
                segs.push((l1, r1));
            }
        }
        segs
    };
    Some((segs(&left, &right), if apart { segs(&oleft, &oright) } else { Vec::new() }, clips))
}

/// One line's spans, its outer outline's alone, and its join clips.
type Spans = (Vec<Seg>, Vec<Seg>, Vec<Clip>);

fn unit(x: f32, y: f32) -> (f32, f32) {
    let l = x.hypot(y);
    if l > 1e-6 { (x / l, y / l) } else { (1.0, 0.0) }
}

/// Arc length between two indices of a branch (the shorter way round a closed one).
fn arc_between(b: &Branch, i: usize, j: usize) -> f32 {
    let (a, c) = (b.arc.get(i).copied().unwrap_or(0.0), b.arc.get(j).copied().unwrap_or(0.0));
    let d = (a - c).abs();
    if b.closed { d.min(b.len() - d) } else { d }
}

/// A small running mean along a branch, so the width changes smoothly.
fn smooth(v: &mut [f32], closed: bool, k: usize) {
    let m = v.len();
    if m < 3 {
        return;
    }
    let src = v.to_vec();
    let k = k as i64;
    for (i, out) in v.iter_mut().enumerate() {
        let (mut s, mut c) = (0.0, 0.0);
        for d in -k..=k {
            let j = i as i64 + d;
            let j = if closed { j.rem_euclid(m as i64) as usize } else if j < 0 || j >= m as i64 { continue } else { j as usize };
            s += src[j];
            c += 1.0;
        }
        *out = s / c;
    }
}

/// One span across the thicker line, from its left edge `a` to its right edge `b`: coverage
/// within [`SPAN_HALF`] of the segment, kept to the front of each `clips` (a
/// point and the unit direction that is the front). `rows` holds the image's rows from `row0`.
fn span(rows: &mut [f32], w: usize, h: usize, row0: usize, a: (f32, f32), b: (f32, f32), clips: &[Clip]) {
    let Some(ys) = span_rows(w, h, a, b) else { return };
    let pad = SPAN_HALF + 1.0;
    let (x0, x1) = ((a.0.min(b.0) - pad).floor().max(0.0) as usize, ((a.0.max(b.0) + pad).ceil().max(0.0) as usize).min(w - 1));
    let last = row0 + rows.len() / w.max(1);
    for y in (*ys.start()).max(row0)..=(*ys.end()).min(last.saturating_sub(1)) {
        for x in x0..=x1 {
            let p = (x as f32, y as f32);
            let d = seg_dist(p, a, b);
            let behind = clips
                .iter()
                .filter(|(o, _, near)| (p.0 - o.0).hypot(p.1 - o.1) <= *near)
                .map(|(o, u, _)| (p.0 - o.0) * u.0 + (p.1 - o.1) * u.1)
                .fold(f32::MAX, f32::min);
            let cov = (SPAN_HALF + 0.5 - d).clamp(0.0, 1.0) * (behind + 0.5).clamp(0.0, 1.0);
            if let Some(g) = rows.get_mut((y - row0) * w + x)
                && cov > *g
            {
                *g = cov;
            }
        }
    }
}

/// The ink summed across a line at `p` along unit `n`, out to `reach` either side: its width, px.
fn across(alpha: &[u8], w: usize, h: usize, p: (f32, f32), n: (f32, f32), reach: f32) -> f32 {
    let sample = |x: f32, y: f32| -> f32 {
        if !(x.is_finite() && y.is_finite()) || x < 0.0 || y < 0.0 || x > (w - 1) as f32 || y > (h - 1) as f32 {
            return 0.0;
        }
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |x: usize, y: usize| f32::from(alpha.get(y * w + x).copied().unwrap_or(0)) / 255.0;
        let top = at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx;
        let bottom = at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx;
        top * (1.0 - fy) + bottom * fy
    };
    if w == 0 || h == 0 {
        return 0.0;
    }
    let steps = (reach / 0.25).ceil().clamp(1.0, 400.0) as i32;
    let mut sum = 0.0;
    for s in -steps..=steps {
        let t = s as f32 * 0.25;
        sum += sample(p.0 + n.0 * t, p.1 + n.1 * t);
    }
    sum * 0.25
}

/// Distance from `p` to the segment `a`–`b`.
fn seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 1e-9 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

/// Calls `f` on every pixel within `r` of `c`.
fn disc<T>(buf: &mut [T], w: usize, h: usize, c: (f32, f32), r: f32, mut f: impl FnMut(&mut T)) {
    if w == 0 || h == 0 || !r.is_finite() || !c.0.is_finite() || !c.1.is_finite() {
        return;
    }
    let (x0, x1) = ((c.0 - r).floor().max(0.0) as usize, ((c.0 + r).ceil().max(0.0) as usize).min(w - 1));
    let (y0, y1) = ((c.1 - r).floor().max(0.0) as usize, ((c.1 + r).ceil().max(0.0) as usize).min(h - 1));
    for y in y0..=y1 {
        for x in x0..=x1 {
            if (x as f32 - c.0).hypot(y as f32 - c.1) <= r
                && let Some(p) = buf.get_mut(y * w + x)
            {
                f(p);
            }
        }
    }
}

mod thinning;
pub use thinning::{LineThinOptions, line_thin};

#[cfg(test)]
mod tests;

/// The web build has no threads: the same calls, run in order.
#[cfg(target_arch = "wasm32")]
mod seq {
    pub trait SeqSlice<T> {
        fn par_iter(&self) -> std::slice::Iter<'_, T>;
        fn par_iter_mut(&mut self) -> std::slice::IterMut<'_, T>;
        fn par_chunks_mut(&mut self, n: usize) -> std::slice::ChunksMut<'_, T>;
    }
    impl<T> SeqSlice<T> for [T] {
        fn par_iter(&self) -> std::slice::Iter<'_, T> {
            self.iter()
        }
        fn par_iter_mut(&mut self) -> std::slice::IterMut<'_, T> {
            self.iter_mut()
        }
        fn par_chunks_mut(&mut self, n: usize) -> std::slice::ChunksMut<'_, T> {
            self.chunks_mut(n)
        }
    }
    pub trait SeqRange: Sized {
        fn into_par_iter(self) -> Self {
            self
        }
    }
    impl SeqRange for std::ops::Range<usize> {}
}
