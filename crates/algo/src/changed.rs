//! Where an AI model's redraw of a picture changed it (user request, 2026-12-09: a full-page edit
//! by Nano Banana should keep the full resolution of everything it didn't change).
//!
//! The model redraws the whole page at its own, lower resolution, a pixel or so off here and there
//! and a little different in tone. So the two are compared at about the model's resolution
//! ([`WORK`] px across), both lightly blurred; what differs by more than [`THRESHOLD`] counts. Thin
//! slivers (a redrawn line one pixel off) are opened away, specks smaller than [`MIN_SPECK`] of the
//! page dropped, small holes in a change filled, and the result grown a little and feathered so
//! the changed part blends into the original around it.

use crate::selection::{contract, expand, feather};

/// The long side compared at, at most.
const WORK: usize = 1024;
/// Least difference (0..=1, the largest of the three channels, both blurred) that counts.
const THRESHOLD: f32 = 0.12;
/// Radius (work pixels) of the opening that removes slivers along redrawn lines.
const OPEN: f32 = 2.0;
/// Smallest change kept, as a share of the work grid.
const MIN_SPECK: f64 = 0.0004;
/// Largest hole inside a change that is filled, as a share of the work grid.
const MAX_HOLE: f64 = 0.01;
/// How far (work pixels) a change is grown past where it differed, and its feather.
const GROW: f32 = 3.0;
const FEATHER: f32 = 2.0;

/// The mask (`w` × `h`, 0..=1) of where `new` differs from `orig` (both interleaved sRGB, 0..=1,
/// `w` × `h`), and the share of the picture it covers. Empty when a size doesn't fit its data.
pub fn changed(orig: &[f32], new: &[f32], (w, h): (usize, usize)) -> (Vec<f32>, f64) {
    if w == 0 || h == 0 || orig.len() != 3 * w * h || new.len() != orig.len() {
        return (Vec::new(), 0.0);
    }
    let k = w.max(h).div_ceil(WORK).max(1);
    let (ww, wh) = (w.div_ceil(k), h.div_ceil(k));
    let (a, b) = (box_blur(&shrink(orig, (w, h), k), ww, wh), box_blur(&shrink(new, (w, h), k), ww, wh));
    let n = ww * wh;
    let mut on: Vec<f32> = (0..n)
        .map(|i| {
            let d = (0..3).map(|c| (a[3 * i + c] - b[3 * i + c]).abs()).fold(0.0f32, f32::max);
            if d > THRESHOLD { 1.0 } else { 0.0 }
        })
        .collect();
    on = expand(&contract(&on, ww, wh, OPEN), ww, wh, OPEN);
    let min_speck = ((n as f64 * MIN_SPECK).ceil() as usize).max(4);
    keep_large(&mut on, ww, wh, min_speck, true);
    // Holes: the unchanged parts not reaching the edge that are small.
    let mut off: Vec<f32> = on.iter().map(|v| if *v > 0.5 { 0.0 } else { 1.0 }).collect();
    keep_large(&mut off, ww, wh, (n as f64 * MAX_HOLE).ceil() as usize, false);
    on = off.iter().map(|v| 1.0 - *v).collect();
    on = feather(&expand(&on, ww, wh, GROW), ww, wh, FEATHER);
    let share = on.iter().map(|v| f64::from(*v)).sum::<f64>() / n as f64;
    (enlarge(&on, (ww, wh), (w, h), k), share)
}

/// Interleaved RGB averaged over `k` × `k` blocks.
fn shrink(rgb: &[f32], (w, h): (usize, usize), k: usize) -> Vec<f32> {
    let (ww, wh) = (w.div_ceil(k), h.div_ceil(k));
    let mut out = vec![0.0f32; 3 * ww * wh];
    let mut count = vec![0u32; ww * wh];
    for y in 0..h {
        for x in 0..w {
            let o = (y / k) * ww + x / k;
            count[o] += 1;
            for c in 0..3 {
                out[3 * o + c] += rgb[3 * (y * w + x) + c];
            }
        }
    }
    for (o, n) in count.iter().enumerate() {
        let n = (*n).max(1) as f32;
        for c in 0..3 {
            out[3 * o + c] /= n;
        }
    }
    out
}

/// A 3 × 3 box blur of interleaved RGB, the edge repeated.
fn box_blur(rgb: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; rgb.len()];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0.0f32; 3];
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (sx, sy) = ((x as i64 + dx).clamp(0, w as i64 - 1) as usize, (y as i64 + dy).clamp(0, h as i64 - 1) as usize);
                    for (c, a) in acc.iter_mut().enumerate() {
                        *a += rgb[3 * (sy * w + sx) + c];
                    }
                }
            }
            for (c, a) in acc.iter().enumerate() {
                out[3 * (y * w + x) + c] = a / 9.0;
            }
        }
    }
    out
}

/// Clears the set parts (above ½, 4-connected) of `m` smaller than `least` pixels; with
/// `touching_edge` false, parts that reach the edge are kept whatever their size.
fn keep_large(m: &mut [f32], w: usize, h: usize, least: usize, touching_edge: bool) {
    let mut seen = vec![false; w * h];
    let mut part = Vec::new();
    for start in 0..w * h {
        if seen[start] || m[start] <= 0.5 {
            continue;
        }
        part.clear();
        let mut stack = vec![start];
        seen[start] = true;
        let mut edge = false;
        while let Some(i) = stack.pop() {
            part.push(i);
            let (x, y) = (i % w, i / w);
            edge |= x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            let mut visit = |j: usize| {
                if !seen[j] && m[j] > 0.5 {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < w {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - w);
            }
            if y + 1 < h {
                visit(i + w);
            }
        }
        if part.len() < least && (touching_edge || !edge) {
            for &i in &part {
                m[i] = 0.0;
            }
        }
    }
}

/// `m` (`ww` × `wh`, each pixel `k` × `k` of the picture) at `w` × `h`, bilinear.
fn enlarge(m: &[f32], (ww, wh): (usize, usize), (w, h): (usize, usize), k: usize) -> Vec<f32> {
    if k == 1 {
        return m.to_vec();
    }
    let at = |x: usize, y: usize| m[y.min(wh - 1) * ww + x.min(ww - 1)];
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let fy = ((y as f32 + 0.5) / k as f32 - 0.5).max(0.0);
        let (y0, ty) = (fy.floor() as usize, fy.fract());
        for x in 0..w {
            let fx = ((x as f32 + 0.5) / k as f32 - 0.5).max(0.0);
            let (x0, tx) = (fx.floor() as usize, fx.fract());
            let top = at(x0, y0) * (1.0 - tx) + at(x0 + 1, y0) * tx;
            let bottom = at(x0, y0 + 1) * (1.0 - tx) + at(x0 + 1, y0 + 1) * tx;
            out.push((top * (1.0 - ty) + bottom * ty).clamp(0.0, 1.0));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page of thin diagonal lines on paper.
    fn page(w: usize, h: usize, shift: usize) -> Vec<f32> {
        (0..w * h).flat_map(|i| if ((i % w) + (i / w) + shift).is_multiple_of(12) { [0.1; 3] } else { [0.95; 3] }).collect()
    }

    #[test]
    fn only_what_was_changed_shows() {
        let (w, h) = (300, 200);
        let orig = page(w, h, 0);
        // Redrawn: every line a pixel off, the paper a little darker, and a red box added.
        let mut new = page(w, h, 1);
        for (i, px) in new.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            if (100..160).contains(&x) && (60..120).contains(&y) {
                px.copy_from_slice(&[0.9, 0.1, 0.1]);
            } else {
                px.iter_mut().for_each(|v| *v -= 0.04);
            }
        }
        let (m, share) = changed(&orig, &new, (w, h));
        assert_eq!(m.len(), w * h);
        assert!(m[90 * w + 130] > 0.99, "the box shows");
        assert!(m[60 * w + 100] > 0.5, "to its edge");
        assert!(m[20 * w + 20] < 0.01 && m[180 * w + 280] < 0.01 && m[90 * w + 200] < 0.01, "the redrawn lines don't");
        assert!((0.05..0.12).contains(&share), "{share}");
    }

    #[test]
    fn a_change_keeps_its_unchanged_middle_and_large_pages_work_shrunk() {
        let (w, h) = (2400, 1200);
        let orig = vec![0.9f32; 3 * w * h];
        let mut new = orig.clone();
        // A dark ring 300 px wide with a 60 px paper middle, and one speck.
        for (i, px) in new.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            let ring = (900..1200).contains(&x) && (400..700).contains(&y) && !((1020..1080).contains(&x) && (520..580).contains(&y));
            if ring || ((50..53).contains(&x) && (50..53).contains(&y)) {
                px.copy_from_slice(&[0.2; 3]);
            }
        }
        let (m, _) = changed(&orig, &new, (w, h));
        assert!(m[550 * w + 1050] > 0.99, "the middle is filled");
        assert!(m[51 * w + 51] < 0.01, "the speck is dropped");
        assert!(m[100 * w + 2000] < 0.01);
        assert!(changed(&orig, &new[3..], (w, h)).0.is_empty());
        assert!(changed(&orig, &orig, (w, h)).0.iter().all(|v| *v == 0.0));
    }
}
