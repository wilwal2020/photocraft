//! The Remove tool's Generative AI mode: LaMa inpainting from `photocraft-ml`, run on this computer
//! by ONNX Runtime (on Windows on the GPU through DirectML). The model and the runtime are installed
//! separately (`packaging/models/README.md`); without them the Remove tool uses its patch fill.
//!
//! These are the hooks the shell needs around `paint.remove`'s `generative` param: the model's state
//! for the options bar, loading it before the first stroke, and more folders to look for it in.

use std::path::PathBuf;

pub use photocraft_ml::Device;
pub use photocraft_ml::lama::State;

/// What the model is doing. Touches the disk while the model isn't loaded (it looks for the files),
/// so the shell polls it at most every second or so.
pub fn state() -> State {
    photocraft_ml::lama::state()
}

/// Load the model on a background thread ahead of the first removal (seconds, once per run). Does
/// nothing when it isn't installed, or is already loading or loaded.
pub fn preload() {
    photocraft_ml::lama::preload();
}

/// Manga LaMa's state (`paint.remove` `model: "mangaLama"`), as [`state`].
pub fn manga_state() -> State {
    photocraft_ml::lama::state_of(photocraft_ml::lama::Variant::Manga)
}

/// Load Manga LaMa in the background, as [`preload`].
pub fn preload_manga() {
    photocraft_ml::lama::preload_of(photocraft_ml::lama::Variant::Manga);
}

/// OSOR's state (`paint.remove` and Edit › Generative Fill with `model: "osor"`), as [`state`].
pub fn osor_state() -> State {
    photocraft_ml::osor::state()
}

/// Load OSOR in the background (about 13 s, once per run), as [`preload`].
pub fn preload_osor() {
    photocraft_ml::osor::preload();
}

/// Also look for the model and ONNX Runtime in `dir` (the app adds its settings folder's `models`).
pub fn add_search_dir(dir: PathBuf) {
    photocraft_ml::add_search_dir(dir);
}

/// The folders searched for the model and the runtime, in order.
pub fn search_dirs() -> Vec<PathBuf> {
    photocraft_ml::search_dirs()
}

/// Google's Nano Banana (`paint.remove` and `edit.generativeFill` with `model: "nanoBanana"`, 2.1,
/// or `"nanoBanana3"`):
/// online, paid per image with the user's own Google API key. The key is kept in the system's
/// credential store, never in the preferences, and never goes through a command (a command's
/// params can be journaled or recorded in an action).
pub mod nano_banana {
    pub use photocraft_ml::exchange_rate::Rate;
    pub use photocraft_ml::gemini::{ENV_KEY, KeySource, MAX_1K, NAME, PRICE_1K, PRICE_2K};

    /// What Google billed this run, USD (worked out from each answer's token usage at Google's
    /// list prices); it only grows.
    pub fn billed() -> f64 {
        photocraft_ml::gemini::billed()
    }

    /// Today's USD → NOK rate from Norges Bank (one blocking HTTPS request: call it off the UI
    /// thread).
    pub fn usd_nok() -> Result<Rate, String> {
        photocraft_ml::exchange_rate::usd_nok().map_err(|e| e.to_string())
    }

    /// Where the key in use comes from, `None` when there is none.
    pub fn key_source() -> Option<KeySource> {
        photocraft_ml::gemini::key_source()
    }

    /// Whether the system has a credential store the key can be saved in.
    pub fn can_save_key() -> bool {
        photocraft_ml::gemini::can_save_key()
    }

    /// Save the key (`None` deletes the saved one).
    pub fn set_key(key: Option<&str>) -> Result<(), String> {
        photocraft_ml::gemini::set_key(key)
    }
}
