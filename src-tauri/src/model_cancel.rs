//! Cancel for a model download (MODELDL1): the Activity entry of a model
//! download (`ai-model-download-start` … `-finish`) offers Cancel, which
//! stops the download of that model at its next poll; the dropped download
//! removes its temporary file (`VerifiedDownload`).
//!
//! A tool whose first download fails may fetch another form of the same
//! model at once (the Core ML program falls back to the ONNX model, under
//! the same name): a download of a cancelled model that starts within
//! [`HOLD`] after the Cancel stops too, so one Cancel ends the whole load.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long after a Cancel a new download of the same model is refused.
pub(crate) const HOLD: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Model {
    /// Downloads of this model running now (each Activity entry's span).
    active: usize,
    cancelled_at: Option<Instant>,
}

static MODELS: Mutex<Option<HashMap<String, Model>>> = Mutex::new(None);

fn with_model<T>(name: &str, f: impl FnOnce(&mut Model) -> T) -> T {
    let mut models = MODELS.lock().unwrap_or_else(|e| e.into_inner());
    let models = models.get_or_insert_with(HashMap::new);
    f(models.entry(name.to_string()).or_default())
}

/// One running download of a model, from its start event to its finish
/// event: Cancel finds it by the model's name.
pub(crate) struct Active {
    name: String,
    started: Instant,
}

impl Active {
    pub fn begin(name: &str) -> Self {
        with_model(name, |model| model.active += 1);
        Self {
            name: name.to_string(),
            started: Instant::now(),
        }
    }

    /// Whether Cancel was asked for this download: after it started, or
    /// less than [`HOLD`] before (tests; downloads poll `cancelled_flag`).
    #[cfg(test)]
    pub fn cancelled(&self) -> bool {
        Self::cancelled_at(&self.name, self.started)
    }
}

impl Active {
    /// [`Active::cancelled`] as a check of its own, not borrowing `self`.
    pub fn cancelled_flag(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let (name, started) = (self.name.clone(), self.started);
        move || Self::cancelled_at(&name, started)
    }

    fn cancelled_at(name: &str, started: Instant) -> bool {
        with_model(name, |model| {
            model.cancelled_at.is_some_and(|at| at + HOLD > started)
        })
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        with_model(&self.name, |model| {
            model.active = model.active.saturating_sub(1);
        });
    }
}

/// Cancels the running download of `model` (its name in the download
/// events). Returns false when none runs, so a late click blocks nothing.
pub(crate) fn cancel(model: &str) -> bool {
    with_model(model, |entry| {
        if entry.active == 0 {
            return false;
        }
        entry.cancelled_at = Some(Instant::now());
        true
    })
}

/// The Activity entry's Cancel of a model download.
#[tauri::command]
pub fn cancel_model_download(model: String) -> bool {
    let cancelled = cancel(&model);
    log::info!("AI: cancel of the download of {model}: {cancelled}");
    cancelled
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cancel stops the running download of that model only, and a download
    /// of it that starts right after (a fallback) too; a Cancel with no
    /// download running blocks nothing later.
    #[test]
    fn cancel_reaches_the_running_download_and_its_fallback_only() {
        let other = Active::begin("test other model");
        assert!(!cancel("test idle model"));
        let idle_later = Active::begin("test idle model");
        assert!(!idle_later.cancelled());

        let running = Active::begin("test model");
        assert!(!running.cancelled());
        assert!(cancel("test model"));
        assert!(running.cancelled());
        assert!(!other.cancelled());
        drop(running);
        let fallback = Active::begin("test model");
        assert!(fallback.cancelled());
    }

    /// Once [`HOLD`] has passed, a new download of a cancelled model runs.
    #[test]
    fn a_later_download_runs_after_the_hold() {
        let first = Active::begin("test held model");
        assert!(cancel("test held model"));
        drop(first);
        with_model("test held model", |model| {
            model.cancelled_at = Some(Instant::now() - HOLD - Duration::from_millis(10));
        });
        assert!(!Active::begin("test held model").cancelled());
    }
}
