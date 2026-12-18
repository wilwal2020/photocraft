//! Clean Greys ([`CleanGreys`]): flat greys and grey gradients turned white, the lines drawn over
//! them kept.
//!
//! A drawing with grey tones is its line art times the tone: `seen = ink × paper`. The paper's tone
//! is estimated at every pixel and divided out, so a dark grey and a light one both come out white,
//! a gradient is followed as it changes, and a line keeps its contrast against the grey it is on.
//! One curve for the whole picture can't do that: what whitens the darkest grey burns out the thin
//! lines on the light ones (user request, 2026-12-13).
//!
//! The paper's tone is the picture's *closing* (a maximum, then a minimum, over an octagon half the
//! line width across): lines and dots narrower than it vanish, edges between greys stay put. Then:
//! - a flat spot is its own paper, so slivers of grey between two lines come clean too, with the
//!   soft rims of the lines beside them;
//! - what is darker than the darkest grey is ink. Its rim is measured against the grey next to it
//!   (dividing by its own darkness would leave a white halo), and the darkest ink near a pixel counts
//!   as black, so a page whose black is washed out keeps solid blacks. Black with a paper texture
//!   (user's page, 2026-12-17) has light specks above the darkest grey everywhere, and the closing
//!   took them for the paper, so the black came out speckled: a second closing, of the picture
//!   without specks a pixel or two across, says where it is ink;
//! - marks too faint to be lines fade out;
//! - with Complete Clean, so does everything that is neither nearly black nor a stroke: dark all along
//!   a straight piece of some length in one of eight directions, as a line is and grain isn't. How
//!   much at each pixel is the layer's second mask (user request, 2026-12-13): where it is black,
//!   only faint marks fade, as without it. Its Intensity says how dark both have to be, and with
//!   Remove Dots a black mark also has to be wider than a dot of that size, which takes specks and
//!   screentone (user request, 2026-12-14). A shortest line to keep was tried too: it broke up the
//!   curves long before it took anything these two leave.
//!
//! [`steps`] lists the passes, and both compositors run them (`compose.wgsl` `fs_blur`, the kinds
//! from `GREYS_PREPARE`), so they can't drift apart.

use photocraft_doc::adjust::CleanGreys;
use photocraft_geom::Rect;

use super::Transfer;
use crate::Buffer;

/// How much a 3 × 3 spot may vary and still be flat, and where it no longer is at all.
pub const FLAT: [f32; 2] = [0.03, 0.075];
/// How colourful (largest channel less the smallest) a pixel starts and stops counting as grey.
pub const COLORFUL: [f32; 2] = [0.06, 0.16];
/// What of the divided picture becomes black and white: the closing follows the noise's lightest
/// pixels, so clean paper lies a little under 1.
pub const LEVELS: [f32; 2] = [0.03, 0.95];
/// How much lighter than the flat spot beside it a pixel may be and still be its rim: the same grey
/// with a little noise on it. Fully so up to the first, not at all past the second: a hard limit
/// would let rounding switch single pixels.
pub const TIE: [f32; 2] = [0.012, 0.03];
/// The paper tone light specks in black are darker than: past it a spot is paper, however dark it
/// is without its specks (a noisy grey would otherwise switch back and forth at Darkest Grey).
pub const SPECKS: [f32; 2] = [0.45, 0.6];
/// "No flat spot near by", white, above any other tone.
pub const NONE: f32 = 1.0;

/// One pass. The four channels of the pixels it works on are named at each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// The picture's lightness, four times: `[grey, solid, ink, paper]`.
    Prepare,
    /// The least (`ops` -1) or most (1) of the pixels along a line through this one, `radii` steps
    /// of `dir` either way per channel; 0 keeps the channel.
    Line { dir: [i32; 2], radii: [i32; 4], ops: [i32; 4] },
    /// From the closings: `[paper, the same on flat spots, 1 where it is not ink, ink]`. Keeps what
    /// it read for the two after it. `solid`, the closing without light specks, is the paper where
    /// it is ink (user's page, 2026-12-17: black with a paper texture came out speckled).
    Tone,
    /// The rims of lines take the flat spot beside them: `[paper, paper, not near ink, ink]`.
    Rim,
    /// The grey divided out: `[line art, line art, 0, 0]`.
    Divide,
    /// Complete Clean: how light the darkest stroke through the pixel is, `[line art, line art, stroke,
    /// line art]`. A stroke is `count` pixels in a row, each `stride` steps of a direction of [`STROKES`].
    /// `open`: past the canvas is white, or a dot cut off by its edge would go on as a line.
    Stroke { counts: [i32; 8], stride: i32, open: bool },
    /// Faint marks, strength and colours, on the picture itself.
    Resolve,
}

/// An octagon of `r` as four lines: across, down and both diagonals.
fn octagon(r: i32) -> [i32; 4] {
    let mut d = (r as f32 * 0.29).round() as i32;
    while r - 2 * d < 0 {
        d -= 1;
    }
    [r - 2 * d, r - 2 * d, d, d]
}

/// The radii of `g`: the closing's, and how far a line's soft rim reaches.
pub fn radii(g: &CleanGreys) -> [i32; 2] {
    let r = ((g.sanitized().line_width * 0.5).round() as i32).max(1);
    [r, if r < 3 { 1 } else { ((r as f32 / 3.0).round() as i32).max(2) }]
}

/// How far [`Step::Tone`]'s `solid` shrinks the light first: the specks of a paper texture, which
/// grow with the page as the Line Width does.
fn speck(g: &CleanGreys) -> i32 {
    ((radii(g)[0] as f32 / 5.0).round() as i32).max(1)
}

/// The directions strokes are looked for in. The first four are straight or diagonal, the last four
/// lie between.
pub const STROKES: [[i32; 2]; 8] = [[1, 0], [0, 1], [1, 1], [1, -1], [2, 1], [1, 2], [2, -1], [1, -2]];
/// The most pixels of a stroke that are looked at.
pub const STROKE_PIXELS: usize = 20;

/// How long a stroke is, in pixels: longer than grain clumps and than the dots to remove, short
/// enough to follow a curve.
fn stroke_length(g: &CleanGreys) -> f32 {
    let g = g.sanitized();
    let dots = if g.dots > 0.0 { g.dots * 1.25 + 1.0 } else { 0.0 };
    (3.0 + g.line_width * 0.5).max(dots).round()
}

/// The radius Remove Dots shrinks the dark by: what is no wider than the dots is gone then.
fn dot_radius(g: &CleanGreys) -> i32 {
    ((g.sanitized().dots + 1.0) * 0.5) as i32
}

/// The pixels of a stroke along each of [`STROKES`], and how many steps apart they are.
fn stroke_pixels(g: &CleanGreys) -> ([i32; 8], i32) {
    let long = stroke_length(g);
    let stride = ((long / 10.0) as i32).max(1);
    let count = |d: [i32; 2]| {
        let step = ((d[0] * d[0] + d[1] * d[1]) as f32).sqrt() * stride as f32;
        (((long / step).round() as i32).max(2) + 1).min(STROKE_PIXELS as i32)
    };
    (STROKES.map(count), stride)
}

/// The passes of `g`.
pub fn steps(g: &CleanGreys) -> Vec<Step> {
    const DIRS: [[i32; 2]; 4] = [[1, 0], [0, 1], [1, 1], [1, -1]];
    let [r, e] = radii(g);
    let (wide, rim, up) = (octagon(r), octagon(e), octagon(e + 1));
    let lines = |of: [([i32; 4], i32); 4]| {
        (0..4).filter_map(move |i| {
            let radii = of.map(|(o, op)| if op == 0 { 0 } else { o[i] });
            (radii != [0; 4]).then_some(Step::Line { dir: DIRS[i], radii, ops: of.map(|(_, op)| op) })
        })
    };
    let no = ([0; 4], 0);
    let mut out = vec![Step::Prepare];
    // The second closing first takes out light specks a pixel or two across: in black with a
    // paper texture they would be the paper, and the black would come out speckled.
    out.extend(lines([no, (octagon(speck(g)), -1), no, no]));
    out.extend(lines([no, (wide, 1), (rim, -1), (wide, 1)]));
    out.extend(lines([no, (wide, -1), no, (wide, -1)]));
    out.push(Step::Tone);
    out.extend(lines([no, (rim, -1), (rim, -1), no]));
    out.push(Step::Rim);
    out.extend(lines([no, (up, 1), no, no]));
    out.push(Step::Divide);
    if g.complete {
        let (counts, stride) = stroke_pixels(g);
        out.push(Step::Stroke { counts, stride, open: g.dots > 0.0 });
        let dot = dot_radius(g);
        if dot > 0 {
            out.extend(lines([no, no, no, (octagon(dot), 1)]));
        }
        // Black marks are wanted with their rim, as faint ones are.
        out.extend(lines([no, (rim, -1), (octagon(1), -1), (octagon(dot + e), -1)]));
    } else if g.faint > 0.0 {
        out.extend(lines([no, (rim, -1), no, no]));
    }
    out.push(Step::Resolve);
    out
}

/// How far the passes read in all.
pub fn reach(g: &CleanGreys) -> i32 {
    let [r, e] = radii(g);
    // A stroke's pixels are at most its length away (a step past it from rounding). The dots are
    // taken from what was read before it, so only the farther of the two counts.
    let stroke = if g.complete {
        let (counts, stride) = stroke_pixels(g);
        STROKES.iter().zip(counts).map(|(d, n)| d[0].abs().max(d[1].abs()) * stride * (n - 1)).max().unwrap_or(0).max(2 * dot_radius(g)) + 1
    } else {
        0
    };
    2 * r + 3 * e + 2 + speck(g) + stroke
}

/// Where faint marks are gone, and where they are whole, as darkness.
pub fn faint_range(g: &CleanGreys) -> [f32; 2] {
    let f = g.sanitized().faint;
    [f * 0.5, (f * 1.5).min(0.9)]
}

/// Complete Clean: how dark a stroke, and how dark any mark, has to be to start counting and to count
/// fully, by Intensity.
pub fn complete_range(g: &CleanGreys) -> [[f32; 2]; 2] {
    let i = g.sanitized().intensity;
    // At none, half and all of it.
    let at = |v: [f32; 3]| if i <= 0.5 { mix(v[0], v[1], i * 2.0) } else { mix(v[1], v[2], i * 2.0 - 1.0) };
    [[at([0.08, 0.3, 0.7]), at([0.2, 0.5, 0.95])], [at([0.2, 0.55, 0.9]), at([0.5, 0.9, 1.0])]]
}

/// Over half of Intensity, 0 to 1: how far a pixel's own darkness counts too, which takes the grain
/// that clings to lines. Nothing at [`OWN`]`[0]` of it, fully from `[1]`.
pub fn complete_cut(g: &CleanGreys) -> f32 {
    (g.sanitized().intensity * 2.0 - 1.0).max(0.0)
}
/// See [`complete_cut`].
pub const OWN: [f32; 2] = [0.3, 0.7];

/// Line Strength's exponent, 1 or more: of the lightness above 0, of the darkness below 0 (so black
/// stays black either way, and its noise isn't lifted).
pub fn gamma(g: &CleanGreys) -> f32 {
    (g.sanitized().strength.abs() * 2.0).exp2()
}

fn smoothstep(x: f32, a: f32, b: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

/// The lightness the estimate goes by: over white, as seen (linear light is encoded first).
fn lightness(p: [f32; 4], linear: bool) -> f32 {
    let c = [p[0], p[1], p[2]].map(|v| if linear { v.max(0.0).powf(1.0 / 2.2) } else { v });
    let a = p[3].clamp(0.0, 1.0);
    ((0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]).clamp(0.0, 1.0) * a + 1.0 - a).clamp(0.0, 1.0)
}

/// `f` of every pixel of a `w`-wide field, rows on the thread pool.
fn each(w: usize, n: usize, f: impl Fn(i32, i32) -> [f32; 4] + Sync) -> Vec<[f32; 4]> {
    let mut out = vec![[0.0; 4]; n];
    if w > 0 {
        for (y, row) in out.chunks_exact_mut(w).enumerate() {
            for (x, o) in row.iter_mut().enumerate() {
                *o = f(x as i32, y as i32);
            }
        }
    }
    out
}

/// Applies `g` to `buf`, whose pixels outside `canvas` are left alone and never read: past the
/// canvas edge its last pixel goes on. `complete`: how much Complete Clean does at each of its
/// pixels, fully without it.
pub fn apply_greys(g: &CleanGreys, buf: &mut Buffer, complete: Option<&[f32]>, canvas: Rect, transfer: Transfer) {
    let rect = buf.rect;
    let area = rect.intersect(&canvas);
    let full = rect.width() as usize;
    if area.is_empty() || buf.px.len() != full * rect.height() as usize {
        return;
    }
    let g = g.sanitized();
    let linear = transfer == Transfer::Gamma(1.0);
    let (w, h) = (area.width() as usize, area.height() as usize);
    let (iw, ih) = (w as i32, h as i32);
    let at = |v: &[[f32; 4]], x: i32, y: i32| v[y.clamp(0, ih - 1) as usize * w + x.clamp(0, iw - 1) as usize];
    let index = |x: i32, y: i32| (y + area.y0 - rect.y0) as usize * full + (x + area.x0 - rect.x0) as usize;
    let floor = g.darkest;
    let mut now: Vec<[f32; 4]> = Vec::new();
    let mut kept: Vec<[f32; 4]> = Vec::new();
    for step in steps(&g) {
        now = match step {
            Step::Prepare => each(w, w * h, |x, y| {
                let v = lightness(buf.px[index(x, y)], linear);
                [v, v, v, v]
            }),
            Step::Line { dir, radii, ops } => line(&now, iw, ih, dir, radii, ops),
            Step::Tone => {
                let out = each(w, w * h, |x, y| {
                    let [v, solid, ink, paper] = at(&now, x, y);
                    // Flat: how little the 3 × 3 spot varies, if it isn't ink.
                    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
                    for (dx, dy) in (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy))) {
                        let v = at(&now, x + dx, y + dy)[0];
                        (lo, hi) = (lo.min(v), hi.max(v));
                    }
                    let flat = (1.0 - smoothstep(hi - lo, FLAT[0], FLAT[1])) * smoothstep(v, floor * 0.8, floor);
                    let paper = mix(solid, paper, smoothstep(solid, floor * 0.7, floor).max(smoothstep(paper, SPECKS[0], SPECKS[1])));
                    let own = mix(paper, paper.min(v), flat);
                    [own, mix(NONE, own, smoothstep(flat, 0.35, 0.65)), smoothstep(paper, floor * 0.7, floor), ink]
                });
                kept = std::mem::take(&mut now);
                out
            }
            Step::Rim => each(w, w * h, |x, y| {
                let [own, near, clear, ink] = at(&now, x, y);
                let v = at(&kept, x, y)[0];
                let t = mix(own.min(near), own, smoothstep(v - near, TIE[0], TIE[1]));
                [t, t, clear, ink]
            }),
            Step::Divide => each(w, w * h, |x, y| {
                let [t, up, clear, ink] = at(&now, x, y);
                let v = at(&kept, x, y)[0];
                // Deep inside solid ink there is no grey near by: white paper, so it stays as dark.
                let up = mix(1.0, up, smoothstep(up, floor * 0.7, floor));
                let paper = mix(up, t, clear);
                let ink = ink * (1.0 - smoothstep(ink, floor * 0.6, floor));
                let k = ((v - ink) / (paper - ink).max(0.02)).clamp(0.0, 1.0);
                let k = ((k - LEVELS[0]) / (LEVELS[1] - LEVELS[0])).clamp(0.0, 1.0);
                [k, k, 0.0, 0.0]
            }),
            Step::Stroke { counts, stride, open } => each(w, w * h, |x, y| {
                let read = |x: i32, y: i32| if open && (x < 0 || y < 0 || x >= iw || y >= ih) { 1.0 } else { at(&now, x, y)[0] };
                let k = at(&now, x, y)[0];
                let mut best = 1.0f32;
                for (d, n) in STROKES.iter().zip(counts) {
                    // The lightest pixel from here on forwards and backwards, then of every stroke of
                    // `n` pixels this one is in.
                    let n = n as usize;
                    let (mut on, mut back) = ([k; STROKE_PIXELS], [k; STROKE_PIXELS]);
                    for i in 1..n {
                        let (dx, dy) = (d[0] * stride * i as i32, d[1] * stride * i as i32);
                        on[i] = on[i - 1].max(read(x + dx, y + dy));
                        back[i] = back[i - 1].max(read(x - dx, y - dy));
                    }
                    for i in 0..n {
                        best = best.min(on[i].max(back[n - 1 - i]));
                    }
                }
                [k, k, best, k]
            }),
            Step::Resolve => {
                let [gone, whole] = faint_range(&g);
                let [stroke, mark] = complete_range(&g);
                let cut = complete_cut(&g);
                let power = gamma(&g);
                for y in 0..ih {
                    for x in 0..iw {
                        let i = index(x, y);
                        let p = &mut buf.px[i];
                        if p[3] <= 0.0 {
                            continue;
                        }
                        let [mut k, least, line, dark] = at(&now, x, y);
                        let faint = |least: f32| if g.faint > 0.0 { smoothstep(1.0 - least, gone, whole) } else { 1.0 };
                        let mut keep = faint(least);
                        if g.complete {
                            let mut strict = smoothstep(1.0 - line, stroke[0], stroke[1]).max(smoothstep(1.0 - dark, mark[0], mark[1]));
                            if cut > 0.0 {
                                strict *= smoothstep(1.0 - k, OWN[0] * cut, OWN[1] * cut);
                            }
                            let much = complete.and_then(|c| c.get(i)).map_or(1.0, |v| v.clamp(0.0, 1.0));
                            // Never less than the normal cleaning, whose rim leaves out some pixels beside a stroke.
                            keep = mix(keep, strict.min(faint(least.min(line))), much);
                        }
                        k = 1.0 - (1.0 - k) * keep;
                        k = if g.strength < 0.0 { 1.0 - (1.0 - k).powf(power) } else { k.powf(power) };
                        // Seen over white it is `k`.
                        let a = p[3].min(1.0);
                        let mut v = ((k - (1.0 - a)) / a).clamp(0.0, 1.0);
                        let c = [p[0], p[1], p[2]].map(|v| if linear { v.max(0.0).powf(1.0 / 2.2) } else { v });
                        if linear {
                            v = v.powf(2.2);
                        }
                        let color = if g.keep_colors { smoothstep(c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]), COLORFUL[0], COLORFUL[1]) } else { 0.0 };
                        for c in p.iter_mut().take(3) {
                            *c = v * (1.0 - color) + *c * color;
                        }
                    }
                }
                return;
            }
        };
    }
}

/// [`Step::Line`] on a `w` × `h` field, whose last pixels go on past its edges.
fn line(src: &[[f32; 4]], w: i32, h: i32, dir: [i32; 2], radii: [i32; 4], ops: [i32; 4]) -> Vec<[f32; 4]> {
    let mut out = src.to_vec();
    let most = radii.into_iter().max().unwrap_or(0);
    let at = |x: i32, y: i32| y.clamp(0, h - 1) as usize * w as usize + x.clamp(0, w - 1) as usize;
    for i in (-most..=most).filter(|i| *i != 0) {
        for c in (0..4).filter(|&c| ops[c] != 0 && i.abs() <= radii[c]) {
            for y in 0..h {
                for x in 0..w {
                    let v = src[at(x + i * dir[0], y + i * dir[1])][c];
                    let o = &mut out[(y * w + x) as usize][c];
                    *o = if ops[c] > 0 { o.max(v) } else { o.min(v) };
                }
            }
        }
    }
    out
}

/// What Darkest Grey and Line Width suit a page of `size` pixels with `hist` flat spots at each of
/// 256 lightnesses (`flat_tones`): the black of a scan can be as light as another page's dark grey,
/// so the limit goes above the darkest tone there is a good deal of, halfway to the next.
pub fn suggest(hist: &[u32; 256], size: (u32, u32)) -> (f32, f32) {
    let total: u64 = hist.iter().map(|v| u64::from(*v)).sum();
    let near = |i: usize| -> u64 { hist[i.saturating_sub(3)..(i + 4).min(256)].iter().map(|v| u64::from(*v)).sum() };
    // A tone worth the name covers 0.3 % of what is flat.
    let enough = (total / 330).max(1);
    let peak = |i: usize| near(i) >= enough && (i.saturating_sub(6)..(i + 7).min(256)).all(|j| near(j) <= near(i));
    let darkest = (0..70).find(|&i| peak(i));
    let floor = match darkest {
        Some(b) => {
            let next = (b + 12..256).find(|&i| peak(i)).unwrap_or(255);
            // Up to 31 levels over the black: lines over a dark grey must stay under it.
            ((b + next) / 2).clamp(b + 10, b + 31).max(26)
        }
        None => 38,
    };
    let width = (size.0.max(size.1) as f32 / 200.0).round().clamp(6.0, 40.0);
    ((floor as f32 / 255.0 * 100.0).round() / 100.0, width)
}

/// Adds the flat spots of `rgb` (interleaved, `w` wide) to a histogram of lightness, for [`suggest`].
pub fn flat_tones(rgb: &[u8], w: usize) -> [u32; 256] {
    let mut hist = [0u32; 256];
    if w < 3 {
        return hist;
    }
    let grey: Vec<u8> = rgb.as_chunks::<3>().0.iter().map(|p| ((299 * u32::from(p[0]) + 587 * u32::from(p[1]) + 114 * u32::from(p[2]) + 500) / 1000) as u8).collect();
    for y in (1..(grey.len() / w).saturating_sub(1)).step_by(2) {
        let rows = [y - 1, y, y + 1].map(|y| &grey[y * w..(y + 1) * w]);
        for x in (1..w - 1).step_by(2) {
            let spot = rows.iter().flat_map(|r| &r[x - 1..=x + 1]);
            let (lo, hi) = spot.fold((255u8, 0u8), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
            if hi - lo <= 8 {
                hist[usize::from(rows[1][x])] += 1;
            }
        }
    }
    hist
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page drawn by `f` (lightness), opaque.
    fn page(w: i32, h: i32, f: impl Fn(i32, i32) -> f32) -> Buffer {
        let rect = Rect::new(0, 0, w, h);
        let px = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| {
                let v = f(x, y);
                [v, v, v, 1.0]
            })
            .collect();
        Buffer { rect, px }
    }
    fn clean(g: &CleanGreys, mut b: Buffer) -> Buffer {
        let canvas = b.rect;
        apply_greys(g, &mut b, None, canvas, Transfer::Srgb);
        b
    }
    fn v(b: &Buffer, x: i32, y: i32) -> f32 {
        b.px[(y * b.rect.width() as i32 + x) as usize][0]
    }

    #[test]
    fn greys_of_any_tone_go_white_and_their_lines_stay() {
        // A dark grey, a light one and white side by side, a line across all three.
        let tone = |x: i32| {
            if x < 40 {
                0.3
            } else if x < 80 {
                0.7
            } else {
                1.0
            }
        };
        let out = clean(&CleanGreys::default(), page(120, 60, |x, y| if (28..31).contains(&y) { 0.0 } else { tone(x) }));
        for x in 0..120 {
            for y in [0, 10, 24, 35, 59] {
                assert!(v(&out, x, y) > 0.98, "grey left at {x},{y}: {}", v(&out, x, y));
            }
            assert!(v(&out, x, 29) < 0.02, "the line at {x}: {}", v(&out, x, 29));
        }
    }

    #[test]
    fn a_gradient_goes_white_and_a_grey_line_keeps_its_contrast() {
        let paper = |x: i32| 0.4 + 0.5 * x as f32 / 160.0;
        let out = clean(&CleanGreys::default(), page(160, 40, |x, y| if y == 20 { paper(x) * 0.4 } else { paper(x) }));
        for x in 4..156 {
            assert!(v(&out, x, 8) > 0.97, "{x}: {}", v(&out, x, 8));
            assert!((v(&out, x, 20) - 0.4).abs() < 0.08, "as dark on the dark end as on the light one, {x}: {}", v(&out, x, 20));
        }
    }

    /// User's page (2026-12-17): black inked with a dry brush has light specks of paper all over it.
    /// It stays black, and hatching on a grey beside it keeps its white gaps.
    #[test]
    fn black_with_a_paper_texture_stays_black() {
        let speck = |x: i32, y: i32| (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)).wrapping_mul(83_492_791) >> 16 & 7;
        let art = page(160, 80, |x, y| {
            if x < 80 {
                // Black, every fourth pixel or so a speck of paper as light as a dark grey.
                if speck(x, y) < 2 { 0.3 } else { 0.06 }
            } else if x % 4 == 0 {
                0.05
            } else {
                0.45
            }
        });
        let out = clean(&CleanGreys::default(), art);
        let lightest = (10..70).flat_map(|y| (8..70).map(move |x| (x, y))).map(|(x, y)| v(&out, x, y)).fold(0.0, f32::max);
        assert!(lightest < 0.4, "a speck came out light: {lightest}");
        for x in 92..150 {
            let want = if x % 4 == 0 { 0.1 } else { 0.9 };
            assert!(if x % 4 == 0 { v(&out, x, 40) < want } else { v(&out, x, 40) > want }, "hatching at {x}: {}", v(&out, x, 40));
        }
    }

    #[test]
    fn solid_black_keeps_its_edge_without_a_halo() {
        // Washed-out black on a dark grey, with a soft edge.
        let out = clean(
            &CleanGreys::default(),
            page(80, 80, |x, _| {
                if x < 40 {
                    0.08
                } else if x == 40 {
                    0.2
                } else {
                    0.35
                }
            }),
        );
        assert!(v(&out, 5, 40) < 0.1 && v(&out, 38, 40) < 0.1, "{} {}", v(&out, 5, 40), v(&out, 38, 40));
        assert!((0.2..0.7).contains(&v(&out, 40, 40)), "the soft pixel stays soft: {}", v(&out, 40, 40));
        assert!(v(&out, 41, 40) > 0.98 && v(&out, 70, 40) > 0.98);
    }

    #[test]
    fn a_sliver_of_grey_between_lines_beside_white_comes_clean() {
        let out = clean(
            &CleanGreys::default(),
            page(80, 60, |x, _| match x {
                30 | 31 | 36 | 37 => 0.0,
                32..=35 => 0.4,
                _ => 1.0,
            }),
        );
        assert!(v(&out, 33, 30) > 0.97 && v(&out, 34, 30) > 0.97, "{} {}", v(&out, 33, 30), v(&out, 34, 30));
        assert!(v(&out, 30, 30) < 0.02 && v(&out, 37, 30) < 0.02);
    }

    #[test]
    fn faint_marks_fade_only_as_asked_and_strength_darkens_lines() {
        let art = || {
            page(60, 60, |x, y| {
                if y == 20 {
                    0.8 * 0.85
                } else if y == 40 {
                    0.0
                } else if x == 30 {
                    0.4
                } else {
                    0.8
                }
            })
        };
        let none = clean(&CleanGreys { faint: 0.0, ..Default::default() }, art());
        let more = clean(&CleanGreys { faint: 0.4, ..Default::default() }, art());
        assert!(v(&none, 10, 20) < 0.95 && v(&more, 10, 20) > 0.98, "{} {}", v(&none, 10, 20), v(&more, 10, 20));
        assert!(v(&more, 10, 40) < 0.02, "a real line is untouched");
        let strong = clean(&CleanGreys { faint: 0.0, strength: 0.5, ..Default::default() }, art());
        assert!(v(&strong, 30, 10) < v(&none, 30, 10) - 0.1 && v(&strong, 10, 10) > 0.98);
    }

    /// User request (2026-12-13): the grain in a shaded area goes altogether, with the thin grey
    /// lines and the black dots beside it kept.
    #[test]
    fn complete_clean_takes_the_grain_and_leaves_lines_and_dots() {
        let grain = |x: i32, y: i32| (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)).wrapping_mul(83_492_791) >> 16 & 15;
        let art = || {
            page(120, 120, |x, y| match (x, y) {
                (_, 20) => 0.2,
                (x, y) if x == y / 2 + 60 => 0.2,
                (80..=83, 100..=103) => 0.0,
                (x, y) => 0.55 + 0.02 * grain(x, y) as f32,
            })
        };
        let dirt = |b: &Buffer| (30..90).flat_map(|y| (5..50).map(move |x| (x, y))).map(|(x, y)| 1.0 - v(b, x, y)).fold(0.0, f32::max);
        let normal = clean(&CleanGreys::default(), art());
        let all = clean(&CleanGreys { complete: true, ..Default::default() }, art());
        assert!(dirt(&normal) > 0.2, "{}", dirt(&normal));
        assert!(dirt(&all) < 0.02, "{}", dirt(&all));
        assert!(v(&all, 40, 20) < 0.4 && v(&all, 80, 40) < 0.4, "{} {}", v(&all, 40, 20), v(&all, 80, 40));
        assert!(v(&all, 81, 101) < 0.05);
    }

    /// User request (2026-12-14): how much it takes is a setting, and so is the size of the black
    /// dots that go with it.
    #[test]
    fn intensity_takes_darker_marks_and_remove_dots_the_black_ones() {
        // Grey lines from dark to light, 5 px black dots like a screentone, a black line through them.
        let art = || {
            page(160, 120, |x, y| match (x, y) {
                (_, 10) => 0.3,
                (_, 25) => 0.55,
                (_, 40) => 0.7,
                (_, 80..=82) => 0.0,
                (x, y) if y >= 50 && (x % 12 - 5).pow(2) + (y % 12 - 5).pow(2) <= 6 => 0.0,
                _ => 1.0,
            })
        };
        let at = |intensity: f32, dots: f32| clean(&CleanGreys { complete: true, intensity, dots, ..Default::default() }, art());
        let lines = |b: &Buffer| [10, 25, 40].map(|y| 1.0 - v(b, 70, y));
        let (low, mid, high) = (at(0.0, 0.0), at(0.5, 0.0), at(1.0, 0.0));
        assert!(lines(&low).iter().all(|d| *d > 0.1), "{:?}", lines(&low));
        assert!(lines(&mid)[0] > 0.6 && lines(&mid)[2] < 0.02, "{:?}", lines(&mid));
        assert!(lines(&high)[1] < 0.02 && lines(&high)[0] < lines(&mid)[0], "{:?}", lines(&high));
        for b in [&low, &mid, &high] {
            assert!(v(b, 65, 65) < 0.05 && v(b, 70, 81) < 0.05, "dots stay at any intensity: {}", v(b, 65, 65));
        }
        for intensity in [0.0, 0.5, 1.0] {
            let gone = at(intensity, 6.0);
            let dirt = (50..75).flat_map(|y| (0..160).map(move |x| (x, y))).map(|(x, y)| 1.0 - v(&gone, x, y)).fold(0.0, f32::max);
            assert!(dirt < 0.02, "{intensity}: {dirt}");
            assert!((0..160).all(|x| v(&gone, x, 81) < 0.05), "the line through them stays");
        }
        let small = at(0.5, 2.0);
        assert!(v(&small, 65, 65) < 0.05, "larger dots than asked stay");
    }

    #[test]
    fn colours_stay_unless_asked_and_so_does_the_alpha() {
        let art = || {
            let mut b = page(60, 40, |_, _| 0.5);
            for (i, p) in b.px.iter_mut().enumerate() {
                if i % 60 < 30 {
                    *p = [0.8, 0.3, 0.2, 1.0];
                } else if i % 60 > 50 {
                    *p = [0.0; 4];
                }
            }
            b
        };
        let kept = clean(&CleanGreys::default(), art());
        assert_eq!(kept.px[5], [0.8, 0.3, 0.2, 1.0]);
        assert!(v(&kept, 40, 20) > 0.98);
        assert_eq!(kept.px[55], [0.0; 4]);
        let all = clean(&CleanGreys { keep_colors: false, ..Default::default() }, art());
        assert!(v(&all, 5, 20) > 0.98 && all.px[5][2] > 0.98);
    }

    #[test]
    fn a_tile_with_its_apron_matches_the_whole_page() {
        let f = |x: i32, y: i32| if (x * 7 + y * 3) % 23 < 2 { 0.1 } else { 0.3 + 0.5 * ((x / 37 + y / 29) % 3) as f32 / 2.0 };
        for g in [
            CleanGreys::default(),
            CleanGreys { line_width: 24.0, faint: 0.3, ..Default::default() },
            CleanGreys { complete: true, line_width: 38.0, ..Default::default() },
            CleanGreys { complete: true, line_width: 4.0, dots: 25.0, intensity: 0.8, ..Default::default() },
        ] {
            let canvas = Rect::new(0, 0, 220, 200);
            let mut whole = page(220, 200, f);
            apply_greys(&g, &mut whole, None, canvas, Transfer::Srgb);
            let tile = Rect::new(90, 80, 130, 120);
            let rect = tile.inflate(reach(&g)).intersect(&canvas);
            let px = (rect.y0..rect.y1).flat_map(|y| (rect.x0..rect.x1).map(move |x| (x, y))).map(|(x, y)| [f(x, y), f(x, y), f(x, y), 1.0]).collect();
            let mut part = Buffer { rect, px };
            apply_greys(&g, &mut part, None, canvas, Transfer::Srgb);
            for y in tile.y0..tile.y1 {
                for x in tile.x0..tile.x1 {
                    let p = part.px[(y - rect.y0) as usize * rect.width() as usize + (x - rect.x0) as usize][0];
                    assert_eq!(p, v(&whole, x, y), "{x},{y}");
                }
            }
        }
    }

    /// Complete Clean's mask: black is the layer without it, white all of it, grey between the two.
    #[test]
    fn complete_clean_goes_as_far_as_its_mask() {
        let f = |x: i32, y: i32| if y == 20 { 0.2 } else if (x * 13 + y * 29) % 31 == 0 { 0.45 } else { 0.8 };
        let canvas = Rect::new(0, 0, 90, 40);
        let complete = CleanGreys { complete: true, ..Default::default() };
        let mask: Vec<f32> = (0..90 * 40).map(|i| if i % 90 < 30 { 0.0 } else if i % 90 < 60 { 0.5 } else { 1.0 }).collect();
        let mut masked = page(90, 40, f);
        apply_greys(&complete, &mut masked, Some(&mask), canvas, Transfer::Srgb);
        let (normal, all) = (clean(&CleanGreys::default(), page(90, 40, f)), clean(&complete, page(90, 40, f)));
        assert!((0..90).any(|x| (v(&all, x, 10) - v(&normal, x, 10)).abs() > 0.2), "the specks differ");
        for (x, y) in (0..40).flat_map(|y| (0..90).map(move |x| (x, y))) {
            let want = [v(&normal, x, y), (v(&normal, x, y) + v(&all, x, y)) / 2.0, v(&all, x, y)][(x / 30) as usize];
            assert!((v(&masked, x, y) - want).abs() < 1e-5, "{x},{y}");
        }
    }

    #[test]
    fn the_suggested_limit_lies_between_black_and_the_darkest_grey() {
        let hist = |t: &[(usize, u32)]| {
            let mut h = [0u32; 256];
            t.iter().for_each(|(i, n)| h[*i] = *n);
            h
        };
        // The user's page: black at 2, greys at 80 and 130.
        let (d, w) = suggest(&hist(&[(2, 5000), (80, 900), (130, 1500), (254, 9000)]), (1369, 2000));
        assert!((0.1..0.2).contains(&d), "{d}");
        assert_eq!(w, 10.0);
        // A scan whose black is 36 would lose it to the same limit.
        let (d, _) = suggest(&hist(&[(36, 5000), (120, 900), (200, 9000)]), (2000, 1500));
        assert!(d > 37.0 / 255.0 + 0.03 && d < 0.4, "{d}");
        assert!(suggest(&[0; 256], (10, 10)).0 > 0.1, "an empty page too");
    }
}
