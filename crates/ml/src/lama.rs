//! LaMa inpainting on ONNX Runtime: finding the model, one session per model and process, and a
//! run.
//!
//! Two models share this code ([`Variant`]):
//! - [`Variant::Big`]: the Carve export of big-lama (`lama_fp32.onnx`, Apache-2.0: declared 512 ×
//!   512, opset 17; inputs `image`, RGB 0–1, and `mask`, 1 = fill; output RGB 0–255).
//! - [`Variant::Manga`]: big-lama trained further on 300k manga and anime pictures (dreMaz's
//!   AnimeMangaInpainting, MIT; the ONNX export `lama-manga.onnx`, Apache-2.0). Same network and
//!   inputs; its output is the network's own picture, 0–1, which [`inpaint_with`] pastes into the hole.
//!
//! Their Fourier units build their DFT matrices from the tensors' shapes, so once
//! [`crate::onnx_edit::symbolic_size`] frees the declared size they run at any square side
//! ([`SIDES`]): 1024 for the Quality mode ([`crate::inpaint::LAMA_QUALITY`]). Loading takes seconds
//! (DirectML compiles the network for the GPU), so [`preload_of`] starts it in the background when
//! the Remove tool is picked, and the session then serves every removal of the run.

use std::path::PathBuf;

use crate::{Device, MlError};

/// The model's file.
pub const FILE: &str = "lama_fp32.onnx";

/// The file names looked for, in order. A copy already rewritten for DirectML (by
/// [`crate::onnx_edit`] or by hand) is used as it is.
pub const FILES: &[&str] = &[FILE, "lama_fp32_dml.onnx"];

/// The manga model's file.
pub const MANGA_FILE: &str = "lama-manga.onnx";

/// The model's name in messages.
pub const NAME: &str = "LaMa";

/// The square sides the model is run at: the standard crop and the Quality mode's.
pub const SIDES: [usize; 2] = [crate::inpaint::SIDE, 1024];

/// Which LaMa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// big-lama, trained on photos.
    Big,
    /// big-lama trained further on manga and anime.
    Manga,
}

impl Variant {
    /// The model's name in messages.
    pub fn name(self) -> &'static str {
        match self {
            Variant::Big => NAME,
            Variant::Manga => "Manga LaMa",
        }
    }

    /// The file to install.
    pub fn file(self) -> &'static str {
        match self {
            Variant::Big => FILE,
            Variant::Manga => MANGA_FILE,
        }
    }

    /// The file names looked for, in order.
    pub fn files(self) -> &'static [&'static str] {
        match self {
            Variant::Big => FILES,
            Variant::Manga => &[MANGA_FILE, "lama-manga_dml.onnx"],
        }
    }
}

/// The square side of planar RGB `rgb` and its `mask`, when it is one of [`SIDES`].
pub fn side_of(rgb: &[f32], mask: &[f32]) -> Option<usize> {
    SIDES.into_iter().find(|s| mask.len() == s * s && rgb.len() == 3 * s * s)
}

/// What the model is doing, for the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// The model or the runtime isn't installed (or this build has none).
    Missing,
    /// Installed, not loaded yet.
    Idle,
    Loading,
    Ready(Device),
    Failed(String),
}

/// big-lama's file, or why there is none.
pub fn model_file() -> Result<PathBuf, MlError> {
    model_file_of(Variant::Big)
}

/// The model file of `v`, or why there is none.
pub fn model_file_of(v: Variant) -> Result<PathBuf, MlError> {
    let dirs = crate::search_dirs();
    crate::find_in(&dirs, v.files()).ok_or_else(|| MlError::ModelMissing { model: v.name(), file: v.file(), searched: crate::list(&dirs) })
}

/// big-lama's state.
pub fn state() -> State {
    state_of(Variant::Big)
}

/// Whether big-lama can run.
pub fn availability() -> Result<(), MlError> {
    availability_of(Variant::Big)
}

/// Start loading big-lama in the background.
pub fn preload() {
    preload_of(Variant::Big);
}

/// Run big-lama (see [`inpaint_with`]).
pub fn inpaint(rgb: &[f32], mask: &[f32]) -> Result<(Vec<f32>, Device), MlError> {
    inpaint_with(Variant::Big, rgb, mask)
}

/// Drop both models' sessions now, freeing their graphics memory for a larger model; the next fill
/// loads them again (seconds).
pub fn release() {
    release_of(Variant::Big);
    release_of(Variant::Manga);
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::{availability_of, inpaint_with, preload_of, release_of, state_of};

#[cfg(target_arch = "wasm32")]
pub use web::{availability_of, inpaint_with, preload_of, release_of, state_of};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::{Mutex, PoisonError};

    use ort::session::Session;
    use ort::value::Tensor;

    use super::{SIDES, State, Variant, side_of};
    use crate::inpaint::SIDE;
    use crate::{Device, MlError, runtime};

    struct Loaded {
        session: Session,
        device: Device,
        output: String,
    }

    /// One model's session and load state.
    struct Runner {
        /// The session; `None` until the first load, and again after a failed run so the next one
        /// starts afresh.
        slot: Mutex<Option<Result<Loaded, MlError>>>,
        /// The load's progress, readable while the slot is locked for a load.
        phase: AtomicU8,
        failure: Mutex<Option<MlError>>,
        /// Its last use; unloaded after [`IDLE_AFTER`] without one (`crate::idle`).
        keep: crate::idle::Keeper,
    }

    impl Runner {
        const fn new() -> Self {
            Runner { slot: Mutex::new(None), phase: AtomicU8::new(IDLE), failure: Mutex::new(None), keep: crate::idle::Keeper::new() }
        }
    }

    static BIG: Runner = Runner::new();
    static MANGA: Runner = Runner::new();

    fn runner(v: Variant) -> &'static Runner {
        match v {
            Variant::Big => &BIG,
            Variant::Manga => &MANGA,
        }
    }

    /// LaMa holds about 1.2 GB of GPU memory while loaded and loads again in seconds.
    const IDLE_AFTER: std::time::Duration = std::time::Duration::from_secs(300);
    const IDLE: u8 = 0;
    const LOADING: u8 = 1;
    const READY_GPU: u8 = 2;
    const READY_CPU: u8 = 3;
    const FAILED: u8 = 4;

    pub fn state_of(v: Variant) -> State {
        let r = runner(v);
        match r.phase.load(Ordering::Acquire) {
            LOADING => State::Loading,
            READY_GPU => State::Ready(Device::DirectMl),
            READY_CPU => State::Ready(Device::Cpu),
            FAILED => State::Failed(r.failure.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(ToString::to_string).unwrap_or_default()),
            _ if availability_of(v).is_ok() => State::Idle,
            _ => State::Missing,
        }
    }

    /// Whether the model can run: `Ok` when it is loaded, loading or installed, else why not (the
    /// missing file and the folders searched, or the load's failure).
    pub fn availability_of(v: Variant) -> Result<(), MlError> {
        let r = runner(v);
        match r.phase.load(Ordering::Acquire) {
            LOADING | READY_GPU | READY_CPU => Ok(()),
            FAILED => Err(r.failure.lock().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_else(|| MlError::Load("unknown error".into()))),
            _ => {
                super::model_file_of(v)?;
                runtime::library(&crate::search_dirs())?;
                Ok(())
            }
        }
    }

    /// Start loading in the background, when the model and the runtime are installed and nothing
    /// has started yet.
    pub fn preload_of(v: Variant) {
        let r = runner(v);
        // Unloaded for being idle: not again until it is used.
        if r.phase.load(Ordering::Acquire) != IDLE || r.keep.released() || availability_of(v).is_err() {
            return;
        }
        let started = std::thread::Builder::new().name("lama-load".into()).spawn(move || {
            let mut slot = r.slot.lock().unwrap_or_else(PoisonError::into_inner);
            if let Err(e) = run_in(v, &mut slot, |_| Ok(())) {
                log::info!("[ml] {} didn't load: {e}", v.name());
            }
        });
        if let Err(e) = started {
            log::warn!("[ml] couldn't start loading {}: {e}", v.name());
        }
    }

    /// Run the model on planar RGB (a square of one of [`SIDES`], 0–1) and its mask (1 = fill);
    /// the fill comes back as planar RGB 0–1. Loads the model first if it isn't loaded (seconds,
    /// once).
    pub fn inpaint_with(v: Variant, rgb: &[f32], mask: &[f32]) -> Result<(Vec<f32>, Device), MlError> {
        let Some(side) = side_of(rgb, mask) else {
            return Err(MlError::BadInput(format!("{} takes a square of {SIDES:?} pixels", v.name())));
        };
        let r = runner(v);
        let mut slot = r.slot.lock().unwrap_or_else(PoisonError::into_inner);
        r.keep.touch();
        let out = run_in(v, &mut slot, |l| run(v, l, rgb, mask, side).map(|o| (o, l.device)));
        r.keep.touch();
        if matches!(out, Err(MlError::Inference(_))) {
            // A lost device (driver reset) or a broken session: load again next time.
            *slot = None;
            r.phase.store(IDLE, Ordering::Release);
        }
        out
    }

    /// Drop the session now, freeing its graphics memory for a larger model; the next fill loads
    /// it again (seconds).
    pub fn release_of(v: Variant) {
        let r = runner(v);
        let mut slot = r.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*slot, Some(Ok(_))) {
            *slot = None;
            r.phase.store(IDLE, Ordering::Release);
        }
    }

    /// Drop the session when it has been idle for [`IDLE_AFTER`] (see `crate::idle`).
    fn release_idle(v: Variant) -> crate::idle::Check {
        let r = runner(v);
        let Ok(mut slot) = r.slot.try_lock() else { return crate::idle::Check::Kept };
        if !matches!(*slot, Some(Ok(_))) {
            return crate::idle::Check::Gone;
        }
        if r.keep.idle_for() < IDLE_AFTER {
            return crate::idle::Check::Kept;
        }
        *slot = None;
        r.phase.store(IDLE, Ordering::Release);
        crate::idle::Check::Released
    }

    fn release_idle_big() -> crate::idle::Check {
        release_idle(Variant::Big)
    }

    fn release_idle_manga() -> crate::idle::Check {
        release_idle(Variant::Manga)
    }

    fn run_in<R>(v: Variant, slot: &mut Option<Result<Loaded, MlError>>, f: impl FnOnce(&mut Loaded) -> Result<R, MlError>) -> Result<R, MlError> {
        let r = runner(v);
        // Missing files may have been installed since: look again.
        if matches!(slot, Some(Err(MlError::ModelMissing { .. } | MlError::RuntimeMissing { .. }))) {
            *slot = None;
        }
        if slot.is_none() {
            r.phase.store(LOADING, Ordering::Release);
            let loaded = load(v);
            match &loaded {
                Ok(l) => r.phase.store(if l.device == Device::DirectMl { READY_GPU } else { READY_CPU }, Ordering::Release),
                Err(e @ (MlError::ModelMissing { .. } | MlError::RuntimeMissing { .. })) => {
                    log::info!("[ml] {e}");
                    r.phase.store(IDLE, Ordering::Release);
                }
                Err(e) => {
                    *r.failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(e.clone());
                    r.phase.store(FAILED, Ordering::Release);
                }
            }
            let ok = loaded.is_ok();
            *slot = Some(loaded);
            if ok {
                r.keep.touch();
                match v {
                    Variant::Big => r.keep.watch("lama", release_idle_big),
                    Variant::Manga => r.keep.watch("lama-manga", release_idle_manga),
                }
            }
        }
        match slot.as_mut() {
            Some(Ok(l)) => f(l),
            Some(Err(e)) => Err(e.clone()),
            None => Err(MlError::Load("no session".into())),
        }
    }

    fn load(v: Variant) -> Result<Loaded, MlError> {
        let name = v.name();
        let dirs = crate::search_dirs();
        let library = runtime::library(&dirs)?;
        let model = super::model_file_of(v)?;
        let env = runtime::environment(&library)?;
        let started = std::time::Instant::now();
        let mut bytes = std::fs::read(&model).map_err(|e| MlError::Load(format!("{}: {e}", model.display())))?;
        // Any square side, not just the declared 512 (the Quality mode runs it at 1024).
        match crate::onnx_edit::symbolic_size(&bytes) {
            Ok(Some(b)) => bytes = b,
            Ok(None) => {}
            Err(e) => log::warn!("[ml] {name}'s input size wasn't freed (only 512 will run): {e}"),
        }
        #[cfg(windows)]
        if !crate::cpu_only() {
            let rewritten = match crate::onnx_edit::for_directml(&bytes) {
                Ok(Some((b, n))) => {
                    log::info!("[ml] {name}: {n} Fourier MatMuls made 4-D for DirectML");
                    Some(b)
                }
                Ok(None) => None,
                Err(e) => {
                    log::warn!("[ml] {name} wasn't rewritten for DirectML: {e}");
                    None
                }
            };
            match session(v, &env, rewritten.as_deref().unwrap_or(&bytes), Device::DirectMl) {
                Ok(l) => {
                    log::info!("[ml] {name} on DirectML in {:.1} s", started.elapsed().as_secs_f32());
                    return Ok(l);
                }
                Err(e) => log::warn!("[ml] {name} on DirectML failed ({e}); using the CPU"),
            }
        }
        let l = session(v, &env, &bytes, Device::Cpu)?;
        log::info!("[ml] {name} on the CPU in {:.1} s", started.elapsed().as_secs_f32());
        Ok(l)
    }

    fn session(v: Variant, env: &ort::environment::Environment, bytes: &[u8], device: Device) -> Result<Loaded, MlError> {
        let name = v.name();
        let fail = |e: &dyn std::fmt::Display| MlError::Load(format!("{}: {e}", device.name()));
        let builder = Session::builder(env).map_err(|e| fail(&e))?;
        let mut builder = match device {
            Device::DirectMl => runtime::directml(builder).map_err(|e| fail(&e))?,
            Device::Cpu => builder.with_execution_providers([ort::ep::CPU::default().build().error_on_failure()]).map_err(|e| fail(&e))?,
            Device::Google => return Err(fail(&"not a device local models run on")),
        };
        let session = builder.commit_from_memory(bytes).map_err(|e| fail(&e))?;
        let inputs: Vec<&str> = session.inputs().iter().map(|i| i.name()).collect();
        if !inputs.contains(&"image") || !inputs.contains(&"mask") {
            return Err(MlError::Load(format!("not the {name} model (its inputs are {inputs:?}, not image and mask)")));
        }
        let output = session.outputs().first().map(|o| o.name().to_string()).ok_or_else(|| MlError::Load("the model has no output".into()))?;
        let mut l = Loaded { session, device, output };
        // The first run sets the GPU up (a second or two): do it now, not on the first stroke.
        run(v, &mut l, &vec![0.0; 3 * SIDE * SIDE], &vec![0.0; SIDE * SIDE], SIDE).map_err(|e| MlError::Load(e.to_string()))?;
        Ok(l)
    }

    fn run(v: Variant, l: &mut Loaded, rgb: &[f32], mask: &[f32], side: usize) -> Result<Vec<f32>, MlError> {
        let fail = |e: ort::Error| MlError::Inference(e.to_string());
        if !SIDES.contains(&side) {
            return Err(MlError::BadInput(format!("{} takes a square of {SIDES:?} pixels", v.name())));
        }
        let image = Tensor::from_array(([1usize, 3, side, side], rgb.to_vec().into_boxed_slice())).map_err(fail)?;
        let hole = Tensor::from_array(([1usize, 1, side, side], mask.to_vec().into_boxed_slice())).map_err(fail)?;
        let outputs = l.session.run(ort::inputs!["image" => image, "mask" => hole]).map_err(fail)?;
        let value = outputs.get(&l.output).ok_or_else(|| MlError::Inference("the model gave no output".into()))?;
        let (_, data) = value.try_extract_tensor::<f32>().map_err(fail)?;
        if data.len() != 3 * side * side {
            return Err(MlError::Inference(format!("the model gave {} values, not {}", data.len(), 3 * side * side)));
        }
        Ok(match v {
            // Carve's export pastes the fill into the picture itself and gives 0–255.
            Variant::Big => data.iter().map(|v| (v / 255.0).clamp(0.0, 1.0)).collect(),
            // The manga export gives the network's own picture, 0–1, everywhere: the picture
            // is kept outside the hole as Carve's export does.
            Variant::Manga => {
                let n = side * side;
                data.iter()
                    .zip(rgb)
                    .enumerate()
                    .map(|(i, (out, orig))| {
                        let m = mask.get(i % n).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                        (orig * (1.0 - m) + out * m).clamp(0.0, 1.0)
                    })
                    .collect()
            }
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn wrong_sizes_are_refused_before_anything_loads() {
            for v in [Variant::Big, Variant::Manga] {
                assert!(matches!(inpaint_with(v, &[0.0; 3], &[0.0; 1]), Err(MlError::BadInput(_))));
                assert_eq!(runner(v).phase.load(Ordering::Acquire), IDLE);
            }
        }

        #[test]
        fn without_its_files_the_model_is_missing_and_says_where_it_looked() {
            if std::env::var_os("PHOTOCRAFT_MODEL_DIR").is_some() {
                return;
            }
            for v in [Variant::Big, Variant::Manga] {
                let e = availability_of(v).unwrap_err();
                assert!(matches!(e, MlError::ModelMissing { .. }), "{e}");
                assert!(e.to_string().contains(&format!("looked for {} in", v.file())), "{e}");
                assert_eq!(state_of(v), State::Missing);
                // Preloading without a model starts nothing.
                preload_of(v);
                assert_eq!(runner(v).phase.load(Ordering::Acquire), IDLE);
            }
        }

        /// The real models, when `PHOTOCRAFT_MODEL_DIR` holds them and ONNX Runtime: a grey square
        /// with a hole comes back grey. `cargo test -p photocraft-ml -- --ignored`.
        #[test]
        #[ignore = "needs the LaMa models and ONNX Runtime"]
        fn the_installed_models_fill_a_flat_grey() {
            let n = SIDE * SIDE;
            let rgb = vec![0.5f32; 3 * n];
            let mut mask = vec![0.0f32; n];
            for y in 200..300 {
                for x in 200..300 {
                    mask[y * SIDE + x] = 1.0;
                }
            }
            for v in [Variant::Big, Variant::Manga] {
                let (out, device) = inpaint_with(v, &rgb, &mask).unwrap();
                let hole = out[250 * SIDE + 250];
                assert!((hole - 0.5).abs() < 0.05, "{v:?}: {hole} on {device:?}");
                assert!(matches!(state_of(v), State::Ready(_)));
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use super::{State, Variant};
    use crate::{Device, MlError};

    pub fn state_of(_v: Variant) -> State {
        State::Missing
    }

    pub fn preload_of(_v: Variant) {}

    pub fn release_of(_v: Variant) {}

    pub fn availability_of(_v: Variant) -> Result<(), MlError> {
        Err(MlError::Unsupported)
    }

    pub fn inpaint_with(_v: Variant, _rgb: &[f32], _mask: &[f32]) -> Result<(Vec<f32>, Device), MlError> {
        Err(MlError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_are_recognised_and_others_refused() {
        let n = 512 * 512;
        assert_eq!(side_of(&vec![0.0; 3 * n], &vec![0.0; n]), Some(512));
        assert_eq!(side_of(&vec![0.0; 3 * 1024 * 1024], &vec![0.0; 1024 * 1024]), Some(1024));
        assert_eq!(side_of(&[0.0; 3], &[0.0; 1]), None);
        assert_eq!(side_of(&vec![0.0; 3 * n], &[0.0; 4]), None, "mask and image disagree");
        assert!(matches!(inpaint(&[0.0; 3], &[0.0; 1]), Err(MlError::BadInput(_))));
    }

    #[test]
    fn the_manga_model_has_its_own_file_and_name() {
        assert_eq!(Variant::Manga.file(), MANGA_FILE);
        assert_eq!(Variant::Manga.files()[0], MANGA_FILE);
        assert_ne!(Variant::Manga.name(), Variant::Big.name());
    }
}
