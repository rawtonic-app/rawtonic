//! Desktop glue for `rawtonic_gpu::gpu_processing` (ADR 0009): the window
//! surface, the processors and the context kept in `GpuState`, and the Tauri
//! commands stay here; the pipeline lives in the GPU crate.
pub use rawtonic_gpu::gpu_processing::*;

use std::sync::Arc;

use image::DynamicImage;
use tauri::Manager;

use crate::app_state::AppState;
use crate::state::develop::DevelopSession;
use crate::state::gpu::GpuState;
use crate::state::lock::lock_recover;

/// The program version the app's pipeline cache file is named for
/// (`rawtonic_gpu::pipeline_cache`); the idle compile helper names its file
/// the same way (`gpu_idle_helper`), so the app finds it.
pub const PIPELINE_CACHE_BUILD: &str = env!("CARGO_PKG_VERSION");

/// The processing context, created on first use. It is made without the
/// window (the device and the first display variant start before the window
/// exists, `start_early`); `attach_display` adds the window surface.
pub fn get_or_init_gpu_context(
    gpu: &GpuState,
    app_handle: &tauri::AppHandle,
) -> Result<GpuContext, String> {
    let mut context_lock = gpu.context_slot();
    if let Some(context) = &*context_lock {
        return Ok(context.clone());
    }
    let first_start = gpu.initial_context_start.get().is_none();
    let (context, instance, adapter) =
        start_with_initial_verdict(&gpu.initial_context_start, || {
            create_context(gpu, app_handle, None).or_else(|error| {
                // Only a window's run has the flag file.
                let flag = gpu.crash_flag_path().filter(|_| first_start);
                retry_left_out(
                    gpu,
                    flag.as_deref().and_then(std::path::Path::parent),
                    rawtonic_gpu::device_start::usable_backends(),
                    error,
                    || create_context(gpu, app_handle, None),
                )
            })
        })?;
    *lock_recover(&gpu.adapter) = Some((instance, adapter));
    *context_lock = Some(context.clone());
    drop(context_lock);
    if !first_start {
        crate::gpu_recovery::graphics_started(app_handle);
    }
    Ok(context)
}

/// Backend selection already attempts its fallbacks. Remember a failed
/// first start under the context lock so later previews take the degraded
/// path. Once a device has started, device-loss recovery can retry as usual.
fn start_with_initial_verdict<T>(
    initial: &std::sync::OnceLock<Result<(), String>>,
    start: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    match initial.get() {
        Some(Err(error)) => Err(error.clone()),
        Some(Ok(())) => start(),
        None => {
            let result = start();
            let _ = initial.set(result.as_ref().map(|_| ()).map_err(String::clone));
            result
        }
    }
}

/// A window's first device start failed with `error`: where the start guard
/// left backends out after a crash, they are tried now, once
/// (`gpu_start_guard::begin_retry_in_start`). It runs under the context
/// lock, before the start's verdict is kept: whoever waits for the context
/// gets this outcome, never the first failure. When it succeeds the start
/// has nothing to tell; the left-out backends are then the ones this run
/// uses.
fn retry_left_out<T>(
    gpu: &GpuState,
    config_dir: Option<&std::path::Path>,
    usable: wgpu::Backends,
    error: String,
    start: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let left_out = gpu.avoid_backends();
    let Some(config_dir) = config_dir.filter(|_| !left_out.is_empty()) else {
        return Err(error);
    };
    match crate::gpu_start_guard::begin_retry_in_start(config_dir, left_out) {
        Ok(true) => {}
        Ok(false) => return Err(error),
        Err(unsaved) => {
            log::warn!("Could not save the GPU start state: {unsaved}");
            return Err(error);
        }
    }
    let names = crate::gpu_start_guard::names(left_out);
    log::warn!("{error}. Trying {names}, left out after a crash, again in this start.");
    let notice = gpu.start_notice();
    gpu.set_start_guard(usable - left_out, None);
    start().map_err(|again| {
        gpu.set_start_guard(left_out, notice);
        format!("{error}; {names} tried again: {again}")
    })
}

/// Starts the device, the processor and with it the RAW default display
/// variant on their own thread, before the window and its webview exist:
/// on a cold driver shader cache the first Develop frame waits for that
/// compile (11.7 s on NVIDIA/Windows; notes: benchmark-results/
/// windows-gpu-vfio-2026-10-30/COLD-START-OPTIONS.md, B2).
pub fn start_early(app_handle: &tauri::AppHandle) {
    let app_handle = app_handle.clone();
    let spawned = std::thread::Builder::new()
        .name("gpu-start".into())
        .stack_size(rawtonic_runtime::RENDER_STACK_SIZE)
        .spawn(move || {
            // The start's own work: its driver compiles, and those of the
            // compile threads it starts, are the start's (`gpu_start_guard`);
            // a photo opened with the app compiles on other threads.
            let _start = rawtonic_runtime::driver_compile::start_work();
            let gpu = app_handle.state::<GpuState>();
            match get_or_init_gpu_context(&gpu, &app_handle) {
                // A window whose adapter cannot present replaces the context
                // while it holds the processor slot (`attach_display`): no
                // processor for the replaced device.
                Ok(context) => {
                    // The first processor's compile is part of the start: a
                    // driver that crashes compiling it is left out next time.
                    let flag = gpu.crash_flag_path();
                    let backend = lock_recover(&gpu.adapter)
                        .as_ref()
                        .map(|(_, adapter)| wgpu::Backends::from(adapter.get_info().backend));
                    if let (Some(flag), Some(backend)) = (&flag, backend) {
                        crate::gpu_start_guard::write_flag(
                            flag,
                            backend,
                            crate::gpu_start_guard::COMPILE_STAGE,
                        );
                        #[cfg(feature = "qa-control")]
                        crate::qa_crash::at("gpu-compile");
                    }
                    prewarm_gpu_processor_if(&gpu.processor, &context, || is_current(&gpu, &context));
                    compile_ahead_for_new_raw(&gpu.processor, &app_handle);
                    // Up to the first display variant (at most 30 s); the
                    // compiles after it keep the flag while they run
                    // (`gpu_start_guard::set_flag_path`).
                    after_first_display_variant();
                    finish_gpu_start(
                        flag.as_deref(),
                        context.device.adapter_info().backend,
                        wait_for_first_display_variant,
                        || {
                            lock_recover(&gpu.processor).as_ref().is_some_and(|state| {
                                state.processor.first_display_variant_compiled()
                            })
                        },
                        || is_current(&gpu, &context),
                    );
                }
                Err(error) => {
                    log::error!(
                        "GPU pre-initialization failed (editing and thumbnails may be degraded): {}",
                        error
                    );
                    record_start_error(&gpu, &app_handle, error);
                    // A window's start that left backends out after a crash
                    // and could start none of the others: the next start
                    // tries them again instead of staying without a GPU.
                    if !gpu.avoid_backends().is_empty()
                        && let Some(config_dir) =
                            gpu.crash_flag_path().as_deref().and_then(std::path::Path::parent)
                    {
                        crate::gpu_start_guard::note_fallback_failed(config_dir);
                    }
                    // Nothing to wait for.
                    first_display_variant_settled();
                }
            }
        });
    if let Err(error) = spawned {
        log::warn!("GPU start thread unavailable: {error}");
    }
}

/// Completes the window's start after the initial display-variant wait.
fn finish_gpu_start(
    flag: Option<&std::path::Path>,
    backend: wgpu::Backend,
    wait: impl FnOnce(std::time::Duration) -> bool,
    compiled: impl FnOnce() -> bool,
    current: impl FnOnce() -> bool,
) {
    let Some(flag) = flag else {
        return;
    };
    crate::gpu_start_guard::clear_flag(flag);
    let Some(config_dir) = flag.parent() else {
        return;
    };
    let path = crate::gpu_start_guard::state_path(config_dir);
    match crate::gpu_start_guard::note_backend_started(&path, backend, || {
        wait(std::time::Duration::from_secs(15 * 60)) && compiled() && current()
    }) {
        Ok(true) => log::info!(
            "GPU fallback cleared for {} after a successful start.",
            backend.to_str()
        ),
        Ok(false) => {}
        Err(error) => log::warn!("Could not save the GPU start state: {error}"),
    }
}

/// Under a compile limit (AMD's Windows Vulkan driver), starts the idle
/// compiles of a new RAW edit with the app instead of after the first photo
/// is shown (`GpuProcessor::compile_ahead_for_new_raw`): on a computer's
/// first session the Basic panel's variant compiles while the photographer
/// is still in the Library (G76/COLD).
fn compile_ahead_for_new_raw(slot: &GpuProcessorSlot, app_handle: &tauri::AppHandle) {
    let look = crate::image_processing::resolve_tonemapper_override_from_handle(app_handle, true);
    let processor = match slot.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    // It only plans and starts threads: nothing here waits for a compile.
    if let Some(state) = processor.as_ref() {
        state.processor.compile_ahead_for_new_raw(look);
    }
}

/// Records why the GPU did not start, for the window (`gpu_start_error`):
/// without it no photo can be developed.
fn record_start_error(gpu: &GpuState, app_handle: &tauri::AppHandle, error: String) {
    use tauri::Emitter;
    // Stored first: a window that asks after missing the event finds it.
    gpu.set_start_error(error.clone());
    let _ = app_handle.emit("gpu-start-failed", &error);
}

/// The reason the GPU did not start, if it did not: the window shows it
/// (it may load after the `gpu-start-failed` event).
#[tauri::command]
pub fn gpu_start_error(gpu: tauri::State<'_, GpuState>) -> Option<String> {
    gpu.start_error()
}

/// The processing backend as the window shows it: the one in use, and
/// what the start guard left out after a crash (`gpu_start_guard`).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuBackendStatus {
    /// The backend the GPU runs on ("vulkan"), once it started.
    in_use: Option<String>,
    adapter: Option<String>,
    /// "clean", "fellBack", "retrying" or "kept".
    step: crate::gpu_start_guard::Step,
    /// Left out after a crash (comma list), and the newest crash.
    avoided: String,
    crashed: String,
    crashed_on: Option<String>,
    /// Kept at the first crash, without a retry (`GuardState::kept_at_once`).
    kept_at_once: bool,
    /// The start left backends out and none of the others started: the
    /// next start tries the left-out ones again (`GuardState::fallback_failed`).
    fallback_failed: bool,
    /// What this start tells about it, once.
    notice: Option<crate::gpu_start_guard::Notice>,
}

fn gpu_backend_status_blocking(app_handle: &tauri::AppHandle) -> Result<GpuBackendStatus, String> {
    let gpu = app_handle.state::<GpuState>();
    // Waits (at most 20 s) for the start thread's device or its failure;
    // never starts one itself.
    let waited = std::time::Instant::now();
    while gpu.context().is_none()
        && gpu.start_error().is_none()
        && waited.elapsed() < std::time::Duration::from_secs(20)
    {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let info = lock_recover(&gpu.adapter)
        .as_ref()
        .map(|(_, adapter)| adapter.get_info());
    let config_dir = app_handle
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?;
    let state =
        crate::gpu_start_guard::read_state(&crate::gpu_start_guard::state_path(&config_dir));
    Ok(GpuBackendStatus {
        in_use: info.as_ref().map(|info| info.backend.to_str().to_string()),
        adapter: info.map(|info| info.name),
        step: state.step,
        avoided: state.avoid,
        crashed: state.crashed,
        crashed_on: state.crashed_on,
        kept_at_once: state.kept_at_once,
        // This start's own failure counts before `note_fallback_failed` saved it.
        fallback_failed: state.fallback_failed
            || (gpu.start_error().is_some() && !gpu.avoid_backends().is_empty()),
        notice: gpu.start_notice(),
    })
}

#[tauri::command]
pub async fn gpu_backend_status(app_handle: tauri::AppHandle) -> Result<GpuBackendStatus, String> {
    tauri::async_runtime::spawn_blocking(move || gpu_backend_status_blocking(&app_handle))
        .await
        .map_err(|e| e.to_string())?
}

/// "Use automatic again": nothing is left out from the next start on (the
/// window sets the preference to Auto and offers the relaunch).
#[tauri::command]
pub async fn gpu_backend_use_automatic(app_handle: tauri::AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let config_dir = app_handle
            .path()
            .app_config_dir()
            .map_err(|e| e.to_string())?;
        let path = crate::gpu_start_guard::state_path(&config_dir);
        crate::gpu_start_guard::reset_state(&path)?;
        log::info!("GPU backends left out after a crash: cleared (Use automatic again).");
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Resolves once the start's RAW default display variant has compiled (or
/// the GPU did not start): the window shows "Preparing graphics" in the
/// activity centre while it waits, the visible form of the first start's
/// shader compile (G76: no installer compiles ahead any more). `false`
/// when the GPU did not start, or after 15 minutes without the variant.
#[tauri::command]
pub async fn gpu_first_display_ready(app_handle: tauri::AppHandle) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let ready = wait_for_first_display_variant(std::time::Duration::from_secs(15 * 60))
            && app_handle.state::<GpuState>().start_error().is_none();
        // QA reads the window's "Graphics prepared" moment from the log.
        log::info!("Graphics prepared: first display variant ready = {ready}");
        ready
    })
    .await
    .map_err(|e| e.to_string())
}

/// Holds optional start-up work (background library passes, model
/// warm-ups) until the RAW default display variant is compiled, for at most
/// 30 s: a cold start's first Develop frame waits for that compile.
pub fn after_first_display_variant() {
    wait_for_first_display_variant(std::time::Duration::from_secs(30));
}

/// A sharpening view asked for while its variant compiled showed the photo:
/// the editor renders it again once the variant is ready (every preview
/// path, native display or readback).
pub fn notify_sharpen_view_ready(app_handle: &tauri::AppHandle) {
    let app_handle = app_handle.clone();
    rawtonic_gpu::gpu_processing::on_sharpen_view_ready(move || {
        use tauri::Emitter;
        let _ = app_handle.emit("sharpen-view-ready", ());
    });
}

/// Tells the window when something the photographer asked for (a frame, Auto,
/// an export) starts and stops waiting for a shader compile (`gpu-compiling`,
/// true or false), so it shows "Preparing graphics" instead of a panel that
/// looks dead (WFQ: 65–90 s per compile on a Radeon 680M). `gpu_compiling`
/// answers a window that starts listening during such a wait.
pub fn notify_compile_awaited(app_handle: &tauri::AppHandle) {
    let app_handle = app_handle.clone();
    rawtonic_gpu::gpu_processing::on_compile_awaited(move |waits| {
        use tauri::Emitter;
        let _ = app_handle.emit("gpu-compiling", waits);
    });
}

/// Under a compile limit holds the AI models' GPU checks while a shader
/// compile waits or runs, idle compiles included: a check runs a model on
/// the CPU and on the GPU, and on a Radeon 680M one ran 59 s beside the
/// Glow compile, which took 66 s instead of ~42 s at 11.7 GB with Memory
/// pressure Critical (G76/WSMOKE14). A running check stops and runs again
/// when the app is idle. Without a compile limit compiles are short and
/// nothing is held.
pub fn hold_ai_checks_during_compiles() {
    static HELD: std::sync::Mutex<Option<rawtonic_onnx::ChecksHeld>> = std::sync::Mutex::new(None);
    rawtonic_gpu::gpu_processing::on_compile_work(|working| {
        let mut held = lock_recover(&HELD);
        if !working {
            *held = None;
        } else if rawtonic_gpu::gpu_processing::compiles_limited() && held.is_none() {
            *held = Some(rawtonic_onnx::hold_checks());
        }
    });
}

#[tauri::command]
pub fn gpu_compiling() -> bool {
    rawtonic_gpu::gpu_processing::compile_awaited()
}

/// Presents onto the main window: its surface on the context's adapter, or,
/// where that adapter cannot present to it, a new context from an adapter
/// that can (the processor of the old one is dropped).
#[cfg(not(target_os = "linux"))]
pub fn attach_display(gpu: &GpuState, app_handle: &tauri::AppHandle) {
    let settings = crate::state::settings::current(app_handle);
    if !settings.use_wgpu_renderer.unwrap_or(true) {
        return;
    }
    let Some(window) = app_handle.get_webview_window("main") else {
        return;
    };
    // Waits for a context the start thread is creating.
    let context = match get_or_init_gpu_context(gpu, app_handle) {
        Ok(context) => context,
        Err(error) => {
            log::warn!(
                "GPU pre-initialization failed (editing and thumbnails may be degraded): {error}"
            );
            return;
        }
    };
    let Some((instance, adapter)) = lock_recover(&gpu.adapter).clone() else {
        return;
    };
    let surface = match instance.create_surface(window.clone()) {
        Ok(surface) => surface,
        Err(error) => {
            log::warn!("Failed to create surface, falling back to compute-only: {error}");
            return;
        }
    };
    if adapter.is_surface_supported(&surface) {
        match configure_display(&context.device, &adapter, surface, &window) {
            Ok(display) => {
                *context.display.lock().unwrap_or_else(|e| e.into_inner()) = Some(display);
                crate::monitor_profile::display_created(app_handle, "main");
            }
            Err(error) => log::warn!("Window display unavailable, compute-only: {error}"),
        }
        return;
    }
    log::warn!("The GPU adapter cannot present to the window; choosing one that can.");
    // No render may use the old processor with the new context.
    let mut processor = gpu.processor.lock().unwrap_or_else(|e| e.into_inner());
    let mut context_lock = gpu.context_lock();
    *processor = None;
    drop(surface);
    match create_context(gpu, app_handle, Some(&window)) {
        Ok((context, instance, adapter)) => {
            *lock_recover(&gpu.adapter) = Some((instance, adapter));
            *context_lock = Some(context.clone());
            crate::monitor_profile::display_created(app_handle, "main");
            let app_handle = app_handle.clone();
            // At start, the start's own processor (`start_work`).
            let start_work = rawtonic_runtime::driver_compile::in_start_work();
            rawtonic_runtime::spawn_render_thread("gpu-prewarm", move || {
                let _start = start_work.then(rawtonic_runtime::driver_compile::start_work);
                let gpu = app_handle.state::<GpuState>();
                prewarm_gpu_processor_if(&gpu.processor, &context, || is_current(&gpu, &context));
            });
        }
        Err(error) => {
            *context_lock = None;
            log::warn!("GPU initialization with the window failed: {error}");
        }
    }
}

/// Whether `context` is the app's processing context (not one replaced by
/// `attach_display`).
fn is_current(gpu: &GpuState, context: &GpuContext) -> bool {
    gpu.context()
        .is_some_and(|current| Arc::ptr_eq(&current.device, &context.device))
}

/// A device on the high-performance adapter (one that can present to
/// `window` when given), with that window's display. The backend falls back
/// when the device cannot be created (`rawtonic_gpu::device_start`).
fn create_context(
    gpu: &GpuState,
    app_handle: &tauri::AppHandle,
    #[allow(unused_variables)] window: Option<&tauri::WebviewWindow>,
) -> Result<(GpuContext, wgpu::Instance, wgpu::Adapter), String> {
    // The flag names each step and its backends with this process's id: a
    // crash leaves it for the next start (`gpu_start_guard`), and another
    // process starting meanwhile does not take it for one.
    let flag_path = gpu.crash_flag_path();
    let remove_flag = || {
        if let Some(p) = &flag_path {
            crate::gpu_start_guard::clear_flag(p);
        }
    };
    let on_step = |step: rawtonic_gpu::device_start::StartStep| {
        use rawtonic_gpu::device_start::StartStep;
        let Some(p) = &flag_path else { return };
        let (backends, stage) = match step {
            StartStep::Adapter(backends) => (backends, "adapter"),
            StartStep::Device(backend) => (wgpu::Backends::from(backend), "device"),
        };
        crate::gpu_start_guard::write_flag(p, backends, stage);
        #[cfg(feature = "qa-control")]
        crate::qa_crash::at(&format!("gpu-{stage}"));
    };

    let started = rawtonic_gpu::device_start::start_device(
        |instance| {
            #[cfg(not(target_os = "linux"))]
            if let Some(window) = window {
                return instance.create_surface(window.clone()).ok();
            }
            #[cfg(target_os = "linux")]
            let _ = instance;
            None
        },
        gpu.avoid_backends(),
        on_step,
    )
    .inspect_err(|_| remove_flag())?;
    let rawtonic_gpu::device_start::StartedDevice {
        instance,
        adapter,
        surface,
        device,
        queue,
    } = started;

    let info = adapter.get_info();
    log_adapter(&info);
    crate::contribute::note_gpu(&info);
    // An integrated GPU works in the system's memory, which bounds how much
    // large previews keep between frames.
    rawtonic_gpu::gpu_processing::set_shared_memory(
        if info.device_type == wgpu::DeviceType::IntegratedGpu {
            crate::memory_pressure::total_memory()
        } else {
            0
        },
    );
    // An integrated GPU shares the system's memory: where its shader
    // compiles run under a limit (AMD's Windows Vulkan driver), the AI
    // models' GPU check alone took a 15 GB Radeon 680M laptop to 10.6 GB
    // with memory pressure, and the GPU was slower than the CPU every time
    // (G76/WSMOKE15). The models stay on the CPU there.
    if info.device_type == wgpu::DeviceType::IntegratedGpu
        && rawtonic_gpu::gpu_processing::compiles_limited()
    {
        rawtonic_onnx::keep_models_on_cpu(&format!(
            "{} is an integrated GPU whose shader compiles run under a limit",
            info.name
        ));
        // And a network on the CPU never runs beside an idle compile: both
        // take the same memory (G76/WSMOKE20: 8.25-8.5 GB together).
        rawtonic_gpu::memory_turns::enable();
    }
    let limits = adapter.limits();

    device.on_uncaptured_error(Arc::new(|err: wgpu::Error| {
        log::error!("[wgpu-error] {}", err);
    }));

    // The device's step ends; its compiles keep the flag while they run.
    if let Some(p) = &flag_path {
        crate::gpu_start_guard::device_started(p, wgpu::Backends::from(info.backend));
    }

    if let Ok(cache_dir) = app_handle.path().app_cache_dir() {
        rawtonic_gpu::pipeline_cache::open(
            &device,
            &info,
            &cache_dir.join("gpu-pipelines"),
            PIPELINE_CACHE_BUILD,
        );
    }

    #[cfg(not(target_os = "linux"))]
    let display_opt = match (surface, window) {
        (Some(surface), Some(window)) => {
            Some(configure_display(&device, &adapter, surface, window)?)
        }
        (None, Some(_)) => {
            log::warn!("Failed to create surface, falling back to compute-only");
            None
        }
        _ => None,
    };

    #[cfg(target_os = "linux")]
    let display_opt = {
        drop(surface);
        None
    };

    // Display frames are encoded in the space the window layer is tagged with.
    let display_space = if cfg!(target_os = "macos") {
        rawtonic_engine::output_color_space::OutputColorSpace::DisplayP3
    } else {
        rawtonic_engine::output_color_space::OutputColorSpace::Srgb
    };
    let new_context = GpuContext {
        device,
        queue: Arc::new(queue),
        limits,
        display: Arc::new(std::sync::Mutex::new(display_opt)),
        display_space,
    };
    crate::gpu_demosaic::register(new_context.device.clone(), new_context.queue.clone());
    rawtonic_engine::edge_fringe::gpu::register(
        new_context.device.clone(),
        new_context.queue.clone(),
    );
    Ok((new_context, instance, adapter))
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn configure_display(
    device: &wgpu::Device,
    adapter: &wgpu::Adapter,
    surface: wgpu::Surface<'static>,
    window: &tauri::WebviewWindow,
) -> Result<WgpuDisplay, String> {
    let swapchain_caps = surface.get_capabilities(adapter);
    let swapchain_format = swapchain_caps
        .formats
        .iter()
        .copied()
        .find(|f| !f.is_srgb())
        .unwrap_or(swapchain_caps.formats[0]);

    let alpha_mode = if cfg!(target_os = "windows")
        && swapchain_caps
            .alpha_modes
            .contains(&wgpu::CompositeAlphaMode::Opaque)
    {
        wgpu::CompositeAlphaMode::Opaque
    } else if swapchain_caps
        .alpha_modes
        .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
    {
        wgpu::CompositeAlphaMode::PreMultiplied
    } else if swapchain_caps
        .alpha_modes
        .contains(&wgpu::CompositeAlphaMode::PostMultiplied)
    {
        wgpu::CompositeAlphaMode::PostMultiplied
    } else {
        swapchain_caps.alpha_modes[0]
    };

    // macOS: present without waiting for vsync. Frames are presented once
    // per preview job, not in a loop, and the window server still
    // composites whole frames. With FIFO about one live frame in eleven
    // waited ~26 ms for a free drawable while the previous ones queued for
    // vsync. Elsewhere immediate presentation can tear, so FIFO stays.
    let present_mode = if cfg!(target_os = "macos")
        && swapchain_caps
            .present_modes
            .contains(&wgpu::PresentMode::Immediate)
    {
        wgpu::PresentMode::Immediate
    } else {
        wgpu::PresentMode::Fifo
    };

    let size = window
        .inner_size()
        .unwrap_or(tauri::PhysicalSize::new(1280, 720));
    let config = wgpu::SurfaceConfiguration {
        width: size.width.max(1),
        height: size.height.max(1),
        format: swapchain_format,
        color_space: display_surface_color_space(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        present_mode,
        alpha_mode,
        view_formats: vec![],
        // Three drawables. Two would save one window-sized buffer (about
        // 80 MB at 6K) but made live brush frames wait for a free one.
        desired_maximum_frame_latency: 2,
    };
    surface.configure(device, &config);

    WgpuDisplay::new(device, surface, config)
}

/// Why the main window's surface changes size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceChange {
    /// The window was resized (its size in points changed).
    Resized,
    /// Its scale factor changed at the same size in points
    /// (`WgpuDisplay::rescale`).
    Rescaled,
}

/// The surface size for the main window's `event`, or None when the event
/// does not change it. A changed scale factor comes alone on macOS (tao
/// sends no Resized with it): the surface must follow it too, or it stays
/// at the size of the factor before (DSHOTG4: made while the window was
/// hidden at factor 1, the photograph showed at twice its place).
pub fn surface_change(event: &tauri::WindowEvent) -> Option<(u32, u32, SurfaceChange)> {
    match event {
        tauri::WindowEvent::Resized(size) => {
            Some((size.width, size.height, SurfaceChange::Resized))
        }
        tauri::WindowEvent::ScaleFactorChanged { new_inner_size, .. } => Some((
            new_inner_size.width,
            new_inner_size.height,
            SurfaceChange::Rescaled,
        )),
        _ => None,
    }
}

/// The newest surface size and why, in one atomic word (width in the high
/// half, height and the change in the low half), so a waiting resize
/// never reads the size of one event with the change of another.
fn pack_surface_size(width: u32, height: u32, change: SurfaceChange) -> u64 {
    let rescaled = u64::from(change == SurfaceChange::Rescaled);
    (u64::from(width) << 32) | (u64::from(height.min(u32::MAX >> 1)) << 1) | rescaled
}

fn unpack_surface_size(packed: u64) -> (u32, u32, SurfaceChange) {
    let change = if packed & 1 == 1 {
        SurfaceChange::Rescaled
    } else {
        SurfaceChange::Resized
    };
    ((packed >> 32) as u32, (packed as u32) >> 1, change)
}

/// Fits the window surface to a window now `width` × `height` device pixels.
/// While a frame or placement holds the display, the resize waits for it on
/// a worker (the main thread must not block) and then takes the newest size:
/// the window's last resize event — the end of a zoom animation — is never
/// dropped, which left the photograph on a surface of an earlier size.
/// After a new scale factor (`change` Rescaled) the placement is kept
/// (`WgpuDisplay::rescale`).
pub fn resize_display(
    gpu: &GpuState,
    context: GpuContext,
    width: u32,
    height: u32,
    change: SurfaceChange,
) {
    use std::sync::atomic::Ordering;
    #[cfg(feature = "performance-profiling")]
    log::info!(
        "[PERF] {}",
        serde_json::json!({
            "stage": "display_resize_event",
            "epoch_ms": crate::performance::epoch_ms(),
            "size": [width, height],
            "rescaled": change == SurfaceChange::Rescaled
        })
    );
    let window_size = Arc::clone(&gpu.window_size);
    window_size.store(pack_surface_size(width, height, change), Ordering::SeqCst);
    let apply = move |display: &mut Option<WgpuDisplay>, context: &GpuContext| {
        let (width, height, change) = unpack_surface_size(window_size.load(Ordering::SeqCst));
        let Some(display) = display.as_mut() else {
            return;
        };
        if (display.config.width, display.config.height) != (width.max(1), height.max(1)) {
            match change {
                SurfaceChange::Resized => {
                    display.resize(&context.device, &context.queue, width, height)
                }
                SurfaceChange::Rescaled => {
                    display.rescale(&context.device, &context.queue, width, height)
                }
            }
        } else {
            // The same size again (macOS repeats the final size when a full
            // screen animation ends): a placement dropped meanwhile is drawn.
            display.redraw_missed(&context.device, &context.queue);
        }
    };
    if on_display(context, apply) {
        #[cfg(feature = "performance-profiling")]
        log::info!(
            "[PERF] {}",
            serde_json::json!({ "stage": "display_resize_deferred", "size": [width, height] })
        );
    }
}

/// The main window was just shown: its surface, made while it was hidden,
/// takes the size the window has now. A hidden macOS window reads scale
/// factor 1; shown on a Retina display it is at 2, and tao may report that
/// before the listener runs or not at all (DSHOTG4). Same size: nothing
/// changes but a missed draw is made.
#[cfg(not(target_os = "linux"))]
pub fn fit_shown_window(app_handle: &tauri::AppHandle, size: tauri::PhysicalSize<u32>) {
    let gpu = app_handle.state::<GpuState>();
    let Some(context) = gpu.context() else {
        return;
    };
    resize_display(
        &gpu,
        context,
        size.width,
        size.height,
        SurfaceChange::Rescaled,
    );
}

/// The main window is visible again (macOS: its occlusion state changed to
/// visible, as at the end of a full screen animation): a draw that found no
/// drawable while it was hidden is made now, so the screen shows the last
/// placement (FSZ2: leaving the photo-only full screen left the photograph
/// at an earlier, larger size).
#[cfg(target_os = "macos")]
pub fn redraw_missed_present(context: GpuContext) {
    on_display(context, |display, context| {
        if let Some(display) = display.as_mut()
            && display.redraw_missed(&context.device, &context.queue)
        {
            #[cfg(feature = "performance-profiling")]
            log::info!(
                "[PERF] {}",
                serde_json::json!({
                    "stage": "display_redrawn_when_visible",
                    "epoch_ms": crate::performance::epoch_ms()
                })
            );
        }
    });
}

/// Runs `apply` on the display now, or, while a frame or placement holds
/// it, on a worker once it is free (the main thread must not block; the
/// work then takes the newest state). Whether it was deferred.
fn on_display(
    context: GpuContext,
    apply: impl FnOnce(&mut Option<WgpuDisplay>, &GpuContext) + Send + 'static,
) -> bool {
    let apply = match context.display.try_lock() {
        Ok(mut display) => {
            apply(&mut display, &context);
            return false;
        }
        Err(std::sync::TryLockError::Poisoned(e)) => {
            apply(&mut e.into_inner(), &context);
            return false;
        }
        Err(std::sync::TryLockError::WouldBlock) => apply,
    };
    tauri::async_runtime::spawn_blocking(move || {
        let mut display = context.display.lock().unwrap_or_else(|e| e.into_inner());
        apply(&mut display, &context);
    });
    true
}

/// Builds the processing pipelines ahead of the first render (shader
/// compilation: seconds on a cold driver cache), so an export overlaps it
/// with decoding. A processor that already exists
/// is kept; the render path creates one itself if this has not finished.
pub fn prewarm_gpu_processor(slot: &GpuProcessorSlot, context: &GpuContext) {
    prewarm_gpu_processor_if(slot, context, || true);
}

/// [`prewarm_gpu_processor`] when `current` still holds once the slot is
/// taken and found empty. (An export's prewarm takes its memory first:
/// `export_processing::make_export_processor`.)
fn prewarm_gpu_processor_if(
    slot: &GpuProcessorSlot,
    context: &GpuContext,
    current: impl FnOnce() -> bool,
) {
    fill_slot_if(slot, true, current, || processor_ahead(slot, context));
}

/// A processor for `slot` made ahead of its first render, at the size the
/// render makes it (`lock_processor`); `None` when it could not be made
/// (the render then tries again and reports why).
pub(crate) fn processor_ahead(
    slot: &GpuProcessorSlot,
    context: &GpuContext,
) -> Option<crate::app_state::GpuProcessorState> {
    let max_dim = context.limits.max_texture_dimension_2d;
    match create_processor(slot, context, max_dim, max_dim) {
        Ok(processor) => Some(crate::app_state::GpuProcessorState {
            processor,
            width: max_dim,
            height: max_dim,
        }),
        Err(error) => {
            log::warn!("GPU processor prewarm failed: {error}");
            first_display_variant_settled();
            None
        }
    }
}

/// Puts what `make` makes into `slot` when the slot, once taken, holds
/// nothing and `current` still holds; the slot stays taken meanwhile, so
/// a render waits for it rather than making its own. Unless `wait`, a slot
/// another thread holds is left as it is: a render uses the processor in
/// it, or one is being made.
pub(crate) fn fill_slot_if<T>(
    slot: &ProcessorSlot<Option<T>>,
    wait: bool,
    current: impl FnOnce() -> bool,
    make: impl FnOnce() -> Option<T>,
) {
    use std::sync::TryLockError;
    let taken = if wait {
        slot.lock().map_err(TryLockError::from)
    } else {
        slot.try_lock()
    };
    let mut held = match taken {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    if held.is_none() && current() {
        *held = make();
    }
}

pub fn process_and_get_dynamic_image(
    context: &GpuContext,
    gpu: &GpuState,
    develop: &DevelopSession,
    base_image: &DynamicImage,
    transform_hash: u64,
    request: RenderRequest,
    caller_id: &str,
) -> Result<DynamicImage, String> {
    process_and_get_dynamic_image_inner(
        context,
        &gpu.processor,
        &develop.gpu_image_cache,
        RenderSource::Image {
            image: base_image,
            transform_hash,
        },
        request,
        caller_id,
        RenderOutputPrecision::EightBit,
        false,
        None,
        None,
        ReadbackShader::Export,
    )
}

/// CPU readback with the display shader variants; see [`ReadbackShader::Display`].
#[allow(clippy::too_many_arguments)]
pub fn process_and_get_dynamic_image_with_display_shader(
    context: &GpuContext,
    gpu: &GpuState,
    develop: &DevelopSession,
    base_image: &DynamicImage,
    transform_hash: u64,
    request: RenderRequest,
    caller_id: &str,
    check: Option<&PreviewCheck>,
) -> Result<DynamicImage, String> {
    process_and_get_dynamic_image_inner(
        context,
        &gpu.processor,
        &develop.gpu_image_cache,
        RenderSource::Image {
            image: base_image,
            transform_hash,
        },
        request,
        caller_id,
        RenderOutputPrecision::EightBit,
        false,
        None,
        None,
        check.map_or(ReadbackShader::Display, ReadbackShader::Checked),
    )
}

/// CPU readback with the display arithmetic and the foreground preview's
/// retained intermediates (blurs, masks); see [`ReadbackShader::Preview`].
/// For small samples of the shown preview's base, never for exports.
#[allow(clippy::too_many_arguments)]
pub fn process_and_get_dynamic_image_with_preview_shader(
    context: &GpuContext,
    gpu: &GpuState,
    develop: &DevelopSession,
    base_image: &DynamicImage,
    transform_hash: u64,
    request: RenderRequest,
    caller_id: &str,
    pipeline_pin: Option<&PreviewPipelinePin>,
) -> Result<DynamicImage, String> {
    process_and_get_dynamic_image_inner(
        context,
        &gpu.processor,
        &develop.gpu_image_cache,
        RenderSource::Image {
            image: base_image,
            transform_hash,
        },
        request,
        caller_id,
        RenderOutputPrecision::EightBit,
        false,
        None,
        None,
        pipeline_pin.map_or(ReadbackShader::Preview, ReadbackShader::PreviewPinned),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn process_and_get_dynamic_image_with_precision(
    context: &GpuContext,
    gpu: &GpuState,
    develop: &DevelopSession,
    base_image: &DynamicImage,
    transform_hash: u64,
    request: RenderRequest,
    caller_id: &str,
    output_precision: RenderOutputPrecision,
) -> Result<DynamicImage, String> {
    process_and_get_dynamic_image_inner(
        context,
        &gpu.processor,
        &develop.gpu_image_cache,
        RenderSource::Image {
            image: base_image,
            transform_hash,
        },
        request,
        caller_id,
        output_precision,
        false,
        None,
        None,
        ReadbackShader::Export,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn process_and_get_dynamic_image_with_analytics(
    context: &GpuContext,
    gpu: &GpuState,
    develop: &DevelopSession,
    base_image: &DynamicImage,
    transform_hash: u64,
    request: RenderRequest,
    caller_id: &str,
    output_to_display: bool,
    analytics_config: Option<crate::app_state::AnalyticsConfig>,
    display_identity: Option<DisplayFrameIdentity>,
    check: Option<&PreviewCheck>,
) -> Result<DynamicImage, String> {
    let readback_shader = if let Some(check) = check {
        ReadbackShader::Checked(check)
    } else if !output_to_display {
        // The browser preview reads analytics from the 8-bit preview pass.
        ReadbackShader::Preview
    } else {
        ReadbackShader::Export
    };
    process_and_get_dynamic_image_inner(
        context,
        &gpu.processor,
        &develop.gpu_image_cache,
        RenderSource::Image {
            image: base_image,
            transform_hash,
        },
        request,
        caller_id,
        RenderOutputPrecision::EightBit,
        output_to_display,
        analytics_config,
        display_identity,
        readback_shader,
    )
}

/// Mean linear RGB of the preview's input around a point, before any
/// adjustment (exposure, white balance, tone): what the shader's white balance
/// multiplies. Values are scene-linear for RAW and linearised sRGB otherwise.
pub(crate) fn mean_linear_rgb(
    image: &DynamicImage,
    is_raw: bool,
    x: f64,
    y: f64,
) -> Option<[f64; 3]> {
    let roi = preview_sample_roi(image.width(), image.height(), x, y)?;
    linear_mean(&image.crop_imm(roi.x, roi.y, roi.width, roi.height), is_raw)
}

/// Mean linear RGB of the whole preview input (grey world): what Auto white
/// balance neutralises for files without a camera calibration.
fn grey_world_rgb(image: &DynamicImage, is_raw: bool) -> Option<[f64; 3]> {
    linear_mean(&crate::image_processing::thumbnail(image, 512, 512), is_raw)
}

fn linear_mean(image: &DynamicImage, is_raw: bool) -> Option<[f64; 3]> {
    let patch = image.to_rgb32f();
    let count = patch.pixels().len();
    if count == 0 {
        return None;
    }
    let linear = |value: f32| -> f64 {
        let value = value as f64;
        if is_raw {
            value
        } else if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let mut sums = [0f64; 3];
    for pixel in patch.pixels() {
        for channel in 0..3 {
            sums[channel] += linear(pixel[channel]);
        }
    }
    Some(sums.map(|sum| sum / count as f64))
}

/// The cached preview base of `path` (and whether it is a RAW), or `None`
/// when no current preview exists or when `js_adjustments` names a transform
/// or negative conversion that does not match the cached preview base.
fn current_preview_base(
    state: &AppState,
    develop: &DevelopSession,
    path: &str,
    js_adjustments: Option<&serde_json::Value>,
) -> Option<(Arc<DynamicImage>, bool)> {
    let (source, is_raw, decode) = {
        let original = state
            .source
            .original_image
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let image = original.as_ref().filter(|image| image.path == path)?;
        (Arc::clone(&image.image), image.is_raw, image.decode)
    };
    let expected_hash = js_adjustments.map(|recipe| {
        let mut normalized = recipe.clone();
        crate::adjustment_utils::normalize_editor_recipe(develop, &mut normalized);
        (
            rawtonic_engine::cache_utils::calculate_transform_hash(&normalized),
            rawtonic_engine::negative::is_active(&normalized),
        )
    });
    if let Some((_, want_negative)) = expected_hash
        && is_raw
        && decode.is_some_and(|variant| variant.raw_transmission != want_negative)
    {
        return None;
    }
    develop
        .cached_preview
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
        .filter(|preview| preview.source.ptr_eq(&Arc::downgrade(&source)))
        .filter(|preview| expected_hash.is_none_or(|(hash, _)| preview.transform_hash == hash))
        .map(|preview| (Arc::clone(&preview.image), is_raw))
}

/// The white balance picker's sample: [`mean_linear_rgb`] of the cached
/// preview base of `path`, or `None` when no current preview exists (or when
/// the preview's transform/negative conversion does not match `js_adjustments`).
#[tauri::command]
pub async fn sample_preview_white_balance(
    path: String,
    normalized_x: f64,
    normalized_y: f64,
    js_adjustments: Option<serde_json::Value>,
    app_handle: tauri::AppHandle,
) -> Result<Option<[f64; 3]>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.state::<AppState>();
        let develop = app_handle.state::<DevelopSession>();
        Ok(
            current_preview_base(&state, &develop, &path, js_adjustments.as_ref()).and_then(
                |(image, is_raw)| mean_linear_rgb(&image, is_raw, normalized_x, normalized_y),
            ),
        )
    })
    .await
    .map_err(|error| format!("White balance sampling task failed: {error}"))?
}

/// Auto white balance's sample for files without a camera calibration (and for
/// film negatives): [`grey_world_rgb`] of the cached preview base of `path`,
/// validated against `js_adjustments` when provided.
#[tauri::command]
pub async fn sample_preview_grey_world(
    path: String,
    js_adjustments: Option<serde_json::Value>,
    app_handle: tauri::AppHandle,
) -> Result<Option<[f64; 3]>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.state::<AppState>();
        let develop = app_handle.state::<DevelopSession>();
        Ok(
            current_preview_base(&state, &develop, &path, js_adjustments.as_ref())
                .and_then(|(image, is_raw)| grey_world_rgb(&image, is_raw)),
        )
    })
    .await
    .map_err(|error| format!("Auto white balance sampling task failed: {error}"))?
}

/// `sample` on the GPU processor for the shown frame of `path`, or `None`
/// when the photograph, its load or its render changed meanwhile.
fn sample_current_frame<T>(
    state: &AppState,
    gpu: &GpuState,
    path: &str,
    sample: impl FnOnce(&GpuProcessor, &Arc<DynamicImage>, usize, usize) -> Result<Option<T>, String>,
) -> Result<Option<T>, String> {
    use std::sync::atomic::Ordering;
    let load = state.source.load_image_generation.load(Ordering::SeqCst);
    let render = state.preview.preview_generation.load(Ordering::SeqCst);
    let source = state
        .source
        .original_image
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
        .filter(|image| image.path == path)
        .map(|image| Arc::clone(&image.image));
    let Some(source) = source else {
        return Ok(None);
    };
    let sampled = {
        let processor = gpu
            .processor
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let Some(processor) = processor.as_ref() else {
            return Ok(None);
        };
        sample(&processor.processor, &source, load, render)?
    };
    if load != state.source.load_image_generation.load(Ordering::SeqCst)
        || render != state.preview.preview_generation.load(Ordering::SeqCst)
    {
        return Ok(None);
    }
    let still_current = state
        .source
        .original_image
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
        .is_some_and(|image| image.path == path && Arc::ptr_eq(&image.image, &source));
    Ok(if still_current { sampled } else { None })
}

#[tauri::command]
pub async fn sample_preview_color(
    path: String,
    normalized_x: f64,
    normalized_y: f64,
    app_handle: tauri::AppHandle,
) -> Result<Option<[f64; 3]>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.state::<AppState>();
        sample_current_frame(
            &state,
            &app_handle.state::<GpuState>(),
            &path,
            |processor, source, load, render| {
                processor.sample_display_color(
                    &path,
                    source,
                    load,
                    render,
                    normalized_x,
                    normalized_y,
                )
            },
        )
    })
    .await
    .map_err(|error| format!("Preview color sampling task failed: {error}"))?
}

/// [`DisplayPatch`] for the webview.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewPatch {
    column: u32,
    row: u32,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    center: [u32; 2],
    mean: Option<[f64; 3]>,
    frame: [u32; 2],
}

/// The picker loupe's and the pointer readout's sample: the shown frame's
/// 11 × 11 display pixels around a point ([`GpuProcessor::sample_display_patch`]);
/// `mean` is exactly what [`sample_preview_color`] returns there.
#[tauri::command]
pub async fn sample_preview_patch(
    path: String,
    normalized_x: f64,
    normalized_y: f64,
    app_handle: tauri::AppHandle,
) -> Result<Option<PreviewPatch>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(feature = "performance-profiling")]
        let started = std::time::Instant::now();
        let state = app_handle.state::<AppState>();
        let patch = sample_current_frame(
            &state,
            &app_handle.state::<GpuState>(),
            &path,
            |processor, source, load, render| {
                processor.sample_display_patch(
                    &path,
                    source,
                    load,
                    render,
                    normalized_x,
                    normalized_y,
                )
            },
        )?;
        #[cfg(feature = "performance-profiling")]
        log::info!(
            "[PERF] {}",
            serde_json::json!({
                "stage": "preview_patch_sample",
                "micros": started.elapsed().as_micros() as u64,
                "sampled": patch.is_some(),
                "frame": patch.as_ref().map(|patch| patch.frame),
            })
        );
        Ok(patch.map(|patch| PreviewPatch {
            column: patch.column,
            row: patch.row,
            width: patch.width,
            height: patch.height,
            pixels: patch.pixels,
            center: patch.center,
            mean: patch.mean,
            frame: patch.frame,
        }))
    })
    .await
    .map_err(|error| format!("Preview patch sampling task failed: {error}"))?
}

/// Display frames are encoded in Display P3 (D65 primaries, sRGB curve) on
/// macOS, so colours beyond sRGB reach a wide-gamut panel. Tagging the Metal
/// layer as Display P3 makes Core Animation convert the values to the
/// display's colour space (sRGB monitors included), as WebKit does for the
/// interface. wgpu sets the tag on every `configure` (resizes included);
/// `Srgb` would set an explicit `nil`, which turns matching off on macOS 26
/// (measured: sRGB 200,100,50 appeared as 215,93,31 on the P3 panel), while
/// a layer whose colour space was never set is matched as sRGB. Elsewhere
/// frames are sRGB, as `GpuContext::display_space` says.
#[cfg(not(target_os = "linux"))]
fn display_surface_color_space() -> wgpu::SurfaceColorSpace {
    if cfg!(target_os = "macos") {
        wgpu::SurfaceColorSpace::DisplayP3
    } else {
        wgpu::SurfaceColorSpace::Srgb
    }
}

#[cfg(test)]
mod preview_readback_tests {
    use super::*;

    #[test]
    fn browser_preview_reads_back_picture_and_analytics() {
        let Ok(context) = GpuContext::headless() else {
            return;
        };
        let gpu = GpuState::default();
        let develop = DevelopSession::default();
        let (width, height) = (32, 24);
        let source = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            width,
            height,
            image::Rgb([90, 120, 150]),
        ));

        // The caller label is used for logging. Changing it must not choose
        // a different pipeline for the same browser preview.
        for caller in ["apply_adjustments", "browser_preview_test"] {
            let (tx, rx) = std::sync::mpsc::channel();
            let rendered = process_and_get_dynamic_image_with_analytics(
                &context,
                &gpu,
                &develop,
                &source,
                1,
                RenderRequest {
                    adjustments: Default::default(),
                    mask_bitmaps: &[],
                    lut: None,
                    roi: None,
                },
                caller,
                false,
                Some(AnalyticsConfig {
                    path: String::new(),
                    compute_waveform: false,
                    active_waveform_channel: None,
                    interactive: false,
                    sender: AnalyticsSink::ClipMarks(tx),
                    generation: 1,
                    also_clipped: Default::default(),
                    layer_masks: Default::default(),
                    also_clipped_layers: Default::default(),
                    crop_edit: false,
                }),
                None,
                None,
            )
            .unwrap_or_else(|error| panic!("{caller}: {error}"));
            assert_eq!((rendered.width(), rendered.height()), (width, height));
            let marks = rx.try_recv().expect("clipping marks from the preview");
            assert_eq!(marks.per_pixel.len(), (width * height) as usize);
        }
    }
}

#[cfg(test)]
mod wb_sampler_tests {
    use super::*;
    use crate::state::develop::CachedPreview;
    use crate::state::source::LoadedImage;

    #[test]
    fn current_preview_base_rejects_stale_preview_when_negative_changes() {
        let state = AppState::default();
        let develop = DevelopSession::default();
        let source = Arc::new(DynamicImage::new_rgb32f(16, 16));
        let preview_img = Arc::new(DynamicImage::new_rgb32f(16, 16));
        let path = "/tmp/neg.raf";

        let base_recipe = serde_json::json!({});
        let mut neg_recipe = serde_json::json!({
            "negative": {
                "version": 1,
                "enabled": true,
                "type": "color",
                "base": [0.7, 0.4, 0.2],
                "highlight": [0.07, 0.04, 0.02]
            }
        });
        let mut base_norm = base_recipe.clone();
        crate::adjustment_utils::normalize_editor_recipe(&develop, &mut base_norm);
        let base_hash = rawtonic_engine::cache_utils::calculate_transform_hash(&base_norm);

        *state.source.original_image.lock().unwrap() = Some(LoadedImage {
            path: path.into(),
            image: Arc::clone(&source),
            is_raw: true,
            decode: Some(crate::image_loader::DecodeVariant::default()),
            preview_decode: None,
            ai_denoise: None,
            decoder: None,
            measures: None,
        });
        *develop.cached_preview.lock().unwrap() = Some(CachedPreview {
            source: Arc::downgrade(&source),
            image: Arc::clone(&preview_img),
            small_image: None,
            transform_hash: base_hash,
            scale: 1.0,
            unscaled_crop_offset: (0.0, 0.0),
            preview_dim: 16,
            interactive_divisor: 1.0,
            interim: false,
            draft: false,
            preparation_key: 0,
            measures: None,
        });

        // Matching non-negative recipe hits the cached preview.
        assert!(current_preview_base(&state, &develop, path, Some(&base_recipe)).is_some());
        // Enabling Negative rejects the stale non-negative preview (both hash and raw_transmission).
        assert!(current_preview_base(&state, &develop, path, Some(&neg_recipe)).is_none());

        // Switching to a raw_transmission decode + matching negative preview hash accepts it.
        let mut neg_norm = neg_recipe.clone();
        crate::adjustment_utils::normalize_editor_recipe(&develop, &mut neg_norm);
        let neg_hash = rawtonic_engine::cache_utils::calculate_transform_hash(&neg_norm);
        state
            .source
            .original_image
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .decode = Some(crate::image_loader::DecodeVariant {
            raw_transmission: true,
            ..Default::default()
        });
        develop
            .cached_preview
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .transform_hash = neg_hash;
        assert!(current_preview_base(&state, &develop, path, Some(&neg_recipe)).is_some());

        // Changing a negative parameter rejects the previous conversion's preview.
        neg_recipe["negative"]["exposure"] = serde_json::json!(1.0);
        assert!(current_preview_base(&state, &develop, path, Some(&neg_recipe)).is_none());
    }
}

#[cfg(test)]
mod surface_change_tests {
    use super::{SurfaceChange, pack_surface_size, surface_change, unpack_surface_size};

    #[test]
    fn a_new_scale_factor_alone_brings_the_surface_to_it() {
        // DSHOTG4: made hidden at factor 1 (1000 × 600 points = px), shown
        // on a Retina display at factor 2. tao reports only the new factor,
        // no Resized: the surface must still go to 2000 × 1200 px, keeping
        // the webview's placement (Rescaled), not the 1× size. (tauri's
        // ScaleFactorChanged cannot be built outside tauri: the size it
        // carries is built here as tao computes it, and goes through the
        // word a waiting resize reads.)
        let logical = tauri::LogicalSize::new(1000.0, 600.0);
        let hidden: tauri::PhysicalSize<u32> = logical.to_physical(1.0);
        let shown: tauri::PhysicalSize<u32> = logical.to_physical(2.0);
        assert_eq!((hidden.width, hidden.height), (1000, 600));
        assert_eq!(
            unpack_surface_size(pack_surface_size(
                shown.width,
                shown.height,
                SurfaceChange::Rescaled
            )),
            (2000, 1200, SurfaceChange::Rescaled)
        );
        let resized = tauri::WindowEvent::Resized(tauri::PhysicalSize::new(2200, 1200));
        assert_eq!(
            surface_change(&resized),
            Some((2200, 1200, SurfaceChange::Resized))
        );
        assert_eq!(surface_change(&tauri::WindowEvent::Focused(true)), None);
    }

    #[test]
    fn a_waiting_resize_reads_size_and_change_of_one_event() {
        for (width, height, change) in [
            (2000, 1200, SurfaceChange::Rescaled),
            (2200, 1300, SurfaceChange::Resized),
            (1, 1, SurfaceChange::Rescaled),
            (15360, 8640, SurfaceChange::Resized),
        ] {
            assert_eq!(
                unpack_surface_size(pack_surface_size(width, height, change)),
                (width, height, change)
            );
        }
    }
}

#[cfg(test)]
mod context_start_tests {
    use super::{finish_gpu_start, retry_left_out, start_with_initial_verdict};
    use crate::gpu_start_guard::{self as guard, FLAG_FILE, Step};
    use crate::state::gpu::GpuState;
    use std::sync::OnceLock;
    use wgpu::{Backend, Backends};

    #[test]
    fn a_vulkan_retry_clears_the_exclusion_only_after_a_usable_display_compile() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join(FLAG_FILE);
        let state = guard::state_path(dir.path());
        rawtonic_fs::atomic_write(
            &flag,
            r#"{"pid":4242,"backends":"vulkan","stage":"compile"}"#,
        )
        .unwrap();
        let start = || {
            guard::at_start(
                dir.path(),
                None,
                false,
                Backends::VULKAN | Backends::DX12,
                "2026-12-15",
                |_| false,
            )
            .0
        };

        assert_eq!(start().avoid, Backends::VULKAN);
        // DX12 could not start, so the next startup is allowed to try Vulkan.
        guard::note_fallback_failed(dir.path());
        assert_eq!(start().avoid, Backends::empty());
        assert_eq!(guard::read_state(&state).avoid, "vulkan");

        let wait = |timeout| {
            assert_eq!(timeout, std::time::Duration::from_secs(15 * 60));
            true
        };
        let unexpected = || panic!("checked the context before the shader was ready");
        finish_gpu_start(
            Some(&flag),
            Backend::Vulkan,
            |_| false,
            unexpected,
            unexpected,
        );
        assert_eq!(guard::read_state(&state).avoid, "vulkan");
        finish_gpu_start(Some(&flag), Backend::Vulkan, wait, || false, unexpected);
        assert_eq!(guard::read_state(&state).avoid, "vulkan");
        finish_gpu_start(Some(&flag), Backend::Vulkan, wait, || true, || false);
        assert_eq!(guard::read_state(&state).avoid, "vulkan");
        finish_gpu_start(Some(&flag), Backend::Vulkan, wait, || true, || true);
        assert!(guard::read_state(&state).avoid.is_empty());
    }

    const LINUX: Backends = Backends::VULKAN.union(Backends::GL);

    /// One window start on Linux where OpenGL never starts: `vulkan` is what
    /// happens on Vulkan. Returns the outcome and what each device start
    /// left out.
    fn linux_start(
        dir: &std::path::Path,
        vulkan: impl Fn() -> Result<(), String>,
    ) -> (Result<(), String>, Vec<Backends>, GpuState) {
        let (decision, _) = guard::at_start(dir, None, true, LINUX, "2026-12-28", |_| false);
        let gpu = GpuState::default();
        gpu.set_start_guard(decision.avoid, decision.notice);
        let tried = std::cell::RefCell::new(Vec::new());
        let create = || {
            let avoid = gpu.avoid_backends();
            tried.borrow_mut().push(avoid);
            if avoid.contains(Backends::VULKAN) {
                return Err("gl: Parent device is lost".to_string());
            }
            vulkan()
        };
        let result = start_with_initial_verdict(&gpu.initial_context_start, || {
            create().or_else(|error| retry_left_out(&gpu, Some(dir), LINUX, error, create))
        });
        // As `start_early` does for a failed start.
        if result.is_err() && !gpu.avoid_backends().is_empty() {
            guard::note_fallback_failed(dir);
        }
        (result, tried.into_inner(), gpu)
    }

    fn crashed_in_compile(dir: &std::path::Path) {
        rawtonic_fs::atomic_write(
            &dir.join(FLAG_FILE),
            r#"{"pid":4242,"backends":"vulkan","stage":"compile"}"#,
        )
        .unwrap();
    }

    #[test]
    fn a_start_whose_fallback_fails_tries_the_left_out_backend_itself() {
        let dir = tempfile::tempdir().unwrap();
        let state = guard::state_path(dir.path());
        crashed_in_compile(dir.path());
        let (result, tried, gpu) = linux_start(dir.path(), || {
            // Saved before the device starts, so a crash here is known.
            let saved = guard::read_state(&guard::state_path(dir.path()));
            assert_eq!(saved.retried_in_start, "vulkan");
            assert_eq!(saved.step, Step::Retrying);
            Ok(())
        });
        assert_eq!(result, Ok(()));
        assert_eq!(tried, [Backends::VULKAN, Backends::GL]);
        // Waiting callers and later ones get the success, and the window
        // has nothing to tell.
        assert_eq!(gpu.initial_context_start.get(), Some(&Ok(())));
        assert_eq!(gpu.start_notice(), None);
        assert_eq!(gpu.start_error(), None);

        // Its display variant compiled: Vulkan is left out no more. The run
        // ended without a crash, so a kill during the next start gets the
        // same help again.
        let flag = dir.path().join(FLAG_FILE);
        finish_gpu_start(Some(&flag), Backend::Vulkan, |_| true, || true, || true);
        let saved = guard::read_state(&state);
        assert_eq!(saved.step, Step::Clean);
        assert!(saved.avoid.is_empty());
        assert_eq!(linux_start(dir.path(), || Ok(())).1, [Backends::empty()]);
        assert!(guard::read_state(&state).retried_in_start.is_empty());
        crashed_in_compile(dir.path());
        assert_eq!(linux_start(dir.path(), || Ok(())).0, Ok(()));
    }

    /// The driver crashes in a compile after the first display variant
    /// (issue #1403), at every start: a start that does not try it lies
    /// between two crashes, although each try got that variant.
    #[test]
    fn a_crash_after_the_first_display_variant_is_no_loop_either() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join(FLAG_FILE);
        let ready_then_crash = || {
            finish_gpu_start(Some(&flag), Backend::Vulkan, |_| true, || true, || true);
            crashed_in_compile(dir.path());
        };
        crashed_in_compile(dir.path());
        assert!(linux_start(dir.path(), || Ok(())).0.is_ok());
        ready_then_crash();
        for _ in 0..3 {
            let (result, _, gpu) = linux_start(dir.path(), || panic!("a crash loop"));
            assert!(result.is_err() && gpu.start_notice().is_some());
            assert_eq!(linux_start(dir.path(), || Ok(())).1, [Backends::empty()]);
            ready_then_crash();
        }
    }

    #[test]
    fn a_crash_in_that_retry_is_followed_by_a_start_that_does_not_try() {
        let dir = tempfile::tempdir().unwrap();
        crashed_in_compile(dir.path());
        assert!(linux_start(dir.path(), || Ok(())).0.is_ok());
        // It crashed before its first display variant.
        crashed_in_compile(dir.path());
        let never = || panic!("tried the crashed backend again");
        let (result, tried, gpu) = linux_start(dir.path(), never);
        assert_eq!(result, Err("gl: Parent device is lost".into()));
        assert_eq!(tried, [Backends::VULKAN]);
        assert!(gpu.start_notice().is_some());
        // The start after that tries it as before; it crashes once more, and
        // again a start without a try follows.
        assert_eq!(linux_start(dir.path(), || Ok(())).1, [Backends::empty()]);
        crashed_in_compile(dir.path());
        assert!(linux_start(dir.path(), never).0.is_err());
        // Then it works, and that run ends without a crash: the mark goes.
        assert!(linux_start(dir.path(), || Ok(())).0.is_ok());
        let flag = dir.path().join(FLAG_FILE);
        finish_gpu_start(Some(&flag), Backend::Vulkan, |_| true, || true, || true);
        assert!(linux_start(dir.path(), || Ok(())).0.is_ok());
        let saved = guard::read_state(&guard::state_path(dir.path()));
        assert!(saved.avoid.is_empty() && saved.retried_in_start.is_empty());
    }

    #[test]
    fn quitting_during_that_retry_is_no_crash() {
        let dir = tempfile::tempdir().unwrap();
        crashed_in_compile(dir.path());
        assert!(linux_start(dir.path(), || Ok(())).0.is_ok());
        // No flag is left by a quit: the next start uses Vulkan at once. A
        // quit is no success either, so the mark stays for this start.
        let (result, tried, gpu) = linux_start(dir.path(), || Ok(()));
        assert_eq!(result, Ok(()));
        assert_eq!(tried, [Backends::empty()]);
        assert_eq!(gpu.start_notice(), None);
        let state = guard::state_path(dir.path());
        assert_eq!(guard::read_state(&state).retried_in_start, "vulkan");
        assert!(linux_start(dir.path(), || Ok(())).0.is_ok());
        assert!(guard::read_state(&state).retried_in_start.is_empty());
    }

    #[test]
    fn a_retry_that_fails_tells_both_failures_and_the_notice() {
        let dir = tempfile::tempdir().unwrap();
        crashed_in_compile(dir.path());
        let (result, tried, gpu) = linux_start(dir.path(), || Err("vulkan: no device".into()));
        assert_eq!(tried, [Backends::VULKAN, Backends::GL]);
        let error = result.unwrap_err();
        assert!(error.contains("Parent device is lost") && error.contains("vulkan: no device"));
        assert_eq!(gpu.avoid_backends(), Backends::VULKAN);
        assert!(gpu.start_notice().is_some());
        // No crash: the next start has every backend.
        assert_eq!(linux_start(dir.path(), || Ok(())).1, [Backends::empty()]);
    }

    #[test]
    fn only_a_window_whose_guard_left_something_out_tries_again() {
        let dir = tempfile::tempdir().unwrap();
        let never = || -> Result<(), String> { panic!("tried again") };
        let gpu = GpuState::default();
        let failed = || "no adapter".to_string();
        // Nothing left out.
        assert!(retry_left_out(&gpu, Some(dir.path()), LINUX, failed(), never).is_err());
        // A headless run (no flag file).
        gpu.set_start_guard(Backends::VULKAN, None);
        assert!(retry_left_out(&gpu, None, LINUX, failed(), never).is_err());
        // The mark cannot be saved: a crash could repeat without end.
        crashed_in_compile(dir.path());
        guard::at_start(dir.path(), None, true, LINUX, "2026-12-28", |_| false);
        let lock = guard::state_path(dir.path()).with_extension("json.lock");
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
        assert!(retry_left_out(&gpu, Some(dir.path()), LINUX, failed(), never).is_err());
    }

    #[test]
    fn later_preview_jobs_do_not_retry_failed_initial_device_selection() {
        let initial = OnceLock::new();
        assert_eq!(
            start_with_initial_verdict::<()>(&initial, || Err("GL device lost".into())),
            Err("GL device lost".into())
        );
        assert_eq!(
            start_with_initial_verdict::<()>(&initial, || panic!("retried device selection")),
            Err("GL device lost".into())
        );
    }

    #[test]
    fn device_loss_recovery_can_retry_after_a_successful_start() {
        let initial = OnceLock::new();
        assert_eq!(start_with_initial_verdict(&initial, || Ok(1)), Ok(1));
        assert_eq!(
            start_with_initial_verdict::<()>(&initial, || Err("GPU resetting".into())),
            Err("GPU resetting".into())
        );
        assert_eq!(start_with_initial_verdict(&initial, || Ok(2)), Ok(2));
    }
}
