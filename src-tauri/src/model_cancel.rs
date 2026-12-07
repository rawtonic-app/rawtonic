//! Cancel for a model download (MODELDL1): the Activity entry of a model
//! download (`ai-model-download-start` … `-finish`) offers Cancel, which
//! stops the download of that model at its next poll; the dropped download
//! removes its temporary file (`VerifiedDownload`).
//!
//! Cancel belongs to the request that started the download: a tool whose
//! first download stops may fetch or load another form of the model in the
//! same task (the Core ML program falls back to the ONNX model), and every
//! later download of that request stops too (`stop_if_cancelled` before an
//! installed fallback), so one Cancel ends the whole load.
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
    /// Requests with a cancelled download, oldest first.
    cancelled: VecDeque<Request>,
}

static DOWNLOADS: Mutex<Option<Downloads>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

fn with_downloads<T>(f: impl FnOnce(&mut Downloads) -> T) -> T {
    let mut downloads = DOWNLOADS.lock().unwrap_or_else(|e| e.into_inner());
    f(downloads.get_or_insert_with(Downloads::default))
}

/// Whether a download of `request` was cancelled: then every download it
/// starts afterwards stops too, whichever model (a fallback, or a second
/// model the same load wanted).
fn is_cancelled(request: Request) -> bool {
    with_downloads(|d| d.cancelled.iter().any(|r| *r == request))
}

/// `Err(Cancelled)` when a model download of the running request (its tokio
/// task) was cancelled: a tool checks it before falling back to another
/// model it has installed, so a Cancel ends the whole load (MODELDL1).
pub(crate) fn stop_if_cancelled() -> anyhow::Result<()> {
    match tokio::task::try_id() {
        Some(id) if is_cancelled(Request::Task(id)) => Err(anyhow::Error::new(
            rawtonic_runtime::Cancelled::new("The download was cancelled"),
        )),
        _ => Ok(()),
    }
}

/// One running download of a model, from its start event to its finish
/// event: Cancel finds it by the model's name.
pub(crate) struct Active {
    token: u64,
    request: Request,
}

impl Active {
    pub fn begin(name: &str) -> Self {
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        let request = tokio::task::try_id().map_or(Request::Alone(token), Request::Task);
        with_downloads(|d| d.active.insert(token, (name.to_string(), request)));
        Self { token, request }
    }

    /// Whether Cancel was asked for this download or an earlier download in
    /// the same request.
    #[cfg(test)]
    pub fn cancelled(&self) -> bool {
        is_cancelled(self.request)
    }

    /// [`Active::cancelled`] as a check of its own, not borrowing `self`.
    pub fn cancelled_flag(&self) -> impl Fn() -> bool + Send + Sync + 'static + use<> {
        let request = self.request;
        move || is_cancelled(request)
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
            if !d.cancelled.contains(request) {
                d.cancelled.push_back(*request);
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

    /// Cancel stops the running download of that model only (not one of
    /// another request); a download the same request starts next (a
    /// fallback) stops too, while a new
    /// request (the next click) downloads at once; a Cancel with no download
    /// running blocks nothing later.
    #[test]
    fn cancel_reaches_the_request_and_its_fallback_but_not_the_next_click() {
        tauri::async_runtime::block_on(async {
            // Another request's download of the same model.
            let other = tokio::spawn(async { Active::begin("test model").cancelled_flag() })
                .await
                .unwrap();
            tokio::spawn(async move {
                assert!(!cancel("test idle model"));
                assert!(!Active::begin("test idle model").cancelled());

                let running = Active::begin("test model");
                assert!(!running.cancelled());
                assert!(cancel("test model"));
                assert!(running.cancelled());
                assert!(!other());
                drop(running);
                // The Core ML download stopped: the ONNX fallback in the
                // same request stops as well.
                assert!(Active::begin("test model").cancelled());
                // So does another model the same load wants next, and a tool
                // stops before using one it has installed.
                assert!(Active::begin("test second model").cancelled());
                assert!(
                    stop_if_cancelled()
                        .unwrap_err()
                        .is::<rawtonic_runtime::Cancelled>()
                );
            })
            .await
            .unwrap();
            // The photographer's next click: a new request.
            tokio::spawn(async {
                assert!(!Active::begin("test model").cancelled());
                assert!(stop_if_cancelled().is_ok());
            })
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
