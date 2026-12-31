//! The file operations that are running or waiting for their turn, for the
//! question before the app quits or restarts (`utils/quit.ts`). The one
//! list: whatever changes the user's files holds a [`Running`] while it does.
use std::cell::Cell;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

/// The longest a caller of [`running_file_operations`] is made to wait.
const MAX_WAIT: Duration = Duration::from_secs(2);

struct Registry {
    /// Each entry's number and label, oldest first.
    entries: Mutex<Vec<(u64, String)>>,
    emptied: Condvar,
}

static REGISTRY: Registry = Registry::new();

thread_local! {
    /// Set while this thread holds an entry: an operation made of others
    /// (Empty Trash moves each entry on its own) is listed once.
    static LISTED: Cell<bool> = const { Cell::new(false) };
}

/// Lists an operation until it is dropped.
#[must_use]
pub(crate) struct Running<'a> {
    registry: &'a Registry,
    id: Option<u64>,
}

impl Registry {
    const fn new() -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
            emptied: Condvar::new(),
        }
    }

    fn begin(&self, label: &str) -> Running<'_> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        if LISTED.replace(true) {
            return Running {
                registry: self,
                id: None,
            };
        }
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((id, label.to_string()));
        Running {
            registry: self,
            id: Some(id),
        }
    }

    /// The labels of the operations still running after at most `wait`;
    /// returns as soon as there is none.
    fn wait(&self, wait: Duration) -> Vec<String> {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let (entries, _) = self
            .emptied
            .wait_timeout_while(entries, wait, |entries| !entries.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        entries.iter().map(|(_, label)| label.clone()).collect()
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let Some(id) = self.id else {
            return;
        };
        LISTED.set(false);
        let mut entries = self
            .registry
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        entries.retain(|(other, _)| *other != id);
        if entries.is_empty() {
            self.registry.emptied.notify_all();
        }
    }
}

/// Lists the operation `label` as running until the result is dropped. Take
/// it on the thread that does the work, before waiting for the journal.
pub(crate) fn begin(label: &str) -> Running<'static> {
    REGISTRY.begin(label)
}

/// What is listed now.
#[cfg(test)]
pub(crate) fn listed() -> Vec<String> {
    REGISTRY.wait(Duration::ZERO)
}

/// The file operations still running after waiting at most `wait_ms` for
/// them to end (none running: at once).
#[tauri::command]
pub(crate) async fn running_file_operations(wait_ms: u64) -> Result<Vec<String>, String> {
    let wait = Duration::from_millis(wait_ms).min(MAX_WAIT);
    tauri::async_runtime::spawn_blocking(move || REGISTRY.wait(wait))
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn an_operation_is_listed_while_it_runs() {
        let registry = Registry::new();
        let running = registry.begin("Move 2 photos");
        assert_eq!(registry.wait(Duration::ZERO), ["Move 2 photos"]);
        drop(running);
        assert!(registry.wait(Duration::ZERO).is_empty());
    }

    #[test]
    fn waiting_ends_with_the_last_operation() {
        let registry = Registry::new();
        let (listed, ready) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let registry = &registry;
            scope.spawn(move || {
                let _running = registry.begin("Rename");
                listed.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(50));
            });
            ready.recv().unwrap();
            let start = Instant::now();
            assert!(registry.wait(LONG).is_empty());
            assert!(start.elapsed() < LONG);
        });
    }

    #[test]
    fn an_operation_made_of_others_is_listed_once() {
        let registry = Registry::new();
        let all = registry.begin("Empty Trash");
        drop(registry.begin("Empty Trash: one"));
        let part = registry.begin("Empty Trash: two");
        assert_eq!(registry.wait(Duration::ZERO), ["Empty Trash"]);
        drop(part);
        assert_eq!(registry.wait(Duration::ZERO), ["Empty Trash"]);
        drop(all);
        let _next = registry.begin("Move");
        assert_eq!(registry.wait(Duration::ZERO), ["Move"]);
    }

    #[test]
    fn a_failed_operation_leaves_the_list() {
        fn fail(registry: &Registry) -> Result<(), ()> {
            let _running = registry.begin("Move");
            Err(())
        }
        let registry = Registry::new();
        assert!(fail(&registry).is_err());
        assert!(registry.wait(Duration::ZERO).is_empty());
    }
}
