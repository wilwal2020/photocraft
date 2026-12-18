use super::types::Unsupported;
use super::{Adjustment, BlendMode, Fill, Gradient, Layer, LayerContent, Pattern, StrokePosition, ToneSpace, Transfer, adjust, lut3d_len};

/// Paint source of an effect.
pub(super) enum Paint<'a> {
    None,
    Color([f32; 3]),
    Gradient(&'a Gradient),
    /// A glow's gradient with its opacity gain (`effects::paint_glow`).
    GlowGradient(&'a Gradient, f32),
    Pattern(&'a Pattern, Placement),
}

/// `compose::pattern::Placement` (origin, inverse rotation, inverse scale).
#[derive(Clone, Copy, Debug)]
pub(super) struct Placement {
    pub(super) origin: (f64, f64),
    pub(super) cs: (f64, f64),
    pub(super) inv_scale: f64,
}

/// `Placement::anchored`: linked patterns tile from `anchor` (the effects reference point).
pub(super) fn placement(anchor: (f64, f64), link: bool, phase: (f32, f32), scale: f32, angle: f32) -> Placement {
    let base = if link { anchor } else { (0.0, 0.0) };
    let origin = (base.0 + f64::from(phase.0), base.1 + f64::from(phase.1));
    let s = f64::from(scale);
    let inv_scale = if s.is_finite() && s > 0.0 { 1.0 / s.max(photocraft_compose::pattern::MIN_PLACEMENT_SCALE) } else { 1.0 };
    let a = f64::from(angle).to_radians();
    Placement { origin, cs: (a.cos(), a.sin()), inv_scale }
}

/// (inside width, outside width) of a stroke.
pub fn stroke_widths(st: &photocraft_doc::StrokeFx) -> (f32, f32) {
    match st.position {
        StrokePosition::Outside => (0.0, st.size),
        StrokePosition::Inside => (st.size, 0.0),
        StrokePosition::Center => (st.size / 2.0, st.size / 2.0),
    }
}

pub(super) fn style_index(s: photocraft_doc::GradientStyle) -> f32 {
    match s {
        photocraft_doc::GradientStyle::Linear => 0.0,
        photocraft_doc::GradientStyle::Radial => 1.0,
        photocraft_doc::GradientStyle::Angle => 2.0,
        photocraft_doc::GradientStyle::Reflected => 3.0,
        photocraft_doc::GradientStyle::Diamond => 4.0,
    }
}

fn sample_stops4(stops: &[(f32, [f32; 4])], t: f32) -> [f32; 4] {
    match stops {
        [] => [0.0; 4],
        [only] => only.1,
        _ => {
            if t <= stops[0].0 {
                return stops[0].1;
            }
            for w in stops.windows(2) {
                let (a, b) = (&w[0], &w[1]);
                if t <= b.0 {
                    let k = if b.0 > a.0 { (t - a.0) / (b.0 - a.0) } else { 0.0 };
                    return std::array::from_fn(|i| a.1[i] + (b.1[i] - a.1[i]) * k);
                }
            }
            stops[stops.len() - 1].1
        }
    }
}

fn lut_rows(f: impl Fn(usize, f32) -> f32, rows: usize) -> Vec<[f32; 4096]> {
    (0..rows)
        .map(|r| {
            let mut row = [0.0f32; 4096];
            for (k, v) in row.iter_mut().enumerate() {
                *v = f(r, k as f32 / 4095.0);
            }
            row
        })
        .collect()
}

type Program = (i32, [[f32; 4]; 4], Option<Vec<[f32; 4096]>>);

/// What the LUT rows of `adj` at `depth` are built from, hashed bit for bit (so `-0.0` and `0.0`
/// stay apart): every field the row builder reads and nothing else, so settings outside the
/// tables (Hue/Saturation's master sliders) don't add entries. The settings are destructured in
/// full (Hue/Saturation's builder takes only `ranges`), so a new field fails to compile here until
/// it is placed. `None`: rows aren't cached.
pub(super) fn row_key(adj: &Adjustment, depth: photocraft_color::SampleType) -> Option<u64> {
    use photocraft_doc::adjust::{CurvePoint, HueRange, LevelsChannel};
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let level = |h: &mut std::collections::hash_map::DefaultHasher, c: &LevelsChannel| {
        let LevelsChannel { in_black, in_white, gamma, out_black, out_white } = c;
        [in_black, in_white, gamma, out_black, out_white].map(|v| v.to_bits()).hash(h);
    };
    let curve = |h: &mut std::collections::hash_map::DefaultHasher, c: &[CurvePoint]| {
        c.len().hash(h);
        for CurvePoint { input, output } in c {
            (input.to_bits(), output.to_bits()).hash(h);
        }
    };
    match adj {
        // adjust::tone_luts_depth, which rounds to the depth's quantum.
        Adjustment::Levels { master, per_channel, space, black } => {
            (0u8, depth, *space as u8).hash(&mut h);
            for c in [master, &per_channel[0], &per_channel[1], &per_channel[2], black] {
                level(&mut h, c);
            }
        }
        Adjustment::Curves { master, per_channel, space, black, pencil } => {
            (1u8, depth, *space as u8, *pencil).hash(&mut h);
            for c in [master, &per_channel[0], &per_channel[1], &per_channel[2], black] {
                curve(&mut h, c);
            }
        }
        // adjust::hue_range_tables reads only the ranges, at any depth.
        Adjustment::HueSaturation { ranges, .. } => {
            2u8.hash(&mut h);
            for HueRange { hue, saturation, lightness, bounds } in ranges {
                [hue, saturation, lightness].map(|v| v.to_bits()).hash(&mut h);
                bounds.map(f32::to_bits).hash(&mut h);
            }
        }
        // adjust::BalanceCurve::rgb, at any depth.
        Adjustment::ColorBalance { shadows, midtones, highlights, preserve_luminosity } => {
            (3u8, *preserve_luminosity).hash(&mut h);
            for tone in [shadows, midtones, highlights] {
                tone.map(f32::to_bits).hash(&mut h);
            }
        }
        _ => return None,
    }
    Some(h.finish())
}

/// LUT rows for `adj` at `depth`, built by `build` once per [`row_key`] and reused by later plans
/// (`compose::lut_rows`): the Levels tables alone took 1–2 ms per layer on every plan (#11498).
fn cached_rows(adj: &Adjustment, depth: photocraft_color::SampleType, build: impl FnOnce() -> Vec<[f32; 4096]>) -> Vec<[f32; 4096]> {
    match row_key(adj, depth) {
        Some(key) => photocraft_compose::lut_rows::cached(key, build),
        None => build(),
    }
}

/// A CPU LUT (4096 entries) as one texture row.
fn to_row(t: &[f32]) -> [f32; 4096] {
    let mut row = [0.0f32; 4096];
    for (o, v) in row.iter_mut().zip(t) {
        *o = *v;
    }
    row
}

/// Whether the adjustment kernel can evaluate `adj` in a document of colour `mode`: Levels and
/// Curves on CMYK ink or Lab channels convert through ICC profiles per pixel, and so do the
/// adjustments a Lab document evaluates on L, a and b (`photocraft_compose::adjust::lab_channel_adjustment`)
/// and a CMYK document on its inks (`cmyk_channel_adjustment`), which only the CPU does.
pub fn adjustment_on_gpu(adj: &Adjustment, mode: photocraft_color::ColorMode) -> bool {
    use photocraft_compose::adjust::{cmyk_channel_adjustment, lab_channel_adjustment};
    let tone_in_space =
        matches!(adj, Adjustment::Levels { space: ToneSpace::Cmyk | ToneSpace::Lab, .. } | Adjustment::Curves { space: ToneSpace::Cmyk | ToneSpace::Lab, .. });
    let own_channels = match mode {
        photocraft_color::ColorMode::Lab => lab_channel_adjustment(adj),
        photocraft_color::ColorMode::Cmyk => cmyk_channel_adjustment(adj),
        _ => false,
    };
    !tone_in_space && !own_channels
}

/// A tone transfer as the shader's `t_decode`/`t_encode` exponent (0: the sRGB curve).
pub(super) fn transfer_exponent(t: Transfer) -> f32 {
    match t {
        Transfer::Srgb => 0.0,
        Transfer::Gamma(g) => g,
    }
}

/// The `fs_adjmix` kind that shades the backdrop itself (`compose::adjust::shading`): the
/// layer's opacity × mask is the shadow amount fed into the maths, not a mix of a full-strength
/// result, so Shading doesn't go through the `adjust()` kernel.
pub const SHADING_KIND: i32 = 19;

/// Shading for `fs_adjmix` (`shading_px` in compose.wgsl): the colour word (mood colour and the
/// transfer exponent), the parameters, and the gamut table as LUT rows (`TABLE_L` × `TABLE_H`
/// entries, lightness-major).
pub fn shading_program(s: &photocraft_doc::adjust::Shading, transfer: Transfer) -> ([f32; 4], [[f32; 4]; 4], Vec<[f32; 4096]>) {
    use photocraft_compose::adjust::shading::Prepared;
    let prepared = Prepared::new(s);
    let (s, dir) = (prepared.settings(), prepared.ambient_direction());
    let color = [s.mood[0], s.mood[1], s.mood[2], transfer_exponent(transfer)];
    let amb = prepared.ambient_light();
    let extras = vec![
        s.chroma_retention,
        s.self_bounce,
        prepared.terminator_hue(),
        s.terminator_amount,
        s.terminator_position,
        s.terminator_width,
        if s.physical { 1.0 } else { 0.0 },
        amb[0],
        amb[1],
        amb[2],
        if s.picker_axes { 1.0 } else { 0.0 },
        s.saturation_shift,
    ];
    let params = [
        [s.depth, s.saturation, s.hue_shift, s.split_hue],
        [s.protect_neutrals, s.ambient_amount, s.protect_darks, s.steps as f32],
        [dir[0], dir[1], s.mood_amount, 0.0],
        [if s.literal_curve { 1.0 } else { 0.0 }, s.saturation_curve, 0.0, 0.0],
    ];
    (color, params, rows_with(&with_curves(extras, prepared.path(), prepared.hue_curve())))
}

/// The `fs_adjmix` kind for Lighting (`compose::adjust::lighting`), planned like Shading.
pub const LIGHTING_KIND: i32 = 20;

/// Where the Advanced Curve's flag sits in the extras: the Hue Curve's flag follows, then the
/// Advanced Curve's table (two words a point), then the Hue Curve's.
const PATH_EXTRA: usize = 15;

/// `extras` with the Advanced Curve (`photocraft_compose::adjust::shading::path_table`) and the
/// Hue Curve (`hue_table`) after them, as `shading_path_at` and `shading_hue_at` in compose.wgsl
/// read them; nothing when both are straight.
fn with_curves(mut extras: Vec<f32>, path: Option<&[[f32; 2]]>, hue: Option<&[f32]>) -> Vec<f32> {
    use photocraft_compose::adjust::shading::PATH_LEN;
    if path.is_none() && hue.is_none() {
        return extras;
    }
    debug_assert!(extras.len() <= PATH_EXTRA);
    let (path_at, hue_at) = (PATH_EXTRA + 2, PATH_EXTRA + 2 + 2 * PATH_LEN);
    extras.resize(hue_at + PATH_LEN, 0.0);
    if let Some(t) = path {
        extras[PATH_EXTRA] = 1.0;
        for (i, v) in t.iter().flatten().take(2 * PATH_LEN).enumerate() {
            extras[path_at + i] = *v;
        }
    }
    if let Some(t) = hue {
        extras[PATH_EXTRA + 1] = 1.0;
        for (i, v) in t.iter().take(PATH_LEN).enumerate() {
            extras[hue_at + i] = *v;
        }
    }
    extras
}

/// The gamut table as LUT rows with `extras` (the parameters that don't fit the four words)
/// right after it, read by `shading_extra` in compose.wgsl.
fn rows_with(extras: &[f32]) -> Vec<[f32; 4096]> {
    let mut rows = chroma_rows();
    let base = photocraft_compose::adjust::shading::chroma_table().len();
    for (i, v) in extras.iter().enumerate() {
        let at = base + i;
        while rows.len() * 4096 <= at {
            rows.push([0.0; 4096]);
        }
        rows[at / 4096][at % 4096] = *v;
    }
    rows
}

/// The gamut table as LUT rows, shared by Shading and Lighting.
fn chroma_rows() -> Vec<[f32; 4096]> {
    static ROWS: std::sync::OnceLock<Vec<[f32; 4096]>> = std::sync::OnceLock::new();
    ROWS.get_or_init(|| photocraft_compose::adjust::shading::chroma_table().chunks(4096).map(to_row).collect()).clone()
}

/// Lighting for `fs_adjmix` (`lighting_px` in compose.wgsl): the colour word (glow colour and
/// the transfer exponent), the parameters, and the gamut table as LUT rows.
pub fn lighting_program(s: &photocraft_doc::adjust::Lighting, transfer: Transfer) -> ([f32; 4], [[f32; 4]; 4], Vec<[f32; 4096]>) {
    let prepared = photocraft_compose::adjust::lighting::Prepared::new(s);
    let (s, dir) = (prepared.settings(), prepared.light_direction());
    let color = [s.glow[0], s.glow[1], s.glow[2], transfer_exponent(transfer)];
    let params = [
        [s.lift, s.saturation, s.hue_shift, s.light_hue],
        [s.protect_neutrals, s.light_amount, s.protect_darks, s.steps as f32],
        [dir[0], dir[1], s.glow_amount, 0.0],
        [if s.literal_curve { 1.0 } else { 0.0 }, s.saturation_curve, s.highlight_fade, prepared.light_chroma()],
    ];
    let extras = vec![s.gloss, s.gloss_size, if s.metallic { 1.0 } else { 0.0 }];
    (color, params, rows_with(&with_curves(extras, prepared.path(), prepared.hue_curve())))
}

/// An `fs_adjmix` program: kind, colour word, parameters, LUT rows.
pub type AmountProgram = (i32, [f32; 4], [[f32; 4]; 4], Vec<[f32; 4096]>);

/// The `fs_adjmix` program of an adjustment that reads its mask as the amount (Shading,
/// Lighting); None for any other adjustment.
pub fn amount_program(adj: &Adjustment, transfer: Transfer) -> Option<AmountProgram> {
    match adj {
        Adjustment::Shading(s) => {
            let (c, p, r) = shading_program(s, transfer);
            Some((SHADING_KIND, c, p, r))
        }
        Adjustment::Lighting(s) => {
            let (c, p, r) = lighting_program(s, transfer);
            Some((LIGHTING_KIND, c, p, r))
        }
        _ => None,
    }
}

/// Adjustment → (kernel kind, parameters, LUT rows). Kinds are the `switch` in `adjust()`.
pub fn adjustment_program(adj: &Adjustment, transfer: Transfer, depth: photocraft_color::SampleType, mode: photocraft_color::ColorMode) -> Program {
    let mut p = [[0.0f32; 4]; 4];
    match adj {
        Adjustment::Invert => (1, p, None),
        Adjustment::Threshold { level } => {
            // The level, the depth's split (compose::adjust::threshold_white) and the level in 16 bits.
            let t = (level * 255.0).round();
            p[0] = match depth {
                photocraft_color::SampleType::U8 => [t, 1.0, 0.0, 0.0],
                photocraft_color::SampleType::U16 => [t, 2.0, (t * 32768.0 / 255.0).round(), 0.0],
                photocraft_color::SampleType::F32 => [t, 0.0, 0.0, 0.0],
            };
            (2, p, None)
        }
        Adjustment::Posterize { levels } => {
            // The levels, and the 16-bit rule (compose::adjust::posterize_in).
            p[0][0] = (*levels).clamp(2, 255) as f32;
            p[0][1] = if depth == photocraft_color::SampleType::U16 { 1.0 } else { 0.0 };
            (3, p, None)
        }
        Adjustment::BrightnessContrast { brightness, contrast, legacy: true } => {
            let c = contrast.clamp(-100.0, 99.0);
            let k = if c >= 0.0 { 1.0 / (1.0 - c / 100.0) } else { 1.0 + c / 100.0 };
            // Brightness before contrast when it is raised, after it when lowered (compose::adjust).
            let (pre, post) = if c >= 0.0 { (brightness / 255.0, 0.0) } else { (0.0, brightness / 255.0) };
            // 32-bit documents pivot at 127 of 255 and don't clip (the shader checks F_HDR).
            let pivot = if depth == photocraft_color::SampleType::F32 { 127.0 / 255.0 } else { photocraft_compose::adjust::LEGACY_PIVOT };
            p[0] = [pre, k, pivot, post];
            (4, p, None)
        }
        Adjustment::BrightnessContrast { brightness, contrast, .. } => {
            // Modern B/C: the CPU's lookup table (compose::adjust::modern_lut) on every channel,
            // through the Levels / Curves kernel.
            let row = to_row(&adjust::modern_lut(*brightness, *contrast));
            (7, p, Some(vec![row; 3]))
        }
        Adjustment::Exposure { exposure, offset, gamma } => {
            p[0] = [2f32.powf(*exposure), *offset, gamma.max(0.01), transfer_exponent(transfer.for_exposure())];
            (6, p, None)
        }
        Adjustment::Levels { master, per_channel, space: ToneSpace::Rgb, .. } if depth == photocraft_color::SampleType::F32 => {
            // Twenty coefficients exceed the sixteen uniform parameters. Store four records
            // in LUT row 0, read texel-exact by the analytic float Levels kernel.
            let mut row = [0.0f32; 4096];
            for (i, ch) in std::iter::once(master).chain(per_channel).enumerate() {
                let coefficients = [ch.in_black, ch.in_white, ch.gamma.max(0.01), ch.out_black, ch.out_white];
                row[i * 5..i * 5 + 5].copy_from_slice(&coefficients);
            }
            (17, p, Some(vec![row]))
        }
        // RGB space only (see `adjustment_on_gpu`); the rows are the CPU's channel∘master LUTs.
        Adjustment::Levels { .. } | Adjustment::Curves { .. } => {
            for (v, identity) in p[0].iter_mut().zip(adjust::float_tone_identity(adj, Some(depth))) {
                *v = if identity { 1.0 } else { 0.0 };
            }
            // p0.w: continue the curve past 0..1 (32-bit RGB Curves, #7157).
            p[0][3] = if adjust::float_tone_extrapolates(adj, Some(depth), mode) { 1.0 } else { 0.0 };
            (7, p, Some(cached_rows(adj, depth, || adjust::tone_luts_depth(adj, Some(depth)).iter().take(3).map(|t| to_row(t)).collect())))
        }
        Adjustment::HueSaturation { hue, saturation, lightness, colorize, ranges } => {
            let sat = adjust::colorize_saturation(saturation / 100.0, lightness / 100.0, *colorize, Some(depth));
            p[0] = [*hue, sat, lightness / 100.0, if *colorize { 1.0 } else { 0.0 }];
            if !*colorize && ranges.iter().any(|r| !r.is_neutral()) {
                // Range edits: hue-indexed rows (shift, saturation, lightness), as on the CPU.
                p[1][0] = 1.0;
                (8, p, Some(cached_rows(adj, depth, || adjust::hue_range_tables(ranges).iter().map(|t| to_row(t)).collect())))
            } else {
                (8, p, None)
            }
        }
        Adjustment::Vibrance { vibrance, saturation } => {
            // compose::adjust::vibrance_px; 32-bit samples aren't clipped at 1.
            let hi = if depth == photocraft_color::SampleType::F32 { f32::MAX } else { 1.0 };
            p[0] = [vibrance / 100.0, saturation / 100.0, transfer_exponent(transfer), hi];
            let b = adjust::VIBRANCE_BOOST;
            p[1] = [b[0], b[1], b[2], b[3]];
            p[2] = [b[4], b[5], b[6], 0.0];
            (9, p, None)
        }
        Adjustment::ChannelMixer { matrix, monochrome } => {
            // compose::adjust: 32-bit documents cut each percentage to 1/1024, count 255/512 of
            // the constant and don't clip (the shader checks F_HDR).
            let hdr = depth == photocraft_color::SampleType::F32;
            let cut = |v: f32| if hdr { (v * 1024.0).trunc() / 1024.0 } else { v };
            let rows = matrix.map(|r| [cut(r[0]), cut(r[1]), cut(r[2]), if hdr { r[3] * 255.0 / 512.0 } else { r[3] }]);
            p[0] = rows[0];
            p[1] = rows[1];
            p[2] = rows[2];
            p[3][0] = if *monochrome { 1.0 } else { 0.0 };
            (10, p, None)
        }
        Adjustment::PhotoFilter { color, density, preserve_luminosity } => {
            // compose::adjust: the linear-light matrix, then SetLum on the encoded values (8/16-bit).
            let linear_doc = depth == photocraft_color::SampleType::F32;
            let m = adjust::photo_filter_matrix(*color, *density, *preserve_luminosity && linear_doc);
            for (row, m) in p.iter_mut().zip(m) {
                *row = [m[0], m[1], m[2], 0.0];
            }
            p[3] = [if *preserve_luminosity && !linear_doc { 1.0 } else { 0.0 }, transfer_exponent(transfer), 0.0, 0.0];
            (11, p, None)
        }
        Adjustment::BlackWhite { weights, tint } => {
            p[0] = [weights[0], weights[1], weights[2], weights[3]];
            p[1] = [weights[4], weights[5], if tint.is_some() { 1.0 } else { 0.0 }, 0.0];
            if let Some(t) = tint {
                p[2] = [t[0], t[1], t[2], 0.0];
            }
            (12, p, None)
        }
        Adjustment::GradientMap { stops, reverse, dither, midpoints, blend } => {
            let stops = &*photocraft_doc::adjust::gradient_map_stops(stops, midpoints, blend);
            p[0][0] = if *reverse { 1.0 } else { 0.0 };
            p[0][1] = if *dither { 1.0 } else { 0.0 };
            let s4: Vec<(f32, [f32; 4])> = stops.iter().map(|(t, c)| (*t, [c[0], c[1], c[2], 1.0])).collect();
            let sample = |t: f32| if s4.is_empty() { [t, t, t, 1.0] } else { sample_stops4(&s4, t) };
            let mut rows = lut_rows(|r, t| sample(t)[r], 3);
            // Checked when planned (`check_gradient_stops`).
            add_edges(&mut rows, &gradient_edges(stops.iter().map(|s| s.0)).unwrap_or_default(), sample);
            (13, p, Some(rows))
        }
        Adjustment::ColorBalance { shadows, midtones, highlights, preserve_luminosity } => {
            // Per-channel curves (compose::adjust::BalanceCurve), through the Levels kernel.
            let rows = || {
                let curves = adjust::BalanceCurve::rgb([*shadows, *midtones, *highlights], *preserve_luminosity);
                lut_rows(|ch, v| curves[ch].eval(v), 3)
            };
            (7, p, Some(cached_rows(adj, depth, rows)))
        }
        Adjustment::SelectiveColor { relative, adjustments } => {
            // 9 ranges × CMYK don't fit the 16 params: they go in LUT row 0 (read texel-exact).
            p[0][0] = if *relative { 1.0 } else { 0.0 };
            let mut row = [0.0f32; 4096];
            for (i, v) in adjustments.iter().flatten().enumerate() {
                row[i] = *v;
            }
            (15, p, Some(vec![row]))
        }
        Adjustment::ColorLookup { lut: Some(table), size, tetrahedral, dither, .. } if lut3d_len(*size).is_some_and(|len| table.len() >= len) => {
            // The flattened table (n³ RGB triplets) spans as many 4096-wide rows as it needs.
            let n = *size as usize;
            let rows = lut3d_len(*size)
                .and_then(|len| table.get(..len))
                .unwrap_or_default()
                .chunks(4096)
                .map(|c| {
                    let mut row = [0.0f32; 4096];
                    row[..c.len()].copy_from_slice(c);
                    row
                })
                .collect();
            p[0] = [n as f32, if *tetrahedral { 1.0 } else { 0.0 }, if *dither { 1.0 } else { 0.0 }, 0.0];
            (16, p, Some(rows))
        }
        Adjustment::Grain { amount, size, roughness, .. } => {
            // compose::adjust::{grain_noise, grain_px} with the same filter (the raw noise is
            // integer-exact).
            let g = photocraft_compose::adjust::GrainParams::new(*amount, *size, *roughness);
            if g.is_identity() {
                return (0, p, None);
            }
            let k = g.kernel;
            p[0] = [k[0], k[1], k[2], k[3]];
            p[1] = [k[4], k[5], 0.0, 0.0];
            (18, p, None)
        }
        // Identity on the CPU too (not evaluated there).
        Adjustment::ColorLookup { .. } | Adjustment::Unsupported { .. } => (0, p, None),
        // Planned by `Planner::amount_mix`, never through `adjust()`.
        Adjustment::Shading(_) | Adjustment::Lighting(_) => (0, p, None),
        // Planned by `Planner::chromatic` ([`chromatic_program`]); one that changes nothing (no
        // shift, or no colour channels to shift) is the identity here.
        Adjustment::ChromaticAberration(_) => (0, p, None),
        // Planned by `Planner::blur`, never through here.
        Adjustment::Blur(_) => (0, p, None),
        // Planned by `Planner::greys`.
        Adjustment::CleanGreys(_) => (0, p, None),
    }
}

/// The `fs_adjust` kinds of Chromatic Aberration's passes (`ca_blur`, `ca_px` in compose.wgsl).
pub const CA_BLUR_KIND: i32 = 21;
pub const CA_KIND: i32 = 22;

/// The kinds of `Kernel::Blur` passes (`fs_blur` in compose.wgsl).
pub const BLUR_PREPARE: i32 = 0;
pub const BLUR_FILL: i32 = 1;
pub const BLUR_TAPS: i32 = 2;
pub const BLUR_STREAK: i32 = 3;
pub const BLUR_RESOLVE: i32 = 4;
/// Clean Greys' passes, which read around a pixel as Blur's do and run in the same kernel.
pub const GREYS_PREPARE: i32 = 5;
pub const GREYS_LINE: i32 = 6;
pub const GREYS_TONE: i32 = 7;
pub const GREYS_RIM: i32 = 8;
pub const GREYS_DIVIDE: i32 = 9;
pub const GREYS_RESOLVE: i32 = 10;
pub const GREYS_STROKE: i32 = 11;

/// Blur taps as LUT rows, x, y and weight one after another (`blur_tap`).
pub fn tap_rows(taps: &[photocraft_compose::adjust::blur::kernel::Tap]) -> Vec<[f32; 4096]> {
    taps.chunks(1365)
        .map(|c| {
            let mut row = [0.0f32; 4096];
            for (o, v) in row.iter_mut().zip(c.iter().flatten()) {
                *o = *v;
            }
            row
        })
        .collect()
}

/// The shift pass's parameters and, with softness, the blur's (sigma, radius).
pub type ChromaticProgram = ([[f32; 4]; 4], Option<(f32, i32)>);

/// Chromatic Aberration's passes (`compose::adjust::chromatic`): the shift's parameters (p0:
/// centre x, y, centre-to-corner distance, falloff; p1: red and blue shift, offset x, y; p2: the
/// canvas) and, with softness, the blur's (sigma, radius). `None` when it changes nothing:
/// no shift, or a document without colour channels.
pub fn chromatic_program(
    c: &photocraft_doc::adjust::ChromaticAberration,
    canvas: photocraft_geom::Rect,
    mode: photocraft_color::ColorMode,
) -> Option<ChromaticProgram> {
    use photocraft_color::ColorMode;
    use photocraft_compose::adjust::chromatic;
    let c = c.sanitized();
    if c.is_identity() || matches!(mode, ColorMode::Grayscale | ColorMode::Bitmap | ColorMode::Duotone) || canvas.is_empty() {
        return None;
    }
    let g = chromatic::geometry(&c, canvas);
    let radius = c.blur_radius();
    let blur = (radius > 0).then(|| (chromatic::blur_sigma(&c), radius));
    let p = [
        [g.cx, g.cy, g.corner, c.falloff],
        [c.red_shift, c.blue_shift, c.offset_x, c.offset_y],
        [canvas.x0 as f32, canvas.y0 as f32, canvas.x1 as f32, canvas.y1 as f32],
        [if blur.is_some() { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
    ];
    Some((p, blur))
}

/// A gradient's colour and alpha as four 4096-entry LUT rows (`lut_tex`), with its hard edges
/// ([`add_edges`]).
pub(super) fn gradient_rows(g: &Gradient) -> Vec<[f32; 4096]> {
    let sample = |t: f32| photocraft_compose::effects::sample_gradient(g, t);
    let mut rows = vec![[0.0f32; 4096]; 4];
    for k in 0..4096 {
        let v = sample(k as f32 / 4095.0);
        for (ch, row) in rows.iter_mut().enumerate() {
            row[k] = v[ch];
        }
    }
    // Checked when planned (`check_gradient_stops`).
    let edges = gradient_edges(g.stops.iter().map(|s| s.0).chain(g.opacity_stops.iter().map(|s| s.0))).unwrap_or_default();
    add_edges(&mut rows, &edges, sample);
    rows
}

/// The LUT rows past the four colour rows that keep a gradient's hard edges (`glut` in
/// compose.wgsl): where in each step an edge falls (-1: none), then the colour just before it and
/// just after it.
pub const EDGE_ROW: usize = 4;
pub const EDGE_ROWS: usize = 13;
/// How far either side of an edge its two colours are read.
const EDGE_EPS: f32 = 2e-6;

/// Where a gradient has hard edges: runs of stops (colour and opacity together, in any order)
/// closer than one LUT step, each as (first, last). Linear interpolation between LUT entries
/// would soften them, so [`add_edges`] keeps them. Two edges in one step can't be kept apart:
/// those (rare) composite on the CPU (#3053).
pub(super) fn gradient_edges(positions: impl IntoIterator<Item = f32>) -> Result<Vec<(f32, f32)>, Unsupported> {
    const STEP: f32 = 1.0 / 4095.0;
    let mut p: Vec<f32> = positions.into_iter().filter(|t| t.is_finite()).map(|t| t.clamp(0.0, 1.0)).collect();
    p.sort_by(f32::total_cmp);
    let crowded = || Unsupported("gradient stops crowded into one step (composited on the CPU)".into());
    let mut edges: Vec<(f32, f32)> = Vec::new();
    let mut i = 0;
    while i < p.len() {
        let mut j = i;
        while j + 1 < p.len() && p[j + 1] - p[j] < STEP {
            j += 1;
        }
        if j > i {
            if p[j] - p[i] >= STEP {
                return Err(crowded());
            }
            edges.push((p[i], p[j]));
        }
        i = j + 1;
    }
    // At most one edge per step, and one step clear of each other's (an edge on an entry marks
    // the steps either side).
    if edges.windows(2).any(|w| (w[1].0 + w[1].1) * 0.5 - (w[0].0 + w[0].1) * 0.5 < STEP * 2.0) {
        return Err(crowded());
    }
    Ok(edges)
}

/// Adds the [`EDGE_ROWS`] layout to four colour `rows` (padded to four) for `edges` from
/// [`gradient_edges`], `sample` giving the colour at a position. Nothing without edges.
pub(super) fn add_edges(rows: &mut Vec<[f32; 4096]>, edges: &[(f32, f32)], sample: impl Fn(f32) -> [f32; 4]) {
    if edges.is_empty() {
        return;
    }
    rows.resize(EDGE_ROW, [0.0; 4096]);
    rows.push([-1.0; 4096]);
    rows.resize(EDGE_ROWS, [0.0; 4096]);
    for &(lo, hi) in edges {
        let (before, after) = (sample((lo - EDGE_EPS).max(0.0)), sample((hi + EDGE_EPS).min(1.0)));
        let x = (lo + hi) * 0.5 * 4095.0;
        let k = x.round();
        // On an entry: the step before ends at it, the step after starts at it.
        let marks: Vec<(usize, f32)> = if (x - k).abs() < 1e-3 {
            let k = k as usize;
            [(k > 0).then(|| (k - 1, 1.0)), (k < 4095).then_some((k, 0.0))].into_iter().flatten().collect()
        } else {
            vec![(x.floor() as usize, x - x.floor())]
        };
        for (i, at) in marks {
            if i >= 4096 {
                continue;
            }
            rows[EDGE_ROW][i] = at;
            for ch in 0..4 {
                rows[EDGE_ROW + 1 + ch][i] = before[ch];
                rows[EDGE_ROW + 5 + ch][i] = after[ch];
            }
        }
    }
}

/// Whether the GPU can draw these stops (colour and opacity together): see [`gradient_edges`].
pub(super) fn check_gradient_stops(positions: impl IntoIterator<Item = f32>) -> Result<(), Unsupported> {
    gradient_edges(positions).map(|_| ())
}

/// Mode index used by the shader (declaration order of [`BlendMode`]).
pub fn mode_index(m: BlendMode) -> i32 {
    match m {
        BlendMode::PassThrough => 0,
        BlendMode::Normal => 1,
        BlendMode::Dissolve => 2,
        BlendMode::Darken => 3,
        BlendMode::Multiply => 4,
        BlendMode::ColorBurn => 5,
        BlendMode::LinearBurn => 6,
        BlendMode::DarkerColor => 7,
        BlendMode::Lighten => 8,
        BlendMode::Screen => 9,
        BlendMode::ColorDodge => 10,
        BlendMode::LinearDodge => 11,
        BlendMode::LighterColor => 12,
        BlendMode::Overlay => 13,
        BlendMode::SoftLight => 14,
        BlendMode::HardLight => 15,
        BlendMode::VividLight => 16,
        BlendMode::LinearLight => 17,
        BlendMode::PinLight => 18,
        BlendMode::HardMix => 19,
        BlendMode::Difference => 20,
        BlendMode::Exclusion => 21,
        BlendMode::Subtract => 22,
        BlendMode::Divide => 23,
        BlendMode::Hue => 24,
        BlendMode::Saturation => 25,
        BlendMode::Color => 26,
        BlendMode::Luminosity => 27,
        BlendMode::Reflect => 28,
        BlendMode::Glow => 29,
        BlendMode::Negation => 30,
        BlendMode::Xor => 31,
        BlendMode::PaintNetColorBurn => 32,
        BlendMode::PaintNetColorDodge => 33,
    }
}

/// Whether `Planner::content` draws `layer` as one `Planner::content_pass`: not a group's stack,
/// an adjustment, or a pattern fill painted in passes.
pub(super) fn single_content_pass(layer: &Layer) -> bool {
    match &layer.content {
        LayerContent::Group(_) | LayerContent::Adjustment(_) => false,
        LayerContent::Fill(f @ Fill::Pattern { .. }) => layer.fill_cache.as_ref().is_some_and(|c| c.fill == *f),
        _ => true,
    }
}
