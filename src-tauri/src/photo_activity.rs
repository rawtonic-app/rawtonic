//! Keep imports, exports and preview builds awake even without a visible window.
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString, ns_string};

pub(super) struct PhotoActivity(Retained<ProtocolObject<dyn NSObjectProtocol>>);

// SAFETY: This private token comes only from NSProcessInfo. Activities are
// process-wide and can end on another thread when the async task moves.
// Only Drop uses the token, exactly once, with the same process singleton.
unsafe impl Send for PhotoActivity {}

impl PhotoActivity {
    pub(super) fn export() -> Self {
        Self::begin(ns_string!("Exporting photos"))
    }

    pub(super) fn import() -> Self {
        Self::begin(ns_string!("Importing photos"))
    }

    pub(super) fn previews() -> Self {
        Self::begin(ns_string!("Building previews"))
    }

    fn begin(reason: &NSString) -> Self {
        // UserInitiated prevents idle system sleep but lets the display sleep.
        Self(
            NSProcessInfo::processInfo()
                .beginActivityWithOptions_reason(NSActivityOptions::UserInitiated, reason),
        )
    }
}

impl Drop for PhotoActivity {
    fn drop(&mut self) {
        // SAFETY: This is the unmodified token returned by beginActivity.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    // This macOS test depends on the PID and assertion format of pmset -g assertions.
    fn expect_activity(reason: &str, active: bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let pid = format!("pid {}(", std::process::id());
        loop {
            let output = std::process::Command::new("/usr/bin/pmset")
                .args(["-g", "assertions"])
                .output()
                .unwrap();
            assert!(output.status.success(), "pmset failed: {output:?}");
            let found = String::from_utf8_lossy(&output.stdout).lines().any(|line| {
                line.contains(&pid)
                    && line.contains("PreventUserIdleSystemSleep")
                    && line.contains(reason)
            });
            if found == active {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "expected {reason} activity = {active}, last pmset output: {}",
                String::from_utf8_lossy(&output.stdout)
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn an_import_worker_releases_its_sleep_assertion_on_return_and_error() {
        for result in [Ok(()), Err(())] {
            let worker = std::thread::spawn(move || {
                let _activity = PhotoActivity::import();
                expect_activity("Importing photos", true);
                result
            });
            assert_eq!(worker.join().unwrap(), result);
            expect_activity("Importing photos", false);
        }
    }

    #[tokio::test]
    async fn cancelling_an_export_task_releases_its_sleep_assertion() {
        let (started, ready) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _activity = PhotoActivity::export();
            started.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        ready.await.unwrap();
        expect_activity("Exporting photos", true);
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        expect_activity("Exporting photos", false);
    }
}
