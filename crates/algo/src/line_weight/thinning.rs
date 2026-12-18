//! Line Thinning: Line Weight's opposite (user request, 2026-12-07). Line art drawn with one
//! width throughout (a mouse, a pen with no pressure) is made thinner, the thick lines most and
//! the thin ones less or not at all, and its free line ends taper as a pressure stroke's do.
//! Where lines meet they can stay heavier, and screentone dots, solid black and (optionally)
//! hatching are left alone.
//!
//! The line art is traced as Line Weight traces it ([`super::analyse`]). Each pixel of a line
//! belongs to the nearest point of its centre line, and that point says how far the line's edge
//! moves in there: the line is eroded from both sides by that much, so its own edge (wobbles,
//! grain, soft edge) is kept and only moved inward. The result is a mask of how much of each
//! pixel's ink goes (0..=255): the thinned line art is the line art times one minus it.

use std::collections::VecDeque;

#[cfg(target_arch = "wasm32")]
use super::seq::*;
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;

use super::{Branch, Class, INK, LineWeightOptions, Node, analyse, finite, neighbours8, smooth, smoothstep, window};

/// The settings (sizes in pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineThinOptions {
    /// How much thinner the lines get at most, px of width (both sides together).
    pub amount: f32,
    /// A line never loses more than this share of its width, 0..=1.
    pub most: f32,
    /// Lines this thin or thinner are left as they are, px.
    pub min_width: f32,
    /// Lines this wide or wider get all of `amount`; thinner ones (down to `min_width`) less, px.
    pub full_width: f32,
    /// -1..=1: how the thinning eases off between the two widths. 0 evenly; above 0 the thick
    /// lines take most of it; below 0 thinner lines take nearly as much.
    pub curve: f32,
    /// Free line ends taper over this length, px (0: no taper).
    pub end_taper: f32,
    /// 0..=1: how thin a tip gets (1: to a point).
    pub end_thin: f32,
    /// 0..=1: how much of the thinning is kept off joins, so lines stay heavier where they meet.
    pub keep_joins: f32,
    /// How far along the lines that fades out, px.
    pub join_reach: f32,
    /// 0..=1: how much pixel steps are smoothed away along a line.
    pub smoothing: f32,
    /// Leave hatching (short, parallel strokes) alone; how readily strokes count as it, 0..=1.
    pub skip_hatching: bool,
    pub hatching_sensitivity: f32,
    pub skip_cross_hatching: bool,
    /// Leave screentone dots and specks alone.
    pub skip_tone: bool,
    /// Leave solid black (ink wider than `solid_width`) alone.
    pub skip_solid: bool,
    pub solid_width: f32,
}

impl Default for LineThinOptions {
    fn default() -> Self {
        LineThinOptions {
            amount: 2.0,
            most: 0.6,
            min_width: 1.5,
            full_width: 8.0,
            curve: 0.0,
            end_taper: 16.0,
            end_thin: 0.8,
            keep_joins: 0.5,
            join_reach: 12.0,
            smoothing: 0.5,
            skip_hatching: false,
            hatching_sensitivity: 0.5,
            skip_cross_hatching: false,
            skip_tone: true,
            skip_solid: true,
            solid_width: 18.0,
        }
    }
}

impl LineThinOptions {
    /// The tracing and sorting settings Line Weight's analysis takes.
    fn analysis(&self) -> LineWeightOptions {
        LineWeightOptions {
            smoothing: self.smoothing,
            skip_hatching: self.skip_hatching,
            hatching_sensitivity: self.hatching_sensitivity,
            skip_cross_hatching: self.skip_cross_hatching,
            skip_tone: self.skip_tone,
            skip_solid: self.skip_solid,
            solid_width: self.solid_width,
            // Width is this module's to judge, line by line.
            min_width: 0.0,
            ..LineWeightOptions::default()
        }
    }

    /// The share (0..=1) of `amount` a line `width` px wide gets.
    fn share(&self, width: f32) -> f32 {
        let lo = finite(self.min_width, 64.0);
        let hi = finite(self.full_width, 200.0).max(lo + 0.01);
        if width <= lo {
            return 0.0;
        }
        let t = ((width - lo) / (hi - lo)).clamp(0.0, 1.0);
        t.powf(3f32.powf(self.curve.clamp(-1.0, 1.0)))
    }
}

/// No pixel belongs to a centre line.
const NONE: u32 = u32::MAX;

/// How many times each ink pixel's erosion is averaged with its neighbours' (about 2 px of
/// blending).
const BLEND_PASSES: usize = 6;

/// How much of each pixel's ink Line Thinning takes away from `alpha` (line art coverage,
/// row-major `w` × `h`), 0..=255; `amount` (the same size, 0..=1, when given) scales it where it
/// is less than 1 (a layer's second mask: grey thins less, black not at all). `None` for a bad
/// size.
pub fn line_thin(alpha: &[u8], w: usize, h: usize, o: &LineThinOptions, amount: Option<&[f32]>) -> Option<Vec<u8>> {
    let a = analyse(alpha, w, h, &o.analysis())?;
    let n = w * h;
    let amount = amount.filter(|v| v.len() == n);
    // Each centre-line point's erosion, px, flattened: `first[b]` is branch b's first point.
    let mut first = Vec::with_capacity(a.branches.len());
    let mut erode: Vec<f32> = Vec::new();
    let k = window(&o.analysis());
    for b in &a.branches {
        first.push(erode.len());
        erode.extend(branch_erosion(b, &a.nodes, &a.t.depth, o, k));
    }
    if erode.iter().all(|e| *e <= 0.0) {
        return Some(vec![0; n]);
    }
    // Each ink pixel belongs to the nearest centre-line point (the nearest by steps through the
    // ink, faint edge pixels included).
    let mut owner = vec![NONE; n];
    let mut queue = VecDeque::new();
    for (bi, b) in a.branches.iter().enumerate() {
        for (j, &i) in b.px.iter().enumerate() {
            if let Some(p) = owner.get_mut(i) {
                *p = (first[bi] + j) as u32;
                queue.push_back(i);
            }
        }
    }
    while let Some(i) = queue.pop_front() {
        let Some(&from) = owner.get(i) else { continue };
        for j in neighbours8(i, w, h).into_iter().flatten() {
            if alpha.get(j).is_some_and(|&v| v > 0)
                && let Some(p) = owner.get_mut(j).filter(|p| **p == NONE)
            {
                *p = from;
                queue.push_back(j);
            }
        }
    }
    // Each ink pixel's erosion is its centre-line point's, blended a little with its
    // neighbours' through the ink: where the pixels of two branches meet (at a join) each took
    // its own branch's, and the edge stepped there.
    let on: Vec<bool> = (0..n).map(|i| owner[i] != NONE && alpha.get(i).is_some_and(|&v| v > 0)).collect();
    let mut e: Vec<f32> = (0..n).map(|i| if on[i] { erode.get(owner[i] as usize).copied().unwrap_or(0.0) } else { 0.0 }).collect();
    let ink: Vec<usize> = (0..n).filter(|&i| on[i]).collect();
    for _ in 0..BLEND_PASSES {
        let next: Vec<f32> = ink
            .par_iter()
            .map(|&i| {
                let (mut sum, mut k) = (e[i], 1.0);
                for j in neighbours8(i, w, h).into_iter().flatten() {
                    if on[j] {
                        sum += e[j];
                        k += 1.0;
                    }
                }
                sum / k
            })
            .collect();
        for (&i, v) in ink.iter().zip(next) {
            e[i] = v;
        }
    }
    let depth = &a.t.depth;
    Some(
        (0..n)
            .map(|i| {
                let Some(&v) = alpha.get(i) else { return 0 };
                if !on[i] {
                    return 0;
                }
                let e = e[i] * amount.map_or(1.0, |m| m[i].clamp(0.0, 1.0));
                if e <= 0.0 {
                    return 0;
                }
                // An ink pixel `d` from the paper keeps its ink while the edge, moved in by `e`,
                // is past it; a faint edge pixel (not counted as ink) goes within half a pixel.
                let kept = if v >= INK { (depth.get(i).copied().unwrap_or(1.0) - e).clamp(0.0, 1.0) } else { (1.0 - 2.0 * e).clamp(0.0, 1.0) };
                ((1.0 - kept) * 255.0).round() as u8
            })
            .collect(),
    )
}

/// How far the edge moves in at each point of `b`'s centre line, px.
fn branch_erosion(b: &Branch, nodes: &[Node], depth: &[f32], o: &LineThinOptions, k: usize) -> Vec<f32> {
    let m = b.px.len();
    if b.class != Class::Line || m == 0 {
        return vec![0.0; m];
    }
    // Half the line's width at each point: a line one pixel wide is 1 px from the paper at its
    // centre.
    let mut half: Vec<f32> = b.px.iter().map(|&i| (depth.get(i).copied().unwrap_or(1.0) - 0.5).max(0.5)).collect();
    smooth(&mut half, b.closed, k);
    let amount = finite(o.amount, 64.0).max(0.0);
    let most = o.most.clamp(0.0, 1.0);
    let node = |n: Option<usize>| n.and_then(|n| nodes.get(n));
    let free = |n: Option<usize>| !b.closed && node(n).is_some_and(|n| !n.junction);
    let join = |n: Option<usize>| !b.closed && node(n).is_some_and(|n| n.junction && !n.dense);
    let len = b.len();
    let (keep, reach) = (o.keep_joins.clamp(0.0, 1.0), finite(o.join_reach, 500.0).max(1.0));
    let (taper, tip) = (finite(o.end_taper, 500.0).max(0.0), o.end_thin.clamp(0.0, 1.0));
    // A stub no longer than the line is wide is a dot or a blob: no taper.
    let tapers = taper > 0.0 && tip > 0.0 && len > b.width * 2.0;
    // A free end whose branch reaches a join sooner than the taper would end (a point past
    // where two strokes meet) tapers over the branch, so it is done narrowing at the join: the
    // lines on the join's other side are not tapered, and a taper still going there left a step.
    let joined = |n: Option<usize>| !b.closed && node(n).is_some_and(|n| n.junction);
    let reach_of = |other: Option<usize>| if joined(other) { taper.min(len) } else { taper };
    let (reach0, reach1) = (reach_of(b.end), reach_of(b.start));
    (0..m)
        .map(|i| {
            let hw = half[i];
            let width = hw * 2.0;
            if width <= finite(o.min_width, 64.0) {
                return 0.0;
            }
            let s0 = b.arc.get(i).copied().unwrap_or(0.0);
            let s1 = len - s0;
            let mut cut = (amount * o.share(width)).min(most * width) * 0.5;
            // Lines keep more of their weight where they meet.
            for (n, s) in [(b.start, s0), (b.end, s1)] {
                if join(n) {
                    cut *= 1.0 - keep * super::falloff(s / reach);
                }
            }
            // Toward a free end, what is left of the line narrows toward a point.
            if tapers {
                for (n, s, r) in [(b.start, s0, reach0), (b.end, s1, reach1)] {
                    if free(n) {
                        let narrow = tip * (1.0 - smoothstep(s / r.max(1e-3)));
                        cut += (hw - cut).max(0.0) * narrow;
                    }
                }
            }
            cut.min(hw + 0.5)
        })
        .collect()
}

#[cfg(test)]
mod tests;
