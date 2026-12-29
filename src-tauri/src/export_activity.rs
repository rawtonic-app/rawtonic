//! Keep desktop and command-line exports running at normal speed without a visible window.
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, ns_string};

pub(super) struct ExportActivity(Retained<ProtocolObject<dyn NSObjectProtocol>>);

// SAFETY: This private token comes only from NSProcessInfo. Activities are
// process-wide and can end on another thread when the async task moves.
// Only Drop uses the token, exactly once, with the same process singleton.
unsafe impl Send for ExportActivity {}

impl ExportActivity {
    pub(super) fn begin() -> Self {
        // UserInitiated prevents idle system sleep but lets the display sleep.
        Self(
            NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                NSActivityOptions::UserInitiated,
                ns_string!("Exporting photos"),
            ),
        )
    }
}

impl Drop for ExportActivity {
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
    fn expect_activity(active: bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let pid = format!("pid {}(", std::process::id());
        loop {
            let output = std::process::Command::new("/usr/bin/pmset")
                .args(["-g", "assertions"])
                .output()
                .unwrap();
            assert!(output.status.success());
            let found = String::from_utf8_lossy(&output.stdout).lines().any(|line| {
                line.contains(&pid)
                    && line.contains("PreventUserIdleSystemSleep")
                    && line.contains("Exporting photos")
            });
            if found == active {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "expected export activity = {active}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[tokio::test]
    async fn cancelling_an_export_task_releases_its_sleep_assertion() {
        let (started, ready) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _activity = ExportActivity::begin();
            started.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        ready.await.unwrap();
        expect_activity(true);
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        expect_activity(false);
    }
}
