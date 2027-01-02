//! Start-up services: logging, window placement, the frontend-ready handshake
//! and the GPU crash check. Moved out of `lib.rs`.
use crate::app_state::WindowState;
use crate::launch_request::LaunchPayload;
use crate::state::lock::lock_recover;
use crate::state::startup::StartupState;
use std::fs;
use std::io::Write;
use std::panic;
use std::sync::{OnceLock, mpsc};
use tauri::Manager;

/// Windows/Linux floor requested for a usable two-panel Develop workspace.
/// This deliberately cannot fit a 960px half-screen tile at 100% DPI.
#[cfg(any(not(target_os = "macos"), test))]
pub(crate) const MIN_WINDOW_SIZE: (f64, f64) = (1000.0, 600.0);

enum LogMessage {
    Line(String),
    Flush(mpsc::SyncSender<()>),
}

static LOG_WRITER: OnceLock<mpsc::Sender<LogMessage>> = OnceLock::new();

/// Log lines are written to the log file on a thread of their
/// own. A write can block: on the Linux PC's btrfs one waited ~0.9 s for
/// metadata space right after preview proxies were written, and fern writes
/// every output under a lock all logging threads share, so the preview
/// command, the preview worker and the main thread (which presents the
/// webview) stood still with it — the first slider drag after opening a
/// photo showed no frame for ~0.9 s (notes: parity-gaps/G55-performance.md).
fn start_log_writer(file: Option<fs::File>) -> mpsc::Sender<LogMessage> {
    let (sender, receiver) = mpsc::channel::<LogMessage>();
    let _ = LOG_WRITER.set(sender.clone());
    let spawned = std::thread::Builder::new()
        .name("log-writer".into())
        .spawn(move || {
            let mut file = file.map(std::io::BufWriter::new);
            while let Ok(message) = receiver.recv() {
                // Flush each line even while the queue stays busy.
                let mut next = Some(message);
                while let Some(message) = next {
                    match message {
                        LogMessage::Line(line) => {
                            if let Some(file) = file.as_mut() {
                                let _ = file.write_all(line.as_bytes());
                                let _ = file.flush();
                            } else {
                                let _ = std::io::stderr().write_all(line.as_bytes());
                            }
                        }
                        LogMessage::Flush(done) => {
                            if let Some(file) = file.as_mut() {
                                let _ = file.flush();
                            }
                            let _ = done.send(());
                        }
                    }
                    next = receiver.try_recv().ok();
                }
                if let Some(file) = file.as_mut() {
                    let _ = file.flush();
                }
            }
        });
    if let Err(e) = spawned {
        eprintln!("Failed to start the log writer: {}", e);
    }
    sender
}

/// Waits (at most 2 s) until the lines logged so far are written: before the
/// process ends.
pub(crate) fn flush_logs() {
    if let Some(sender) = LOG_WRITER.get() {
        let (done, written) = mpsc::sync_channel(1);
        if sender.send(LogMessage::Flush(done)).is_ok() {
            let _ = written.recv_timeout(std::time::Duration::from_secs(2));
        }
    }
}

/// The panic hook until the logger's (`setup_logging`) replaces it: a panic
/// before the log exists goes to stderr and, once the crash records are
/// armed, leaves a note for the next start's crash report.
pub(crate) fn install_early_panic_hook() {
    let default = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if rawtonic_rawdecode::gpu_poll::handles_panic(info) {
            return;
        }
        rawtonic_contribute::crash::note_panic(info);
        default(info);
    }));
}

/// Preserve four completed sessions. Each archive is published atomically;
/// failure leaves the active log untouched and disables file logging this run.
fn rotate_logs(path: &std::path::Path) -> anyhow::Result<()> {
    for index in (1..=4).rev() {
        let source = if index == 1 {
            path.to_path_buf()
        } else {
            path.with_file_name(format!("app.{}.log", index - 1))
        };
        let bytes = match fs::read(&source) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        rawtonic_fs::atomic_write(&path.with_file_name(format!("app.{index}.log")), bytes)?;
    }
    rawtonic_fs::atomic_write(path, b"")
}

#[cfg(test)]
mod log_rotation_tests {
    use super::*;

    #[test]
    fn lenovo_restore_clamps_normal_height_to_work_area() {
        let normal = MonitorBounds {
            x: 10,
            y: 10,
            width: 2540,
            height: 1560,
        };
        let area = MonitorBounds {
            x: 0,
            y: 0,
            width: 2560,
            height: 1504,
        };
        assert_eq!(
            fit_into_work_area(normal, (0.0, 0.0), (0, 0), &[(area, 2.0)]),
            WorkAreaFit::Place(MonitorBounds {
                x: 10,
                y: 0,
                width: 2540,
                height: 1504
            })
        );
    }

    #[test]
    fn line_reaches_disk_without_shutdown_or_explicit_flush() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("live.log");
        rawtonic_fs::atomic_write(&path, b"").unwrap();
        let file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        let sender = start_log_writer(Some(file));
        sender.send(LogMessage::Line("live line\n".into())).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while fs::read_to_string(&path).unwrap() != "live line\n" {
            assert!(
                std::time::Instant::now() < deadline,
                "log did not flush within one second"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn keeps_four_previous_sessions_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        for run in 0..7 {
            rawtonic_fs::atomic_write(&path, format!("session {run}")).unwrap();
            rotate_logs(&path).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), "");
        }
        for index in 1..=4 {
            assert_eq!(
                fs::read_to_string(dir.path().join(format!("app.{index}.log"))).unwrap(),
                format!("session {}", 7 - index)
            );
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 5);
    }
}

/// Logs to `file_name` in the app's log folder (four previous sessions retained).
pub(crate) fn setup_logging(app_handle: &tauri::AppHandle, file_name: &str) {
    let log_dir = match app_handle.path().app_log_dir() {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("Failed to get app log directory: {}", e);
            return;
        }
    };

    if let Err(e) = fs::create_dir_all(&log_dir) {
        eprintln!("Failed to create log directory at {:?}: {}", log_dir, e);
    }

    let log_file_path = log_dir.join(file_name);

    let log_file = rotate_logs(&log_file_path)
        .map_err(|error| eprintln!("Failed to rotate logs: {error:#}"))
        .ok()
        .and_then(|()| {
            fs::OpenOptions::new()
                .append(true)
                .open(&log_file_path)
                .ok()
        });

    let var = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".to_string());
    let level: log::LevelFilter = var.parse().unwrap_or(log::LevelFilter::Info);

    let dispatch = fern::Dispatch::new()
        .format(|out, message, record| {
            out.finish(format_args!(
                "{} [{}] {}",
                rawtonic_runtime::local_time::now().strftime("%Y-%m-%d %H:%M:%S"),
                record.level(),
                message
            ))
        })
        .level(level);
    if log_file.is_none() {
        eprintln!(
            "Failed to open log file at {:?}. Logging to console only.",
            log_file_path
        );
    }
    let sender = start_log_writer(log_file);
    let dispatch = dispatch.chain(fern::Output::call(move |record| {
        let _ = sender.send(LogMessage::Line(format!("{}\n", record.args())));
    }));

    if let Err(e) = dispatch.apply() {
        eprintln!("Failed to apply logger configuration: {}", e);
    }

    panic::set_hook(Box::new(|info| {
        // A lost graphics device: an error for whoever polled it, no crash.
        if rawtonic_rawdecode::gpu_poll::handles_panic(info) {
            log::warn!("A graphics device was lost under a wait for it");
            return;
        }
        let message = if let Some(s) = info.payload().downcast_ref::<&'static str>() {
            s.to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            format!("{:?}", info.payload())
        };
        let location = info.location().map_or_else(
            || "at an unknown location".to_string(),
            |loc| format!("at {}:{}:{}", loc.file(), loc.line(), loc.column()),
        );
        log::error!("PANIC! {} - {}", location, message.trim());
        // For the crash report on the next start, should the app end now.
        rawtonic_contribute::crash::note_panic(info);
        flush_logs();
    }));

    log::info!(
        "Logger initialized successfully. Log file at: {:?}",
        log_file_path
    );
}

#[tauri::command]
pub(crate) fn get_log_file_path(app_handle: tauri::AppHandle) -> Result<String, String> {
    let log_dir = app_handle.path().app_log_dir().map_err(|e| e.to_string())?;
    let log_file_path = log_dir.join("app.log");
    Ok(log_file_path.to_string_lossy().to_string())
}

#[tauri::command]
pub(crate) fn frontend_log(level: String, message: String) -> Result<(), String> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    #[cfg(feature = "performance-profiling")]
    if let Some(json) = trimmed.strip_prefix("[PERF] ")
        && let Ok(mut record) = serde_json::from_str::<serde_json::Value>(json)
        && record["stage"] == "library_first_grid_frame"
        && let Some(elapsed) = crate::performance::application_elapsed_ms()
    {
        record["native_boot_ms"] = serde_json::json!(elapsed);
        log::info!("[PERF] {record}");
        return Ok(());
    }

    let log_line = |line: &str| match level.to_lowercase().as_str() {
        "error" => log::error!("[frontend] {}", line),
        "warn" => log::warn!("[frontend] {}", line),
        "debug" => log::debug!("[frontend] {}", line),
        "trace" => log::trace!("[frontend] {}", line),
        _ => log::info!("[frontend] {}", line),
    };

    for line in trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        log_line(line);
    }

    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MonitorBounds {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

pub(crate) fn saved_window_state_is_usable(
    state: &WindowState,
    monitors: &[MonitorBounds],
) -> bool {
    if state.width < 800 || state.height < 600 {
        return false;
    }
    overlaps_a_monitor(state.x, state.y, state.width, state.height, monitors)
}

/// Whether a window at `x`, `y` of `width` × `height` (physical px) shows
/// at least 100 × 100 px on one of `monitors` (none known: assumed so).
pub(crate) fn overlaps_a_monitor(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    monitors: &[MonitorBounds],
) -> bool {
    if monitors.is_empty() {
        return true;
    }

    let window_left = x as i64;
    let window_top = y as i64;
    let window_right = window_left + width as i64;
    let window_bottom = window_top + height as i64;

    monitors.iter().any(|monitor| {
        let monitor_left = monitor.x as i64;
        let monitor_top = monitor.y as i64;
        let monitor_right = monitor_left + monitor.width as i64;
        let monitor_bottom = monitor_top + monitor.height as i64;

        let overlap_width = window_right.min(monitor_right) - window_left.max(monitor_left);
        let overlap_height = window_bottom.min(monitor_bottom) - window_top.max(monitor_top);

        overlap_width >= 100 && overlap_height >= 100
    })
}

pub(crate) fn available_monitor_bounds(window: &tauri::WebviewWindow) -> Vec<MonitorBounds> {
    window
        .available_monitors()
        .map(|monitors| {
            monitors
                .into_iter()
                .map(|monitor| {
                    let position = monitor.position();
                    let size = monitor.size();
                    MonitorBounds {
                        x: position.x,
                        y: position.y,
                        width: size.width,
                        height: size.height,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Restores window geometry using the platform's stored-size convention.
/// Windows stores outer bounds, but Tauri's setter takes an inner size.
/// Move first so the frame measurements use the destination monitor's DPI.
pub(crate) fn restore_window_bounds(
    window: &tauri::WebviewWindow,
    state: &WindowState,
    _configured_size: tauri::LogicalSize<f64>,
) {
    let position = tauri::Position::Physical(tauri::PhysicalPosition::new(state.x, state.y));
    #[cfg(windows)]
    let _ = window.set_position(position);

    #[cfg(windows)]
    let size = match (window.outer_size(), window.inner_size()) {
        (Ok(outer), Ok(inner)) => inner_size_for_saved_outer(
            tauri::PhysicalSize::new(state.width, state.height),
            outer,
            inner,
        ),
        _ => None,
    }
    .map(tauri::Size::Physical)
    .unwrap_or_else(|| {
        log::warn!("Could not measure the window frame; using the configured window size.");
        tauri::Size::Logical(_configured_size)
    });
    #[cfg(not(windows))]
    let size = restored_window_size_in_points(state.width, state.height, state.scale_factor)
        .unwrap_or(tauri::Size::Logical(_configured_size));
    // macOS places windows in points; the hidden window does not know its
    // screen's scale yet (it reads 1), so physical pixels came back doubled
    // on a Retina display (notes: reference/ux-macos-review-2026-11-16
    // UXR4M-02). The scale saved with the pixels turns them into points.
    #[cfg(target_os = "macos")]
    let position =
        restored_position_in_points(state.x, state.y, state.scale_factor).unwrap_or(position);

    let _ = window.set_size(size);
    #[cfg(not(windows))]
    let _ = window.set_position(position);
}

/// A saved physical position in points, from the scale saved with it.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn restored_position_in_points(
    x: i32,
    y: i32,
    scale: Option<f64>,
) -> Option<tauri::Position> {
    let scale = scale.filter(|scale| scale.is_finite() && *scale > 0.0)?;
    Some(tauri::Position::Logical(tauri::LogicalPosition::new(
        x as f64 / scale,
        y as f64 / scale,
    )))
}

#[cfg(any(windows, test))]
fn inner_size_for_saved_outer(
    saved_outer: tauri::PhysicalSize<u32>,
    current_outer: tauri::PhysicalSize<u32>,
    current_inner: tauri::PhysicalSize<u32>,
) -> Option<tauri::PhysicalSize<u32>> {
    let frame_width = current_outer.width.checked_sub(current_inner.width)?;
    let frame_height = current_outer.height.checked_sub(current_inner.height)?;
    let width = saved_outer.width.checked_sub(frame_width)?;
    let height = saved_outer.height.checked_sub(frame_height)?;
    (width > 0 && height > 0).then_some(tauri::PhysicalSize::new(width, height))
}

/// Saved sizes are physical pixels. A hidden GTK window and its monitor have
/// not yet adopted Wayland's scale, nor a hidden macOS window its Retina
/// screen's, so use the scale stored with those pixels.
/// Older files migrate to the configured logical size once.
#[cfg(any(not(windows), test))]
pub(crate) fn restored_window_size_in_points(
    width: u32,
    height: u32,
    scale: Option<f64>,
) -> Option<tauri::Size> {
    let scale = scale.filter(|scale| scale.is_finite() && *scale > 0.0)?;
    Some(tauri::Size::Logical(tauri::LogicalSize::new(
        width as f64 / scale,
        height as f64 / scale,
    )))
}

/// What the start does with a window that does not fit on its screen.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum WorkAreaFit {
    /// Fully inside a work area.
    Keep,
    /// Move (and shrink) to these outer bounds.
    Place(MonitorBounds),
    /// Not even the minimum size fits: maximize on this work area.
    Maximize(MonitorBounds),
}

/// Fits a window's outer bounds into the work area (the screen without the
/// taskbar) of the monitor it overlaps most, or the first one when it is on
/// none. A window that only sticks out is moved in at its size; one larger
/// than the work area shrinks to it and is centred; when even the minimum
/// size does not fit, it is maximized. `work_areas` pairs each monitor's
/// work area with its scale; the minimum (`min_inner`, logical, plus the
/// window `frame`) is taken at the scale of the chosen monitor. Bounds are
/// physical pixels.
#[cfg(any(windows, test))]
pub(crate) fn fit_into_work_area(
    window: MonitorBounds,
    min_inner: (f64, f64),
    frame: (u32, u32),
    work_areas: &[(MonitorBounds, f64)],
) -> WorkAreaFit {
    let overlap = |area: &MonitorBounds| {
        let width = (window.x as i64 + window.width as i64).min(area.x as i64 + area.width as i64)
            - (window.x as i64).max(area.x as i64);
        let height = (window.y as i64 + window.height as i64)
            .min(area.y as i64 + area.height as i64)
            - (window.y as i64).max(area.y as i64);
        width.max(0) * height.max(0)
    };
    let Some((area, scale)) = work_areas
        .iter()
        .copied()
        .filter(|(area, _)| area.width > 0 && area.height > 0)
        .max_by_key(|(area, _)| overlap(area))
        .filter(|(area, _)| overlap(area) > 0)
        .or_else(|| work_areas.first().copied())
    else {
        return WorkAreaFit::Keep;
    };
    let inside = window.x >= area.x
        && window.y >= area.y
        && window.x as i64 + window.width as i64 <= area.x as i64 + area.width as i64
        && window.y as i64 + window.height as i64 <= area.y as i64 + area.height as i64;
    if inside {
        return WorkAreaFit::Keep;
    }
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let min_outer = (
        (min_inner.0 * scale).ceil() as u32 + frame.0,
        (min_inner.1 * scale).ceil() as u32 + frame.1,
    );
    if min_outer.0 > area.width || min_outer.1 > area.height {
        return WorkAreaFit::Maximize(area);
    }
    let width = window.width.min(area.width);
    let height = window.height.min(area.height);
    let (x, y) = if width < window.width || height < window.height {
        (
            area.x + ((area.width - width) / 2) as i32,
            area.y + ((area.height - height) / 2) as i32,
        )
    } else {
        let clamp = |pos: i32, size: u32, start: i32, extent: u32| {
            pos.clamp(start, start + (extent - size) as i32)
        };
        (
            clamp(window.x, width, area.x, area.width),
            clamp(window.y, height, area.y, area.height),
        )
    };
    WorkAreaFit::Place(MonitorBounds {
        x,
        y,
        width,
        height,
    })
}

/// Set when the start found no room for the window's minimum size; the
/// window is then maximized when it is first shown (`frontend_ready`).
#[cfg(windows)]
static MAXIMIZE_AT_SHOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keeps the hidden main window on screen at the start (Windows): the
/// configured 1440 × 900 at 125 % display scale is taller than a 1080 px
/// screen, and a saved geometry may come from another monitor or scale.
/// Runs after the restore or centring. Moving to a monitor of another scale
/// lets Windows rescale the window, so it measures again after a move.
#[cfg(windows)]
pub(crate) fn keep_window_on_screen(window: &tauri::WebviewWindow, min_inner: (f64, f64)) {
    for _ in 0..2 {
        let (Ok(position), Ok(outer), Ok(inner), Ok(monitors)) = (
            window.outer_position(),
            window.outer_size(),
            window.inner_size(),
            window.available_monitors(),
        ) else {
            return;
        };
        let current = MonitorBounds {
            x: position.x,
            y: position.y,
            width: outer.width,
            height: outer.height,
        };
        let frame = (
            outer.width.saturating_sub(inner.width),
            outer.height.saturating_sub(inner.height),
        );
        let work_areas: Vec<(MonitorBounds, f64)> = monitors
            .iter()
            .map(|monitor| {
                let area = monitor.work_area();
                let bounds = MonitorBounds {
                    x: area.position.x,
                    y: area.position.y,
                    width: area.size.width,
                    height: area.size.height,
                };
                (bounds, monitor.scale_factor())
            })
            .collect();
        match fit_into_work_area(current, min_inner, frame, &work_areas) {
            WorkAreaFit::Keep => return,
            WorkAreaFit::Maximize(area) => {
                log::warn!(
                    "Window {current:?} does not fit the work area {area:?} even at its minimum size; maximizing."
                );
                let _ = window.set_position(tauri::PhysicalPosition::new(area.x, area.y));
                MAXIMIZE_AT_SHOW.store(true, std::sync::atomic::Ordering::Relaxed);
                return;
            }
            WorkAreaFit::Place(bounds) => {
                log::info!("Window {current:?} moved into the work area as {bounds:?}.");
                let _ = window.set_position(tauri::PhysicalPosition::new(bounds.x, bounds.y));
                let _ = window.set_size(tauri::PhysicalSize::new(
                    bounds.width.saturating_sub(frame.0).max(1),
                    bounds.height.saturating_sub(frame.1).max(1),
                ));
            }
        }
    }
}

#[tauri::command]
pub(crate) fn frontend_ready(
    app_handle: tauri::AppHandle,
    window: tauri::Window,
    state: tauri::State<StartupState>,
) -> Result<LaunchPayload, String> {
    let is_first_run = !state
        .window_setup_complete
        .swap(true, std::sync::atomic::Ordering::Relaxed);
    if is_first_run {
        crate::contribute::note_phase("running");
        crate::start_failure::mark_started();
    }

    {
        #[cfg(any(windows, target_os = "linux"))]
        let mut should_maximize = false;
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = (&app_handle, is_first_run);

        #[cfg(any(windows, target_os = "linux"))]
        if is_first_run && let Ok(config_dir) = app_handle.path().app_config_dir() {
            let path = config_dir.join("window_state.json");

            if let Ok(contents) = std::fs::read_to_string(&path)
                && let Ok(saved_state) = serde_json::from_str::<WindowState>(&contents)
            {
                // `fullscreen` in older files is not restored: full screen is
                // the photo-only view (F), which a start does not return to.
                should_maximize = saved_state.maximized;
            }
        }

        if let Err(e) = window.show() {
            log::error!("Failed to show window: {}", e);
        }
        // The surface was made while the window was hidden, which on macOS
        // reads scale factor 1 (DSHOTG4).
        #[cfg(not(target_os = "linux"))]
        if window.label() == "main"
            && let Ok(size) = window.inner_size()
        {
            crate::gpu_processing::fit_shown_window(&app_handle, size);
        }
        if let Err(e) = window.set_focus() {
            log::error!("Failed to focus window: {}", e);
        }
        #[cfg(windows)]
        if is_first_run && MAXIMIZE_AT_SHOW.load(std::sync::atomic::Ordering::Relaxed) {
            should_maximize = true;
        }
        #[cfg(any(windows, target_os = "linux"))]
        if is_first_run && should_maximize {
            #[cfg(windows)]
            if let Ok(hwnd) = window.hwnd() {
                use windows::Win32::UI::WindowsAndMessaging::{
                    GetWindowPlacement, SetWindowPlacement, WINDOWPLACEMENT,
                };
                let hwnd = windows::Win32::Foundation::HWND(hwnd.0 as isize);
                let mut placement = WINDOWPLACEMENT {
                    length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                    ..Default::default()
                };
                if unsafe { GetWindowPlacement(hwnd, &mut placement) }.is_ok() {
                    placement.showCmd = 3;
                    let _ = unsafe { SetWindowPlacement(hwnd, &placement) };
                }
            }
            #[cfg(not(windows))]
            let _ = window.maximize();
        }
    }

    // The restart's note served this start (or a newer launch file won).
    if is_first_run
        && let Ok(dir) = app_handle.path().app_config_dir()
        && let Err(e) = crate::restart_reopen::forget(&dir)
    {
        log::warn!("Could not remove the restart note: {e}");
    }

    #[cfg(windows)]
    if is_first_run {
        tauri::async_runtime::spawn_blocking(move || {
            crate::update_check::staging::cleanup_at_start(&app_handle);
        });
    }

    let open_with_file = lock_recover(&state.initial_file_path).take();
    let edit_session = lock_recover(&state.pending_edit_session).take();
    if let Some(path) = &open_with_file {
        log::info!("Frontend is ready, returning initial path: {}", path);
    }
    if let Some(session) = &edit_session {
        log::info!(
            "Frontend is ready, returning external edit session for: {}",
            session.source
        );
    }
    Ok(LaunchPayload {
        open_with_file,
        edit_session,
    })
}

/// The processing backend chosen in Preferences (other than "auto") for
/// wgpu (`WGPU_BACKEND`), before the GPU starts; the fallback of
/// `rawtonic_gpu::device_start` tries the others after it.
pub(crate) fn apply_processing_backend(backend: Option<&str>) {
    if let Some(backend) = backend
        && backend != "auto"
    {
        // SAFETY: set in the app's setup before the GPU starts and reads it,
        // where the app has always set it.
        unsafe { std::env::set_var("WGPU_BACKEND", backend) };
    }
}

/// Whether a device may start on OpenGL: wgpu's OpenGL backend is not
/// compiled in on Apple platforms (it would need ANGLE), and on Windows it
/// is never used (`rawtonic_gpu::device_start::usable_backends`).
pub(crate) const GL_BACKEND_USABLE: bool = !cfg!(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "windows"
));

pub(crate) fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // Signal 0 only checks that the process exists; EPERM means it
        // exists but belongs to someone else.
        let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
        result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let mut system = sysinfo::System::new();
        let pid = sysinfo::Pid::from_u32(pid);
        system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        system.process(pid).is_some()
    }
}

/// Whether GTK runs on Wayland (else X11 or XWayland): it takes the first
/// backend it can open from GDK_BACKEND.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn gtk_uses_wayland(env: impl Fn(&str) -> Option<String>) -> bool {
    match env("GDK_BACKEND").and_then(|list| {
        list.split(',')
            .map(str::trim)
            .find(|b| !b.is_empty() && *b != "*")
            .map(str::to_owned)
    }) {
        Some(backend) => backend == "wayland",
        None => env("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()),
    }
}

/// Whether to set `WEBKIT_FORCE_DMABUF_RENDERER=1` before the webview exists.
///
/// Set when this process asked GTK for portal dialogs itself; programs it
/// starts (Open With) then get the user's environment without it.
#[cfg(target_os = "linux")]
static PORTAL_DIALOGS_SET: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether to ask GTK for the desktop portal's dialogs: unless the user set
/// `GTK_USE_PORTAL` themselves (`0` keeps GTK's own chooser), and only when
/// the session's portal answers for its FileChooser interface — GTK 3 has no
/// fallback once it asked a portal that cannot show the dialog.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn wants_portal_dialogs(
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
    file_chooser_answers: impl FnOnce() -> bool,
) -> bool {
    env("GTK_USE_PORTAL").is_none() && file_chooser_answers()
}

/// Asks the session bus for the portal's FileChooser version, in a child
/// process (`dbus-send`), so no thread starts in this one before the
/// environment is set. False when there is no bus, no portal, no
/// FileChooser or no `dbus-send`.
#[cfg(target_os = "linux")]
fn portal_file_chooser_answers() -> bool {
    std::process::Command::new("dbus-send")
        .args([
            "--session",
            "--print-reply",
            "--reply-timeout=2000",
            "--dest=org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.DBus.Properties.Get",
            "string:org.freedesktop.portal.FileChooser",
            "string:version",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// File and folder dialogs through the XDG desktop portal (UXR4L-01): KDE
/// shows its own dialog with the user's places, GNOME and others theirs.
/// rfd's GTK backend shows a `GtkFileChooserNative`, which asks the portal
/// when `GTK_USE_PORTAL=1`; without a portal that answers, GTK's own chooser
/// stays. Called first in `run`, before any thread exists.
#[cfg(target_os = "linux")]
pub(crate) fn use_portal_dialogs() {
    if wants_portal_dialogs(|name| std::env::var_os(name), portal_file_chooser_answers) {
        // SAFETY: no other thread runs yet (see the caller).
        unsafe { std::env::set_var("GTK_USE_PORTAL", "1") };
        PORTAL_DIALOGS_SET.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether `use_portal_dialogs` set `GTK_USE_PORTAL` (not the user).
#[cfg(target_os = "linux")]
pub(crate) fn portal_dialogs_set() -> bool {
    PORTAL_DIALOGS_SET.load(std::sync::atomic::Ordering::Relaxed)
}

/// WebKitGTK up to at least 2.50 (the AppImage's) turns its DMA-BUF renderer
/// off when it finds `/dev/nvidia*`, and on Wayland that leaves it without
/// accelerated compositing: every frame of the page is rasterised on the CPU
/// (the photo rescaled each time), which held slider drags to ~30 webview
/// frames per second on an RTX 3080 (notes: benchmark-results/
/// linux-slider-drag-2026-10-17/). Its reason, the explicit-sync protocol
/// error on Wayland, is handled by `tauri_plugin_wayland_nvidia_quirk`
/// (driver 555 and newer). Any WebKit renderer variable the user set wins,
/// and so does Compatibility Mode, which turns the renderer off.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn force_webkit_dmabuf_renderer(
    env: impl Fn(&str) -> Option<String>,
    nvidia_driver: Option<&str>,
    compatibility_mode: bool,
) -> bool {
    const USER_CHOICES: [&str; 3] = [
        "WEBKIT_DISABLE_DMABUF_RENDERER",
        "WEBKIT_FORCE_DMABUF_RENDERER",
        "WEBKIT_DISABLE_COMPOSITING_MODE",
    ];
    if compatibility_mode || USER_CHOICES.iter().any(|name| env(name).is_some()) {
        return false;
    }
    let wayland = gtk_uses_wayland(&env);
    let explicit_sync = nvidia_driver
        .and_then(|version| version.trim().split('.').next()?.parse::<u32>().ok())
        .is_some_and(|major| major >= 555);
    wayland && explicit_sync
}

#[cfg(test)]
mod window_scale_tests {
    use super::restored_window_size_in_points;

    #[test]
    fn saved_outer_bounds_do_not_grow_across_restarts_or_frame_styles() {
        use super::inner_size_for_saved_outer;
        use tauri::PhysicalSize;
        let saved = PhysicalSize::new(1280, 900);
        for frame in [(0, 0), (16, 39), (24, 59), (32, 78)] {
            let mut inner = PhysicalSize::new(900, 650);
            for _ in 0..10 {
                let outer = PhysicalSize::new(inner.width + frame.0, inner.height + frame.1);
                inner = inner_size_for_saved_outer(saved, outer, inner).unwrap();
                assert_eq!(
                    PhysicalSize::new(inner.width + frame.0, inner.height + frame.1),
                    saved,
                    "restoring an outer size as an inner size would add the frame each time"
                );
            }
        }
    }

    #[test]
    fn inconsistent_or_oversized_frames_request_the_configured_size() {
        use super::inner_size_for_saved_outer;
        use tauri::PhysicalSize;
        let saved = PhysicalSize::new(1280, 900);
        assert_eq!(
            inner_size_for_saved_outer(
                saved,
                PhysicalSize::new(900, 700),
                PhysicalSize::new(901, 650)
            ),
            None
        );
        assert_eq!(
            inner_size_for_saved_outer(
                saved,
                PhysicalSize::new(900, 700),
                PhysicalSize::new(850, 701)
            ),
            None
        );
        for saved in [PhysicalSize::new(16, 900), PhysicalSize::new(1280, 38)] {
            assert_eq!(
                inner_size_for_saved_outer(
                    saved,
                    PhysicalSize::new(916, 689),
                    PhysicalSize::new(900, 650)
                ),
                None
            );
        }
    }

    #[test]
    fn hidpi_physical_sizes_restore_without_growing_on_restart() {
        for scale in [1.0, 1.25, 2.0] {
            let size = restored_window_size_in_points(2400, 1600, Some(scale)).unwrap();
            assert_eq!(
                size.to_physical::<u32>(scale),
                tauri::PhysicalSize::new(2400, 1600)
            );
        }
        assert_eq!(
            restored_window_size_in_points(2400, 1600, Some(2.0)),
            Some(tauri::Size::Logical(tauri::LogicalSize::new(1200.0, 800.0)))
        );
    }

    #[test]
    fn a_retina_window_comes_back_at_its_frame_in_points() {
        // UXR4M-02: 1200 × 800 pt at (300, 200) on a 2× display is saved as
        // 2400 × 1600 px at (600, 400) and came back as 2400 × 1600 pt.
        use super::restored_position_in_points;
        assert_eq!(
            restored_window_size_in_points(2400, 1600, Some(2.0)),
            Some(tauri::Size::Logical(tauri::LogicalSize::new(1200.0, 800.0)))
        );
        assert_eq!(
            restored_position_in_points(600, 400, Some(2.0)),
            Some(tauri::Position::Logical(tauri::LogicalPosition::new(
                300.0, 200.0
            )))
        );
        // A second screen left of the main one has negative points.
        assert_eq!(
            restored_position_in_points(-2940, 100, Some(2.0)),
            Some(tauri::Position::Logical(tauri::LogicalPosition::new(
                -1470.0, 50.0
            )))
        );
        assert_eq!(restored_position_in_points(600, 400, None), None);
    }

    #[test]
    fn legacy_or_invalid_scales_request_the_configured_size() {
        assert_eq!(restored_window_size_in_points(1200, 800, None), None);
        for scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(restored_window_size_in_points(1200, 800, Some(scale)), None);
        }
    }
}

#[cfg(test)]
mod gpu_crash_flag_tests {
    use super::process_alive;
    use crate::gpu_start_guard::{FlagCheck, StartCrash, check_flag};

    #[test]
    fn gpu_flag_child_waits_for_stdin() {
        if std::env::var_os("RAWTONIC_GPU_FLAG_TEST_CHILD").is_some() {
            use std::io::Read;
            let _ = std::io::stdin().read(&mut [0]);
        }
    }

    struct TestChild(std::process::Child);
    impl Drop for TestChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn a_flag_of_a_running_process_is_not_a_crash() {
        let dir = std::env::temp_dir().join(format!("rawtonic-gpu-flag-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let flag = dir.join(".gpu_init_crash_flag");
        assert_eq!(check_flag(&flag, process_alive), FlagCheck::Clean);
        // Keep an actual child alive until stdin closes: Windows has no
        // launchd/init PID 1, and a short-lived --list child could exit before
        // the liveness query. The guard also reaps it if an assertion fails.
        let mut child = TestChild(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "startup::gpu_crash_flag_tests::gpu_flag_child_waits_for_stdin",
                ])
                .env("RAWTONIC_GPU_FLAG_TEST_CHILD", "1")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        let pid = child.0.id();
        assert!(process_alive(pid));
        std::fs::write(
            &flag,
            format!(r#"{{"pid":{pid},"backends":"vulkan","stage":"device"}}"#),
        )
        .unwrap();
        assert_eq!(
            check_flag(&flag, process_alive),
            FlagCheck::InProgressElsewhere
        );
        drop(child.0.stdin.take());
        child.0.wait().unwrap();
        assert!(!process_alive(pid));
        assert_eq!(
            check_flag(&flag, process_alive),
            FlagCheck::Crashed(StartCrash {
                backends: wgpu::Backends::VULKAN,
                stage: "device".into()
            })
        );
        // A legacy flag is a crash whose backends are not known.
        std::fs::write(&flag, "initializing_gpu").unwrap();
        assert_eq!(
            check_flag(&flag, process_alive),
            FlagCheck::Crashed(StartCrash {
                backends: wgpu::Backends::empty(),
                stage: "unknown".into()
            })
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod webkit_renderer_tests {
    use super::force_webkit_dmabuf_renderer;

    fn env(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn nvidia_on_wayland_gets_the_accelerated_renderer() {
        let wayland = env(&[("WAYLAND_DISPLAY", "wayland-0")]);
        assert!(force_webkit_dmabuf_renderer(
            &wayland,
            Some("615.78.08\n"),
            false
        ));
        assert!(force_webkit_dmabuf_renderer(
            &wayland,
            Some("555.42.02"),
            false
        ));
        // Before explicit sync the quirk plugin cannot prevent the protocol error.
        assert!(!force_webkit_dmabuf_renderer(
            &wayland,
            Some("550.120"),
            false
        ));
        // Not NVIDIA's driver: WebKit already uses its renderer.
        assert!(!force_webkit_dmabuf_renderer(&wayland, None, false));
        assert!(!force_webkit_dmabuf_renderer(
            &wayland,
            Some("garbage"),
            false
        ));
    }

    #[test]
    fn user_choices_and_x11_are_left_alone() {
        let nvidia = Some("615.78.08");
        assert!(!force_webkit_dmabuf_renderer(
            env(&[("WAYLAND_DISPLAY", "wayland-0")]),
            nvidia,
            true
        ));
        for name in [
            "WEBKIT_DISABLE_DMABUF_RENDERER",
            "WEBKIT_FORCE_DMABUF_RENDERER",
            "WEBKIT_DISABLE_COMPOSITING_MODE",
        ] {
            let vars: &'static [(&'static str, &'static str)] = match name {
                "WEBKIT_DISABLE_DMABUF_RENDERER" => &[
                    ("WAYLAND_DISPLAY", "w"),
                    ("WEBKIT_DISABLE_DMABUF_RENDERER", "0"),
                ],
                "WEBKIT_FORCE_DMABUF_RENDERER" => &[
                    ("WAYLAND_DISPLAY", "w"),
                    ("WEBKIT_FORCE_DMABUF_RENDERER", "0"),
                ],
                _ => &[
                    ("WAYLAND_DISPLAY", "w"),
                    ("WEBKIT_DISABLE_COMPOSITING_MODE", "1"),
                ],
            };
            assert!(
                !force_webkit_dmabuf_renderer(env(vars), nvidia, false),
                "{name}"
            );
        }
        assert!(!force_webkit_dmabuf_renderer(env(&[]), nvidia, false));
        assert!(!force_webkit_dmabuf_renderer(
            env(&[("WAYLAND_DISPLAY", "w"), ("GDK_BACKEND", "x11")]),
            nvidia,
            false
        ));
        assert!(force_webkit_dmabuf_renderer(
            env(&[("GDK_BACKEND", "wayland,x11")]),
            nvidia,
            false
        ));
    }
}

#[cfg(test)]
mod work_area_tests {
    use super::{MonitorBounds, WorkAreaFit, fit_into_work_area};

    fn rect(x: i32, y: i32, width: u32, height: u32) -> MonitorBounds {
        MonitorBounds {
            x,
            y,
            width,
            height,
        }
    }

    /// 1920 × 1080 at 125 % with a 48 px taskbar.
    const LAPTOP: (MonitorBounds, f64) = (
        MonitorBounds {
            x: 0,
            y: 0,
            width: 1920,
            height: 1032,
        },
        1.25,
    );
    /// The configured minimum (logical) and an undecorated window's frame.
    const MIN: (f64, f64) = (780.0, 560.0);
    const FRAME: (u32, u32) = (0, 0);

    fn fit(window: MonitorBounds, areas: &[(MonitorBounds, f64)]) -> WorkAreaFit {
        fit_into_work_area(window, MIN, FRAME, areas)
    }

    #[test]
    fn resized_minimum_at_125_percent_moves_back_inside_work_area() {
        assert_eq!(
            fit_into_work_area(
                rect(100, 100, 2526, 1504),
                (0.0, 0.0),
                FRAME,
                &[(rect(0, 0, 2560, 1552), 1.25)]
            ),
            WorkAreaFit::Place(rect(34, 48, 2526, 1504))
        );
    }

    #[test]
    fn a_window_inside_the_work_area_stays_as_it_is() {
        assert_eq!(fit(rect(100, 50, 1200, 800), &[LAPTOP]), WorkAreaFit::Keep);
        assert_eq!(fit(LAPTOP.0, &[LAPTOP]), WorkAreaFit::Keep);
    }

    #[test]
    fn the_configured_size_at_125_percent_shrinks_to_the_work_area_and_is_centred() {
        // 1440 × 900 logical = 1800 × 1125 physical, centred on the full screen: top above it.
        assert_eq!(
            fit(rect(60, -22, 1800, 1125), &[LAPTOP]),
            WorkAreaFit::Place(rect(60, 0, 1800, 1032))
        );
    }

    #[test]
    fn a_window_that_only_sticks_out_moves_in_at_its_size() {
        assert_eq!(
            fit(rect(1500, -62, 1000, 800), &[LAPTOP]),
            WorkAreaFit::Place(rect(920, 0, 1000, 800))
        );
        assert_eq!(
            fit(rect(-300, 600, 1000, 800), &[LAPTOP]),
            WorkAreaFit::Place(rect(0, 232, 1000, 800))
        );
    }

    #[test]
    fn a_geometry_from_a_monitor_that_is_gone_comes_back_on_the_first_one() {
        assert_eq!(
            fit(rect(2600, 100, 1200, 800), &[LAPTOP]),
            WorkAreaFit::Place(rect(720, 100, 1200, 800))
        );
    }

    #[test]
    fn the_monitor_the_window_overlaps_most_is_the_one_it_is_fitted_to() {
        let left = (rect(-2560, 0, 2560, 1400), 1.0);
        assert_eq!(
            fit(rect(-1500, 900, 1400, 800), &[LAPTOP, left]),
            WorkAreaFit::Place(rect(-1500, 600, 1400, 800))
        );
    }

    #[test]
    fn a_work_area_smaller_than_the_minimum_size_maximizes() {
        let small = (rect(0, 0, 1280, 672), 1.25);
        assert_eq!(
            fit(rect(0, 0, 1800, 1125), &[small]),
            WorkAreaFit::Maximize(small.0)
        );
    }

    #[test]
    fn the_minimum_size_is_taken_at_the_chosen_monitors_scale() {
        // A 200 % display beside the 125 % laptop must not make the laptop's
        // window maximize: 780 × 560 at 125 % fits its work area.
        let large = (rect(1920, 0, 3840, 2112), 2.0);
        assert_eq!(
            fit(rect(60, -22, 1800, 1125), &[LAPTOP, large]),
            WorkAreaFit::Place(rect(60, 0, 1800, 1032))
        );
        // The Lenovo: 2560 × 1600 at 200 %, work area 2560 × 1504; minimum 1560 × 1120 fits.
        let lenovo = (rect(0, 0, 2560, 1504), 2.0);
        assert_eq!(
            fit(rect(-16, -64, 2590, 1630), &[lenovo]),
            WorkAreaFit::Place(rect(0, 0, 2560, 1504))
        );
    }

    #[test]
    fn no_monitor_known_changes_nothing() {
        assert_eq!(fit(rect(0, -62, 1800, 1125), &[]), WorkAreaFit::Keep);
    }
}

/// Also enforce the floor after Win32 resizes that bypass interactive tracking.
#[cfg(any(windows, test))]
pub(crate) fn minimum_window_size(
    width: f64,
    height: f64,
    minimum: (f64, f64),
) -> Option<tauri::LogicalSize<f64>> {
    (width < minimum.0 || height < minimum.1)
        .then(|| tauri::LogicalSize::new(width.max(minimum.0), height.max(minimum.1)))
}

#[cfg(test)]
mod minimum_size_tests {
    #[test]
    fn clamps_logical_client_dimensions_without_shrinking_other_axis() {
        for (width, height, expected) in [
            (150.0, 100.0, (1000.0, 600.0)),
            (600.0, 350.0, (1000.0, 600.0)),
            (1200.0, 350.0, (1200.0, 600.0)),
        ] {
            let size = super::minimum_window_size(width, height, super::MIN_WINDOW_SIZE).unwrap();
            assert_eq!((size.width, size.height), expected);
        }
        assert!(super::minimum_window_size(1000.0, 600.0, super::MIN_WINDOW_SIZE).is_none());
        assert!(super::minimum_window_size(1440.0, 900.0, super::MIN_WINDOW_SIZE).is_none());
    }
}

#[cfg(any(windows, test))]
pub(crate) fn scaled_window_floor(scale: f64, available: (f64, f64)) -> (f64, f64) {
    let scale = if scale.is_finite() {
        scale.max(1.0)
    } else {
        1.0
    };
    // Whole logical pixels, as `scaledMinimum` (useScaledMinimum.ts): a
    // fractional cap would round the outer size past the work area.
    (
        (1000.0 * scale).round().min(available.0.floor()),
        (600.0 * scale).round().min(available.1.floor()),
    )
}

#[cfg(test)]
mod scaled_floor_tests {
    #[test]
    fn resize_uses_current_scale_and_work_area() {
        for scale in [1.0, 1.12, 1.25] {
            let floor = super::scaled_window_floor(scale, (2000.0, 1200.0));
            let size = super::minimum_window_size(300.0, 200.0, floor).unwrap();
            assert!(super::minimum_window_size(size.width, size.height, floor).is_none());
            assert_eq!(
                (size.width, size.height),
                ((1000.0 * scale).round(), (600.0 * scale).round())
            );
        }
        assert_eq!(
            super::scaled_window_floor(1.25, (1100.0, 700.0)),
            (1100.0, 700.0)
        );
        // The Lenovo of G76/WQG at 125 %: (2560 − 26, 1504 − 26) / 2.
        assert_eq!(
            super::scaled_window_floor(1.25, (1267.0, 739.0)),
            (1250.0, 739.0)
        );
        assert_eq!(
            super::scaled_window_floor(1.25, (1920.0, (1041.0 - 16.0) / 1.5)),
            (1250.0, 683.0)
        );
        assert_eq!(
            super::scaled_window_floor(f64::NAN, (2000.0, 1200.0)),
            (1000.0, 600.0)
        );
    }
}

/// A resize correction belongs only to a settled normal-window resize.
#[cfg(any(windows, test))]
pub(crate) fn correct_normal_resize(
    maximized: bool,
    fullscreen: bool,
    minimized: bool,
    expected: tauri::PhysicalSize<u32>,
    current: Option<tauri::PhysicalSize<u32>>,
) -> bool {
    !maximized && !fullscreen && !minimized && current == Some(expected)
}

#[cfg(test)]
mod resize_transition_tests {
    #[test]
    fn native_window_transitions_supersede_minimum_corrections() {
        for scale in [1.0, 1.12, 1.25] {
            let size = tauri::PhysicalSize::new((1000.0 * scale) as u32, (600.0 * scale) as u32);
            assert!(super::correct_normal_resize(
                false,
                false,
                false,
                size,
                Some(size)
            ));
            for flags in [
                (true, false, false),
                (false, true, false),
                (false, false, true),
            ] {
                assert!(!super::correct_normal_resize(
                    flags.0,
                    flags.1,
                    flags.2,
                    size,
                    Some(size)
                ));
            }
            assert!(!super::correct_normal_resize(
                false,
                false,
                false,
                size,
                Some(tauri::PhysicalSize::new(2560, 1530))
            ));
        }
    }
}

/// Classify OS launch paths before any image decode is requested.
#[tauri::command]
pub async fn launch_path_is_directory(path: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || is_launch_directory(&path))
        .await
        .map_err(|error| error.to_string())
}

/// Whether a launch path is a photo the app can show (`formats::is_openable_photo`);
/// any other file is named to the user instead of being decoded.
#[tauri::command]
pub async fn launch_path_is_photo(path: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || rawtonic_engine::formats::is_openable_photo(&path))
        .await
        .map_err(|error| error.to_string())
}

fn is_launch_directory(path: &str) -> bool {
    std::path::Path::new(path).is_dir()
}

/// The library a launch path names: a library's own folder, or one of the
/// files it keeps its state in (its manifest or database, as when a catalog
/// is double-clicked or handed over by file). Such a path opens that library
/// like the recent list does (`session_open`), never as a plain folder.
fn launch_library(path: &str) -> Option<std::path::PathBuf> {
    use rawtonic_catalog::layout::{LibraryLayout, is_library_file};
    let path = std::path::Path::new(path);
    if path.is_dir() {
        return LibraryLayout::at(path).map(LibraryLayout::into_directory);
    }
    let name = path.file_name()?.to_str()?;
    if !is_library_file(name) {
        return None;
    }
    LibraryLayout::at(path.parent()?).map(LibraryLayout::into_directory)
}

/// The library folder a launch path stands for, if it is one.
#[tauri::command]
pub async fn launch_path_library(path: String) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        launch_library(&path).map(|dir| dir.to_string_lossy().into_owned())
    })
    .await
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod launch_path_tests {
    #[test]
    fn directory_launches_are_browse_targets_and_files_are_images() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("photo.tif");
        std::fs::write(&image, b"image").unwrap();
        assert!(super::is_launch_directory(&dir.path().to_string_lossy()));
        assert!(!super::is_launch_directory(&image.to_string_lossy()));
    }

    #[test]
    fn a_library_folder_or_its_files_open_the_library_not_a_folder() {
        use rawtonic_catalog::{Library, Mode};
        let dir = tempfile::tempdir().unwrap();
        for (name, mode) in [("Session", Mode::Session), ("Catalog", Mode::Catalog)] {
            let lib = Library::create(&dir.path().join(name), name, mode).unwrap();
            let root = lib.directory.clone();
            drop(lib);
            let as_text = |p: &std::path::Path| p.to_string_lossy().into_owned();
            // The folder, its manifest and its database.
            for arg in [
                root.clone(),
                root.join(rawtonic_catalog::layout::manifest_name(mode)),
                root.join(rawtonic_catalog::layout::database_name(mode)),
            ] {
                assert_eq!(
                    super::launch_library(&as_text(&arg)),
                    Some(root.clone()),
                    "{arg:?}"
                );
            }
            // A folder inside it and an ordinary file are not the library.
            std::fs::create_dir_all(root.join("sub")).unwrap();
            assert_eq!(super::launch_library(&as_text(&root.join("sub"))), None);
        }
        // A plain folder and a photo.
        let plain = dir.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::write(plain.join("a.nef"), b"x").unwrap();
        assert_eq!(super::launch_library(&plain.to_string_lossy()), None);
        assert_eq!(
            super::launch_library(&plain.join("a.nef").to_string_lossy()),
            None
        );
    }
}

/// The message for a resource directory that cannot be resolved. Tauri derives
/// the directory from the canonical executable path (it follows symlinks on
/// Linux, macOS and Windows alike), so name that path and where the files
/// were expected.
pub(crate) fn resource_dir_missing_message(
    exe: Option<&std::path::Path>,
    resource_dir: Option<&std::path::Path>,
) -> String {
    let exe = exe.map_or_else(|| "unknown".into(), |p| p.display().to_string());
    match resource_dir {
        Some(dir) => format!(
            "resource directory {} (for the executable {exe}) does not exist; the installation is incomplete",
            dir.display()
        ),
        None => format!("cannot resolve the resource directory for the executable {exe}"),
    }
}

#[cfg(all(test, unix))]
mod symlinked_launch_tests {
    use rawtonic_fs::Canonical;
    #[test]
    fn executable_through_symlinks_canonicalizes_to_the_real_resource_neighbour() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real/target/release");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("app"), b"x").unwrap();
        std::os::unix::fs::symlink(tmp.path().join("real"), tmp.path().join("linked")).unwrap();
        std::os::unix::fs::symlink(real.join("app"), tmp.path().join("app-link")).unwrap();
        let via_dir = tmp.path().join("linked/target/release/app");
        let canon = via_dir.canonical().unwrap();
        assert_eq!(canon, real.canonical().unwrap().join("app"));
        assert_eq!(tmp.path().join("app-link").canonical().unwrap(), canon);
        let msg = super::resource_dir_missing_message(
            Some(&canon),
            Some(&canon.parent().unwrap().join("resources")),
        );
        assert!(msg.contains("real/target/release/resources") && !msg.contains("linked"));
        assert!(super::resource_dir_missing_message(None, None).contains("unknown"));
    }
}

#[cfg(test)]
mod portal_dialog_tests {
    use super::wants_portal_dialogs;

    #[test]
    fn dialogs_use_the_portal_unless_the_user_chose_or_it_cannot_answer() {
        assert!(wants_portal_dialogs(|_| None, || true));
        // No portal FileChooser: GTK's own chooser, never a dialog that does not come.
        assert!(!wants_portal_dialogs(|_| None, || false));
        let user = |value: &'static str| {
            move |name: &str| (name == "GTK_USE_PORTAL").then(|| value.into())
        };
        assert!(!wants_portal_dialogs(user("0"), || panic!("not asked")));
        assert!(!wants_portal_dialogs(user("1"), || panic!("not asked")));
    }
}
