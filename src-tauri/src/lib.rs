use rawtonic_runtime::{cli_eprintln, cli_println};

#[cfg(not(all(target_os = "windows", target_arch = "aarch64")))]
use mimalloc::MiMalloc;

#[cfg(not(all(target_os = "windows", target_arch = "aarch64")))]
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

// Common Controls v6 is also required by the dialog imports of lib unit tests.
#[cfg(all(test, target_os = "windows", target_env = "msvc"))]
include!(concat!(env!("OUT_DIR"), "/windows-test-resources.rs"));

mod adjustment_utils;
mod ai_ahead;
mod ai_commands;
mod ai_denoise;
mod ai_faces;
mod ai_lifecycle;
mod ai_processing;
mod app_menu;
mod app_quit;
mod app_settings;
mod app_state;
mod apple_raw;
mod auto_straighten;
mod auto_white_balance;
mod batch_journal;
mod browser_colour;
#[cfg(any(target_os = "linux", test))]
mod browser_preview_transport;
mod bw_auto;
mod cache_utils;
mod camera_crop;
mod camera_preview;
mod camera_profile;
mod camera_tethering;
mod capture_one_layers;
mod capture_time;
mod catalog_subset;
mod collage;
mod color_noise_view;
mod content_search;
mod contribute;
mod costyle;
mod culling;
mod develop_defaults;
mod drag_size;
mod duplicates;
mod editor_preview;
mod embedded_lens;
mod embedded_still;
#[cfg(test)]
mod engine_tools;
mod exif_processing;
mod export_collisions;
mod export_cpus;
mod export_processing;
mod export_queue;
mod face_eyes;
mod file_management;
mod file_operations;
mod folder_sync;
mod gpu_idle_helper;
mod gpu_processing;
mod gpu_recovery;
mod gpu_start_guard;
mod gpu_warmup;
mod guided_perspective;
mod hot_folder;
mod identity_migration;
mod image_loader;
mod image_processing;
mod ingest_zoom;
mod inpainting;
mod interrupted_operations;
mod ipc;
mod keyboard_layout;
mod launch_request;
mod legal;
mod lens_correction;
mod library_import;
mod library_listing;
mod library_removal;
mod library_search;
mod live_stroke;
mod load_cancel;
mod lut_processing;
mod mask_generation;
mod memory_broker;
mod memory_pressure;
mod merges;
mod model_cancel;
mod moebius;
mod monitor_profile;
mod multi_view;
mod multi_view_prefetch;
mod negative;
mod open_with;
#[cfg(feature = "performance-profiling")]
mod performance;
#[cfg(target_os = "macos")]
mod photo_activity;
mod photo_library;
mod preset_converter;
mod preview_cache;
mod preview_jpeg;
mod preview_proxy;
mod preview_slot;
mod privacy_notice;
mod profile_thumbnails;
mod proof_sheet;
mod provenance;
mod proxy_worker;
#[cfg(feature = "qa-control")]
mod qa_control;
#[cfg(feature = "qa-control")]
mod qa_crash;
mod recipe_frame;
mod red_eye;
mod restart_reopen;
mod running_operations;
mod scope_analytics;
mod scope_images;
mod scope_view;
mod second_window;
mod selection_queue;
mod series_match;
mod session_bridge;
mod session_folders;
mod session_move;
mod snap_layout;
mod snapshots;
mod spot_removal;
mod stacks;
mod start_failure;
mod startup;
mod state;
mod storage;
mod storage_fs;
mod super_resolution;
mod tagging;
mod tagging_utils;
mod tone_measures;
mod update_check;
mod upright;
mod webview_args;
mod window_capture;
mod window_customizer;
mod window_limits;
mod window_menu;
mod window_state;
mod xmp_review;
#[cfg(target_os = "macos")]
mod zoom_motion;

// Engine layers extracted from this crate (ADR 0009). Re-exported under
// their former module names so `crate::<module>` paths keep resolving.
use rawtonic_engine::{auto_adjust, baseline_exposure, formats, lens_blur};
use rawtonic_rawdecode::{gpu_demosaic, raw_processing};
use rawtonic_runtime::allocator;

use std::sync::Arc;

use tauri::Manager;

use crate::app_settings::AppSettings;
use crate::app_state::{AppState, WindowState};
use crate::launch_request::{LaunchRequest, emit_launch_request, parse_launch_args};
use crate::window_customizer::PinchZoomDisablePlugin;

#[cfg(target_os = "macos")]
extern "C" fn force_exit(signal: libc::c_int) {
    // An abort while the app runs is a crash for the next start's report;
    // during a clean exit it is not (`contribute::clean_exit`).
    rawtonic_contribute::crash::note_signal(signal);
    unsafe {
        libc::_exit(0);
    }
}

#[cfg(target_os = "macos")]
pub fn register_exit_handler() {
    unsafe {
        libc::signal(libc::SIGABRT, force_exit as *const () as libc::sighandler_t);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn register_exit_handler() {}

/// Tauri's async runtime as its default one (Tokio, multi-threaded, all
/// drivers), but with the render stack on its worker and blocking threads:
/// commands render previews, masks and exports on them through
/// `spawn_blocking`, and Tokio's default is 2 MiB (gap G74). Called before
/// anything uses the async runtime; it lives as long as the process.
fn use_render_stack_for_async_runtime() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(rawtonic_runtime::RENDER_STACK_SIZE)
        .build()
        .expect("start the async runtime");
    tauri::async_runtime::set(runtime.handle().clone());
    std::mem::forget(runtime);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // The idle compiles' helper process does its one job and nothing else.
    if let Some(code) = gpu_idle_helper::run_if_asked() {
        std::process::exit(code);
    }
    // Before any thread starts: the environment is changed here.
    #[cfg(target_os = "linux")]
    startup::use_portal_dialogs();
    rawtonic_onnx::opt_out_of_runtime_telemetry();
    #[cfg(feature = "performance-profiling")]
    performance::mark_application_start();
    gpu_processing::mark_process_start();
    // Until the logger's hook replaces it: a panic before the log exists
    // still leaves a note for the next start's crash report.
    startup::install_early_panic_hook();
    // Thumbnails and other renders run on the global pool and on Tauri's
    // blocking threads: both get the render stack (gap G74).
    let _ = rayon::ThreadPoolBuilder::new()
        .stack_size(rawtonic_runtime::RENDER_STACK_SIZE)
        .build_global();
    use_render_stack_for_async_runtime();

    let args: Vec<String> = std::env::args().skip(1).collect();
    // A panic that ends the start (before the window's page is ready) says
    // so in a message box on Windows instead of closing without a word.
    let headless = start_failure::looks_headless(&args);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| start(args)));
    if let Err(payload) = outcome {
        if !headless && !start_failure::started() {
            start_failure::tell_start_failed(
                &start_failure::short_reason(payload.as_ref()),
                rawtonic_contribute::crash::panic_noted(),
            );
        }
        std::panic::resume_unwind(payload);
    }
}

fn start(args: Vec<String>) {
    let invocation_dir =
        launch_request::invocation_dir(|name| std::env::var_os(name), std::env::current_dir().ok());
    // The working directory itself stays: an AppImage's WebKit finds its
    // helper processes by paths relative to `$APPDIR/usr`.
    let launch_req = parse_launch_args(&args, invocation_dir.as_deref());
    if let LaunchRequest::InvalidHeadless(error) = &launch_req {
        cli_eprintln!("Headless export failed: {}", error);
        std::process::exit(2);
    }
    let is_headless = launch_req.is_headless();
    let context = tauri::generate_context!();
    if !is_headless {
        // Before any webview: without the runtime Tauri's own box says only
        // "Error", and the failed window would count as a crash.
        #[cfg(windows)]
        if start_failure::webview2_missing() {
            start_failure::tell_webview2_missing();
            std::process::exit(1);
        }
        // A panic from here until the setup arms the crash records is
        // noted too (only where Tauri's folders are the default ones).
        if context.config().app.app_directories_override.is_none() {
            contribute::arm_early(&context.config().identifier);
        }
        #[cfg(feature = "qa-control")]
        qa_crash::at("start");
    }

    let mut builder = tauri::Builder::default().register_asynchronous_uri_scheme_protocol(
        scope_images::SCHEME,
        |_context, request, responder| scope_images::serve(request, responder),
    );

    // Thumbnails through the monitor profile (browser_colour.rs): WebKitGTK
    // shows images as device values; WebView2 through the system's profile,
    // not the one chosen in Preferences.
    #[cfg(any(windows, target_os = "linux"))]
    {
        builder = builder.register_asynchronous_uri_scheme_protocol(
            browser_colour::SCHEME,
            |context, request, responder| {
                browser_colour::serve(context.app_handle().clone(), request, responder);
            },
        );
    }

    #[cfg(target_os = "linux")]
    {
        builder = builder.register_asynchronous_uri_scheme_protocol(
            "rawtonic-preview",
            |_context, request, responder| {
                browser_preview_transport::serve(request, responder);
            },
        );

        if !is_headless {
            builder = builder.plugin(tauri_plugin_wayland_nvidia_quirk::init());
        }
    }

    #[cfg(target_os = "macos")]
    if !is_headless {
        builder = builder
            .menu(app_quit::menu)
            .on_menu_event(app_menu::on_menu_event);
    }

    {
        if !is_headless {
            builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
                log::info!(
                    "New instance launched with args: {:?}. Focusing main window.",
                    argv
                );
                if let Some(window) = app.get_webview_window("main") {
                    if let Err(e) = window.unminimize() {
                        log::error!("Failed to unminimize window: {}", e);
                    }
                    if let Err(e) = window.set_focus() {
                        log::error!("Failed to set focus on window: {}", e);
                    }
                }

                let forwarded_args = argv.get(1..).unwrap_or(&[]);
                // The sender forwards its invocation directory; for an
                // AppImage this is the launching shell's folder.
                emit_launch_request(
                    app,
                    parse_launch_args(forwarded_args, Some(std::path::Path::new(&cwd))),
                );
            }));
        }
    }

    builder
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        // In-app update after the photographer's click (update_check::install);
        // the webview gets none of the plugin's own commands.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_shell::init())
        .plugin(PinchZoomDisablePlugin)
        .on_window_event(|window, event| {
            // The second window has its own surface (second_window.rs).
            if window.label() == second_window::LABEL {
                match event {
                    tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed => {
                        second_window::closing(window.app_handle())
                    }
                    tauri::WindowEvent::Resized(size) => {
                        second_window::resized(window.app_handle(), window, size.width, size.height)
                    }
                    // Moved to a display of another scale: same logical
                    // size, other device px.
                    tauri::WindowEvent::ScaleFactorChanged { new_inner_size, .. } => {
                        monitor_profile::refresh(window.app_handle(), window.label());
                        second_window::resized(
                            window.app_handle(),
                            window,
                            new_inner_size.width,
                            new_inner_size.height,
                        )
                    }
                    tauri::WindowEvent::Moved(_) => {
                        monitor_profile::refresh(window.app_handle(), window.label());
                        if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                            second_window::note_bounds(window.app_handle(), &webview);
                        }
                        second_window::repaint(window.app_handle());
                    }
                    tauri::WindowEvent::Focused(true) => {
                        monitor_profile::refresh(window.app_handle(), window.label());
                        // Wayland tells no move: the display it is on is
                        // noted when it is used.
                        if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                            second_window::note_bounds(window.app_handle(), &webview);
                        }
                        second_window::repaint(window.app_handle())
                    }
                    _ => {}
                }
                return;
            }
            // Keys without ⌘ in the menu bar are live only while the main
            // window is key (app_menu.rs).
            #[cfg(target_os = "macos")]
            if let tauri::WindowEvent::Focused(focused) = event
                && window.label() == "main"
            {
                app_menu::main_window_focused(window.app_handle(), *focused);
            }
            // Closing the main window quits once the editor saved (app_quit.rs).
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
                && app_quit::intercept_close(window.app_handle())
            {
                api.prevent_close();
                return;
            }
            #[cfg(all(feature = "performance-profiling", target_os = "macos"))]
            if matches!(event, tauri::WindowEvent::Moved(_) | tauri::WindowEvent::ScaleFactorChanged { .. })
                && let Ok(ns_window) = window.ns_window()
            {
                performance::log_display_refresh(ns_window);
            }
            // The monitor under the window, or its profile, may have
            // changed (moved to another display, a profile set in
            // Colour Management meanwhile).
            if window.label() == "main"
                && matches!(
                    event,
                    tauri::WindowEvent::Moved(_)
                        | tauri::WindowEvent::ScaleFactorChanged { .. }
                        | tauri::WindowEvent::Focused(true)
                )
            {
                monitor_profile::refresh(window.app_handle(), "main");
            }
            // A new scale factor too: on macOS it comes without a Resized
            // (DSHOTG4, the surface stayed at the hidden window's factor 1).
            let Some((width, height, change)) = gpu_processing::surface_change(event) else {
                return;
            };
            if window.label() != "main" {
                return;
            }
            let gpu = window.state::<state::gpu::GpuState>();
            let Some(ctx) = gpu.context() else { return };
            gpu_processing::resize_display(&gpu, ctx, width, height, change);
        })
        .setup(move |app| {
            // Before anything reads settings or user content (see the module).
            let carried_over = identity_migration::carry_over(app.handle());
            selection_queue::install(app.handle());
            gpu_processing::notify_sharpen_view_ready(app.handle());
            gpu_processing::notify_compile_awaited(app.handle());
            gpu_processing::hold_ai_checks_during_compiles();
            // A draw dropped while the window was hidden (the full screen
            // animation) is made when it is visible again (FSZ2).
            #[cfg(target_os = "macos")]
            {
                let handle = app.handle().clone();
                let _ = window_customizer::WINDOW_VISIBLE.set(Box::new(move || {
                    let gpu = handle.state::<state::gpu::GpuState>();
                    if let Some(context) = gpu.context() {
                        gpu_processing::redraw_missed_present(context);
                    }
                    // The second window draws on a surface of its own.
                    second_window::repaint(&handle);
                }));
            }
            gpu_idle_helper::register();
            // The AppImage file as it was at the start: an update replaces
            // only that file, never one put there since.
            update_check::running_appimage();
            if matches!(launch_req, LaunchRequest::WarmGpuCache) {
                gpu_warmup::start(app.handle());
                return Ok(());
            }
            // First, before the log is replaced and before anything that may
            // fail: a crash of the previous run keeps its last lines, and a
            // panic from here on leaves a note (ADR 0017).
            let crash_record = if is_headless {
                None
            } else {
                let keep = crate::state::settings::current(app.handle()).crash_reports.unwrap_or(true);
                contribute::start_crash_records(app.handle(), keep)
            };
            contribute::note_phase("setup");
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if !is_headless
                && let Err(error) = app_quit::install_signal_quit(app.handle())
            {
                log::warn!("Could not listen for process shutdown signals: {error}");
            }
            #[cfg(target_os = "macos")]
            if !is_headless {
                keyboard_layout::observe_changes(app.handle());
            }
            #[cfg(feature = "qa-control")]
            qa_crash::at("setup");
            // Linux has no native display whose creation looks the monitor
            // profile up: the webview's streams get it now.
            #[cfg(target_os = "linux")]
            if !is_headless {
                monitor_profile::refresh(app.handle(), "main");
                monitor_profile::watch_outputs(app.handle());
            }
            let startup_state = app.state::<state::startup::StartupState>();

            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            {
                // A restart's note, read by every start with a window and
                // removed once the window asked for its launch file
                // (`frontend_ready`); headless runs leave it.
                let noted = (!is_headless)
                    .then(|| app.path().app_config_dir().ok())
                    .flatten()
                    .and_then(|dir| restart_reopen::read(&dir));
                let restarted = restart_reopen::restarted(|name| std::env::var_os(name));
                match launch_req.clone() {
                    LaunchRequest::EditSession(session) => {
                        log::info!("Initial launch with external edit session for: {}", session.source);
                        *state::lock::lock_recover(&startup_state.pending_edit_session) = Some(session);
                    }
                    other => {
                        let launch = match other {
                            LaunchRequest::OpenFile(path) => Some(path),
                            _ => None,
                        };
                        if let Some(path) = restart_reopen::choose(launch, restarted, noted) {
                            log::info!("Initial open: Storing path {} for later.", path);
                            *state::lock::lock_recover(&startup_state.initial_file_path) = Some(path);
                        }
                    }
                }
            }

            let app_handle = app.handle().clone();

            library_search::announce_facts_to(app_handle.clone());
            face_eyes::announce_to(app_handle.clone());
            content_search::announce_to(app_handle.clone());
            if let Err(error) = storage::remove_models_on_start(&app_handle) {
                log::error!("Pending model removal failed: {error}");
            }
            if let Ok(models) = ai_processing::models_dir(&app_handle) {
                ai_processing::remove_download_leftovers(&models, std::time::SystemTime::now());
            }
            storage::start_maintenance(app_handle.clone());
            if let Ok(cache_dir) = app_handle.path().app_cache_dir() {
                preview_proxy::set_outside_sessions_dir(cache_dir.join("previews"));
                rawtonic_engine::camera_store::set_dir(&cache_dir);
                crate::exif_processing::initialize_cache_dir(cache_dir);
            }

            {
                let disks_app_handle = app_handle.clone();
                std::thread::spawn(move || {
                    let disks = sysinfo::Disks::new_with_refreshed_list();
                    let state = disks_app_handle.state::<state::library::LibraryState>();
                    *state::lock::lock_recover(&state.disks_cache) = Some(disks);
                });
            }

            let config_dir = app_handle.path().app_config_dir().expect("Failed to get config dir");
            // Only a start with a window writes the GPU start flag: a headless
            // run (an export from a script) may be ended by its caller's time
            // limit or Ctrl+C, which is no driver crash (G76).
            if !is_headless {
                let crash_flag_path = config_dir.join(gpu_start_guard::FLAG_FILE);
                app.state::<state::gpu::GpuState>().set_crash_flag_path(crash_flag_path.clone());
                gpu_start_guard::set_flag_path(crash_flag_path);
            }

            // The settings are read and migrated here, once per run (`state::settings`).
            let mut settings: AppSettings = (*crate::state::settings::current(&app_handle)).clone();

            {
                let develop = app.state::<state::develop::DevelopSession>();
                let cache_size = settings.image_cache_size.unwrap_or(5) as usize;
                state::lock::lock_recover(&develop.decoded_image_cache).set_capacity(cache_size);
            }

            // A crash while the GPU started last time: those backends are
            // left out of this start and the window says so; the processing
            // backend preference itself is never changed (`gpu_start_guard`).
            // A headless run only follows what the guard leaves out.
            let usable_backends = rawtonic_gpu::device_start::usable_backends();
            let (guard, mut startup_messages) = if is_headless {
                (gpu_start_guard::for_headless_run(&config_dir, usable_backends), Vec::new())
            } else {
                gpu_start_guard::at_start(
                    &config_dir,
                    settings.processing_backend.as_deref(),
                    startup::GL_BACKEND_USABLE,
                    usable_backends,
                    &rawtonic_contribute::crash::utc_date(rawtonic_contribute::crash::now_secs()),
                    startup::process_alive,
                )
            };
            let mut gpu_notice = guard.notice;
            // Earlier builds switched to OpenGL after a supposed crash (also
            // when two processes started together), and OpenGL could be
            // chosen on Windows; where OpenGL is not used that left no GPU
            // or a crash at start. The choice becomes Automatic, and the
            // window says so once (the preference never changes silently).
            if !startup::GL_BACKEND_USABLE && settings.processing_backend.as_deref() == Some("gl") {
                startup_messages.push("Processing backend 'gl' is not available on this platform; using auto.".into());
                settings.processing_backend = Some("auto".to_string());
                let _ = crate::state::settings::update(&app_handle, |saved| {
                    saved.processing_backend = Some("auto".to_string());
                    Ok(())
                });
                gpu_notice = gpu_notice.or(Some(gpu_start_guard::Notice::OpenGlUnavailable));
            }
            app.state::<state::gpu::GpuState>().set_start_guard(guard.avoid, gpu_notice);

            // Parsed off the start-up path; users of the database wait for it
            // (`global_lens_db`).
            lens_correction::mark_lens_db_loading();
            {
                let app_handle = app_handle.clone();
                std::thread::spawn(move || {
                    let lens_db = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        lens_correction::load_lensfun_db(&app_handle)
                    }))
                    .unwrap_or_else(|_| {
                        log::error!("Loading the Lensfun database failed; lens profiles are unavailable.");
                        lens_correction::LensDatabase { cameras: Vec::new(), lenses: Vec::new(), mounts: Vec::new() }
                    });
                    lens_correction::set_global_lens_db(Arc::new(lens_db));
                });
            }

            #[cfg(target_os = "linux")]
            let mut webkit_dmabuf_forced = false;
            startup::apply_processing_backend(settings.processing_backend.as_deref());
            unsafe {

                #[cfg(target_os = "linux")]
                {
                    let compatibility_mode = settings.linux_gpu_optimization.unwrap_or(false);
                    if compatibility_mode {
                        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
                        std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
                        std::env::set_var("NODEVICE_SELECT", "1");
                    }
                    let nvidia_driver = std::fs::read_to_string("/sys/module/nvidia/version").ok();
                    if startup::force_webkit_dmabuf_renderer(
                        |name| std::env::var(name).ok(),
                        nvidia_driver.as_deref(),
                        compatibility_mode,
                    ) {
                        std::env::set_var("WEBKIT_FORCE_DMABUF_RENDERER", "1");
                        webkit_dmabuf_forced = true;
                    }
                }

                {
                    let resource_path = app_handle
                        .path()
                        .resolve("resources", tauri::path::BaseDirectory::Resource)
                        .unwrap_or_else(|_| {
                            panic!(
                                "{}",
                                startup::resource_dir_missing_message(
                                    std::env::current_exe().ok().as_deref(),
                                    None
                                )
                            )
                        });

                    rawtonic_gpu::dx12_compiler::set_bundled_dir(&resource_path);
                    let ort_library_name = {
                        #[cfg(target_os = "windows")]
                        { "onnxruntime.dll" }
                        #[cfg(target_os = "linux")]
                        { "libonnxruntime.so" }
                        #[cfg(target_os = "macos")]
                        { "libonnxruntime.dylib" }
                        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
                        { "libonnxruntime.so" }
                    };
                    let ort_library_path = resource_path.join(ort_library_name);
                    std::env::set_var("ORT_DYLIB_PATH", &ort_library_path);
                    cli_println!("Set ORT_DYLIB_PATH to: {}", ort_library_path.display());
                    ai_processing::configure_acceleration(
                        &app_handle,
                        &resource_path,
                        settings.ai_gpu.unwrap_or(true),
                    );
                }
            }

            startup::setup_logging(&app_handle, "app.log");
            #[cfg(windows)]
            if !is_headless {
                app_quit::set_shutdown_order();
            }
            memory_broker::enable_release_log();
            // What the start decided before the logger existed.
            for message in &startup_messages {
                log::warn!("{message}");
            }
            app_settings::log_load_warnings();
            if !is_headless {
                // Before the window and its webview: a cold start's first
                // Develop frame waits for the display variant this compiles.
                // A lost device is replaced while the app runs (DVL1).
                gpu_recovery::install(&app_handle);
                gpu_processing::start_early(&app_handle);
            }
            if !is_headless {
                contribute::start_usage_stats(&app_handle, settings.usage_stats.unwrap_or(false));
            }
            if let Some(record) = &crash_record {
                log::warn!(
                    "The previous run ended in a crash ({} at {}); its report waits for the user's review.",
                    record.crashed_on,
                    record.location
                );
            }
            for message in &carried_over.messages {
                log::info!("{message}");
            }
            #[cfg(target_os = "linux")]
            if webkit_dmabuf_forced {
                log::info!("NVIDIA driver on Wayland: WebKit's accelerated (DMA-BUF) renderer forced on.");
            }
            #[cfg(feature = "qa-control")]
            if !is_headless {
                qa_control::start(&app_handle);
            }
            #[cfg(target_os = "macos")]
            if !is_headless {
                // Dock Quit and log out wait for pending saves too.
                app_quit::hold_system_terminate(&app_handle);
            }
            if !is_headless {
                // Masking models: unloaded when idle or short of memory.
                ai_lifecycle::start(&app_handle);
                memory_broker::start(&app_handle);
                // GPU idle compiles: held while memory is short or an
                // export runs.
                memory_pressure::guard_idle_compiles(&app_handle);
                ai_lifecycle::release_for_cold_helper_compiles(&app_handle);
                export_processing::release_processor_under_pressure(&app_handle);
                // Before the first database: after a restart the old
                // instance may still be ending.
                #[cfg(windows)]
                restart_reopen::wait_for_old_instance(|name| std::env::var_os(name));
                // Roll back file operations a crash interrupted.
                interrupted_operations::start_up(&app_handle);
                file_operations::recover(&app_handle);
                export_queue::open(&app_handle);
            }

            if let Some(backend) = &settings.processing_backend
                && backend != "auto" {
                    log::info!("Applied processing backend setting: {}", backend);
                }

            #[cfg(target_os = "linux")]
            if settings.linux_gpu_optimization.unwrap_or(false) {
                log::info!("Applied Linux Compatibility Mode (forced software compositing).");
            } else {
                log::info!(
                    "Wayland Nvidia quirk status: {:?}",
                    tauri_plugin_wayland_nvidia_quirk::status()
                );
            }

            match launch_req {
                LaunchRequest::HeadlessExport(session) => {
                    let app_handle_clone = app_handle.clone();
                    tauri::async_runtime::spawn(async move {
                        match crate::export_processing::run_headless_export(session, app_handle_clone.clone()).await {
                            Ok(_) => {
                                cli_println!("Headless export completed successfully.");
                                app_handle_clone.exit(0);
                            }
                            Err(e) => {
                                cli_eprintln!("Headless export failed: {}", e);
                                app_handle_clone.exit(1);
                            }
                        }
                    });

                    return Ok(());
                }
                LaunchRequest::InvalidHeadless(_) => unreachable!("invalid headless arguments exit before app setup"),
                LaunchRequest::WarmGpuCache => unreachable!("the GPU warm-up returns before"),
                _ => {}
            }

            editor_preview::start_preview_worker(app_handle.clone());
            editor_preview::start_analytics_worker(app_handle.clone());
            scope_analytics::start_scope_analytics_worker(app_handle.clone());
            file_management::start_thumbnail_workers(app_handle.clone());
            file_management::start_metadata_workers(app_handle.clone());
            session_bridge::start_mount_watch(app_handle.clone());
            jxl_oxide::integration::register_image_decoding_hook();

            let window_cfg = app.config().app.windows.first().unwrap().clone();
            let decorations = settings.decorations.unwrap_or(window_cfg.decorations);
            #[cfg(target_os = "macos")]
            let _ = decorations;

            let main_window_cfg = app
                .config()
                .app
                .windows
                .iter()
                .find(|w| w.label == "main")
                .expect("Main window config not found")
                .clone();

            let mut window_builder = webview_args::from_config(app.handle(), &main_window_cfg)
                .unwrap();

            #[cfg(not(target_os = "macos"))]
            {
                window_builder = window_builder
                    .decorations(decorations)
                    // Preserve a usable viewer between the two tool panels.
                    .min_inner_size(startup::MIN_WINDOW_SIZE.0, startup::MIN_WINDOW_SIZE.1)
                    .visible(false);
            }

            #[cfg(target_os = "macos")]
            {
                // AppKit owns the window controls; the 42px session bar fills the
                // transparent titlebar. Keep its 92px CSS inset in sync with these controls.
                window_builder = window_builder
                    .decorations(true)
                    .title_bar_style(tauri::TitleBarStyle::Overlay)
                    .hidden_title(true)
                    .traffic_light_position(tauri::LogicalPosition::new(14.0, 21.0))
                    .visible(false);
            }

            contribute::note_phase("window");
            let window = window_builder.build().expect("Failed to build window");
            // Maximize onto the work area; the minimum never exceeds it.
            #[cfg(windows)]
            window_limits::install(&window, !decorations);
            #[cfg(windows)]
            app_quit::install_windows_session_quit(&window);
            #[cfg(all(feature = "performance-profiling", target_os = "macos"))]
            if let Ok(ns_window) = window.ns_window() {
                performance::log_display_refresh(ns_window);
            }

            {
                // The device and processor were started before the window
                // (`start_early`); presenting needs the window.
                #[cfg(not(target_os = "linux"))]
                {
                    // The window's display pipeline is the start's own.
                    let _start = rawtonic_runtime::driver_compile::start_work();
                    gpu_processing::attach_display(
                        &app.state::<state::gpu::GpuState>(),
                        app.handle(),
                    );
                }
                second_window::install(app.handle());
                second_window::restore(app.handle());

                if let Ok(config_dir) = app.path().app_config_dir() {
                    let path = config_dir.join("window_state.json");
                    if let Ok(contents) = std::fs::read_to_string(&path) {
                        if let Ok(state) = serde_json::from_str::<WindowState>(&contents) {
                            let monitor_bounds = startup::available_monitor_bounds(&window);
                            if startup::saved_window_state_is_usable(&state, &monitor_bounds) {
                                startup::restore_window_bounds(
                                    &window,
                                    &state,
                                    tauri::LogicalSize::new(
                                        main_window_cfg.width,
                                        main_window_cfg.height,
                                    ),
                                );
                            } else {
                                log::warn!(
                                    "Saved window state was unusable ({}x{} at {},{}), centering instead.",
                                    state.width,
                                    state.height,
                                    state.x,
                                    state.y
                                );
                                let _ = window.center();
                            }
                        } else {
                            let _ = window.center();
                        }
                    } else {
                        let _ = window.center();
                    }
                } else {
                    let _ = window.center();
                }

                #[cfg(not(target_os = "macos"))]
                if let Err(error) = window.set_min_size(Some(tauri::LogicalSize::new(
                    startup::MIN_WINDOW_SIZE.0, startup::MIN_WINDOW_SIZE.1,
                ))) {
                    log::warn!("Could not set the window minimum: {error}");
                }

                #[cfg(windows)]
                startup::keep_window_on_screen(&window, startup::MIN_WINDOW_SIZE);

                let window_failsafe = window.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                    if let Ok(false) = window_failsafe.is_visible() {
                        log::warn!(
                            "Frontend failed to report ready within timeout. Forcing window visibility."
                        );
                        let _ = window_failsafe.show();
                        #[cfg(not(target_os = "linux"))]
                        if let Ok(size) = window_failsafe.inner_size() {
                            gpu_processing::fit_shown_window(window_failsafe.app_handle(), size);
                        }
                        let _ = window_failsafe.set_focus();
                    }
                });

                // Written while the window changes and on quitting (window_state.rs).
                let window_state_path = app
                    .path()
                    .app_config_dir()
                    .ok()
                    .map(|dir| dir.join("window_state.json"));
                tauri::async_runtime::spawn(async move {
                    loop {
                        tokio::time::sleep(window_state::INTERVAL).await;
                        window_state::flush();
                        second_window::flush();
                    }
                });

                let normal_placement = std::sync::Mutex::new(
                    window_state_path.as_ref().and_then(|path| std::fs::read_to_string(path).ok())
                        .and_then(|json| serde_json::from_str::<WindowState>(&json).ok())
                );
                let window_for_handler = window.clone();

                window.on_window_event(move |event| match event {
                    tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Moved(_) => {
                        #[cfg(any(windows, target_os = "linux"))]
                        let maximized = window_for_handler.is_maximized().unwrap_or(false);
                        #[cfg(not(any(windows, target_os = "linux")))]
                        let maximized = false;

                        // Full screen is the photo-only view (F), which a
                        // start does not return to: the window keeps the
                        // size and place it had before.
                        if window_for_handler.is_minimized().unwrap_or(false)
                            || window_for_handler.is_fullscreen().unwrap_or(false)
                        {
                            return;
                        }

                        // Win32 MoveWindow can bypass the native tracking minimum.
                        #[cfg(windows)]
                        if !maximized
                            && let tauri::WindowEvent::Resized(size) = event
                        {
                            // WM_SIZE may arrive before IsZoomed changes. Check the
                            // settled native state before correcting a programmatic resize.
                            let expected = *size;
                            let window_for_handler = window_for_handler.clone();
                            tauri::async_runtime::spawn(async move {
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            if !startup::correct_normal_resize(
                                window_for_handler.is_maximized().unwrap_or(false),
                                window_for_handler.is_fullscreen().unwrap_or(false),
                                window_for_handler.is_minimized().unwrap_or(false),
                                expected, window_for_handler.inner_size().ok()) { return; }
                            let size = &expected;
                            let scale = window_for_handler.scale_factor().unwrap_or(1.0);
                            let logical = size.to_logical::<f64>(scale);
                            // Read the current settings on every resize: Preferences can change
                            // the interface size during this window's lifetime.
                            let ui_scale = crate::state::settings::current(window_for_handler.app_handle()).ui_scale.unwrap_or(1.0);
                            let available = window_for_handler.current_monitor().ok().flatten().map(|monitor| {
                                let outer = window_for_handler.outer_size().unwrap_or(*size);
                                let area = monitor.work_area().size;
                                ((area.width.saturating_sub(outer.width.saturating_sub(size.width))) as f64 / scale,
                                 (area.height.saturating_sub(outer.height.saturating_sub(size.height))) as f64 / scale)
                            }).unwrap_or((f64::INFINITY, f64::INFINITY));
                            let floor = startup::scaled_window_floor(ui_scale, available);
                            if let Some(minimum) = startup::minimum_window_size(logical.width, logical.height, floor) {
                                if window_limits::trace() {
                                    log::info!("window trace: resize {logical:?} below the floor {floor:?}, set to {minimum:?}");
                                }
                                let _ = window_for_handler.set_size(minimum);
                                startup::keep_window_on_screen(&window_for_handler, (0.0, 0.0));
                            }
                            });
                        }

                        let mut state = WindowState {
                            width: 1280,
                            height: 720,
                            x: 0,
                            y: 0,
                            maximized,
                            scale_factor: window_for_handler.scale_factor().ok(),
                            fullscreen: false,
                        };

                        if let Ok(position) = window_for_handler.outer_position() {
                            state.x = position.x;
                            state.y = position.y;
                        }

                        if !maximized
                            && let Ok(size) = window_for_handler.outer_size()
                            && size.width >= 800
                            && size.height >= 600
                        {
                            state.width = size.width;
                            state.height = size.height;
                        }

                        let mut normal = normal_placement.lock().unwrap_or_else(|e| e.into_inner());
                        #[cfg(windows)]
                        window_state::native_normal_placement(&window_for_handler, &mut state);
                        #[cfg(not(windows))]
                        window_state::retain_normal_placement(&mut state, &mut normal);
                        #[cfg(windows)]
                        { *normal = Some(state.clone()); }
                        if let Some(path) = &window_state_path {
                            window_state::note(path.clone(), state);
                        }
                    }
                    _ => {}
                });
            }

            crate::register_exit_handler();
            Ok(())
        })
        .manage(AppState::default())
        .manage(update_check::install::UpdateInstall::default())
        .manage(state::luts::LutState::default())
        .manage(state::settings::SettingsStore::default())
        .manage(state::develop::DevelopSession::default())
        .manage(state::thumbnails::ThumbnailState::default())
        .manage(state::ai::AiState::default())
        .manage(state::export::ExportState::default())
        .manage(state::startup::StartupState::default())
        .manage(state::library::LibraryState::default())
        .manage(state::merge::MergeState::default())
        .manage(state::gpu::GpuState::default())
        .manage(state::library_files::AlbumsStore::default())
        .manage(state::library_files::PresetsStore::default())
        .manage(state::library_files::LibraryQueue::default())
        .invoke_handler(tauri::generate_handler![
            window_customizer::set_window_full_screen,
            snap_layout::set_maximize_button_rect,
            window_limits::set_window_minimum,
            window_menu::show_window_menu,
            second_window::second_window_state,
            second_window::second_window_set_open,
            second_window::second_window_set_locked,
            second_window::second_window_set_zoom,
            second_window::second_window_follow,
            second_window::second_window_frames,
            session_bridge::session_create,
            snapshots::snapshots_list,
            snapshots::snapshot_create,
            snapshots::snapshot_rename,
            snapshots::snapshot_update,
            snapshots::snapshot_delete,
            snapshots::snapshot_thumbnail,
            session_bridge::library_copy,
            session_bridge::session_open,
            session_bridge::session_last,
            session_bridge::session_summary,
            session_bridge::session_pending_xmp,
            session_bridge::session_missed_duplicates,
            session_bridge::session_missed_merged_duplicates,
            session_bridge::session_write_pending_xmp,
            batch_journal::interrupted_batches,
            batch_journal::dismiss_interrupted_batch,
            session_bridge::session_ingest,
            session_bridge::session_naming_preview,
            session_bridge::session_ingest_scan,
            session_bridge::catalog_add_folder_scan,
            session_bridge::session_ingest_thumbnail,
            session_bridge::session_ingest_preview,
            session_bridge::session_ingest_capture_info,
            session_bridge::session_ingest_capture_times,
            session_bridge::session_ingest_full_preview,
            session_bridge::session_ingest_full_size,
            session_bridge::session_ingest_full_region,
            session_bridge::session_ingest_full_region_cancel,
            session_bridge::session_ingest_cards,
            session_bridge::session_eject_card,
            session_bridge::session_cancel_ingest,
            session_bridge::session_ingest_jobs,
            session_bridge::session_ingest_resume,
            session_bridge::session_ingest_forget,
            session_bridge::session_set_flag,
            session_bridge::session_has_assets,
            session_bridge::session_last_directory,
            session_bridge::session_all_text_metadata,
            session_bridge::session_set_text_metadata,
            session_bridge::session_albums,
            session_bridge::session_create_album,
            session_bridge::session_move_album,
            session_bridge::session_rename_album,
            session_bridge::session_delete_album,
            session_bridge::session_album_add,
            session_bridge::session_album_remove,
            session_bridge::session_album_paths,
            library_search::session_search,
            library_search::session_paths_as_listed,
            library_search::session_facets,
            library_search::session_keywords_declared,
            library_search::session_keyword_declare,
            library_search::session_keywords_declared_apply,
            library_search::session_keywords_declared_rename,
            library_search::session_keywords_declared_delete,
            library_search::session_keyword_copies,
            library_search::session_create_smart_album,
            library_search::session_set_smart_album_rules,
            session_bridge::session_offline,
            xmp_review::session_xmp_check,
            xmp_review::session_xmp_review,
            xmp_review::session_xmp_resolve,
            xmp_review::session_xmp_undo,
            session_bridge::session_relink,
            session_bridge::session_relink_folder,
            folder_sync::folder_sync_scan,
            folder_sync::folder_sync_cancel,
            folder_sync::folder_sync_apply,
            folder_sync::session_previous_import,
            session_bridge::catalog_folders,
            session_bridge::session_flags,
            editor_preview::apply_adjustments,
            gpu_processing::sample_preview_color,
            gpu_processing::sample_preview_patch,
            scope_view::follow_scope_reference_moves,
            scope_view::sample_scope_points,
            scope_view::sample_scope_reference_point,
            scope_view::set_scope_reference,
            scope_view::set_scope_view,
            editor_preview::sample_curve_input,
            editor_preview::sample_levels_input,
            editor_preview::sample_mixer_input,
            editor_preview::sample_color_range_input,
            editor_preview::sample_color_range_result,
            editor_preview::levels_input_histogram,
            profile_thumbnails::profile_thumbnails,
            profile_thumbnails::cancel_profile_thumbnails,
            profile_thumbnails::preset_thumbnails,
            profile_thumbnails::cancel_preset_thumbnails,
            gpu_processing::sample_preview_white_balance,
            gpu_processing::sample_preview_grey_world,
            editor_preview::generate_preview_for_path,
            multi_view::render_browser_view,
            multi_view::release_browser_cell_region,
            editor_preview::generate_uncropped_preview,
            startup::get_log_file_path,
            gpu_processing::gpu_start_error,
            gpu_processing::gpu_backend_status,
            gpu_processing::gpu_backend_use_automatic,
            gpu_processing::gpu_first_display_ready,
            gpu_processing::gpu_compiling,
            startup::frontend_log,
            collage::save_collage,
            proof_sheet::proof_sheet_preview,
            proof_sheet::queue_proof_sheet,
            merges::merge_photos,
            merges::save_merge,
            merges::refinish_merge,
            merges::discard_merge,
            app_quit::quit_saving,
            app_quit::finish_quit,
            app_quit::cancel_quit,
            app_menu::set_app_menu,
            app_menu::set_app_menu_state,
            app_menu::app_menu_text_action,
            keyboard_layout::keyboard_layout,
            lut_processing::load_and_parse_lut,
            camera_profile::import_camera_profile,
            recipe_frame::undecided_frame_move,
            recipe_frame::installed_selection_models,
            camera_profile::list_camera_profiles,
            camera_profile::white_balance_info,
            develop_defaults::develop_defaults_for,
            camera_profile::white_balance_from_sample,
            bw_auto::auto_gray_mix,
            preset_converter::place_lightroom_masks,
            preset_converter::place_lightroom_retouch,
            red_eye::detect_red_eye,
            red_eye::red_eyes_shown,
            red_eye::red_eye_point,
            spot_removal::find_spot_source,
            mask_generation::warp_drawn_shape,
            spot_removal::find_another_spot_source,
            spot_removal::visualize_spots,
            spot_removal::find_dust,
            spot_removal::sync_dust_spots,
            auto_white_balance::auto_white_balance_for,
            lut_processing::list_luts,
            legal::third_party_licenses,
            lut_processing::import_luts,
            lut_processing::remove_lut,
            startup::frontend_ready,
            startup::launch_path_is_directory,
            startup::launch_path_is_photo,
            startup::launch_path_library,
            editor_preview::cancel_thumbnail_generation,
            editor_preview::update_wgpu_transform,
            camera_preview::show_camera_preview,
            camera_preview::hide_camera_preview,
            editor_preview::render_split_before,
            editor_preview::prewarm_mask_source,
            cache_utils::clear_image_caches,
            storage::storage_usage,
            storage::storage_touch_thumbnails,
            file_management::restore_thumbnail,
            storage::storage_cancel_scan,
            storage::storage_clear,
            storage::storage_apply_limits,
            update_check::check_updates,
            update_check::updates_managed_by_flatpak,
            update_check::install::update_download,
            update_check::install::update_cancel_download,
            update_check::install::update_install,
            privacy_notice::privacy_notice_pending,
            privacy_notice::privacy_notice_acknowledge,
            contribute::contribution_app_info,
            contribute::contribution_available,
            contribute::contribution_prepare,
            contribute::contribution_send,
            contribute::contribution_delete,
            contribute::problem_report_context,
            contribute::problem_report_screenshot,
            contribute::crash_reports_pending,
            contribute::crash_report_mark_asked,
            contribute::crash_report_remove,
            contribute::crash_reports_set_enabled,
            contribute::usage_stats_set_enabled,
            monitor_profile::monitor_profile_status,
            monitor_profile::monitor_profile_choose,
            contribute::usage_stats_note_tools,
            contribute::usage_stats_preview,
            app_settings::command::load_settings,
            app_settings::save_settings,
            ai_commands::generate_ai_depth_mask,
            file_management::delete_files_from_disk,
            file_management::delete_files_with_associated,
            file_management::shared_trash_refusal,
            library_removal::library_remove_photos,
            library_removal::library_set_removed,
            ai_commands::generate_ai_subject_mask,
            ai_commands::precompute_ai_subject_mask,
            ai_commands::prefetch_low_peak_subject,
            ai_commands::precompute_ai_foreground_mask,
            ai_commands::precompute_ai_sky_mask,
            ai_commands::admit_ai_ahead_work,
            super_resolution::prepare_super_resolution,
            ai_commands::preload_ai_mask_models,
            ai_commands::warm_up_ai_mask_models,
            ai_lifecycle::unload_ai_models,
            ai_lifecycle::note_ai_mask_use,
            ai_lifecycle::note_ai_masking_tools,
            ai_commands::generate_ai_foreground_mask,
            ai_commands::generate_ai_sky_mask,
            ai_commands::generate_ai_landscape_mask,
            ai_commands::detect_landscape_parts,
            ai_commands::generate_relight_depth,
            ai_commands::load_relight_pattern,
            ai_commands::cancel_ai_task,
            ai_faces::detect_people,
            content_search::start_content_index,
            content_search::stop_content_index,
            content_search::content_search_status,
            content_search::content_search_download,
            content_search::content_search_rank,
            face_eyes::start_eye_check,
            face_eyes::stop_eye_check,
            model_cancel::cancel_model_download,
            face_eyes::photo_eyes,
            face_eyes::photo_eye_summaries,
            face_eyes::set_face_eyes,
            face_eyes::face_eye_crops,
            face_eyes::face_boxes_shown,
            ai_faces::generate_ai_people_mask,
            ai_faces::analyze_face_retouch,
            ai_faces::apply_face_retouch_to_paths,
            inpainting::invoke_generative_replace_with_mask_def,
            image_loader::load_image,
            image_loader::apply_ai_denoise,
            ai_denoise::ai_denoise_default_quality,
            ai_denoise::ai_denoise_full_memory,
            ai_denoise::ai_denoise_full_on_cpu,
            ai_denoise::raw_sensor_kind,
            image_loader::load_embedded_preview,
            export_processing::export_images,
            export_processing::export_images_batch,
            export_processing::save_as_target_stamp,
            export_collisions::plan_export_collisions,
            export_processing::export_naming_preview,
            provenance::provenance_identity,
            provenance::generate_provenance_identity,
            provenance::import_provenance_certificate,
            provenance::remove_provenance_identity,
            provenance::export_provenance_preview,
            export_processing::cancel_export,
            export_processing::estimate_export_sizes,
            export_processing::list_font_families,
            image_processing::calculate_auto_adjustments,
            mask_generation::generate_mask_overlay,
            mask_generation::sample_luma_range,
            mask_generation::generate_mask_thumbnails,
            file_management::update_exif_fields,
            capture_time::capture_time_preview,
            capture_time::capture_time_plan,
            capture_time::capture_time_apply,
            stacks::stacks_list,
            stacks::stacks_group,
            stacks::stacks_unstack,
            stacks::stacks_remove,
            stacks::stacks_move_to_top,
            stacks::stacks_split,
            stacks::stacks_move,
            stacks::stacks_set_collapsed,
            stacks::stacks_restore,
            stacks::stacks_auto_plan,
            stacks::stacks_auto_apply,
            duplicates::duplicates_start,
            duplicates::duplicates_cancel,
            duplicates::duplicates_groups,
            duplicates::duplicates_confirm,
            file_management::file_size,
            file_management::get_supported_file_types,
            file_management::read_exif_for_paths,
            library_listing::begin_image_listing,
            library_listing::next_image_listing_page,
            library_listing::cancel_image_listing,
            file_management::get_folder_tree,
            file_management::get_folder_children,
            file_management::get_pinned_folder_trees,
            file_management::update_thumbnail_queue,
            file_management::create_folder,
            file_management::delete_folder,
            file_operations::undo_file_operation,
            file_operations::redo_file_operation,
            running_operations::running_file_operations,
            interrupted_operations::take_interrupted_operations,
            file_operations::session_trash_contents,
            file_operations::empty_session_trash,
            file_operations::stop_file_operation,
            file_operations::trash_kept_copy,
            export_queue::export_queue_jobs,
            hot_folder::hot_folder_start,
            library_import::library_import_preview,
            library_import::library_import,
            library_import::library_apply_source_geometry,
            hot_folder::hot_folder_stop,
            hot_folder::hot_folder_suspend,
            hot_folder::hot_folder_resume,
            export_queue::export_queue_resume,
            export_queue::export_queue_remove,
            export_queue::export_queue_items,
            export_queue::export_queue_pause,
            export_queue::export_queue_cancel,
            export_queue::export_queue_hold,
            file_management::copy_files,
            file_management::move_files,
            file_management::plan_move_files,
            file_management::move_folder,
            file_management::plan_move_folder,
            session_move::move_session,
            session_folders::session_folders,
            session_folders::session_usable_folder,
            session_folders::session_set_folder,
            session_folders::session_move_folder_contents,
            catalog_subset::library_export_catalog,
            catalog_subset::library_export_catalog_cancel,
            catalog_subset::library_export_catalog_owned,
            catalog_subset::library_import_catalog_review,
            catalog_subset::library_import_catalog,
            catalog_subset::library_import_catalog_cancel,
            catalog_subset::library_import_catalog_travel,
            file_management::rename_folder,
            file_management::rename_files,
            file_management::preview_rename,
            file_management::duplicate_file,
            file_management::show_in_finder,
            open_with::open_with_apps,
            open_with::open_with_describe,
            open_with::open_with_pick,
            open_with::edit_with_apps,
            open_with::open_with_open,
            open_with::open_with_prefs,
            open_with::edit_with_set_recipe,
            open_with::edit_with_set_program_settings,
            open_with::edit_with_start,
            open_with::edit_with_finish,
            open_with::edit_with_interrupted,
            file_management::save_metadata_and_update_thumbnail,
            file_management::apply_adjustments_to_paths,
            selection_queue::queue_selections,
            selection_queue::adopt_selections,
            file_management::load_metadata,
            file_management::keep_damaged_edits,
            file_management::load_presets,
            file_management::load_builtin_presets,
            file_management::save_presets,
            file_management::reset_adjustments_for_paths,
            file_management::apply_auto_lens_correction_to_paths,
            file_management::resolve_pasted_lens,
            file_management::apply_auto_adjustments_to_paths,
            file_management::set_recipe_values,
            file_management::replace_recipes,
            series_match::analyze_series_match,
            series_match::cancel_series_match,
            series_match::clear_series_match_cache,
            file_management::handle_import_presets_from_file,
            file_management::handle_import_legacy_presets_from_file,
            file_management::handle_import_presets_from_files,
            file_management::handle_export_presets_to_file,
            file_management::clear_all_sidecars,
            file_management::set_color_label_for_paths,
            file_management::set_rating_for_paths,
            file_management::restore_culling,
            file_management::create_virtual_copy,
            file_management::get_albums,
            file_management::add_to_album,
            file_management::library_change,
            file_management::library_flush,
            file_management::get_album_images,
            tagging::start_background_indexing,
            tagging::clear_ai_tags,
            tagging::clear_all_tags,
            tagging::add_tag_for_paths,
            tagging::remove_tag_for_paths,
            tagging::rename_keyword_for_paths,
            tagging::delete_keyword_for_paths,
            tagging::restore_keywords,
            culling::cull_suggestions,
            culling::cull_dismiss,
            lens_correction::get_lensfun_makers,
            embedded_lens::get_camera_lens_profile,
            camera_crop::get_camera_crops,
            upright::calculate_upright,
            auto_straighten::calculate_auto_straighten,
            image_loader::load_image_proxy,
            editor_preview::activate_photo,
            multi_view::set_multi_view,
            multi_view::prepare_multi_view_stand_ins,
            multi_view::set_multi_view_zoom,
            multi_view::set_multi_view_live,
            proxy_worker::prepare_preview_proxies,
            embedded_still::prepare_embedded_stills,
            proxy_worker::build_previews,
            proxy_worker::stop_preview_build,
            proxy_worker::preview_build_progress,
            proxy_worker::discard_previews,
            proxy_worker::apply_preview_limits,
            lens_correction::get_lensfun_lenses_for_maker,
            lens_correction::autodetect_lens,
            lens_correction::get_lens_distortion_params,
            negative::analyze_negative,
            negative::analyze_negative_at_path,
            negative::sample_film_base,
            camera_tethering::tether_cameras,
            camera_tethering::tether_connect,
            camera_tethering::tether_disconnect,
            camera_tethering::tether_status,
            camera_tethering::tether_settings,
            camera_tethering::tether_set_setting,
            camera_tethering::tether_capture,
            camera_tethering::tether_autofocus,
            camera_tethering::tether_live_view,
            camera_tethering::tether_live_view_frame,
            camera_tethering::tether_next_capture,
            guided_perspective::calculate_guided_perspective,
            guided_perspective::calculate_manual_transform,
        ])
        .build(context)
        .expect("error while building tauri application")
        .run(#[allow(unused_variables)] |app_handle, event| {
            match event {
                #[cfg(target_os = "macos")]
				tauri::RunEvent::Opened { urls } => {
				    if let Some(url) = urls.first()
				        && let Ok(path) = url.to_file_path()
				        && let Some(path_str) = path.to_str()
				    {
				        let startup_state = app_handle.state::<state::startup::StartupState>();

				        if startup_state
				            .window_setup_complete
				            .load(std::sync::atomic::Ordering::Relaxed)
				        {
				            if let Some(window) = app_handle.get_webview_window("main") {
				                let _ = window.unminimize();
				                let _ = window.show();
				                let _ = window.set_focus();
				            }

				            log::info!("macOS runtime open: Opening {}.", path_str);

				            emit_launch_request(
				                app_handle,
				                LaunchRequest::OpenFile(path_str.to_string()),
				            );
				        } else {
				            *state::lock::lock_recover(&startup_state.initial_file_path) =
				                Some(path_str.to_string());

				            log::info!(
				                "macOS initial open: Stored path {} for later.",
				                path_str
				            );
				        }
				    }
				}
                // Closing and quitting reach this only after the editor
                // saved its pending edits (app_quit.rs).
                tauri::RunEvent::ExitRequested { api, code, .. } => {
                    api.prevent_exit();
                    // A GPU check of an AI model running in the background
                    // stops without a verdict.
                    rawtonic_onnx::stop_checks();
                    contribute::clean_exit();
                    window_state::flush();
                    second_window::flush();
                    startup::flush_logs();
                    let exit_code = if app_quit::is_restart(code) {
                        app_quit::start_new_instance(app_handle);
                        // A failed restart logs its error; write it out too.
                        startup::flush_logs();
                        0
                    } else {
                        code.unwrap_or(0)
                    };

                    // libc exit handlers can tear down the GPU driver while
                    // its resources are still being dropped on worker threads.
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    unsafe { libc::_exit(exit_code); }

                    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                    std::process::exit(exit_code);
                }
                tauri::RunEvent::Exit => {
                    rawtonic_onnx::stop_checks();
                    contribute::clean_exit();
                    window_state::flush();
                    second_window::flush();
                    startup::flush_logs();
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    unsafe { libc::_exit(0); }

                    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                    std::process::exit(0);
                }
                _ => {}
            }
        });
}

#[cfg(test)]
mod main_stack_tests {
    /// The build script's Windows main-thread stack is the render stack.
    #[test]
    fn the_main_thread_stack_is_the_render_stack() {
        assert_eq!(
            env!("RAWTONIC_MAIN_STACK_SIZE").parse::<usize>().unwrap(),
            rawtonic_runtime::RENDER_STACK_SIZE
        );
    }
}
