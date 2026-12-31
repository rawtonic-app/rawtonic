//! Quitting waits for the editor's pending saves. The editor saves recipes
//! shortly after an edit (debounced), so closing the main window, the
//! title bar's close button and Quit (Cmd+Q) first ask the webview
//! (`app-quit-requested`, payload `{requestId}`) to write what is pending;
//! it answers with `quit_saving(requestId)` at once and
//! `finish_quit(requestId, false)` when everything is on disk, or with
//! `cancel_quit(requestId, allowQuitAnyway)` when a save failed.
//!
//! No elapsed time ends a quit requested from the UI (decision
//! 2026-10-29, QUIT-CONTRACT-DECISION.md). A request the editor did not take
//! within `ACK_TIMEOUT`, or that made no saving progress for `SAVE_TIMEOUT`, is
//! cancelled instead: the app stays open, keeps saving what is queued, and
//! the editor is told (`app-quit-cancelled`, payload
//! `{requestId, reason}`) to show a keep-open warning. The editor answers
//! `quit_saving` again each time one of its queued photo writes settles (a
//! long batch keeps it saving, a hung write does not).
//!
//! The app quits only when the editor says so for its own request: a normal
//! `finish_quit` while it is saving, or a forced one after the user chose
//! "Quit Anyway". All transitions run under one lock (`QuitState`), which
//! also owns the request ids, so an answer, a deadline or a new request
//! cannot interleave. Every call names its request; an answer to a
//! cancelled or replaced request changes nothing, not even after a newer
//! request started. The commands return whether they accepted the call.
//!
//! SIGTERM and SIGINT on Linux and macOS use the same save request. The
//! signal's watchdog replaces the ordinary deadlines. Once the editor is
//! done checking its writes, it cannot hold the process open with a dialog.
//!
//! macOS terminating the app from outside its menu (Dock Quit, log out,
//! restart, shut down) asks the app delegate `applicationShouldTerminate:`,
//! which tao does not implement; `hold_system_terminate` adds it to tao's
//! delegate class (`system_terminate`). It answers "later" and runs the same
//! request; the process ends when the editor finished. A cancellation, also
//! one with `allowQuitAnyway` (the user then decides as after Cmd+Q),
//! answers AppKit "cancel": a log out stops, as with any app holding
//! unsaved work. When the editor is done the app answers AppKit
//! (`replyToApplicationShouldTerminate:`), which replies to the quit Apple
//! event and ends the app through `RunEvent::Exit`: ending the process
//! without that reply (`_exit` alone) left the sender (AppleScript, the
//! Dock, log out) waiting about half a second for an answer that never came.
//!
//! Windows asks the main window to prepare and then sends a separate
//! confirmation or cancellation. See `windows_session` for the response
//! deadline and message pump.
#[cfg(target_os = "macos")]
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, Runtime};

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix_signal;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) use unix_signal::install as install_signal_quit;
#[cfg(windows)]
mod windows_session;
#[cfg(windows)]
pub(crate) use windows_session::{install as install_windows_session_quit, set_shutdown_order};

/// The webview did not take the request (not loaded, hung).
const ACK_TIMEOUT: Duration = Duration::from_secs(3);
/// Saving made no progress for longer than any recipe write should take.
const SAVE_TIMEOUT: Duration = Duration::from_secs(30);
/// During Windows logoff a webview that has already gone cannot acknowledge.
#[cfg(any(windows, test))]
const SESSION_ACK_TIMEOUT: Duration = Duration::from_millis(500);
/// Below Windows' five-second threshold for offering forced termination.
#[cfg(any(windows, test))]
const SESSION_SAVE_TIMEOUT: Duration = Duration::from_secs(4);

/// Why a request ended without the app quitting (`app-quit-cancelled`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CancelReason {
    /// The editor did not take the request in time.
    NotAcknowledged,
    /// Saving made no progress in time.
    SavingStalled,
    /// Windows cancelled the session end after asking for a save.
    #[cfg(windows)]
    SessionContinues,
}

impl CancelReason {
    /// The webview's `reason`, which it shows as a keep-open warning.
    fn as_str(self) -> &'static str {
        match self {
            CancelReason::NotAcknowledged => "notAcknowledged",
            CancelReason::SavingStalled => "savingStalled",
            #[cfg(windows)]
            CancelReason::SessionContinues => "sessionContinues",
        }
    }
}

/// `app-quit-cancelled`: request `request_id` ended without a quit; the
/// editor drops that request's guard (only if it is still the active one)
/// and shows that the app stays open.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct QuitCancelled {
    request_id: u64,
    reason: &'static str,
}

/// Where the one quit request is (see the module). Every phase but `Idle`
/// is a live request; only `Quitting` ends the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// No request.
    Idle,
    /// Asked (`app-quit-requested`); the editor has not answered yet. The
    /// acknowledgement deadline runs from `at`.
    WaitingAck { id: u64, at: Instant },
    /// The editor saves; its last `quit_saving` (or the request) was `last`.
    Saving { id: u64, last: Instant },
    /// A save failed and `cancel_quit(id, true)` armed the user's "Quit
    /// Anyway" decision: only `finish_quit(id, true)` ends the app, and no
    /// deadline ends the request.
    Decision { id: u64 },
    /// The app is on its way out.
    Quitting,
}

impl Phase {
    /// The id of the request this phase is (not `Quitting`, which has
    /// none).
    fn live_id(self) -> Option<u64> {
        match self {
            Phase::Idle | Phase::Quitting => None,
            Phase::WaitingAck { id, .. } | Phase::Saving { id, .. } | Phase::Decision { id } => {
                Some(id)
            }
        }
    }

    /// Saves or waits for the acknowledgement: a normal finish may quit.
    fn is_saving(self, id: u64) -> bool {
        match self {
            Phase::WaitingAck { id: other, .. } | Phase::Saving { id: other, .. } => other == id,
            _ => false,
        }
    }

    /// When the deadline running from now ends the request: the
    /// acknowledgement deadline until the editor answered, the save
    /// deadline after (a "Quit Anyway" decision has none).
    fn deadline(self) -> Option<Instant> {
        match self {
            Phase::WaitingAck { at, .. } => Some(at + ACK_TIMEOUT),
            Phase::Saving { last, .. } => Some(last + SAVE_TIMEOUT),
            Phase::Idle | Phase::Decision { .. } | Phase::Quitting => None,
        }
    }
}

/// The one quit state: the generation and the phase, changed only under
/// `QUIT.lock()` (see the module).
#[derive(Debug)]
struct QuitState {
    /// The id of the latest request; every transition that ends or replaces
    /// a request takes a new one (an older `app-quit-requested` payload
    /// stays unique). `0` before the first request.
    generation: u64,
    phase: Phase,
    /// An external process signal has its own deadline and cannot be cancelled.
    signal_quit: bool,
    #[cfg(any(windows, test))]
    session: Option<SessionQuit>,
}

#[cfg(any(windows, test))]
#[derive(Debug)]
struct SessionQuit {
    id: u64,
    saved: bool,
}

#[cfg(any(windows, test))]
enum SessionQuery {
    Wait { id: u64, ask: bool },
    Answer(bool),
}

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
enum SessionStatus {
    Waiting,
    Saved,
    Veto,
    TimedOut(CancelReason),
}

impl QuitState {
    const fn new() -> QuitState {
        QuitState {
            generation: 0,
            phase: Phase::Idle,
            signal_quit: false,
            #[cfg(any(windows, test))]
            session: None,
        }
    }

    /// A session query can pick up a save that a close already started.
    #[cfg(any(windows, test))]
    fn begin_session(&mut self, now: Instant) -> SessionQuery {
        if self.phase == Phase::Quitting {
            return SessionQuery::Answer(true);
        }
        if let Some(session) = &self.session {
            // A sent message can reenter during the nested message pump.
            return SessionQuery::Answer(session.saved);
        }
        let asked = self.begin(now);
        let id = self.phase.live_id().expect("a quit request is pending");
        self.session = Some(SessionQuit { id, saved: false });
        SessionQuery::Wait {
            id,
            ask: asked.is_some(),
        }
    }

    #[cfg(any(windows, test))]
    fn session_status(&self, id: u64) -> SessionStatus {
        match &self.session {
            Some(session) if session.id == id && session.saved => SessionStatus::Saved,
            Some(session) if session.id == id && self.phase.is_saving(id) => SessionStatus::Waiting,
            _ => SessionStatus::Veto,
        }
    }

    #[cfg(any(windows, test))]
    fn poll_session(&self, id: u64, started: Instant, now: Instant) -> SessionStatus {
        let status = self.session_status(id);
        if status != SessionStatus::Waiting {
            return status;
        }
        if let Phase::WaitingAck { at, .. } = self.phase
            && now >= at + SESSION_ACK_TIMEOUT
        {
            return SessionStatus::TimedOut(CancelReason::NotAcknowledged);
        }
        if now >= started + SESSION_SAVE_TIMEOUT {
            return SessionStatus::TimedOut(CancelReason::SavingStalled);
        }
        SessionStatus::Waiting
    }

    /// A prepared request stays alive until Windows commits or cancels it.
    #[cfg(any(windows, test))]
    fn prepare_session(&mut self, id: u64, force: bool) -> bool {
        if force || self.session_status(id) != SessionStatus::Waiting {
            return false;
        }
        if let Some(session) = &mut self.session {
            session.saved = true;
        }
        true
    }

    #[cfg(any(windows, test))]
    fn commit_session(&mut self) -> bool {
        self.session
            .take()
            .is_some_and(|session| session.saved && self.finish(session.id, false))
    }

    /// Leave a failed save's ordinary Quit Anyway decision to the editor.
    #[cfg(any(windows, test))]
    fn release_session(&mut self, id: Option<u64>) -> Option<u64> {
        if let Some(id) = id
            && self.session.as_ref().is_none_or(|session| session.id != id)
        {
            return None;
        }
        let session = self.session.take()?;
        (self.phase.is_saving(session.id) && self.cancel(session.id, false)).then_some(session.id)
    }

    /// The id of the next request.
    fn next_id(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    /// A new request from the menu, Cmd+Q or a close. It replaces an idle
    /// request or a "Quit Anyway" decision (its authorization is gone, the
    /// new id invalidates its answers); requests that are being asked or
    /// are saving, and quitting, keep theirs. Returns the requested id if
    /// the editor must be asked.
    fn begin(&mut self, now: Instant) -> Option<u64> {
        if !matches!(self.phase, Phase::Idle | Phase::Decision { .. }) {
            return None;
        }
        let id = self.next_id();
        self.phase = Phase::WaitingAck { id, at: now };
        Some(id)
    }

    /// Reuses a drain already underway. If a dialog was pending, its answer
    /// is no longer valid and the editor gets a fresh request.
    #[cfg(any(target_os = "linux", target_os = "macos", test))]
    fn begin_signal_quit(&mut self, now: Instant) -> Option<u64> {
        self.signal_quit = true;
        self.begin(now)
    }

    fn finish_signal_quit_after_drain(&mut self, id: u64) -> bool {
        self.signal_quit && self.finish(id, false)
    }

    /// `quit_saving`: the editor took the request, or a photo write
    /// settled. Only its own request that is waiting or saving makes
    /// progress; returns whether the call was accepted.
    fn saving(&mut self, id: u64, now: Instant) -> bool {
        if !self.phase.is_saving(id) {
            return false;
        }
        self.phase = Phase::Saving { id, last: now };
        true
    }

    /// `finish_quit`: everything is saved (`force` false: only a request
    /// that is waiting or saving; force true: only the "Quit Anyway"
    /// decision of this request). True: the app quits.
    fn finish(&mut self, id: u64, force: bool) -> bool {
        let allowed = if force {
            self.phase == Phase::Decision { id }
        } else {
            self.phase.is_saving(id)
        };
        if !allowed {
            return false;
        }
        self.next_id();
        self.phase = Phase::Quitting;
        true
    }

    /// `cancel_quit`, after a failed save: with `allow_quit_anyway` this
    /// request waits for the user's "Quit Anyway" decision, without it the
    /// request ends. Only a live request of this id; returns whether the
    /// call was accepted.
    fn cancel(&mut self, id: u64, allow_quit_anyway: bool) -> bool {
        if self.signal_quit || self.phase.live_id() != Some(id) {
            return false;
        }
        self.next_id();
        self.phase = if allow_quit_anyway {
            Phase::Decision { id }
        } else {
            Phase::Idle
        };
        true
    }

    /// The deadline of request `id` ran out at `now` (evaluated only while
    /// `id` is the waiting or saving request, see `expire`): it ends, and
    /// the app stays open. `None`: nothing to tell the editor.
    fn timed_out(&mut self, id: u64, now: Instant) -> Option<CancelReason> {
        let reason = match self.phase {
            Phase::WaitingAck { id: other, .. } if other == id => CancelReason::NotAcknowledged,
            Phase::Saving { id: other, .. } if other == id => CancelReason::SavingStalled,
            _ => return None,
        };
        if self.phase.deadline().is_none_or(|deadline| now < deadline) {
            return None;
        }
        self.next_id();
        self.phase = Phase::Idle;
        Some(reason)
    }

    /// What request `id`'s deadline watcher does at `now`, decided under
    /// the one lock (a progress report cannot slip between reading the
    /// deadline and ending the request): sleep until the deadline of the
    /// moment, end the request because it ran out, or stop because the
    /// request is no longer waiting or saving.
    fn watch(&mut self, id: u64, now: Instant) -> Watch {
        if self.signal_quit {
            return Watch::Done;
        }
        #[cfg(any(windows, test))]
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.id == id)
        {
            return Watch::Done;
        }
        let Some(deadline) = self
            .phase
            .deadline()
            .filter(|_| self.phase.live_id() == Some(id))
        else {
            return Watch::Done;
        };
        if now < deadline {
            return Watch::Until(deadline);
        }
        self.timed_out(id, now).map_or(Watch::Done, Watch::Expired)
    }

    /// The editor could not be asked (the event did not go out): its
    /// request ends, and nothing quits.
    fn abort(&mut self, id: u64) -> bool {
        if self.signal_quit
            || !matches!(self.phase, Phase::WaitingAck { id: other, .. } if other == id)
        {
            return false;
        }
        self.next_id();
        self.phase = Phase::Idle;
        true
    }
}

/// See `QuitState::watch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watch {
    Until(Instant),
    Expired(CancelReason),
    Done,
}

fn lock() -> MutexGuard<'static, QuitState> {
    QUIT.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The quit state (see the module).
static QUIT: Mutex<QuitState> = Mutex::new(QuitState::new());

/// Whether the app is on its way out (`app_quit::is_quitting`; a
/// `Quitting` can never be undone, so this only reads the truth).
pub fn is_quitting() -> bool {
    lock().phase == Phase::Quitting
}

/// The custom Quit menu item (macOS) that replaces AppKit's predefined one.
#[cfg(target_os = "macos")]
const QUIT_MENU_ID: &str = "rawtonic-quit";

/// "Report a Problem…" in the Help menu (macOS); the webview opens the
/// report (src/components/contribute/ContributionHost.tsx).
#[cfg(target_os = "macos")]
const REPORT_MENU_ID: &str = "rawtonic-report-problem";
#[cfg(target_os = "macos")]
const REPORT_EVENT: &str = "report-problem-requested";

/// A close of the main window: returns whether it must be held while the
/// webview saves (the close then becomes a quit request). Once the app
/// quits, it closes.
pub fn intercept_close<R: Runtime>(app: &AppHandle<R>) -> bool {
    if is_quitting() {
        return false;
    }
    request_quit(app);
    true
}

/// Asks the webview to save what is pending and quit (see the module).
pub fn request_quit<R: Runtime>(app: &AppHandle<R>) {
    let Some(id) = lock().begin(Instant::now()) else {
        return;
    };
    ask_editor_to_quit(app, id, true);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn request_quit_from_signal<R: Runtime>(app: &AppHandle<R>) {
    let Some(id) = lock().begin_signal_quit(Instant::now()) else {
        return;
    };
    ask_editor_to_quit(app, id, false);
}

fn ask_editor_to_quit<R: Runtime>(app: &AppHandle<R>, id: u64, run_normal_deadline: bool) {
    // The user ends the app: however it ends from here (its first shader
    // compile may hold the quit, or the system may end it), that is no GPU
    // start crash (G76). A request that ends without quitting gives the
    // guard back its flag (`emit_cancelled`, `cancel_quit`).
    crate::gpu_start_guard::quit_requested(id);
    let asked = app.emit_to(
        "main",
        "app-quit-requested",
        serde_json::json!({ "requestId": id }),
    );
    if let Err(e) = asked {
        log::warn!("Could not ask the editor to save before quitting: {e}");
        // A normal quit stays open if nobody can answer. A process signal
        // still has its own deadline.
        if lock().abort(id) {
            emit_cancelled(app, id, CancelReason::NotAcknowledged);
        }
    } else if run_normal_deadline {
        run_deadline(app, id);
    }
}

/// Watches request `id`'s deadline in the existing sleep loop (see
/// `expire`). It ends only its own request.
fn run_deadline<R: Runtime>(app: &AppHandle<R>, id: u64) {
    let app = app.clone();
    std::thread::spawn(move || expire(&app, id));
}

/// Sleeps request `id`'s deadline and cancels it when it runs out: the app
/// stays open and the editor is told why. It never exits, and never touches
/// another request.
fn expire<R: Runtime>(app: &AppHandle<R>, id: u64) {
    // A new progress report may move the deadline while this thread sleeps:
    // each wake decides again (`watch`); cancellation and newer ids end it.
    loop {
        let watch = lock().watch(id, Instant::now());
        match watch {
            Watch::Until(deadline) => {
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            }
            Watch::Expired(reason) => {
                log::warn!(
                    "The quit request ended without quitting: {}",
                    reason.as_str()
                );
                emit_cancelled(app, id, reason);
                return;
            }
            Watch::Done => return,
        }
    }
}

/// Tells the editor that request `id` ended without a quit; a termination
/// AppKit waits for is cancelled with it.
fn emit_cancelled<R: Runtime>(app: &AppHandle<R>, id: u64, reason: CancelReason) {
    crate::gpu_start_guard::quit_cancelled(id);
    #[cfg(target_os = "macos")]
    system_terminate::cancel(app);
    let told = app.emit_to(
        "main",
        "app-quit-cancelled",
        QuitCancelled {
            request_id: id,
            reason: reason.as_str(),
        },
    );
    if let Err(e) = told {
        log::warn!("Could not tell the editor that the quit was cancelled: {e}");
    }
}

/// The webview took the quit request and is saving (again: a write
/// settled): returns whether the request was the live one.
#[tauri::command]
pub(crate) fn quit_saving(request_id: u64) -> bool {
    lock().saving(request_id, Instant::now())
}

/// Everything is saved (or the user quits anyway): quit now. Returns
/// whether the app quits, or that a Windows session is prepared.
#[derive(serde::Serialize)]
#[serde(untagged)]
pub(crate) enum FinishQuitResponse {
    Quit(bool),
    #[cfg(windows)]
    Prepared(&'static str),
}

#[tauri::command]
pub(crate) fn finish_quit(
    app_handle: AppHandle,
    request_id: u64,
    force: bool,
) -> FinishQuitResponse {
    let mut state = lock();
    #[cfg(windows)]
    if state
        .session
        .as_ref()
        .is_some_and(|session| session.id == request_id)
    {
        return if state.prepare_session(request_id, force) {
            FinishQuitResponse::Prepared("sessionPrepared")
        } else {
            FinishQuitResponse::Quit(false)
        };
    }
    if !state.finish(request_id, force) {
        return FinishQuitResponse::Quit(false);
    }
    drop(state);
    exit(&app_handle);
    FinishQuitResponse::Quit(true)
}

/// The editor does not quit (a save failed): the app stays open, and with
/// `allow_quit_anyway` only this request's "Quit Anyway" may end it. A
/// termination AppKit waits for is cancelled either way. Returns whether
/// the request was the live one.
#[tauri::command]
pub(crate) fn cancel_quit(app_handle: AppHandle, request_id: u64, allow_quit_anyway: bool) -> bool {
    let mut state = lock();
    // A request to show a confirmation arrives only after the webview finished
    // draining its writes. A process signal must proceed without the dialog.
    if allow_quit_anyway && state.finish_signal_quit_after_drain(request_id) {
        drop(state);
        exit(&app_handle);
        return false;
    }
    let accepted = state.cancel(request_id, allow_quit_anyway);
    drop(state);
    if accepted {
        // The app stays open (also while "Quit Anyway" waits, whose quit
        // is a clean exit): a driver crash counts again.
        crate::gpu_start_guard::quit_cancelled(request_id);
        #[cfg(target_os = "macos")]
        system_terminate::cancel(&app_handle);
        #[cfg(not(target_os = "macos"))]
        let _ = &app_handle;
    }
    accepted
}

/// Ends the app now; its phase is `Quitting` already.
fn exit<R: Runtime>(app: &AppHandle<R>) {
    // AppKit waits for its termination: let it go on (system_terminate).
    #[cfg(target_os = "macos")]
    if system_terminate::WAITING.load(Ordering::SeqCst) {
        system_terminate::finish(app);
        return;
    }
    // ExitRequested with a code: lib.rs ends the process at once.
    app.exit(0);
}

/// Whether an exit request asks for a restart (`relaunch()` in the webview,
/// Tauri's `request_restart`).
pub fn is_restart(code: Option<i32>) -> bool {
    code == Some(tauri::RESTART_EXIT_CODE)
}

/// Starts the new instance of a restart. Tauri would start it after
/// `RunEvent::Exit`, which the app never reaches: lib.rs ends the process in
/// `ExitRequested`. The single-instance name is released first, else the new
/// process would find this one, hand its arguments over and quit.
pub fn start_new_instance<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    tauri_plugin_single_instance::destroy(app);
    let env = app.env();
    let started = tauri::process::current_binary(&env).and_then(|binary| {
        let mut command = std::process::Command::new(binary);
        command
            .args(env.args_os.iter().skip(1))
            .env(crate::restart_reopen::RESTARTED_ENV, "1")
            .env(
                crate::restart_reopen::RESTART_PARENT_ENV,
                std::process::id().to_string(),
            );
        // An AppImage runs in its own mount (`$APPDIR/usr`); started from
        // there, the new copy would take that folder as the one it was
        // launched in (`OWD`), and relative arguments resolved inside the
        // old mount. Elsewhere this is the working directory, as before.
        if let Some(dir) = restart_dir(|name| std::env::var_os(name), std::env::current_dir().ok())
        {
            command.current_dir(dir);
        }
        command.spawn()
    });
    if let Err(e) = started {
        log::error!("Could not restart the app: {e}");
    }
}

/// The folder a restart starts the new instance in: the one this instance
/// was launched in, while it still exists.
fn restart_dir(
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
    cwd: Option<std::path::PathBuf>,
) -> Option<std::path::PathBuf> {
    crate::launch_request::invocation_dir(var, cwd).filter(|dir| dir.is_dir())
}

#[cfg(target_os = "macos")]
pub use system_terminate::hold_system_terminate;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_waits_for_save_and_for_windows_confirmation() {
        let mut state = QuitState::new();
        assert!(matches!(
            state.begin_session(t(0)),
            SessionQuery::Wait { id: 1, ask: true }
        ));
        assert!(matches!(
            state.begin_session(t(0)),
            SessionQuery::Answer(false)
        ));
        assert_eq!(state.session_status(1), SessionStatus::Waiting);
        assert!(state.saving(1, t(1)));
        assert!(!state.prepare_session(2, false));
        assert!(!state.prepare_session(1, true));
        assert!(state.prepare_session(1, false));
        assert_eq!(state.session_status(1), SessionStatus::Saved);
        assert_ne!(state.phase, Phase::Quitting);
        assert!(state.commit_session());
        assert_eq!(state.phase, Phase::Quitting);
    }

    #[test]
    fn session_times_out_early_only_if_the_editor_has_not_acknowledged() {
        let mut state = QuitState::new();
        let started = t(0);
        assert!(matches!(
            state.begin_session(started),
            SessionQuery::Wait { id: 1, ask: true }
        ));
        let before_ack_limit = started + SESSION_ACK_TIMEOUT - Duration::from_millis(1);
        let ack_limit = started + SESSION_ACK_TIMEOUT;
        assert_eq!(
            state.poll_session(1, started, before_ack_limit),
            SessionStatus::Waiting
        );
        assert_eq!(
            state.poll_session(1, started, ack_limit),
            SessionStatus::TimedOut(CancelReason::NotAcknowledged)
        );
        assert!(state.saving(1, before_ack_limit));
        assert_eq!(
            state.poll_session(1, started, ack_limit),
            SessionStatus::Waiting
        );
        assert_eq!(
            state.poll_session(1, started, started + SESSION_SAVE_TIMEOUT),
            SessionStatus::TimedOut(CancelReason::SavingStalled)
        );
    }

    #[test]
    fn cancelled_session_allows_a_fresh_close_and_rejects_late_replies() {
        let mut state = requested(true);
        assert!(matches!(
            state.begin_session(t(1)),
            SessionQuery::Wait { id: 1, ask: false }
        ));
        assert_eq!(state.watch(1, t(60)), Watch::Done);
        assert_eq!(state.release_session(Some(2)), None);
        assert!(state.prepare_session(1, false));
        assert_eq!(state.release_session(None), Some(1));
        assert_eq!(state.begin(t(2)), Some(3));
        assert!(!state.prepare_session(1, false));
        assert!(!state.finish(1, false));
        assert!(state.finish(3, false));
    }

    #[test]
    fn session_veto_preserves_the_failed_save_decision() {
        let mut state = QuitState::new();
        assert!(matches!(
            state.begin_session(t(0)),
            SessionQuery::Wait { id: 1, .. }
        ));
        assert!(state.cancel(1, true));
        assert_eq!(state.session_status(1), SessionStatus::Veto);
        assert_eq!(state.release_session(Some(1)), None);
        assert_eq!(state.phase, Phase::Decision { id: 1 });
        assert_eq!(state.begin(t(1)), Some(3));
    }

    /// One fixed start for every `t(…)` of a test: nothing else yaws.
    fn t(seconds: u64) -> Instant {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *START.get_or_init(Instant::now) + Duration::from_secs(seconds)
    }

    /// A request made at `t(0)`; `saving`: the editor answered it.
    fn requested(saving: bool) -> QuitState {
        let mut state = QuitState::new();
        assert_eq!(state.begin(t(0)), Some(1));
        if saving {
            assert!(state.saving(1, t(0)));
        }
        state
    }

    /// A request whose save failed and who waits for "Quit Anyway".
    fn decided() -> QuitState {
        let mut state = requested(true);
        assert!(state.cancel(1, true));
        state
    }

    #[test]
    fn a_signal_keeps_an_in_progress_drain_and_skips_confirmation() {
        let mut state = requested(true);
        assert_eq!(state.begin_signal_quit(t(1)), None);
        assert_eq!(state.watch(1, t(40)), Watch::Done);
        assert!(!state.cancel(1, false));
        assert!(!state.cancel(1, true));
        assert!(!state.finish_signal_quit_after_drain(2));
        assert!(state.finish_signal_quit_after_drain(1));
        assert_eq!(state.phase, Phase::Quitting);
    }

    #[test]
    fn a_signal_replaces_a_pending_confirmation_and_can_finish_normally() {
        let mut state = decided();
        let id = state.begin_signal_quit(t(1)).unwrap();
        assert_ne!(id, 1);
        assert!(!state.finish(1, true));
        assert!(state.saving(id, t(1)));
        assert!(state.finish(id, false));
    }

    #[test]
    fn a_new_request_is_not_started_while_one_is_asked_or_saving_or_quitting() {
        let mut state = requested(false);
        assert_eq!(state.begin(t(1)), None);
        assert_eq!(state.phase, Phase::WaitingAck { id: 1, at: t(0) });
        let mut state = requested(true);
        assert_eq!(state.begin(t(1)), None);
        assert_eq!(state.phase, Phase::Saving { id: 1, last: t(0) });
        assert!(state.finish(1, false));
        assert_eq!(state.begin(t(1)), None);
        assert_eq!(state.phase, Phase::Quitting);
    }

    /// The rejected implementation kept the decision and ignored every
    /// newer request; here the new request replaces it: asked, and the old
    /// request's forced finish does not quit.
    #[test]
    fn a_new_request_replaces_a_quit_anyway_decision() {
        let mut state = decided();
        let new = state.begin(t(5));
        assert!(new.is_some(), "a newer request is asked");
        let new = new.unwrap();
        assert_ne!(new, 1, "the new request has its own id");
        assert_eq!(state.phase, Phase::WaitingAck { id: new, at: t(5) });
        // The replaced authorization: no forced quit, and the new request's
        // answers do not start it either.
        assert!(!state.finish(1, true));
        assert!(!state.finish(1, false));
        assert!(!state.cancel(1, false));
        assert!(!state.finish(new, true), "force needs a decision");
        assert_ne!(state.phase, Phase::Quitting);
        assert_eq!(state.phase, Phase::WaitingAck { id: new, at: t(5) });
    }

    /// The rejected implementation's `finish(id, false)` also accepted a
    /// decision (`!force` was always true); here only a forced finish ends
    /// it, and a request without a decision is never forced.
    #[test]
    fn a_normal_finish_never_accepts_a_decision_and_only_a_decision_is_forced() {
        let mut state = decided();
        assert!(!state.finish(1, false), "a normal finish is not a decision");
        assert_eq!(state.phase, Phase::Decision { id: 1 });
        // The user's answer to the prompt: the forced finish quits, once.
        assert!(state.finish(1, true));
        assert_eq!(state.phase, Phase::Quitting);
        assert!(!state.finish(1, true));
        let mut state = requested(true);
        assert!(!state.finish(1, true), "no decision: no forced quit");
        assert_eq!(state.phase, Phase::Saving { id: 1, last: t(0) });
        assert!(state.finish(1, false), "the request that saves quits");
        assert_eq!(state.phase, Phase::Quitting);
        assert!(!state.cancel(1, false), "decided once");
        assert!(!state.finish(1, true), "force has no decision to accept");
    }

    #[test]
    fn only_the_matching_waiting_or_saving_request_is_accepted() {
        let mut state = requested(false);
        assert!(!state.saving(2, t(1)));
        assert!(!state.finish(2, false));
        assert!(!state.cancel(2, false));
        assert_eq!(state.phase, Phase::WaitingAck { id: 1, at: t(0) });
        assert!(state.saving(1, t(1)));
        assert_eq!(state.phase, Phase::Saving { id: 1, last: t(1) });
        assert!(state.finish(1, false));
        // Done: late answers of anyone change nothing.
        assert!(!state.saving(1, t(2)));
        assert!(!state.finish(1, false));
        assert!(!state.finish(1, true));
        assert!(!state.cancel(1, true));
        assert_eq!(state.phase, Phase::Quitting);
    }

    #[test]
    fn a_cancel_of_a_live_request_ends_it_or_arms_its_decision() {
        let mut state = requested(true);
        assert!(!state.cancel(9, true));
        // A save failed: the prompt waits for the user, so does this request
        // (it takes an id of its own: the decision belongs to this one).
        assert!(state.cancel(1, true));
        assert_eq!(state.phase, Phase::Decision { id: 1 });
        assert!(state.cancel(1, true), "asked again while the prompt shows");
        assert_eq!(state.phase, Phase::Decision { id: 1 });
        assert!(!state.finish(1, false));
        // Refused (user keeps the app open): the request ends and quits
        // nothing (AppKit's termination too, see `cancel_quit`).
        assert!(state.cancel(1, false));
        assert_eq!(state.phase, Phase::Idle);
        assert!(!state.finish(1, true));
        assert!(!state.saving(1, t(1)));
        assert!(!state.cancel(1, false), "ended once");
        // A decision ends the same way, true or false.
        let mut state = decided();
        assert!(state.cancel(1, false));
        assert_eq!(state.phase, Phase::Idle);
        assert!(state.begin(t(9)).is_some());
        let mut state = decided();
        assert!(state.cancel(1, true));
        assert_eq!(state.phase, Phase::Decision { id: 1 });
    }

    #[test]
    fn the_acknowledgement_deadline_ends_a_waiting_request_without_quitting() {
        let mut state = requested(false);
        assert_eq!(state.timed_out(7, t(ACK_TIMEOUT.as_secs() + 1)), None);
        assert_eq!(state.timed_out(1, t(ACK_TIMEOUT.as_secs() - 1)), None);
        assert_eq!(
            state.timed_out(1, t(ACK_TIMEOUT.as_secs())),
            Some(CancelReason::NotAcknowledged)
        );
        assert_eq!(state.phase, Phase::Idle);
        // Late answers change nothing.
        assert!(!state.saving(1, t(4)));
        assert!(!state.finish(1, false));
        assert!(!state.cancel(1, true));
        assert_eq!(state.phase, Phase::Idle);
    }

    #[test]
    fn each_settled_photo_write_extends_the_save_deadline() {
        let mut state = requested(true);
        assert_eq!(state.timed_out(1, t(29)), None);
        assert!(state.saving(1, t(29)));
        assert_eq!(state.timed_out(1, t(40)), None);
        assert_eq!(
            state.timed_out(1, t(29 + SAVE_TIMEOUT.as_secs())),
            Some(CancelReason::SavingStalled)
        );
        assert_eq!(state.phase, Phase::Idle);
    }

    /// Progress that renews the deadline just as it is due keeps the
    /// watcher on the request (the deadline was read and acted on under
    /// one lock): it sleeps on and still ends a later stall.
    #[test]
    fn the_watcher_follows_a_renewed_deadline_and_ends_a_later_stall() {
        let mut state = requested(true);
        assert_eq!(
            state.watch(1, t(1)),
            Watch::Until(t(SAVE_TIMEOUT.as_secs()))
        );
        assert!(state.saving(1, t(SAVE_TIMEOUT.as_secs())));
        let renewed = t(2 * SAVE_TIMEOUT.as_secs());
        assert_eq!(
            state.watch(1, t(SAVE_TIMEOUT.as_secs())),
            Watch::Until(renewed)
        );
        assert_eq!(
            state.watch(1, renewed),
            Watch::Expired(CancelReason::SavingStalled)
        );
        assert_eq!(state.phase, Phase::Idle);
        assert_eq!(state.watch(1, renewed), Watch::Done);
        let mut state = decided();
        assert_eq!(state.watch(1, t(10_000)), Watch::Done);
    }

    #[test]
    fn a_decision_has_no_deadline() {
        let mut state = decided();
        assert_eq!(state.timed_out(1, t(10_000)), None);
        assert_eq!(state.phase, Phase::Decision { id: 1 });
    }

    #[test]
    fn a_stale_deadline_cannot_end_a_newer_request() {
        let mut state = requested(true);
        assert!(state.timed_out(1, t(SAVE_TIMEOUT.as_secs())).is_some());
        let next = state.begin(t(31)).unwrap();
        assert!(state.saving(next, t(31)));
        // Request 1's deadline and answers arriving late.
        assert_eq!(state.timed_out(1, t(31 + SAVE_TIMEOUT.as_secs())), None);
        assert!(!state.saving(1, t(32)));
        assert!(!state.finish(1, false));
        assert!(!state.finish(1, true));
        assert!(!state.cancel(1, true));
        assert_eq!(
            state.phase,
            Phase::Saving {
                id: next,
                last: t(31)
            }
        );
        // Its own deadline still applies.
        assert_eq!(
            state.timed_out(next, t(31 + SAVE_TIMEOUT.as_secs())),
            Some(CancelReason::SavingStalled)
        );
    }

    #[test]
    fn ids_never_repeat_so_an_old_answer_cannot_match_a_new_request() {
        let mut state = requested(true);
        assert!(state.cancel(1, false));
        let next = state.begin(t(2)).unwrap();
        assert!(state.saving(next, t(3)));
        assert!(state.finish(next, false));
        assert_eq!(state.generation, 4);
        assert_eq!(state.phase, Phase::Quitting);
    }

    #[test]
    fn a_request_a_failed_emit_could_not_ask_ends_without_quitting() {
        let mut state = requested(false);
        assert!(!state.abort(2));
        assert!(state.abort(1));
        assert_eq!(state.phase, Phase::Idle);
        assert!(!state.abort(1));
        // Not once the editor answered it.
        let mut state = requested(true);
        assert!(!state.abort(1));
        assert_eq!(state.phase, Phase::Saving { id: 1, last: t(0) });
    }

    #[test]
    fn only_tauris_restart_code_restarts() {
        assert!(is_restart(Some(tauri::RESTART_EXIT_CODE)));
        assert!(!is_restart(Some(0)));
        assert!(!is_restart(Some(1)));
        assert!(!is_restart(None));
    }

    /// UPD3: an AppImage restarted from its mount resolved `photo.NEF`
    /// against the old mount (`/tmp/.mount_…/usr/photo.NEF`).
    #[test]
    fn an_appimage_restarts_in_the_folder_it_was_launched_in() {
        let launched = tempfile::tempdir().unwrap();
        let mount = tempfile::tempdir().unwrap();
        let env = |owd: std::path::PathBuf| {
            move |name: &str| match name {
                "APPIMAGE" => Some("/apps/Rawtonic.AppImage".into()),
                "OWD" => Some(owd.clone().into_os_string()),
                _ => None,
            }
        };
        let cwd = Some(mount.path().to_path_buf());
        assert_eq!(
            restart_dir(env(launched.path().to_path_buf()), cwd.clone()),
            Some(launched.path().to_path_buf())
        );
        // A launch folder removed since: none (the working directory, as before).
        assert_eq!(
            restart_dir(env(launched.path().join("gone")), cwd.clone()),
            None
        );
        // Not an AppImage: the working directory.
        assert_eq!(restart_dir(|_| None, cwd.clone()), cwd);
    }
}

/// macOS: the delegate method AppKit asks before it terminates the app on
/// its own (Dock Quit, log out, restart, shut down).
#[cfg(target_os = "macos")]
mod system_terminate {
    use super::{is_quitting, request_quit};
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::{class, msg_send, sel};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use tauri::{AppHandle, Runtime};

    /// AppKit was told to terminate but the process still runs: end it.
    const FINISH_TIMEOUT: Duration = Duration::from_secs(2);

    // NSApplicationTerminateReply
    const TERMINATE_NOW: usize = 1;
    const TERMINATE_LATER: usize = 2;

    /// Starts the quit request (`request_quit` with the app's handle).
    static REQUEST: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
    /// AppKit waits for `replyToApplicationShouldTerminate:`.
    pub(super) static WAITING: AtomicBool = AtomicBool::new(false);
    /// `should_terminate` runs: a quit decided meanwhile is its answer.
    static DECIDING: AtomicBool = AtomicBool::new(false);

    extern "C-unwind" fn should_terminate(
        _this: &AnyObject,
        _cmd: Sel,
        _sender: *mut AnyObject,
    ) -> usize {
        let Some(request) = REQUEST.get() else {
            return TERMINATE_NOW;
        };
        if is_quitting() {
            return TERMINATE_NOW;
        }
        WAITING.store(true, Ordering::SeqCst);
        log::info!("macOS asked to quit; saving pending edits first.");
        // Answers AppKit when done (`finish`) or cancels (`cancel`).
        DECIDING.store(true, Ordering::SeqCst);
        request();
        DECIDING.store(false, Ordering::SeqCst);
        // The editor could not be asked: quit at once.
        if is_quitting() {
            WAITING.store(false, Ordering::SeqCst);
            return TERMINATE_NOW;
        }
        TERMINATE_LATER
    }

    /// Adds `applicationShouldTerminate:` to the app delegate's class
    /// (tao's, which does not implement it); leaves a delegate alone that
    /// already decides. Once, on the main thread, after launch (setup).
    pub fn hold_system_terminate<R: Runtime>(app: &AppHandle<R>) {
        let handle = app.clone();
        if REQUEST
            .set(Box::new(move || request_quit(&handle)))
            .is_err()
        {
            return;
        }
        unsafe {
            let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let delegate: *mut AnyObject = msg_send![ns_app, delegate];
            let Some(delegate) = delegate.as_ref() else {
                log::warn!("No app delegate: macOS quits (Dock, log out) do not wait for saves.");
                return;
            };
            if let Err(e) = add_should_terminate(delegate.class()) {
                log::warn!("{e}; macOS quits (Dock, log out) do not wait for saves.");
            }
        }
    }

    /// Adds `should_terminate` as `applicationShouldTerminate:` to `class`,
    /// unless it (or a superclass) has one.
    ///
    /// # Safety
    /// `class` is an app delegate class (or a test's own class).
    unsafe fn add_should_terminate(class: &AnyClass) -> Result<(), &'static str> {
        let selector = sel!(applicationShouldTerminate:);
        if class.instance_method(selector).is_some() {
            return Err("The app delegate already answers applicationShouldTerminate:");
        }
        let method: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize =
            should_terminate;
        // SAFETY: an IMP is called with the signature the type encoding
        // gives: NSApplicationTerminateReply (NSUInteger) for (id, SEL, id).
        let added = unsafe {
            let imp = std::mem::transmute::<
                extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize,
                Imp,
            >(method);
            objc2::ffi::class_addMethod(
                class as *const AnyClass as *mut AnyClass,
                selector,
                imp,
                c"Q@:@".as_ptr(),
            )
        };
        if added.as_bool() {
            Ok(())
        } else {
            Err("Could not add applicationShouldTerminate:")
        }
    }

    /// The editor is done: AppKit's waiting termination goes on. AppKit
    /// replies to the quit Apple event and ends the app through tao's
    /// `applicationWillTerminate:` (`RunEvent::Exit` in lib.rs); the process
    /// ends here should that not happen.
    pub(super) fn finish<R: Runtime>(app: &AppHandle<R>) {
        if DECIDING.load(Ordering::SeqCst) {
            return;
        }
        let end = || {
            crate::contribute::clean_exit();
            crate::window_state::flush();
            crate::startup::flush_logs();
            unsafe { libc::_exit(0) };
        };
        std::thread::spawn(move || {
            std::thread::sleep(FINISH_TIMEOUT);
            log::warn!("AppKit did not end the app after the quit; ending it.");
            end();
        });
        let reply = || unsafe {
            let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let () = msg_send![ns_app, replyToApplicationShouldTerminate: Bool::YES];
        };
        if let Err(e) = app.run_on_main_thread(reply) {
            log::warn!("Could not let macOS finish the quit: {e}");
            end();
        }
    }

    /// The quit was cancelled: AppKit's waiting termination is too.
    pub(super) fn cancel<R: Runtime>(app: &AppHandle<R>) {
        if !WAITING.swap(false, Ordering::SeqCst) {
            return;
        }
        let reply = || unsafe {
            let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let () = msg_send![ns_app, replyToApplicationShouldTerminate: Bool::NO];
        };
        if let Err(e) = app.run_on_main_thread(reply) {
            log::warn!("Could not cancel the macOS quit: {e}");
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use objc2::runtime::ClassBuilder;

        /// The added method answers through the Objective-C runtime with the
        /// reply AppKit reads; without a request (no app) it is "now". A
        /// class that already answers is left alone.
        #[test]
        fn adds_should_terminate_to_a_delegate_class_once() {
            let class = ClassBuilder::new(c"RawtonicQuitTestDelegate", class!(NSObject))
                .unwrap()
                .register();
            unsafe {
                add_should_terminate(class).unwrap();
                assert!(add_should_terminate(class).is_err());
                let delegate: *mut AnyObject = msg_send![class, new];
                let responds: Bool =
                    msg_send![delegate, respondsToSelector: sel!(applicationShouldTerminate:)];
                assert!(responds.as_bool());
                let reply: usize = msg_send![delegate, applicationShouldTerminate: std::ptr::null_mut::<AnyObject>()];
                assert_eq!(reply, TERMINATE_NOW);
                assert!(!WAITING.load(Ordering::SeqCst));
                let () = msg_send![delegate, release];
            }
        }
    }
}

/// macOS: the default menu with a Quit that asks the editor to save first
/// (AppKit's predefined Quit terminates without a request to hold).
#[cfg(target_os = "macos")]
pub fn menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<tauri::menu::Menu<R>> {
    use tauri::menu::{Menu, MenuItem, MenuItemKind};
    let menu = Menu::default(app)?;
    if let Some(MenuItemKind::Submenu(app_menu)) = menu.items()?.first() {
        let items = app_menu.items()?;
        if let Some(index) = items.iter().rposition(|item| {
            matches!(item, MenuItemKind::Predefined(quit)
                if quit.text().is_ok_and(|text| text.starts_with("Quit")))
        }) {
            app_menu.remove_at(index)?;
            let quit = quit_item(app, &format!("Quit {}", app.package_info().name))?;
            app_menu.insert(&quit, index)?;
        }
    }
    if let Some(MenuItemKind::Submenu(help)) = menu.get(tauri::menu::HELP_SUBMENU_ID) {
        let report =
            MenuItem::with_id(app, REPORT_MENU_ID, "Report a Problem…", true, None::<&str>)?;
        help.append(&report)?;
    }
    Ok(menu)
}

/// The Quit item that asks the editor to save first (also in `app_menu`).
#[cfg(target_os = "macos")]
pub fn quit_item<R: Runtime>(
    app: &AppHandle<R>,
    label: &str,
) -> tauri::Result<tauri::menu::MenuItem<R>> {
    tauri::menu::MenuItem::with_id(app, QUIT_MENU_ID, label, true, Some("CmdOrCtrl+Q"))
}

#[cfg(target_os = "macos")]
pub fn on_menu_event<R: Runtime>(app: &AppHandle<R>, event: tauri::menu::MenuEvent) {
    if event.id() == QUIT_MENU_ID {
        request_quit(app);
    } else if event.id() == REPORT_MENU_ID {
        let _ = app.emit_to("main", REPORT_EVENT, ());
    }
}
