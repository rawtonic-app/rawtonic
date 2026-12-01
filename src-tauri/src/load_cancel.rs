//! Cancel for the load of a model an export waits for (G74/MEMUNL2 review r2/r3).
//!
//! The wait for the models' initialization lock and the download end when the
//! export is cancelled; the native initialization that follows keeps the lock
//! until it is done, so loads stay one at a time.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How often a wait for a model's load looks at the cancellation.
pub(crate) const POLL: Duration = Duration::from_millis(100);

tokio::task_local! {
    /// Set when the export that waits for the load task was cancelled.
    static LOAD_CANCELLED: Arc<AtomicBool>;
}

/// Whether the export waiting for the running load task (`detached`) was
/// cancelled: false outside such a task.
pub(crate) fn load_cancelled() -> bool {
    LOAD_CANCELLED
        .try_with(|flag| flag.load(Ordering::SeqCst))
        .unwrap_or(false)
}

/// `work`, unless `cancelled` becomes true first (looked at before it starts
/// and every `poll`): then `work` is dropped, which ends a wait for a lock
/// and a download at its next await (a dropped download leaves no partial
/// file, `VerifiedDownload`), and None is returned.
pub(crate) async fn unless_cancelled<T>(
    work: impl Future<Output = T>,
    cancelled: impl Fn() -> bool,
    poll: Duration,
) -> Option<T> {
    tokio::pin!(work);
    loop {
        if cancelled() {
            return None;
        }
        tokio::select! {
            out = &mut work => return Some(out),
            () = tokio::time::sleep(poll) => {}
        }
    }
}

/// Runs `work` under `lock`, unless `cancelled` first: the wait for the lock
/// ends then, and cancellation is looked at again once the lock is held, so
/// a lock that frees as Cancel arrives starts nothing. The lock stays held
/// until `work` ends.
pub(crate) async fn serialised<T>(
    lock: &tokio::sync::Mutex<()>,
    cancelled: impl Fn() -> bool,
    poll: Duration,
    work: impl Future<Output = T>,
) -> Option<T> {
    let guard = unless_cancelled(lock.lock(), &cancelled, poll).await?;
    if cancelled() {
        return None;
    }
    let out = work.await;
    drop(guard);
    Some(out)
}

/// Runs `work` in a task of its own and waits for it, unless `cancelled`
/// first: then the task is told (`load_cancelled`) and left running, so a
/// native initialization it holds the lock for is not cut off, and None is
/// returned. Nothing starts when `cancelled` already.
pub(crate) async fn detached<T: Send + 'static>(
    cancelled: impl Fn() -> bool,
    poll: Duration,
    work: impl Future<Output = T> + Send + 'static,
) -> Option<T> {
    if cancelled() {
        return None;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let mut task = tokio::spawn(LOAD_CANCELLED.scope(Arc::clone(&stop), work));
    loop {
        tokio::select! {
            out = &mut task => return out.ok(),
            () = tokio::time::sleep(poll) => {}
        }
        if cancelled() {
            stop.store(true, Ordering::SeqCst);
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    const FAST: Duration = Duration::from_millis(5);

    struct Dropped(Arc<AtomicBool>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// Cancel ends a wait that never ends (a stalled download) and drops it;
    /// a load that finishes is not interrupted; once cancelled, no load is
    /// even polled.
    #[test]
    fn cancel_ends_a_stalled_wait_and_starts_nothing() {
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = || cancel.load(Ordering::SeqCst);
        assert_eq!(
            tauri::async_runtime::block_on(unless_cancelled(async { 7 }, cancelled, FAST)),
            Some(7)
        );
        let dropped = Arc::new(AtomicBool::new(false));
        let guard = Dropped(Arc::clone(&dropped));
        let stalled = async move {
            let _guard = guard;
            std::future::pending::<()>().await
        };
        let canceller = {
            let cancel = Arc::clone(&cancel);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                cancel.store(true, Ordering::SeqCst);
            })
        };
        assert_eq!(
            tauri::async_runtime::block_on(unless_cancelled(stalled, cancelled, FAST)),
            None
        );
        canceller.join().unwrap();
        assert!(dropped.load(Ordering::SeqCst), "the download is dropped");
        let polled = Arc::new(AtomicBool::new(false));
        let untouched = {
            let polled = Arc::clone(&polled);
            async move { polled.store(true, Ordering::SeqCst) }
        };
        assert_eq!(
            tauri::async_runtime::block_on(unless_cancelled(untouched, cancelled, FAST)),
            None
        );
        assert!(!polled.load(Ordering::SeqCst));
    }

    /// Review r3: a lock that frees at the moment Cancel arrives (before the
    /// next look) starts no load: cancellation is looked at again once the
    /// lock is held.
    #[test]
    fn a_lock_freed_as_cancel_arrives_starts_no_load() {
        let lock = tokio::sync::Mutex::new(());
        let cancel = AtomicBool::new(false);
        for _ in 0..20 {
            let started = AtomicBool::new(false);
            cancel.store(false, Ordering::SeqCst);
            let held = lock.try_lock().unwrap();
            // Cancel is told at the instant the lock is let go, and the
            // waiter gets a very long poll so only the lock can wake it.
            let out = tauri::async_runtime::block_on(async {
                let waiter = serialised(
                    &lock,
                    || cancel.load(Ordering::SeqCst),
                    Duration::from_secs(60),
                    async { started.store(true, Ordering::SeqCst) },
                );
                tokio::pin!(waiter);
                // Let it start waiting for the lock.
                assert!(
                    tokio::time::timeout(Duration::from_millis(10), &mut waiter)
                        .await
                        .is_err()
                );
                cancel.store(true, Ordering::SeqCst);
                drop(held);
                waiter.await
            });
            assert_eq!(out, None);
            assert!(!started.load(Ordering::SeqCst), "no load after Cancel");
        }
    }

    /// Review r3: after Cancel the native initialization goes on holding the
    /// lock, so the next load starts only when it is done.
    #[test]
    fn a_cancelled_load_keeps_the_lock_until_its_native_work_ends() {
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let (open, gate) = std::sync::mpsc::channel::<()>();
        let finished = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        let canceller = {
            let cancel = Arc::clone(&cancel);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(30));
                cancel.store(true, Ordering::SeqCst);
            })
        };
        let first = {
            let (lock, finished) = (Arc::clone(&lock), Arc::clone(&finished));
            detached(|| cancel.load(Ordering::SeqCst), FAST, async move {
                serialised(&lock, load_cancelled, FAST, async {
                    // The native initialization, which cannot be cut off.
                    tokio::task::spawn_blocking(move || gate.recv().ok())
                        .await
                        .unwrap();
                    finished.store(true, Ordering::SeqCst);
                })
                .await
            })
        };
        assert_eq!(
            tauri::async_runtime::block_on(first),
            None,
            "the export stopped waiting"
        );
        canceller.join().unwrap();
        // A second load (the next export) waits for the first to end.
        let second_started = Arc::new(AtomicBool::new(false));
        let second = {
            let (lock, second_started, finished) = (
                Arc::clone(&lock),
                Arc::clone(&second_started),
                Arc::clone(&finished),
            );
            tauri::async_runtime::spawn(async move {
                serialised(&lock, || false, FAST, async {
                    assert!(finished.load(Ordering::SeqCst), "the first was done");
                    second_started.store(true, Ordering::SeqCst);
                })
                .await
            })
        };
        std::thread::sleep(Duration::from_millis(100));
        assert!(!second_started.load(Ordering::SeqCst), "serialised");
        open.send(()).unwrap();
        assert_eq!(tauri::async_runtime::block_on(second).unwrap(), Some(()));
        assert!(second_started.load(Ordering::SeqCst));
    }
}
