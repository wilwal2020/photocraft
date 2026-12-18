//! Enlarging a small map (depth) so that its edges follow the picture it was made from: joint
//! bilateral upsampling (Kopf et al. 2007).

use crate::photo_util::par_map;

/// Small pixels read either way.
const REACH: i32 = 2;
/// How far, in small pixels, and how different (0..=1, all channels together) a small pixel may be
/// and still count.
const NEAR: f32 = 1.0;
const ALIKE: f32 = 0.1;

/// `map` (`mw` × `mh`) at `w` × `h`. Each pixel takes the values around its place whose colours
/// in `small` (the picture at the map's size, planar RGB 0..=1) are like its own in `rgb` (the
/// picture, interleaved RGB). Empty when a size doesn't fit its data.
pub fn joint_upscale(map: &[f32], small: &[f32], (mw, mh): (usize, usize), rgb: &[u8], (w, h): (usize, usize)) -> Vec<f32> {
    let n = mw * mh;
    if n == 0 || map.len() != n || small.len() != 3 * n || rgb.len() != 3 * w * h {
        return Vec::new();
    }
    let (kx, ky) = (mw as f32 / w as f32, mh as f32 / h as f32);
    let rows = par_map(h, |y| {
        let fy = (y as f32 + 0.5) * ky - 0.5;
        (0..w)
            .map(|x| {
                let fx = (x as f32 + 0.5) * kx - 0.5;
                let p = 3 * (y * w + x);
                let me = [0, 1, 2].map(|c| f32::from(rgb[p + c]) / 255.0);
                let (cx, cy) = (fx.round() as i32, fy.round() as i32);
                let (mut sum, mut total) = (0.0f32, 0.0f32);
                for sy in (cy - REACH).max(0)..=(cy + REACH).min(mh as i32 - 1) {
                    for sx in (cx - REACH).max(0)..=(cx + REACH).min(mw as i32 - 1) {
                        let i = sy as usize * mw + sx as usize;
                        let far = (sx as f32 - fx).powi(2) + (sy as f32 - fy).powi(2);
                        let unlike: f32 = (0..3).map(|c| (small[c * n + i] - me[c]).powi(2)).sum();
                        // The floor keeps a colour found nowhere near on the plain average.
                        let g = (-far / (2.0 * NEAR * NEAR)).exp() * ((-unlike / (2.0 * ALIKE * ALIKE)).exp() + 1e-4);
                        sum += g * map[i];
                        total += g;
                    }
                }
                if total > 0.0 { sum / total } else { 0.0 }
            })
            .collect::<Vec<f32>>()
    });
    rows.concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map whose edge is soft and half a small pixel off comes back with the picture's edge.
    #[test]
    fn the_edge_follows_the_picture() {
        let (m, w) = (16usize, 128usize);
        // The picture's edge at x = 68: 8.5 small pixels.
        let rgb: Vec<u8> = (0..w * w).flat_map(|i| if i % w < 68 { [200, 40, 40] } else { [30, 60, 160] }).collect();
        let plane = |a: f32, b: f32| (0..m * m).map(move |i| [a, (a + b) / 2.0, b][(i % m + 1).saturating_sub(8).min(2)]);
        let small: Vec<f32> = [(200.0, 30.0), (40.0, 60.0), (40.0, 160.0)].into_iter().flat_map(|(a, b)| plane(a / 255.0, b / 255.0)).collect();
        let map: Vec<f32> = (0..m * m).map(|i| [0.0, 0.3, 0.7, 1.0][(i % m).saturating_sub(6).min(3)]).collect();
        let out = joint_upscale(&map, &small, (m, m), &rgb, (w, w));
        let row = &out[64 * w..65 * w];
        assert!(row[..40].iter().all(|v| *v < 0.01) && row[90..].iter().all(|v| *v > 0.99));
        assert!(row[68] - row[67] > 0.4, "a step at the edge: {:?}", &row[60..76]);
        assert!(joint_upscale(&map, &small, (m, m), &rgb[1..], (w, w)).is_empty());
    }
}
