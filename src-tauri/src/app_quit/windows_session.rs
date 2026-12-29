//! The visible main window answers Windows before tao's hidden event target
//! can exit on a confirmed session end. Ask the ordinary quit code to flush
//! edits in WM_QUERYENDSESSION and wait at most four seconds, or half a second
//! without an acknowledgement. This stays below Windows' documented
//! five-second threshold before offering forced termination:
//! https://learn.microsoft.com/windows/win32/shutdown/wm-queryendsession
//!
//! Keep dispatching the UI thread's messages so WebView2's IPC can complete.
//! Return TRUE after the save, or FALSE on a failure or timeout. For our
//! visible window the reply is sufficient. ShutdownBlockReasonCreate
//! labels an operation that blocks shutdown and does not extend the budget:
//! https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-shutdownblockreasoncreate
//! A slow drive can keep saving after the veto. Windows can still force a
//! session end, which the app cannot prevent.
//!
//! A successful query is only preparation. WM_ENDSESSION(FALSE) releases
//! the editor's hold. WM_ENDSESSION(TRUE) can end the app immediately:
//! https://learn.microsoft.com/windows/win32/shutdown/wm-endsession

use super::{
    CancelReason, SessionQuery, SessionStatus, ask_editor_to_quit, emit_cancelled, exit, lock,
};
use std::time::Instant;
use tauri::{AppHandle, Manager, WebviewWindow};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, PostQuitMessage, QS_ALLINPUT, TranslateMessage, WM_ENDSESSION, WM_NCDESTROY,
    WM_QUERYENDSESSION, WM_QUIT,
};

const SUBCLASS_ID: usize = 0x5257_5153;

pub(crate) fn set_shutdown_order() {
    use windows::Win32::System::Threading::{
        GetProcessShutdownParameters, SetProcessShutdownParameters,
    };

    let mut level = 0;
    let mut flags = 0;
    // SAFETY: both output pointers refer to live stack variables.
    let before = unsafe { GetProcessShutdownParameters(&mut level, &mut flags) };
    if before.is_ok() {
        log::info!("Windows shutdown level before override: {level:#x}");
    }
    // Windows shuts down higher levels first. 0x300 is the lowest level
    // in the early application range; the default is 0x280.
    // https://learn.microsoft.com/windows/win32/api/processthreadsapi/nf-processthreadsapi-setprocessshutdownparameters
    // SAFETY: this changes only the calling process's shutdown parameters.
    if let Err(error) = unsafe { SetProcessShutdownParameters(0x300, flags) } {
        log::warn!("Could not set Windows shutdown order: {error}");
    }
    // SAFETY: both output pointers refer to live stack variables.
    if unsafe { GetProcessShutdownParameters(&mut level, &mut flags) }.is_ok() {
        log::info!("Windows shutdown level after override: {level:#x}");
    }
}

pub(crate) fn install(window: &WebviewWindow) {
    let hwnd = match window.hwnd() {
        Ok(hwnd) => HWND(hwnd.0 as isize),
        Err(error) => {
            log::warn!("Could not get the main window for Windows session end: {error}");
            return;
        }
    };
    let app = Box::into_raw(Box::new(window.app_handle().clone()));
    // SAFETY: setup runs on the thread that owns this window. The subclass
    // owns the boxed handle until WM_NCDESTROY (or installation fails).
    if !unsafe { SetWindowSubclass(hwnd, Some(window_proc), SUBCLASS_ID, app as usize) }.as_bool() {
        // SAFETY: installation failed, so no callback can own the box.
        drop(unsafe { Box::from_raw(app) });
        log::warn!("Could not install the Windows session end handler");
    }
}

fn release(app: &AppHandle, id: Option<u64>, reason: CancelReason) {
    let id = lock().release_session(id);
    if let Some(id) = id {
        emit_cancelled(app, id, reason);
    }
}

fn query(app: &AppHandle) -> bool {
    let started = Instant::now();
    let request = lock().begin_session(started);
    let (id, ask) = match request {
        SessionQuery::Wait { id, ask } => (id, ask),
        SessionQuery::Answer(answer) => return answer,
    };
    if ask {
        ask_editor_to_quit(app, id, false);
    }
    loop {
        let status = lock().poll_session(id, started, Instant::now());
        match status {
            SessionStatus::Saved => return true,
            SessionStatus::Veto => break,
            SessionStatus::Waiting => {}
            SessionStatus::TimedOut(reason) => {
                release(app, Some(id), reason);
                return false;
            }
        }
        let mut message = MSG::default();
        // SAFETY: this is the owner thread of the main window. No quit-state
        // lock or subclass reference is held while dispatching messages.
        unsafe {
            if PeekMessageW(&mut message, HWND(0), 0, 0, PM_REMOVE).as_bool() {
                if message.message == WM_QUIT {
                    PostQuitMessage(message.wParam.0 as i32);
                    break;
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            } else {
                // An IPC handler can change the quit state on another
                // thread even when the UI queue stays empty.
                MsgWaitForMultipleObjectsEx(None, 25, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }
    release(app, Some(id), CancelReason::SessionContinues);
    false
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    app: usize,
) -> LRESULT {
    match message {
        WM_QUERYENDSESSION | WM_ENDSESSION => {
            // SAFETY: the handle lives until WM_NCDESTROY. Clone it before
            // dispatching messages that could destroy the window.
            let app = unsafe { &*(app as *const AppHandle) }.clone();
            if message == WM_QUERYENDSESSION {
                return LRESULT(isize::from(query(&app)));
            }
            if wparam.0 == 0 {
                release(&app, None, CancelReason::SessionContinues);
            } else {
                let committed = lock().commit_session();
                if committed {
                    exit(&app);
                }
            }
        }
        WM_NCDESTROY => {
            // SAFETY: remove the subclass before freeing its owned handle.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(window_proc), SUBCLASS_ID);
                drop(Box::from_raw(app as *mut AppHandle));
            }
        }
        _ => {}
    }
    // SAFETY: forward this message to the next subclass.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}
