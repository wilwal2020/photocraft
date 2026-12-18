//! Depth Anything 3 on ONNX Runtime: how near each part of a picture is, guessed from the picture
//! alone (the Blur layer's Depth Map).
//!
//! The model is DA3MONO-LARGE (Apache-2.0) in Jens Duttke's ONNX export, in half precision. It
//! takes the whole picture stretched to a square of one of [`SIDES`] and answers with disparity:
//! high is near, 0 is the sky. The export's free sizes must stay free: pinned, ONNX Runtime 1.24 to
//! 1.27 crashes or gives a wrong map (its model card).

use std::path::PathBuf;

use crate::{Device, MlError};

/// The model's file.
pub const FILE: &str = "da-v3-mono-large_fp16_opset21_optimized.onnx";

/// The file names looked for, in order: half precision, then the smaller 4-bit export.
pub const FILES: &[&str] = &[FILE, "da-v3-mono-large_q4f16_opset21_optimized.onnx"];

/// The model's name in messages.
pub const NAME: &str = "Depth Anything 3";

/// The square sides the export runs at; any other gives a NaN.
pub const SIDES: [usize; 5] = [1036, 728, 518, 364, 252];

/// The darkest and brightest few of a map's values (this part of them) don't set its range.
const TAIL: f32 = 0.002;

/// A picture's depth.
#[derive(Clone, Debug)]
pub struct Depth {
    /// `side` × `side`, 1 = the nearest, 0 = the farthest. All 0 when everything is equally far.
    pub near: Vec<f32>,
    /// What the model saw: planar RGB 0–1, `side` × `side`.
    pub seen: Vec<f32>,
    pub side: usize,
    pub device: Device,
}

/// The model's file, or why there is none.
pub fn model_file() -> Result<PathBuf, MlError> {
    let dirs = crate::search_dirs();
    crate::find_in(&dirs, FILES).ok_or_else(|| MlError::ModelMissing { model: NAME, file: FILE, searched: crate::list(&dirs) })
}

/// The side a `w` × `h` picture is shown at: the smallest that keeps all of it, else the largest.
fn side_for(w: usize, h: usize) -> usize {
    SIDES.into_iter().rev().find(|s| *s >= w.max(h)).unwrap_or(SIDES[0])
}

/// For each of `to` pixels, the `from` pixels it covers and their shares (which add up to 1):
/// averaged when shrinking, in between when enlarging.
fn spans(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
    let k = from as f32 / to as f32;
    (0..to)
        .map(|i| {
            if k <= 1.0 {
                let at = ((i as f32 + 0.5) * k - 0.5).clamp(0.0, (from - 1) as f32);
                let (lo, part) = (at as usize, at.fract());
                return vec![(lo, 1.0 - part), ((lo + 1).min(from - 1), part)];
            }
            let (a, b) = (i as f32 * k, (i + 1) as f32 * k);
            (a as usize..from.min(b.ceil() as usize)).map(|p| (p, (b.min(p as f32 + 1.0) - a.max(p as f32)).max(0.0) / k)).collect()
        })
        .collect()
}

/// The `w` × `h` picture (interleaved RGB) stretched to a square: planar RGB 0–1.
fn square(rgb: &[u8], (w, h): (usize, usize), side: usize) -> Vec<f32> {
    let (cols, rows) = (spans(w, side), spans(h, side));
    let mut out = vec![0.0f32; 3 * side * side];
    let mut line = vec![0.0f32; 3 * w];
    for (y, row) in rows.iter().enumerate() {
        line.fill(0.0);
        for (sy, share) in row {
            for (l, v) in line.iter_mut().zip(&rgb[3 * w * sy..]) {
                *l += share * f32::from(*v) / 255.0;
            }
        }
        for (x, col) in cols.iter().enumerate() {
            for c in 0..3 {
                out[(c * side + y) * side + x] = col.iter().map(|(sx, share)| share * line[3 * sx + c]).sum();
            }
        }
    }
    out
}

/// Disparity as 0 (far) to 1 (near), over the range all but [`TAIL`] of it lies in.
fn normalise(mut d: Vec<f32>) -> Result<Vec<f32>, MlError> {
    if d.is_empty() || d.iter().any(|v| !v.is_finite()) {
        return Err(MlError::Inference(format!("{NAME} gave no usable depth")));
    }
    let mut sorted = d.clone();
    sorted.sort_unstable_by(f32::total_cmp);
    let skip = (sorted.len() as f32 * TAIL) as usize;
    let (lo, hi) = (sorted[skip], sorted[sorted.len() - 1 - skip]);
    let range = hi - lo;
    for v in &mut d {
        *v = if range > 1e-4 { ((*v - lo) / range).clamp(0.0, 1.0) } else { 0.0 };
    }
    Ok(d)
}

/// How near each part of the `w` × `h` picture (interleaved RGB) is. Loads the model first if it
/// isn't loaded (seconds). `cancelled` is asked between the steps.
pub fn estimate(rgb: &[u8], (w, h): (usize, usize), cancelled: &dyn Fn() -> bool) -> Result<Depth, MlError> {
    if w == 0 || h == 0 || w.checked_mul(h).and_then(|n| n.checked_mul(3)) != Some(rgb.len()) {
        return Err(MlError::BadInput("the picture's size doesn't fit its pixels".into()));
    }
    let largest = side_for(w, h);
    let mut failed = MlError::Unsupported;
    // Too little graphics memory for a large square may do for a smaller one.
    for side in SIDES.into_iter().filter(|s| *s <= largest) {
        if cancelled() {
            return Err(MlError::Cancelled);
        }
        let seen = square(rgb, (w, h), side);
        match run(&seen, side).and_then(|(d, device)| Ok((normalise(d)?, device))) {
            Ok((near, device)) => return Ok(Depth { near, seen, side, device }),
            Err(e @ MlError::Inference(_)) => {
                log::warn!("[ml] {NAME} at {side}: {e}");
                failed = e;
            }
            Err(e) => return Err(e),
        }
    }
    Err(failed)
}

#[cfg(not(target_arch = "wasm32"))]
use native::run;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{availability, ready};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::sync::{Mutex, PoisonError};

    use half::f16;
    use ort::session::Session;
    use ort::value::Tensor;

    use super::NAME;
    use crate::{Device, MlError, runtime};

    static SLOT: Mutex<Option<(Session, Device)>> = Mutex::new(None);
    static KEEP: crate::idle::Keeper = crate::idle::Keeper::new();
    /// About 2 GB of graphics memory while loaded, and one map is usually all a picture needs.
    const IDLE_AFTER: std::time::Duration = std::time::Duration::from_secs(60);
    /// ImageNet's, which the network was trained with.
    const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
    const STD: [f32; 3] = [0.229, 0.224, 0.225];

    /// `Ok` when the model and the runtime are installed, else what is missing.
    pub fn availability() -> Result<(), MlError> {
        super::model_file()?;
        runtime::library(&crate::search_dirs()).map(|_| ())
    }

    /// Whether the model is loaded (not while it is loading or running).
    pub fn ready() -> bool {
        SLOT.try_lock().is_ok_and(|s| s.is_some())
    }

    fn release_idle() -> crate::idle::Check {
        let Ok(mut slot) = SLOT.try_lock() else { return crate::idle::Check::Kept };
        if slot.is_none() {
            return crate::idle::Check::Gone;
        }
        if KEEP.idle_for() < IDLE_AFTER {
            return crate::idle::Check::Kept;
        }
        *slot = None;
        crate::idle::Check::Released
    }

    fn load() -> Result<(Session, Device), MlError> {
        let library = runtime::library(&crate::search_dirs())?;
        let model = super::model_file()?;
        let env = runtime::environment(&library)?;
        let started = std::time::Instant::now();
        let open = |device: Device| -> Result<Session, MlError> {
            let fail = |e: &dyn std::fmt::Display| MlError::Load(format!("{}: {e}", device.name()));
            let builder = Session::builder(&env).map_err(|e| fail(&e))?;
            let mut builder = if device == Device::DirectMl {
                runtime::directml(builder).map_err(|e| fail(&e))?
            } else {
                builder.with_execution_providers([ort::ep::CPU::default().build().error_on_failure()]).map_err(|e| fail(&e))?
            };
            builder.commit_from_file(&model).map_err(|e| fail(&e))
        };
        let mut loaded = None;
        if cfg!(windows) && !crate::cpu_only() {
            match open(Device::DirectMl) {
                Ok(s) => loaded = Some((s, Device::DirectMl)),
                Err(e) => log::warn!("[ml] {NAME} on DirectML failed ({e}); using the CPU"),
            }
        }
        let loaded = match loaded {
            Some(l) => l,
            None => (open(Device::Cpu)?, Device::Cpu),
        };
        log::info!("[ml] {NAME} on {} in {:.1} s", loaded.1.name(), started.elapsed().as_secs_f32());
        Ok(loaded)
    }

    /// The disparity of `seen` (planar RGB 0–1, `side` × `side`).
    pub(super) fn run(seen: &[f32], side: usize) -> Result<(Vec<f32>, Device), MlError> {
        let mut slot = SLOT.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            // Their graphics memory: an 8 GB GPU doesn't hold all of them and the canvas.
            crate::osor::release();
            crate::lama::release();
            *slot = Some(load()?);
            KEEP.watch("depth", release_idle);
        }
        KEEP.touch();
        let Some((session, device)) = slot.as_mut() else { return Err(MlError::Load("no session".into())) };
        let out = infer(session, seen, side).map(|d| (d, *device));
        KEEP.touch();
        if out.is_err() {
            // Out of memory or a lost device: loaded afresh next time.
            *slot = None;
        }
        out
    }

    fn infer(session: &mut Session, seen: &[f32], side: usize) -> Result<Vec<f32>, MlError> {
        let fail = |e: ort::Error| MlError::Inference(e.to_string());
        let started = std::time::Instant::now();
        let n = side * side;
        let input: Vec<f16> =
            seen.chunks(n).zip(MEAN.iter().zip(STD)).flat_map(|(plane, (m, s))| plane.iter().map(move |v| f16::from_f32((v - m) / s))).collect();
        let image = Tensor::from_array(([1usize, 3, side, side], input.into_boxed_slice())).map_err(fail)?;
        let outputs = session.run(ort::inputs![image]).map_err(fail)?;
        let value = outputs.values().next().ok_or_else(|| MlError::Inference("the model gave no output".into()))?;
        let (_, data) = value.try_extract_tensor::<f16>().map_err(fail)?;
        if data.len() != n {
            return Err(MlError::Inference(format!("{NAME} gave {} values, not {n}", data.len())));
        }
        log::info!("[ml] {NAME}: {side} × {side} in {:.2} s", started.elapsed().as_secs_f32());
        Ok(data.iter().map(|v| v.to_f32()).collect())
    }
}

#[cfg(target_arch = "wasm32")]
pub fn availability() -> Result<(), MlError> {
    Err(MlError::Unsupported)
}

#[cfg(target_arch = "wasm32")]
pub fn ready() -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
fn run(_seen: &[f32], _side: usize) -> Result<(Vec<f32>, Device), MlError> {
    Err(MlError::Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_smallest_square_that_keeps_the_picture_is_used() {
        assert_eq!(side_for(100, 80), 252);
        assert_eq!(side_for(300, 518), 518);
        assert_eq!(side_for(519, 10), 728);
        assert_eq!(side_for(6000, 4000), 1036);
    }

    #[test]
    fn a_picture_is_averaged_into_the_square_or_stretched_to_it() {
        for (w, h) in [(700usize, 333usize), (40, 1), (252, 252)] {
            // Red grows to the right, green downwards, blue is even.
            let rgb: Vec<u8> = (0..w * h).flat_map(|i| [(i % w * 255 / w) as u8, (i / w * 255 / h) as u8, 128]).collect();
            let s = square(&rgb, (w, h), 252);
            let n = 252 * 252;
            assert!(s[2 * n..].iter().all(|v| (v - 128.0 / 255.0).abs() < 1e-3), "{w} × {h}");
            let mid = 126 * 252;
            assert!(s[mid + 10] < 0.1 && (s[mid + 126] - 0.5).abs() < 0.03 && s[mid + 245] > 0.9, "{w} × {h}");
            if h > 1 {
                assert!(s[n + 10 * 252] < 0.1 && s[n + 245 * 252] > 0.9, "{w} × {h}");
            }
        }
    }

    #[test]
    fn depth_fills_the_range_without_its_outliers() {
        let mut d: Vec<f32> = (0..1000).map(|i| 1.0 + i as f32 / 1000.0).collect();
        d[500] = 90.0;
        let n = normalise(d).unwrap();
        assert!(n[0] < 0.01 && n[999] > 0.99 && (n[250] - 0.25).abs() < 0.01 && n[500] == 1.0);
        assert!(normalise(vec![2.0; 50]).unwrap().iter().all(|v| *v == 0.0), "equally far");
        assert!(normalise(vec![f32::NAN]).is_err() && normalise(Vec::new()).is_err());
    }

    #[test]
    fn a_wrong_size_or_a_cancel_stops_before_anything_loads() {
        assert!(matches!(estimate(&[0; 5], (2, 2), &|| false), Err(MlError::BadInput(_))));
        assert!(matches!(estimate(&[0; 12], (2, 2), &|| true), Err(MlError::Cancelled)));
        assert!(!ready());
    }
}
