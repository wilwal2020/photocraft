//! Layers of a flat picture from an AI model's map of them (user request, 2026-12-09: "split an
//! image into multiple layers"): one label per pixel, 0 the background and higher numbers nearer.
//! The model's map is a few pixels off the drawing and a little noisy, so [`fit`] drops its specks
//! and redraws its borders over the drawing: within [`fit`]'s reach of a border, the paper on each
//! side of an outline goes with its side and the outline itself with the nearer layer, so a figure
//! lifted off the background takes its whole outline along.

use std::collections::VecDeque;

/// Not decided yet.
const OPEN: u8 = u8::MAX;
/// Darker than this (0..=255 of ink: luminance below about 0.3) is a line rather than paper or
/// a colour. At 110 a mid-blue sky counted as line, and the layer in front took a ring of it
/// round the figure (first live try, 2026-12-09).
const INK: u8 = 180;

/// `labels` (`w` × `h`) fitted to `ink` (0 paper, 255 black): parts smaller than `least` pixels
/// are dropped, and pixels within `reach` of a border are given again, paper from either side,
/// then the lines from the nearest layer back. Sizes that don't fit leave `labels` as it was.
pub fn fit(labels: &mut [u8], ink: &[u8], (w, h): (usize, usize), reach: usize, least: usize) {
    let n = w * h;
    if n == 0 || labels.len() != n || ink.len() != n {
        return;
    }
    drop_small(labels, w, h, least);
    // The band: within `reach` of a pixel of another label (or of a dropped speck).
    let mut border = vec![false; n];
    for y in 0..h {
        for x in 0..w {
            let k = y * w + x;
            let l = labels[k];
            border[k] = l == OPEN || (x + 1 < w && labels[k + 1] != l) || (y + 1 < h && labels[k + w] != l);
        }
    }
    let band = grow(&border, w, h, reach);
    for (l, b) in labels.iter_mut().zip(&band) {
        if *b {
            *l = OPEN;
        }
    }
    // Paper: from the decided pixels next to it, nearest first.
    let paper = |k: usize| ink[k] < INK;
    flood(labels, w, h, &paper, |_| true);
    // Lines: from the nearest layer back, each taking what it reaches first.
    let top = labels.iter().copied().filter(|l| *l != OPEN).max().unwrap_or(0);
    for layer in (0..=top).rev() {
        flood(labels, w, h, &|k| ink[k] >= INK, |l| l == layer);
    }
    for l in labels.iter_mut().filter(|l| **l == OPEN) {
        *l = 0;
    }
}

/// Breadth first from the decided pixels whose label `from` accepts into the open pixels `into`
/// accepts, each taking the label that reaches it first.
fn flood(labels: &mut [u8], w: usize, h: usize, into: &dyn Fn(usize) -> bool, from: impl Fn(u8) -> bool) {
    let mut queue: VecDeque<usize> = (0..w * h).filter(|&k| labels[k] != OPEN && from(labels[k])).collect();
    while let Some(k) = queue.pop_front() {
        let (x, y, l) = (k % w, k / w, labels[k]);
        for j in [(x > 0).then(|| k - 1), (x + 1 < w).then_some(k + 1), (y > 0).then(|| k - w), (y + 1 < h).then_some(k + w)].into_iter().flatten() {
            if labels[j] == OPEN && into(j) {
                labels[j] = l;
                queue.push_back(j);
            }
        }
    }
}

/// `m` grown by `r` pixels (a square).
fn grow(m: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    let pass = |src: &[bool], horizontal: bool| -> Vec<bool> {
        let mut out = vec![false; src.len()];
        let (lines, len) = if horizontal { (h, w) } else { (w, h) };
        let at = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
        let mut prefix = vec![0u32; len + 1];
        for line in 0..lines {
            for i in 0..len {
                prefix[i + 1] = prefix[i] + u32::from(src[at(line, i)]);
            }
            for i in 0..len {
                out[at(line, i)] = prefix[(i + r + 1).min(len)] > prefix[i.saturating_sub(r)];
            }
        }
        out
    };
    pass(&pass(m, true), false)
}

/// Parts (4-connected) smaller than `least` become open.
fn drop_small(labels: &mut [u8], w: usize, h: usize, least: usize) {
    let mut seen = vec![false; w * h];
    let mut part = Vec::new();
    for start in 0..w * h {
        if seen[start] {
            continue;
        }
        let l = labels[start];
        part.clear();
        let mut stack = vec![start];
        seen[start] = true;
        while let Some(k) = stack.pop() {
            part.push(k);
            let (x, y) = (k % w, k / w);
            for j in [(x > 0).then(|| k - 1), (x + 1 < w).then_some(k + 1), (y > 0).then(|| k - w), (y + 1 < h).then_some(k + w)].into_iter().flatten() {
                if !seen[j] && labels[j] == l {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
        if part.len() < least {
            for &k in &part {
                labels[k] = OPEN;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A circle drawn with a 3 px outline on paper; the model's map of it 4 px too far right, with
    /// a speck. The fitted circle takes its whole outline, and nothing outside it.
    #[test]
    fn a_figure_takes_its_outline_and_the_specks_go() {
        let (w, h) = (100usize, 100usize);
        let d = |x: usize, y: usize, cx: f32| ((x as f32 - cx).powi(2) + (y as f32 - 50.0).powi(2)).sqrt();
        let ink: Vec<u8> = (0..w * h).map(|k| if (27.0..30.0).contains(&d(k % w, k / w, 50.0)) { 255 } else { 0 }).collect();
        let mut labels: Vec<u8> = (0..w * h).map(|k| u8::from(d(k % w, k / w, 54.0) < 28.5)).collect();
        labels[5 * w + 5] = 2;
        fit(&mut labels, &ink, (w, h), 6, 10);
        assert_eq!(labels[5 * w + 5], 0, "the speck is background");
        for (k, l) in labels.iter().enumerate() {
            let r = d(k % w, k / w, 50.0);
            if r < 30.0 {
                assert_eq!(*l, 1, "inside or on the outline at {}, {}", k % w, k / w);
            } else if r > 30.5 {
                assert_eq!(*l, 0, "outside at {}, {}", k % w, k / w);
            }
        }
        // The same on a mid-blue sky (ink about 112): the sky around the figure stays background.
        let sky: Vec<u8> = ink.iter().map(|v| if *v == 255 { 255 } else { 112 }).collect();
        let mut labels: Vec<u8> = (0..w * h).map(|k| u8::from(d(k % w, k / w, 54.0) < 28.5)).collect();
        fit(&mut labels, &sky, (w, h), 6, 10);
        for (k, l) in labels.iter().enumerate() {
            let r = d(k % w, k / w, 50.0);
            assert_eq!(*l, u8::from(r < 30.0), "at {}, {}", k % w, k / w);
        }
        let mut odd = vec![1u8; 3];
        fit(&mut odd, &[0; 2], (3, 1), 2, 1);
        assert_eq!(odd, [1, 1, 1]);
    }
}
