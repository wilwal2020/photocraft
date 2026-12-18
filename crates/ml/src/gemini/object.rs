//! Generative Fill's new object on its own layer (user request, 2026-12-09: "the 'new object on
//! its own layer'"): Nano Banana 3 is sent the area around the selection with the selection
//! painted a flat key colour and given as its mask, and asked to draw what the user typed there
//! in the picture's own style, leaving the rest of the selection that colour. [`cut_out`] then
//! keys the colour out (a chroma key), so the object comes on a transparent layer, ready to move
//! and resize.

use super::{MARKERS, Piece, dilate, pick_marker};

/// The order the key colours are preferred in: green, magenta, blue, red (indices of
/// [`MARKERS`]); the first the picture has least of is used.
const PREFERRED: [usize; 4] = [1, 3, 2, 0];
/// Below this distance (sRGB, all three channels) from the key a pixel is fully key, above
/// [`OPAQUE`] fully object; in between it is part of both (an anti-aliased edge).
const CLEAR: f32 = 0.12;
const OPAQUE: f32 = 0.4;
/// The key is measured this far inside the selection's edge (px): the model blends the very
/// edge with what is outside it.
const EDGE: usize = 2;
const RING: usize = 6;

/// The words: what to draw (`extra`, the user's) in the area painted `key` (its name, [`MARKERS`]).
pub(crate) fn words(extra: &str, key: &str) -> String {
    format!(
        "Draw {} inside the masked area, which is painted {key}. Draw it in exactly the same style as the rest of the picture: the same \
line weight, hatching, screentone, colours, lighting and perspective, at a size that fits the area. Everything in the masked area \
around it stays exactly that flat {key}: no background, ground, floor, cast shadow, glow, outline around it, scenery or frame. \
Keep everything outside the masked area exactly as it is.",
        super::typed(extra)
    )
}

/// Which of [`MARKERS`] the crop (interleaved sRGB `rgb`, outside `hole`) has least of, green
/// first.
pub(crate) fn key(rgb: &[f32], hole: &[bool]) -> usize {
    let first = pick_marker(rgb, hole);
    // `pick_marker` counts in MARKERS order; the least used in the preferred order instead.
    let mut counts = [0usize; MARKERS.len()];
    for (px, h) in rgb.chunks(3).zip(hole) {
        if *h || px.len() < 3 {
            continue;
        }
        for (count, (m, _)) in counts.iter_mut().zip(MARKERS) {
            if px.iter().zip(m).all(|(a, b)| (a - b).abs() < 0.3) {
                *count += 1;
            }
        }
    }
    let least = counts.iter().copied().min().unwrap_or(0);
    PREFERRED.iter().copied().find(|i| counts.get(*i) == Some(&least)).unwrap_or(first)
}

/// The object in `piece` taken out of its key: for each of its pixels, the colour with the key
/// unmixed from it and how opaque it is (0 outside the hole and on the key). The key is the
/// colour the model left in the selection just inside its edge (its median there), so a tone
/// shift of the answer doesn't matter. Also the share of the hole that is object.
pub fn cut_out(piece: &Piece) -> (Vec<f32>, Vec<f32>, f64) {
    let w = piece.rect.width() as usize;
    let h = piece.rect.height() as usize;
    let n = w * h;
    if n == 0 || piece.hole.len() != n || piece.rgb.len() != 3 * n {
        return (piece.rgb.clone(), vec![0.0; n], 0.0);
    }
    let outside: Vec<bool> = piece.hole.iter().map(|h| !h).collect();
    let (near, far) = (dilate(&outside, w, h, EDGE), dilate(&outside, w, h, RING));
    let ring: Vec<usize> = (0..n).filter(|&k| piece.hole[k] && far[k] && !near[k]).collect();
    let inside: Vec<usize> = (0..n).filter(|&k| piece.hole[k]).collect();
    let sample = if ring.len() >= 16 { &ring } else { &inside };
    let key = [0, 1, 2].map(|c| {
        let mut v: Vec<f32> = sample.iter().map(|&k| piece.rgb[3 * k + c]).collect();
        v.sort_by(f32::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or(0.0)
    });
    let px = |k: usize| [0, 1, 2].map(|c| piece.rgb[3 * k + c]);
    // First by the distance from the key alone.
    let mut alpha = vec![0.0f32; n];
    for &k in &inside {
        if !near[k] {
            let d = px(k).iter().zip(&key).map(|(a, b)| (a - b).powi(2)).sum::<f32>().sqrt();
            alpha[k] = ((d - CLEAR) / (OPAQUE - CLEAR)).clamp(0.0, 1.0);
        }
    }
    // A pixel between the key and the object (an anti-aliased edge) is a mix of the key and the
    // opaque object pixel beside it it lies closest to on the line between them.
    let first = alpha.clone();
    for &k in &inside {
        let a = first[k];
        if a <= 0.0 || a >= 1.0 {
            continue;
        }
        let (x, y, c) = (k % w, k / w, px(k));
        let mut best: Option<(f32, f32)> = None;
        for ny in y.saturating_sub(MIX_REACH)..(y + MIX_REACH + 1).min(h) {
            for nx in x.saturating_sub(MIX_REACH)..(x + MIX_REACH + 1).min(w) {
                let j = ny * w + nx;
                if first[j] < 1.0 {
                    continue;
                }
                let f = px(j);
                let fk: [f32; 3] = [0, 1, 2].map(|i| f[i] - key[i]);
                let len = fk.iter().map(|v| v * v).sum::<f32>();
                if len < 1e-6 {
                    continue;
                }
                let t = ((0..3).map(|i| (c[i] - key[i]) * fk[i]).sum::<f32>() / len).clamp(0.0, 1.0);
                let off = (0..3).map(|i| (c[i] - key[i] - t * fk[i]).powi(2)).sum::<f32>();
                if best.is_none_or(|(o, _)| off < o) {
                    best = Some((off, t));
                }
            }
        }
        if let Some((_, t)) = best {
            alpha[k] = t;
        }
    }
    let mut rgb = piece.rgb.clone();
    let mut object = 0.0f64;
    // The key's own channel, when it is one (green, blue or red): at the object's edge it may be
    // no stronger than the others (the key's colour spilt into the edge; a green fringe on the
    // first live try, 2026-12-09).
    let strongest = (0..3).max_by(|a, b| key[*a].total_cmp(&key[*b])).unwrap_or(1);
    let single = (0..3).filter(|i| *i != strongest).all(|i| key[i] < 0.5 * key[strongest]);
    let clear: Vec<bool> = alpha.iter().zip(&piece.hole).map(|(a, h)| *h && *a < 0.5).collect();
    let fringe = dilate(&clear, w, h, 1);
    for &k in &inside {
        let a = alpha[k];
        if a <= 0.0 {
            continue;
        }
        let c = px(k);
        for i in 0..3 {
            rgb[3 * k + i] = (key[i] + (c[i] - key[i]) / a).clamp(0.0, 1.0);
        }
        if single && (a < 1.0 || fringe[k]) {
            let others = (0..3).filter(|i| *i != strongest).map(|i| rgb[3 * k + i]).fold(0.0f32, f32::max);
            rgb[3 * k + strongest] = rgb[3 * k + strongest].min(others);
        }
        object += f64::from(a);
    }
    (rgb, alpha, if inside.is_empty() { 0.0 } else { object / inside.len() as f64 })
}

/// How far (px) an edge pixel looks for the opaque object pixel it is a mix with.
const MIX_REACH: usize = 3;

#[cfg(test)]
mod tests {
    use super::*;
    use photocraft_geom::Rect;

    #[test]
    fn the_key_is_green_unless_the_picture_is_green() {
        let hole = vec![false; 4];
        assert_eq!(key(&[0.5; 12], &hole), 1);
        let greenish: Vec<f32> = [[0.0, 1.0, 0.0]; 4].concat();
        assert_eq!(key(&greenish, &hole), 3, "magenta next");
        assert!(words("a wooden crate ", MARKERS[1].1).starts_with("Draw a wooden crate inside the masked area, which is painted solid pure green"));
    }

    /// A brown box drawn on a slightly dark green (the answer's tone shifted), its edge half
    /// green: the box comes out opaque, the edge half, the green clear, the edge colour unmixed.
    #[test]
    fn the_key_colour_comes_out_and_the_object_stays() {
        let (w, h) = (60usize, 60usize);
        let green = [0.05, 0.9, 0.08];
        let brown = [0.5, 0.3, 0.1];
        let mut rgb = Vec::with_capacity(3 * w * h);
        let mut hole = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let inside = (10..50).contains(&x) && (10..50).contains(&y);
                hole.push(inside);
                let c = if (20..40).contains(&x) && (20..40).contains(&y) {
                    brown
                } else if x == 40 && (20..40).contains(&y) {
                    [0, 1, 2].map(|c| (brown[c] + green[c]) / 2.0)
                } else if inside {
                    green
                } else {
                    [0.9, 0.9, 0.9]
                };
                rgb.extend(c);
            }
        }
        let piece = Piece { rect: Rect::new(0, 0, w as i32, h as i32), rgb, hole };
        let (out, alpha, share) = cut_out(&piece);
        assert_eq!(alpha[30 * w + 30], 1.0);
        assert_eq!(alpha[15 * w + 15], 0.0);
        assert_eq!(alpha[5 * w + 5], 0.0, "outside the selection");
        let edge = 30 * w + 40;
        assert!((0.3..0.8).contains(&alpha[edge]), "{}", alpha[edge]);
        assert!((out[3 * edge] - brown[0]).abs() < 0.12 && (out[3 * edge + 1] - brown[1]).abs() < 0.12, "{:?}", &out[3 * edge..3 * edge + 3]);
        assert!((0.2..0.3).contains(&share), "{share}");
        // An edge pixel next to the green: its green no stronger than its red or blue.
        let fringe = 30 * w + 20;
        assert!(out[3 * fringe + 1] <= out[3 * fringe].max(out[3 * fringe + 2]) + 1e-6, "{:?}", &out[3 * fringe..3 * fringe + 3]);
    }
}
