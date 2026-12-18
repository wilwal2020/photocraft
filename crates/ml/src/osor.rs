//! OSOR, One-Step Object Removal (Zhou et al., ECCV 2026; github.com/Zhouqm-Git/osor): SDXL
//! inpainting fine-tuned to remove what is under the mask in a single UNet step, and to say where
//! it changed the picture (an alpha). The Remove tool's best local model: it sees the object
//! ([`crate::inpaint::Options::see_hole`]) and continues the background behind it, where LaMa
//! smudges, in 0.3 to 1 s per 512 crop on an 8 GB laptop GPU (RTX 5070 Laptop, DirectML, int8
//! weights; slower the less graphics memory is free; loading takes about 13 s, once).
//!
//! One crop: the picture's SDXL VAE latent (scaled by [`Meta::scaling`]), the mask max-pooled to
//! the latent's grid, seeded noise and SDXL's size conditioning go through the exported step
//! (`packaging/models/export_osor_sdxl.py`: the latent noised to timestep 400, one UNet call with
//! OSOR's fixed prompt baked in, x0 from the predicted noise, blended with the input latent by the
//! alpha); the result's latent is decoded. [`crate::inpaint`] pastes it into the hole only.
//!
//! The model folder ([`FOLDER`]) holds `osor8.onnx` (or `osor16.onnx`), `model.json` and the SDXL
//! VAE in fp16 (`vae16_encoder.onnx`, `vae16_decoder.onnx`). It runs on the GPU only: its weights
//! are int8 or fp16, which ONNX Runtime's CPU provider has no fast kernels for.

use std::path::PathBuf;

use crate::MlError;

pub const NAME: &str = "OSOR";

/// The model folder's name in a search folder.
pub const FOLDER: &str = "osor-sdxl";

pub use crate::lama::State;

/// The model's settings from its `model.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct Meta {
    /// The VAE latent's scale (SDXL's 0.13025).
    pub scaling: f32,
}

impl Meta {
    pub fn parse(json: &str) -> Result<Self, MlError> {
        let v: serde_json::Value = serde_json::from_str(json).map_err(|e| MlError::Load(format!("model.json: {e}")))?;
        if v.get("kind").and_then(|k| k.as_str()) != Some("osor-sdxl") {
            return Err(MlError::Load("model.json isn't an osor-sdxl model".into()));
        }
        let scaling = v.get("scaling").and_then(serde_json::Value::as_f64).unwrap_or(0.13025) as f32;
        if !(scaling.is_finite() && scaling > 0.0) {
            return Err(MlError::Load("model.json's scaling isn't a positive number".into()));
        }
        Ok(Self { scaling })
    }
}

/// The step networks, best first: int8 weights (2.6 GB, for 8 GB GPUs), then fp16.
const STEPS: [&str; 2] = ["osor8.onnx", "osor16.onnx"];

/// The model folder, or why there is none: `PHOTOCRAFT_OSOR_MODEL` (a folder, or a folder's name in
/// a search folder) when set, else [`FOLDER`] in a search folder.
pub fn model_dir() -> Result<PathBuf, MlError> {
    let dirs = crate::search_dirs();
    let ok = |d: &PathBuf| d.join("model.json").is_file() && STEPS.iter().any(|f| d.join(f).is_file());
    if let Some(chosen) = std::env::var_os("PHOTOCRAFT_OSOR_MODEL").filter(|v| !v.is_empty()) {
        let chosen = PathBuf::from(chosen);
        return std::iter::once(chosen.clone())
            .chain(dirs.iter().map(|d| d.join(&chosen)))
            .find(|p| ok(p))
            .ok_or_else(|| MlError::Load(format!("PHOTOCRAFT_OSOR_MODEL: no model in {} (looked in {})", chosen.display(), crate::list(&dirs))));
    }
    dirs.iter()
        .map(|d| d.join(FOLDER))
        .find(ok)
        .ok_or_else(|| MlError::ModelMissing { model: NAME, file: "osor-sdxl/osor8.onnx", searched: crate::list(&dirs) })
}

/// A seeded source of standard normal samples (SplitMix64 and Box–Muller): the same seed gives
/// the same fill.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) struct Noise(u64);

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
impl Noise {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn uniform(&mut self) -> f64 {
        ((self.next() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    pub(crate) fn gaussian(&mut self, n: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(n + 1);
        while out.len() < n {
            let (u, v) = (self.uniform(), self.uniform());
            let r = (-2.0 * u.ln()).sqrt();
            let a = std::f64::consts::TAU * v;
            out.push((r * a.cos()) as f32);
            out.push((r * a.sin()) as f32);
        }
        out.truncate(n);
        out
    }
}

/// The picture the VAE encodes (planar, -1 to 1): `rgb` outside the mask, `hint` (what is there)
/// in it.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn picture(rgb: &[f32], mask: &[f32], hint: Option<&[f32]>) -> Vec<f32> {
    let n = mask.len();
    rgb.iter()
        .enumerate()
        .map(|(i, v)| {
            let inside = mask.get(i % n.max(1)).is_some_and(|m| *m > 0.0);
            let v = if inside { hint.and_then(|h| h.get(i)).copied().unwrap_or(*v) } else { *v };
            v.clamp(0.0, 1.0) * 2.0 - 1.0
        })
        .collect()
}

/// The mask on the latent's grid (`side / 8` square): a cell any masked pixel reaches is masked.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn latent_mask(mask: &[f32], side: usize) -> Vec<f32> {
    let ls = side / 8;
    let mut out = vec![0f32; ls * ls];
    for (p, m) in mask.iter().enumerate().filter(|(_, m)| **m > 0.0) {
        let (x, y) = ((p % side) / 8, (p / side) / 8);
        if x < ls
            && y < ls
            && let Some(v) = out.get_mut(y * ls + x)
        {
            *v = m.min(1.0).max(*v);
        }
    }
    out.iter_mut().for_each(|v| *v = if *v > 0.0 { 1.0 } else { 0.0 });
    out
}

/// Fill the request's hole with OSOR ([`crate::inpaint::OSOR`]): each part of the hole in a 512
/// crop around it. Loads the model first if it isn't loaded (about 13 s, once).
///
/// 512 only: at 768 and 1024 the VAE's DirectML work took longer than Windows lets a GPU stay busy
/// (about 2 s), which resets the device (RTX 5070 Laptop, 2026-12-08).
pub fn fill(
    req: &crate::inpaint::Request,
    read: &mut dyn FnMut(photocraft_geom::Rect) -> Vec<f32>,
    ctl: &photocraft_raster::Interrupt,
) -> Result<(Vec<f32>, crate::Device), MlError> {
    let mut device = crate::Device::DirectMl;
    let mut run = 0u64;
    // OSOR's networks and their working memory take about 5.7 GB of an 8 GB GPU; with LaMa's
    // 1.2 GB beside them its runs slowed several times over. LaMa loads again in a second.
    crate::lama::release();
    let out = crate::inpaint::fill_with(
        req,
        read,
        &mut |rgb, mask, hint| {
            let side = (mask.len() as f64).sqrt().round() as usize;
            let seed = 0x05_02_e3_0e_u64.wrapping_add(run.wrapping_mul(0x9e37_79b9));
            run += 1;
            ctl.check()?;
            let (o, d) = inpaint(rgb, mask, hint, side, seed)?;
            device = d;
            Ok(o)
        },
        ctl,
        &crate::inpaint::OSOR,
    )?;
    Ok((out, device))
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::{availability, inpaint, preload, release, state};

#[cfg(target_arch = "wasm32")]
pub use web::{availability, inpaint, preload, release, state};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::{Mutex, PoisonError};

    use ort::session::Session;
    use ort::value::Tensor;

    use super::{Meta, NAME, Noise, State};
    use crate::{Device, MlError, runtime};

    struct Loaded {
        step: Session,
        enc: Session,
        dec: Session,
        meta: Meta,
    }

    static SLOT: Mutex<Option<Result<Loaded, MlError>>> = Mutex::new(None);
    static PHASE: AtomicU8 = AtomicU8::new(IDLE);
    static FAILURE: Mutex<Option<MlError>> = Mutex::new(None);
    /// Its last use; unloaded after [`IDLE_AFTER`] without one (`crate::idle`).
    static KEEP: crate::idle::Keeper = crate::idle::Keeper::new();
    /// About 3 GB of an 8 GB GPU while loaded: dropped two minutes after the last fill.
    const IDLE_AFTER: std::time::Duration = std::time::Duration::from_secs(120);
    const IDLE: u8 = 0;
    const LOADING: u8 = 1;
    const READY: u8 = 2;
    const FAILED: u8 = 4;

    pub fn state() -> State {
        match PHASE.load(Ordering::Acquire) {
            LOADING => State::Loading,
            READY => State::Ready(Device::DirectMl),
            FAILED => State::Failed(FAILURE.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(ToString::to_string).unwrap_or_default()),
            _ if availability().is_ok() => State::Idle,
            _ => State::Missing,
        }
    }

    /// `Ok` when the model is loaded, loading or installed, else why not.
    pub fn availability() -> Result<(), MlError> {
        match PHASE.load(Ordering::Acquire) {
            LOADING | READY => Ok(()),
            FAILED => Err(FAILURE.lock().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_else(|| MlError::Load("unknown error".into()))),
            _ => {
                if !cfg!(windows) || crate::cpu_only() {
                    return Err(MlError::Unsuitable(format!("{NAME} runs on the GPU only (DirectML, Windows)")));
                }
                super::model_dir()?;
                runtime::library(&crate::search_dirs())?;
                Ok(())
            }
        }
    }

    /// Load in the background (about 13 s), when installed and not started.
    pub fn preload() {
        // Unloaded for being idle: not again until it is used.
        if PHASE.load(Ordering::Acquire) != IDLE || KEEP.released() || availability().is_err() {
            return;
        }
        let started = std::thread::Builder::new().name("osor-load".into()).spawn(|| {
            let mut slot = SLOT.lock().unwrap_or_else(PoisonError::into_inner);
            if let Err(e) = ensure(&mut slot) {
                log::info!("[ml] {NAME} didn't load: {e}");
            }
        });
        if let Err(e) = started {
            log::warn!("[ml] couldn't start loading {NAME}: {e}");
        }
    }

    /// Drop the sessions (their graphics memory), if loaded.
    pub fn release() {
        let mut slot = SLOT.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.take().is_some() {
            PHASE.store(IDLE, Ordering::Release);
        }
    }

    /// Remove what is under `mask` (`side × side`, 1 = remove; `side` a multiple of 64) from the
    /// planar RGB crop (0–1): `rgb` outside the mask, `hint` (what is there) in it; seeded by
    /// `seed`. Planar RGB (0–1) back. Loads the model first if needed.
    pub fn inpaint(rgb: &[f32], mask: &[f32], hint: Option<&[f32]>, side: usize, seed: u64) -> Result<(Vec<f32>, Device), MlError> {
        let n = side.checked_mul(side).ok_or_else(|| MlError::BadInput("the crop is too large".into()))?;
        if side == 0 || !side.is_multiple_of(64) || mask.len() != n || rgb.len() != 3 * n || hint.is_some_and(|h| h.len() != 3 * n) {
            return Err(MlError::BadInput(format!("{NAME} takes a square crop with a side that is a multiple of 64")));
        }
        let mut slot = SLOT.lock().unwrap_or_else(PoisonError::into_inner);
        KEEP.touch();
        ensure(&mut slot)?;
        let out = match slot.as_mut() {
            Some(Ok(l)) => run(l, rgb, mask, hint, side, seed),
            Some(Err(e)) => Err(e.clone()),
            None => Err(MlError::Load("no session".into())),
        };
        if out.is_err() {
            // A lost device or a broken session: loaded again next time.
            *slot = None;
            PHASE.store(IDLE, Ordering::Release);
        }
        KEEP.touch();
        out.map(|o| (o, Device::DirectMl))
    }

    /// Drop the sessions when idle for [`IDLE_AFTER`] (see `crate::idle`).
    fn release_idle() -> crate::idle::Check {
        let Ok(mut slot) = SLOT.try_lock() else { return crate::idle::Check::Kept };
        if !matches!(*slot, Some(Ok(_))) {
            return crate::idle::Check::Gone;
        }
        if KEEP.idle_for() < IDLE_AFTER {
            return crate::idle::Check::Kept;
        }
        *slot = None;
        PHASE.store(IDLE, Ordering::Release);
        crate::idle::Check::Released
    }

    fn ensure(slot: &mut Option<Result<Loaded, MlError>>) -> Result<(), MlError> {
        if matches!(slot, Some(Err(MlError::ModelMissing { .. } | MlError::RuntimeMissing { .. }))) {
            *slot = None;
        }
        if slot.is_none() {
            PHASE.store(LOADING, Ordering::Release);
            let loaded = load();
            match &loaded {
                Ok(_) => PHASE.store(READY, Ordering::Release),
                Err(e @ (MlError::ModelMissing { .. } | MlError::RuntimeMissing { .. } | MlError::Unsuitable(_))) => {
                    log::info!("[ml] {e}");
                    PHASE.store(IDLE, Ordering::Release);
                }
                Err(e) => {
                    *FAILURE.lock().unwrap_or_else(PoisonError::into_inner) = Some(e.clone());
                    PHASE.store(FAILED, Ordering::Release);
                }
            }
            let ok = loaded.is_ok();
            *slot = Some(loaded);
            if ok {
                KEEP.touch();
                KEEP.watch("osor", release_idle);
            }
        }
        match slot {
            Some(Ok(_)) => Ok(()),
            Some(Err(e)) => Err(e.clone()),
            None => Err(MlError::Load("no session".into())),
        }
    }

    fn load() -> Result<Loaded, MlError> {
        if !cfg!(windows) || crate::cpu_only() {
            return Err(MlError::Unsuitable(format!("{NAME} runs on the GPU only (DirectML, Windows)")));
        }
        let dirs = crate::search_dirs();
        let library = runtime::library(&dirs)?;
        let dir = super::model_dir()?;
        let env = runtime::environment(&library)?;
        let json = dir.join("model.json");
        let meta = Meta::parse(&std::fs::read_to_string(&json).map_err(|e| MlError::Load(format!("{}: {e}", json.display())))?)?;
        let started = std::time::Instant::now();
        let open = |file: &std::path::Path| -> Result<Session, MlError> {
            let fail = |e: &dyn std::fmt::Display| MlError::Load(format!("{} on DirectML: {e}", file.display()));
            if !file.is_file() {
                return Err(MlError::Load(format!("{} is missing", file.display())));
            }
            let builder = Session::builder(&env).map_err(|e| fail(&e))?;
            let mut builder = runtime::directml(builder).map_err(|e| fail(&e))?;
            builder.commit_from_file(file).map_err(|e| fail(&e))
        };
        let step = super::STEPS.iter().map(|f| dir.join(f)).find(|p| p.is_file()).ok_or_else(|| MlError::Load(format!("{} has no osor8.onnx", dir.display())))?;
        let step = open(&step)?;
        let enc = open(&dir.join("vae16_encoder.onnx"))?;
        let dec = open(&dir.join("vae16_decoder.onnx"))?;
        log::info!("[ml] {NAME} on DirectML in {:.1} s ({})", started.elapsed().as_secs_f32(), dir.display());
        Ok(Loaded { step, enc, dec, meta })
    }

    fn fail(e: ort::Error) -> MlError {
        MlError::Inference(e.to_string())
    }

    fn stage(what: &str, e: ort::Error) -> MlError {
        MlError::Inference(format!("{what}: {e}"))
    }

    /// `name`'s output of `outputs` as f32 values.
    fn output(outputs: &ort::session::SessionOutputs<'_>, name: &str) -> Result<Vec<f32>, MlError> {
        let value = outputs.get(name).ok_or_else(|| MlError::Inference(format!("the model gave no {name}")))?;
        Ok(value.try_extract_tensor::<f32>().map_err(fail)?.1.to_vec())
    }

    fn run(l: &mut Loaded, rgb: &[f32], mask: &[f32], hint: Option<&[f32]>, side: usize, seed: u64) -> Result<Vec<f32>, MlError> {
        let started = std::time::Instant::now();
        let ls = side / 8;
        let image = Tensor::from_array(([1usize, 3, side, side], super::picture(rgb, mask, hint).into_boxed_slice())).map_err(fail)?;
        let latent: Vec<f32> = {
            let name = l.enc.outputs().first().map(|o| o.name().to_string()).unwrap_or_default();
            let outputs = l.enc.run(ort::inputs!["image" => image]).map_err(|e| stage("the VAE encoder", e))?;
            output(&outputs, &name)?.iter().map(|v| v * l.meta.scaling).collect()
        };
        if latent.len() != 4 * ls * ls {
            return Err(MlError::Inference(format!("the VAE gave {} values, not {}", latent.len(), 4 * ls * ls)));
        }
        let small = super::latent_mask(mask, side);
        let noise = Noise::new(seed).gaussian(4 * ls * ls);
        let px = side as f32;
        let out = {
            let lt = Tensor::from_array(([1usize, 4, ls, ls], latent.into_boxed_slice())).map_err(fail)?;
            let mt = Tensor::from_array(([1usize, 1, ls, ls], small.into_boxed_slice())).map_err(fail)?;
            let nt = Tensor::from_array(([1usize, 4, ls, ls], noise.into_boxed_slice())).map_err(fail)?;
            let it = Tensor::from_array(([1usize, 6], vec![px, px, 0.0, 0.0, px, px].into_boxed_slice())).map_err(fail)?;
            let outputs = l.step.run(ort::inputs!["latent" => lt, "mask" => mt, "noise" => nt, "time_ids" => it]).map_err(|e| stage("the removal step", e))?;
            output(&outputs, "out_latent")?
        };
        if out.len() != 4 * ls * ls {
            return Err(MlError::Inference(format!("{NAME} gave {} values, not {}", out.len(), 4 * ls * ls)));
        }
        let back: Vec<f32> = out.iter().map(|v| v / l.meta.scaling).collect();
        let decoded = {
            let t = Tensor::from_array(([1usize, 4, ls, ls], back.into_boxed_slice())).map_err(fail)?;
            let name = l.dec.outputs().first().map(|o| o.name().to_string()).unwrap_or_default();
            let outputs = l.dec.run(ort::inputs!["latent" => t]).map_err(|e| stage("the VAE decoder", e))?;
            output(&outputs, &name)?
        };
        if decoded.len() != 3 * side * side {
            return Err(MlError::Inference(format!("the VAE gave {} values, not {}", decoded.len(), 3 * side * side)));
        }
        log::debug!("[ml] {NAME}: {side} × {side} in {:.2} s", started.elapsed().as_secs_f32());
        Ok(decoded.iter().map(|v| ((v + 1.0) / 2.0).clamp(0.0, 1.0)).collect())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn wrong_sizes_are_refused_before_anything_loads() {
            let n = 100 * 100;
            assert!(matches!(inpaint(&vec![0.5; 3 * n], &vec![0.0; n], None, 100, 1), Err(MlError::BadInput(_))));
            let n = 512 * 512;
            assert!(matches!(inpaint(&vec![0.5; 3 * n], &vec![0.0; n - 1], None, 512, 1), Err(MlError::BadInput(_))));
        }

        /// The real model, when installed with ONNX Runtime: a grey crop with a dark square in the
        /// hole comes back grey there. `cargo test -p photocraft-ml --release -- --ignored osor`.
        #[test]
        #[ignore = "needs the OSOR model, ONNX Runtime and a DirectML GPU"]
        fn the_installed_model_removes_a_dark_square_from_grey() {
            {
                let side = 512usize;
                let n = side * side;
                let rgb = vec![0.5f32; 3 * n];
                let mut hint = rgb.clone();
                let mut mask = vec![0.0f32; n];
                let (a, b) = (side * 2 / 5, side * 3 / 5);
                for y in a..b {
                    for x in a..b {
                        mask[y * side + x] = 1.0;
                        for c in 0..3 {
                            hint[c * n + y * side + x] = 0.1;
                        }
                    }
                }
                let mut times = Vec::new();
                let mut result = None;
                for _ in 0..4 {
                    let t = std::time::Instant::now();
                    match inpaint(&rgb, &mask, Some(&hint), side, 7) {
                        Ok(r) => result = Some(r),
                        Err(e) => {
                            eprintln!("{NAME} {side}: {e}");
                            break;
                        }
                    }
                    times.push(format!("{:.2}", t.elapsed().as_secs_f32()));
                }
                eprintln!("{NAME} {side}: {} s (the first with loading)", times.join(", "));
                let Some((out, _)) = result else { panic!("{NAME} failed at {side}") };
                let mean: f32 = (a..b).map(|y| out[y * side + side / 2]).sum::<f32>() / (b - a) as f32;
                assert!((mean - 0.5).abs() < 0.15, "{mean} at {side}");
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use super::State;
    use crate::{Device, MlError};

    pub fn state() -> State {
        State::Missing
    }

    pub fn preload() {}

    pub fn release() {}

    pub fn availability() -> Result<(), MlError> {
        Err(MlError::Unsupported)
    }

    pub fn inpaint(_rgb: &[f32], _mask: &[f32], _hint: Option<&[f32]>, _side: usize, _seed: u64) -> Result<(Vec<f32>, Device), MlError> {
        Err(MlError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_json_is_checked() {
        assert_eq!(Meta::parse(r#"{"kind":"osor-sdxl","scaling":0.13025}"#).unwrap().scaling, 0.13025);
        assert_eq!(Meta::parse(r#"{"kind":"osor-sdxl"}"#).unwrap().scaling, 0.13025);
        assert!(Meta::parse(r#"{"kind":"sdxl-inpaint"}"#).is_err());
        assert!(Meta::parse(r#"{"kind":"osor-sdxl","scaling":-1}"#).is_err());
        assert!(Meta::parse("not json").is_err());
    }

    #[test]
    fn noise_is_standard_normal_and_seeded() {
        let a = Noise::new(5).gaussian(20_001);
        assert_eq!(a.len(), 20_001);
        assert_eq!(a, Noise::new(5).gaussian(20_001));
        assert_ne!(a, Noise::new(6).gaussian(20_001));
        let mean = a.iter().map(|v| f64::from(*v)).sum::<f64>() / a.len() as f64;
        let var = a.iter().map(|v| (f64::from(*v) - mean).powi(2)).sum::<f64>() / a.len() as f64;
        assert!(mean.abs() < 0.03 && (var - 1.0).abs() < 0.05, "{mean} {var}");
    }

    #[test]
    fn the_picture_shows_the_hint_in_the_hole_and_the_crop_elsewhere() {
        let rgb = [0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0];
        let mask = [0.0, 1.0, 0.0, 0.0];
        let hint = [0.5; 12];
        let p = picture(&rgb, &mask, Some(&hint));
        assert_eq!(p, vec![-1.0, 0.0, -1.0, 1.0, -1.0, 0.0, -1.0, 1.0, -1.0, 0.0, -1.0, 1.0]);
        // Without a hint the crop is shown as it is.
        assert_eq!(picture(&rgb, &mask, None)[1], 1.0);
    }

    #[test]
    fn the_latent_mask_takes_every_cell_a_masked_pixel_reaches() {
        let side = 64;
        let mut mask = vec![0.0; side * side];
        mask[9 * side + 17] = 0.3;
        mask[63 * side + 63] = 1.0;
        let small = latent_mask(&mask, side);
        assert_eq!(small.len(), 64);
        let on: Vec<usize> = small.iter().enumerate().filter(|(_, v)| **v > 0.0).map(|(i, _)| i).collect();
        assert_eq!(on, vec![8 + 2, 63]);
        assert!(small.iter().all(|v| *v == 0.0 || *v == 1.0));
    }

    #[test]
    fn without_its_folder_the_model_is_missing() {
        if model_dir().is_err() {
            assert!(!matches!(state(), State::Ready(_)));
        }
    }
}
