// SPDX-License-Identifier: AGPL-3.0-or-later
//! A process signal asks for the normal save drain once. A second signal
//! or the fixed deadline ends the process even if the UI is unresponsive.

use std::io::{self, Read};
use std::os::fd::{AsRawFd, IntoRawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Runtime};

// Syncing a write to a busy drive can take several seconds. A second signal
// still ends the process immediately.
const GRACE: Duration = Duration::from_secs(10);

static SIGNAL_SEEN: AtomicBool = AtomicBool::new(false);
static SIGNAL_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_signal(signal: libc::c_int) {
    if !SIGNAL_SEEN.swap(true, Ordering::Relaxed) {
        let byte = signal as u8;
        // SAFETY: the descriptor is set before registering the handler and
        // kept until exit. Only the first signal writes a single byte. No
        // locks, allocation or GUI calls are safe here.
        if unsafe {
            libc::write(
                SIGNAL_FD.load(Ordering::Acquire),
                (&raw const byte).cast(),
                1,
            )
        } == 1
        {
            return;
        }
    }
    // SAFETY: _exit is async-signal-safe and skips driver exit handlers.
    unsafe { libc::_exit(128 + signal) };
}

pub(crate) fn install<R: Runtime>(app: &AppHandle<R>) -> io::Result<()> {
    let (mut receiver, sender) = UnixStream::pair()?;
    let app = app.clone();
    thread::Builder::new()
        .name("shutdown-signal".into())
        .spawn(move || {
            let mut signal = [0];
            if receiver.read_exact(&mut signal).is_err() {
                return;
            }
            let deadline = Instant::now() + GRACE;
            // Keep the deadline independent of the locks and event delivery
            // used by the normal quit path.
            let _ = thread::Builder::new()
                .name("shutdown-save".into())
                .spawn(move || super::request_quit_from_signal(&app));
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
            // SAFETY: the deadline must end the process without cleanup that
            // could itself wait for a hung worker or GPU.
            unsafe { libc::_exit(128 + i32::from(signal[0])) };
        })?;

    SIGNAL_FD.store(sender.as_raw_fd(), Ordering::Release);
    register(libc::SIGTERM)?;
    // Keep the handler's descriptor live even if registering SIGINT fails.
    let _ = sender.into_raw_fd();
    register(libc::SIGINT)
}

fn register(signal: libc::c_int) -> io::Result<()> {
    // SAFETY: initialize the action and mask before installing the handler.
    // Mask other signals during the one-byte write so it is not interrupted.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handle_signal as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        libc::sigfillset(&mut action.sa_mask);
        if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
