//! Cancel for a model download (MODELDL1): the Activity entry of a model
//! download (`ai-model-download-start` … `-finish`) offers Cancel, which
//! stops the download of that model at its next poll; the dropped download
//! removes its temporary file (`VerifiedDownload`).
//!
//! Cancel belongs to the request that started the download: a tool whose
//! first download stops may fetch another form of the same model in the
//! same task (the Core ML program falls back to the ONNX model, under the
//! same name), and that one stops too, so one Cancel ends the whole load.
//! A new request (the photographer's next click runs in a task of its own)
//! downloads again at once.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Which request a download belongs to: its tokio task, or the download
/// alone outside a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Request {
    Task(tokio::task::Id),
    Alone(u64),
}

/// The requests whose download of a model was cancelled kept at most (task
/// ids are never reused, so an old entry only takes room).
const CANCELLED_KEPT: usize = 256;

#[derive(Default)]
struct Downloads {
    /// Running downloads by their token: the model's name and the request.
    active: HashMap<u64, (String, Request)>,
    /// (model, request) pairs cancelled, oldest first.
    cancelled: VecDeque<(String, Request)>,
}

static DOWNLOADS: Mutex<Option<Downloads>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

fn with_downloads<T>(f: impl FnOnce(&mut Downloads) -> T) -> T {
    let mut downloads = DOWNLOADS.lock().unwrap_or_else(|e| e.into_inner());
    f(downloads.get_or_insert_with(Downloads::default))
}

fn is_cancelled(name: &str, request: Request) -> bool {
    with_downloads(|d| {
        d.cancelled
            .iter()
            .any(|(model, r)| *r == request && model == name)
    })
}

/// One running download of a model, from its start event to its finish
/// event: Cancel finds it by the model's name.
pub(crate) struct Active {
    token: u64,
    name: String,
    request: Request,
}

impl Active {
    pub fn begin(name: &str) -> Self {
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        let request = tokio::task::try_id().map_or(Request::Alone(token), Request::Task);
        with_downloads(|d| d.active.insert(token, (name.to_string(), request)));
        Self {
            token,
            name: name.to_string(),
            request,
        }
    }

    /// Whether Cancel was asked for this download or an earlier download of
    /// the same model in the same request.
    #[cfg(test)]
    pub fn cancelled(&self) -> bool {
        is_cancelled(&self.name, self.request)
    }

    /// [`Active::cancelled`] as a check of its own, not borrowing `self`.
    pub fn cancelled_flag(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let (name, request) = (self.name.clone(), self.request);
        move || is_cancelled(&name, request)
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        with_downloads(|d| d.active.remove(&self.token));
    }
}

/// Cancels the running downloads of `model` (its name in the download
/// events). Returns false when none runs, so a late click blocks nothing.
pub(crate) fn cancel(model: &str) -> bool {
    with_downloads(|d| {
        let requests: Vec<Request> = d
            .active
            .values()
            .filter(|(name, _)| name == model)
            .map(|(_, request)| *request)
            .collect();
        for request in &requests {
            if !d.cancelled.iter().any(|(m, r)| r == request && m == model) {
                d.cancelled.push_back((model.to_string(), *request));
            }
        }
        while d.cancelled.len() > CANCELLED_KEPT {
            d.cancelled.pop_front();
        }
        !requests.is_empty()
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

    /// Cancel stops the running download of that model only; a download of
    /// it the same request starts next (a fallback) stops too, while a new
    /// request (the next click) downloads at once; a Cancel with no download
    /// running blocks nothing later.
    #[test]
    fn cancel_reaches_the_request_and_its_fallback_but_not_the_next_click() {
        tauri::async_runtime::block_on(async {
            tokio::spawn(async {
                let other = Active::begin("test other model");
                assert!(!cancel("test idle model"));
                assert!(!Active::begin("test idle model").cancelled());

                let running = Active::begin("test model");
                assert!(!running.cancelled());
                assert!(cancel("test model"));
                assert!(running.cancelled());
                assert!(!other.cancelled());
                drop(running);
                // The Core ML download stopped: the ONNX fallback in the
                // same request stops as well.
                assert!(Active::begin("test model").cancelled());
            })
            .await
            .unwrap();
            // The photographer's next click: a new request.
            tokio::spawn(async { assert!(!Active::begin("test model").cancelled()) })
                .await
                .unwrap();
        });
    }

    /// Outside a task each download is its own request.
    #[test]
    fn outside_a_task_a_cancel_reaches_that_download_only() {
        let running = Active::begin("test lone model");
        assert!(cancel("test lone model"));
        assert!(running.cancelled());
        drop(running);
        assert!(!Active::begin("test lone model").cancelled());
    }
}
