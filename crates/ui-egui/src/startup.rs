//! How long the app takes to start, step by step, in the log (`startup: … at N ms`), measured
//! from the start of `main`. For finding what holds up the first frame (user report, 2026-12-01:
//! the opening animation only began about a second after launch).

use std::sync::OnceLock;
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();

/// Note the moment the process started (the desktop app's first line of `main`).
pub fn mark_process_start() {
    START.get_or_init(Instant::now);
}

/// Milliseconds since [`mark_process_start`] (since the first call here, if it wasn't called).
pub fn ms() -> f64 {
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

/// Log that `what` happened now.
pub fn note(what: &str) {
    log::info!("startup: {what} at {:.0} ms", ms());
}
