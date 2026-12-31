// SPDX-License-Identifier: AGPL-3.0-or-later
//! ONNX Runtime sessions for Rawtonic's AI models, on a GPU when one is
//! usable and on the CPU otherwise (docs/decisions/0011-gpu-ai.md).
//!
//! GPU execution providers are ONNX Runtime *plugin libraries* registered
//! at run time beside the runtime itself: WebGPU (Dawn: Direct3D 12 on
//! Windows, Vulkan on Linux, any GPU vendor) and, when its plugin and the
//! user's own CUDA libraries are installed, NVIDIA's CUDA. A model is loaded
//! on the first provider that accepts it and whose output matched the CPU's
//! on that device and ran faster (checked once per model and device,
//! `check`; in the app when it is idle, the model on the CPU until the
//! verdict is known, `background`); if a run on
//! the GPU later fails or returns non-finite values (`ensure_finite`), the
//! model is loaded again on the CPU and the run repeated, so a broken driver
//! costs time, not the tool. The CPU is always last.
//!
//! The app (or the CLI) calls `configure` with the user's preference and the
//! folders that may hold plugin libraries; `RAWTONIC_AI_PROVIDER`
//! (`cpu`, `webgpu`, `cuda`) overrides the choice for tests and benchmarks.
//!
//! The runtime library itself is loaded by `ensure_runtime`, which every
//! model load calls first: a missing or broken library is an error, never a
//! panic (`runtime`).

use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use check::Plan;
use ort::AsPointer;
use ort::session::Session;
use ort::session::builder::SessionBuilder;

mod background;
pub mod bench;
mod check;
mod dxc;
mod optimized;
mod runtime;
mod vc_runtime;
mod watch;

pub use optimized::EXTENSIONS as OPTIMIZED_GRAPH_EXTENSIONS;
pub use runtime::{
    RUNTIME_UNAVAILABLE, RuntimeError, RuntimeErrorKind, TELEMETRY_OPT_OUT, ensure_runtime,
    environment, library_path, opt_out_of_runtime_telemetry,
};

/// Where a model runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    /// NVIDIA CUDA (ONNX Runtime's CUDA plugin; needs the user's CUDA and cuDNN).
    Cuda,
    /// WebGPU (ONNX Runtime's WebGPU plugin on Dawn: Direct3D 12 or Vulkan).
    WebGpu,
    Cpu,
}

/// GPU providers in the order they are tried.
pub const GPU_PROVIDERS: [Provider; 2] = [Provider::Cuda, Provider::WebGpu];

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Provider::Cuda => "CUDA",
            Provider::WebGpu => "WebGPU",
            Provider::Cpu => "CPU",
        }
    }

    /// `cpu`, `webgpu` or `cuda` (any case).
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "cpu" => Some(Provider::Cpu),
            "webgpu" => Some(Provider::WebGpu),
            "cuda" => Some(Provider::Cuda),
            _ => None,
        }
    }

    /// ONNX Runtime's name of the execution provider.
    pub fn ep_name(self) -> &'static str {
        match self {
            Provider::Cuda => "CUDAExecutionProvider",
            Provider::WebGpu => "WebGpuExecutionProvider",
            Provider::Cpu => "CPUExecutionProvider",
        }
    }

    /// File name of the plugin library on this platform (`None` for the CPU).
    pub fn library_file(self) -> Option<&'static str> {
        let stem = match self {
            Provider::Cuda => "onnxruntime_providers_cuda",
            Provider::WebGpu => "onnxruntime_providers_webgpu",
            Provider::Cpu => return None,
        };
        Some(match (stem, std::env::consts::OS) {
            ("onnxruntime_providers_cuda", "windows") => "onnxruntime_providers_cuda.dll",
            ("onnxruntime_providers_cuda", "macos") => "libonnxruntime_providers_cuda.dylib",
            ("onnxruntime_providers_cuda", _) => "libonnxruntime_providers_cuda.so",
            (_, "windows") => "onnxruntime_providers_webgpu.dll",
            (_, "macos") => "libonnxruntime_providers_webgpu.dylib",
            _ => "libonnxruntime_providers_webgpu.so",
        })
    }
}

impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// The models, for logging and for the measured per-model exceptions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModelKind {
    /// BiRefNet (Subject and Background masks).
    Subject,
    /// SAM 2.1 image encoder (object masks, Quick Erase).
    SamEncoder,
    /// SAM 2.1 prompt decoder.
    SamDecoder,
    /// UperNet + ConvNeXt-T sky segmentation.
    Sky,
    /// The same network's landscape parts (mountains, water, …).
    Landscape,
    /// Depth Anything V2 Small.
    Depth,
    /// Camera-aware relative geometry for Relight (DA3 Base).
    Relight,
    /// Surface normals of people for Relight (DAViD Base).
    PeopleNormals,
    /// SigLIP 2 image encoder (automatic tags, content search).
    TagVision,
    /// SigLIP 2 text encoder (the user's own tags, content search).
    TagText,
    /// MI-GAN object removal.
    Inpaint,
    /// AI Denoise: Nonlocal MatchFilter, the Fast and the X-Trans network.
    Denoise,
    /// YuNet face detection.
    FaceDetector,
    /// MediaPipe Face Mesh V2.
    FaceMesh,
    /// MediaPipe multiclass selfie segmentation.
    FaceParser,
    /// EasyPortrait FPN face parsing (the face retouch's eyes and teeth).
    EyesTeeth,
    /// Moebius's UNet (large-hole removal).
    MoebiusUnet,
    /// The SDXL VAE's encoder (Moebius).
    MoebiusEncoder,
    /// The SDXL VAE's decoder (Moebius).
    MoebiusDecoder,
    /// Super Resolution's 2× enlargement (Compact network).
    SuperResolution,
}

impl ModelKind {
    pub const ALL: [ModelKind; 20] = [
        ModelKind::Subject,
        ModelKind::SamEncoder,
        ModelKind::SamDecoder,
        ModelKind::Sky,
        ModelKind::Landscape,
        ModelKind::Depth,
        ModelKind::Relight,
        ModelKind::PeopleNormals,
        ModelKind::TagVision,
        ModelKind::TagText,
        ModelKind::Inpaint,
        ModelKind::Denoise,
        ModelKind::FaceDetector,
        ModelKind::FaceMesh,
        ModelKind::FaceParser,
        ModelKind::EyesTeeth,
        ModelKind::MoebiusUnet,
        ModelKind::MoebiusEncoder,
        ModelKind::MoebiusDecoder,
        ModelKind::SuperResolution,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ModelKind::Subject => "subject",
            ModelKind::SamEncoder => "sam-encoder",
            ModelKind::SamDecoder => "sam-decoder",
            ModelKind::Sky => "sky",
            ModelKind::Landscape => "landscape",
            ModelKind::Depth => "depth",
            ModelKind::Relight => "relight",
            ModelKind::PeopleNormals => "people-normals",
            ModelKind::TagVision => "tags-vision",
            ModelKind::TagText => "tags-text",
            ModelKind::Inpaint => "inpaint",
            ModelKind::Denoise => "denoise",
            ModelKind::FaceDetector => "face-detector",
            ModelKind::FaceMesh => "face-mesh",
            ModelKind::FaceParser => "face-parser",
            ModelKind::EyesTeeth => "eyes-teeth",
            ModelKind::MoebiusUnet => "moebius-unet",
            ModelKind::MoebiusEncoder => "moebius-encoder",
            ModelKind::MoebiusDecoder => "moebius-decoder",
            ModelKind::SuperResolution => "super-resolution",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.name() == text.trim())
    }

    /// The model a file of the model pack holds, by its name.
    pub fn from_file_name(name: &str) -> Option<Self> {
        const PREFIXES: [(&str, ModelKind); 22] = [
            ("birefnet", ModelKind::Subject),
            ("sam2.1_tiny_encoder", ModelKind::SamEncoder),
            ("sam2.1_tiny_decoder", ModelKind::SamDecoder),
            ("skyseg", ModelKind::Sky),
            ("landscape_upernet", ModelKind::Landscape),
            ("depth_anything", ModelKind::Depth),
            ("relight_geometry", ModelKind::Relight),
            ("relight_people_normals", ModelKind::PeopleNormals),
            ("siglip2_vision", ModelKind::TagVision),
            ("siglip2_text", ModelKind::TagText),
            ("migan", ModelKind::Inpaint),
            ("nlmf", ModelKind::Denoise),
            ("fast_denoise", ModelKind::Denoise),
            ("xtrans_denoise", ModelKind::Denoise),
            ("face_detection", ModelKind::FaceDetector),
            ("face_mesh", ModelKind::FaceMesh),
            ("selfie_multiclass", ModelKind::FaceParser),
            ("easyportrait", ModelKind::EyesTeeth),
            ("moebius_unet", ModelKind::MoebiusUnet),
            ("sdxl_vae_encoder", ModelKind::MoebiusEncoder),
            ("sdxl_vae_decoder", ModelKind::MoebiusDecoder),
            ("superres", ModelKind::SuperResolution),
        ];
        PREFIXES
            .into_iter()
            .find(|(prefix, _)| name.starts_with(prefix) && name.ends_with(".onnx"))
            .map(|(_, kind)| kind)
    }

    /// Models with several hundred MB of weights or more in the model pack.
    /// This includes external weights and the Moebius pipeline as a whole.
    /// BiRefNet's 470 MB model used 8.4 GB during a WebGPU run on a 680M
    /// (CPU: 3.5 GB, with similar runtime; notes: WMSK2).
    fn is_large(self) -> bool {
        matches!(
            self,
            Self::Subject
                | Self::Relight
                | Self::PeopleNormals
                | Self::TagVision
                | Self::TagText
                | Self::MoebiusUnet
                | Self::MoebiusEncoder
                | Self::MoebiusDecoder
        )
    }

    /// Why this model stays on the CPU with `provider`, if it does. Each
    /// entry is a measurement (docs/decisions/0011-gpu-ai.md): models too
    /// small to gain from a GPU, which run many times per photo. Wrong
    /// output on a device is caught by the check (`check`), not here.
    pub fn gpu_exception(self, provider: Provider) -> Option<&'static str> {
        match (self, provider) {
            (_, Provider::Cpu) => None,
            #[cfg(target_os = "linux")]
            (ModelKind::FaceParser, Provider::WebGpu) => Some(
                "WebGPU face parser crashes inside the provider in the Linux GTK app; use CPU until the provider is fixed",
            ),
            (ModelKind::FaceDetector | ModelKind::FaceMesh, _) => Some(
                "a few milliseconds on the CPU; the GPU's dispatch and upload cost more (WebGPU on Metal: 7-8 ms against 3-5 ms)",
            ),
            (ModelKind::SamDecoder, _) => Some(
                "runs twice per click and in tens of milliseconds on the CPU; kept there for the click's latency",
            ),
            _ => None,
        }
    }

    /// Whether CPU sessions keep this model's optimized graph (`optimized`):
    /// every model whose output from the saved graph was measured
    /// bit-identical to today's (AIW2). Not the SigLIP 2 text encoder (the
    /// content-search file keeps its weights in a separate `.data` file the
    /// cache key does not cover, mapped to save memory), nor Moebius (only
    /// on GPU providers, not measured on the CPU), nor the export steps
    /// Super Resolution and AI Denoise (kept out until full exports with
    /// and without the saved graph are compared byte for byte; their
    /// sessions take milliseconds anyway).
    pub fn keeps_optimized_graph(self) -> bool {
        !matches!(
            self,
            ModelKind::TagText
                | ModelKind::Denoise
                | ModelKind::SuperResolution
                | ModelKind::MoebiusUnet
                | ModelKind::MoebiusEncoder
                | ModelKind::MoebiusDecoder
        )
    }

    /// Options for `provider` when it runs this model, each a measurement.
    pub fn provider_options(self, provider: Provider) -> &'static [(&'static str, &'static str)] {
        match (self, provider) {
            // BiRefNet at 1024 × 1024 with WebGPU's default bucket cache of
            // freed buffers ran out of memory on a 10 GB RTX 3080 (Vulkan:
            // VK_ERROR_OUT_OF_DEVICE_MEMORY, then an invalid buffer); without
            // the cache it runs in 0.73 s (CPU 9.5 s), mask IoU 1.0 to the
            // CPU. Other models keep the cache: without it MI-GAN took 187
            // instead of 59 ms and the SAM encoder 147 instead of 71 ms.
            (ModelKind::Subject, Provider::WebGpu) => &[("storageBufferCacheMode", "disabled")],
            _ => &[],
        }
    }
}

/// The user's choice and where plugin libraries may be.
#[derive(Clone, Debug)]
pub struct Settings {
    /// Use a GPU provider when one works (the preference; on by default).
    pub gpu: bool,
    /// Folders searched for plugin libraries, in order.
    pub plugin_dirs: Vec<PathBuf>,
    /// Where the GPU checks' verdicts are kept (`None`: for this process).
    pub checks_file: Option<PathBuf>,
    /// Check a GPU when the app is idle, the model on the CPU until its
    /// verdict is known (the app), instead of before the model's first use
    /// (the CLI, a forced provider).
    pub check_when_idle: bool,
    /// Where CPU sessions keep their models' optimized graphs (the app's
    /// cache; `None`: every session optimizes the graph, `optimized`).
    pub optimized_graphs: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            gpu: true,
            plugin_dirs: default_plugin_dirs(),
            checks_file: None,
            check_when_idle: false,
            optimized_graphs: None,
        }
    }
}

/// The folder of the ONNX Runtime library (`ORT_DYLIB_PATH`), where the
/// app bundles the plugins, and `RAWTONIC_ORT_PLUGIN_DIR`.
pub fn default_plugin_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("RAWTONIC_ORT_PLUGIN_DIR") {
        dirs.push(PathBuf::from(dir));
    }
    if let Some(lib) = std::env::var_os("ORT_DYLIB_PATH")
        && let Some(dir) = Path::new(&lib).parent()
    {
        dirs.push(dir.to_path_buf());
    }
    dirs
}

static SETTINGS: RwLock<Option<Settings>> = RwLock::new(None);

/// Sets the preference and plugin folders for models loaded from now on
/// (models already loaded keep their provider).
pub fn configure(settings: Settings) {
    *SETTINGS.write().unwrap() = Some(settings);
}

pub fn settings() -> Settings {
    SETTINGS.read().unwrap().clone().unwrap_or_default()
}

/// How a load checks a GPU: before use with a forced provider (it is
/// being measured) or without `check_when_idle`, else when the app is idle.
fn checks_for(settings: &Settings, forced: Option<Provider>) -> check::Checks {
    if forced.is_none() && settings.check_when_idle {
        check::Checks::Idle
    } else {
        check::Checks::Now
    }
}

/// `checks` with the idle check brought forward to before the model's first
/// use (`Model::load_checking_now`).
fn now_for(checks: check::Checks) -> check::Checks {
    match checks {
        check::Checks::Idle => check::Checks::Now,
        checks => checks,
    }
}

/// The photographer works now (an edit renders): a GPU check running in
/// the background stops, and queued ones wait until the app is idle again.
/// Model loads and runs note themselves.
pub fn note_activity() {
    check::CHECKS.activity();
}

/// While it lives, no GPU check runs or changes a verdict (`hold_checks`).
#[must_use = "checks are held only while this lives"]
pub struct ChecksHeld(#[allow(dead_code)] background::Busy<check::Job>);

/// Holds the GPU checks for a batch (an export): when this returns, no
/// verdict changes until the guard is dropped, so every model the batch
/// loads, also again after a memory-pressure unload, gets the provider the
/// first one got.
pub fn hold_checks() -> ChecksHeld {
    ChecksHeld(check::CHECKS.hold())
}

/// The app quits: a running GPU check stops without a verdict and none
/// starts again.
pub fn stop_checks() {
    check::CHECKS.shut();
}

/// A shareable lease held by both a GPU check and its worker, which can
/// outlive the check's caller after a timeout.
pub type CheckReservation = Arc<dyn std::any::Any + Send + Sync>;

/// A GPU check that is about to run.
pub struct IdleCheck<'a> {
    pub path: &'a Path,
    pub kind: ModelKind,
    pub provider: Provider,
}

/// Whether an idle GPU check starts (`IdleCheckHold`).
pub enum IdleCheckStart {
    /// Now, holding this (if anything) until it ends.
    Now(Option<CheckReservation>),
    /// Not now (its memory is not free): it is queued again behind the
    /// other checks, so they are not held up by it.
    Later,
}

/// What the app holds while an idle GPU check runs (its memory, WINMEM1C:
/// the first check of AI Denoise's Full network on CUDA grew the app by
/// several GB). Called on the checks' thread before the check starts; it
/// may wait a while, and gives up when `stopped` says the check was
/// stopped meanwhile (the check then goes behind the other checks). `stop`
/// stops the check (when the photographer's work needs the room).
pub type IdleCheckHold = fn(
    &IdleCheck<'_>,
    stopped: &dyn Fn() -> bool,
    stop: Arc<dyn Fn() + Send + Sync>,
) -> IdleCheckStart;

pub(crate) static IDLE_CHECK_HOLD: std::sync::OnceLock<IdleCheckHold> = std::sync::OnceLock::new();

/// Sets what every idle GPU check holds while it runs (`IdleCheckHold`;
/// the first call counts). Checks before a model's use use
/// `on_inline_check` unless their caller already reserved memory.
pub fn on_idle_check(hold: IdleCheckHold) {
    let _ = IDLE_CHECK_HOLD.set(hold);
}

pub(crate) static INLINE_CHECK_HOLD: std::sync::OnceLock<
    fn(&IdleCheck<'_>) -> Option<CheckReservation>,
> = std::sync::OnceLock::new();

/// Supplies the lease for a synchronous check when its caller has not
/// already reserved its memory. Called only before a new measurement.
/// Returning None defers the check without writing a verdict.
pub fn on_inline_check(hold: fn(&IdleCheck<'_>) -> Option<CheckReservation>) {
    let _ = INLINE_CHECK_HOLD.set(hold);
}

/// Why the models stay on the CPU for this process whatever the
/// preference (`keep_models_on_cpu`), once set.
static CPU_ONLY: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Keeps every model loaded from now on on the CPU for the rest of the
/// process, whatever the preference, and runs no GPU check (queued ones end
/// without a verdict, so a later start without this checks as before); a
/// forced provider still wins. The app calls it on an integrated GPU whose
/// shader compiles run under a limit (a Radeon 680M under Windows): there
/// BiRefNet's GPU check took the app to 10.2-10.6 GB of private memory
/// with memory pressure on a 14 GB laptop, most of it the WebGPU run's
/// shared memory (7.4 GB), and the GPU was slower every time
/// (G76/WSMOKE15, WMSK1; coordinator decision WCC11 D5). Logged once with
/// `why`.
pub fn keep_models_on_cpu(why: &str) {
    if CPU_ONLY.set(why.to_string()).is_ok() {
        log::info!("AI: models stay on the CPU and no GPU check runs: {why}");
    }
}

/// Whether `keep_models_on_cpu` was called.
pub(crate) fn models_kept_on_cpu() -> bool {
    CPU_ONLY.get().is_some()
}

/// The providers to try for `kind`, best first, the CPU last.
pub fn candidates(kind: ModelKind, settings: &Settings, forced: Option<Provider>) -> Vec<Provider> {
    candidates_of(kind, settings, forced, models_kept_on_cpu(), || {
        Provider::WebGpu
            .library_file()
            .and_then(|file| plugin_library(&settings.plugin_dirs, file))
            .is_some()
            && integrated_ai_gpu()
    })
}

/// The backend of the bundled WebGPU provider. Core ML on macOS has its
/// own device policy.
fn ai_backend(os: &str) -> Option<wgpu::Backends> {
    match os {
        "windows" => Some(wgpu::Backends::DX12),
        "linux" => Some(wgpu::Backends::VULKAN),
        _ => None,
    }
}

/// Detect UMA before a GPU session or a check can allocate model memory.
/// Dawn selects its adapter independently of the renderer, so query
/// adapters on the inference backend (also in the CLI). A discrete adapter can
/// still serve the high-performance provider on a hybrid machine.
fn integrated_ai_gpu() -> bool {
    static INTEGRATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *INTEGRATED.get_or_init(|| {
        let Some(backends) = ai_backend(std::env::consts::OS) else {
            return false;
        };
        // Declared before the instance, so that is gone when the turn ends.
        let _turn = rawtonic_runtime::gpu_instance::creating();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapters = pollster::block_on(instance.enumerate_adapters(backends));
        integrated_only(
            adapters
                .iter()
                .map(|adapter| adapter.get_info().device_type),
        )
    })
}

fn integrated_only(adapters: impl IntoIterator<Item = wgpu::DeviceType>) -> bool {
    use wgpu::DeviceType;
    let mut integrated = false;
    for adapter in adapters {
        match adapter {
            DeviceType::IntegratedGpu => integrated = true,
            DeviceType::Cpu => {}
            _ => return false,
        }
    }
    integrated
}

fn candidates_of(
    kind: ModelKind,
    settings: &Settings,
    forced: Option<Provider>,
    cpu_only: bool,
    integrated_gpu: impl FnOnce() -> bool,
) -> Vec<Provider> {
    let mut list = Vec::new();
    match forced {
        Some(Provider::Cpu) => {}
        // A forced provider ignores the preference and the exceptions, so
        // they can be measured.
        Some(provider) => list.push(provider),
        None if cpu_only => {}
        None if settings.gpu && kind.is_large() && integrated_gpu() => {
            log::info!(
                "AI {}: models stay on the CPU: integrated GPU, large model",
                kind.name()
            );
        }
        None if settings.gpu => list.extend(
            GPU_PROVIDERS
                .into_iter()
                .filter(|p| kind.gpu_exception(*p).is_none()),
        ),
        None => {}
    }
    list.push(Provider::Cpu);
    list
}

/// The first GPU provider of `candidates` whose plugin registers.
fn first_gpu(
    kind: ModelKind,
    settings: &Settings,
    forced: Option<Provider>,
) -> Option<Arc<Device>> {
    candidates(kind, settings, forced)
        .into_iter()
        .filter(|&provider| provider != Provider::Cpu)
        .find_map(|provider| device(provider, &settings.plugin_dirs).ok())
}

/// Whether `path` (a model of `kind`) runs on a GPU in this process, as far
/// as known without loading it: a candidate GPU provider (`candidates`)
/// offers a device and the check of `path` there did not reject it
/// (`Verdict::Differs` or `Slower`). A check not run yet counts as the GPU:
/// the load then checks at once or queues the check, which moves the model
/// to the GPU once it passes. Registers that provider's plugin, as loading
/// the model would; loads and queues nothing.
pub fn runs_on_gpu(path: &Path, kind: ModelKind) -> bool {
    let settings = settings();
    // Any candidate that was not rejected: the load skips a provider whose
    // check failed and goes on to the next one (CUDA rejected, WebGPU fine).
    candidates(kind, &settings, forced_provider())
        .into_iter()
        .filter(|&provider| provider != Provider::Cpu)
        .filter_map(|provider| device(provider, &settings.plugin_dirs).ok())
        .any(|device| {
            let (known, _) = check::known(path, kind, &device, settings.checks_file.as_ref());
            gpu_verdict_allows(known)
        })
}

fn gpu_verdict_allows(known: Option<check::Verdict>) -> bool {
    !matches!(
        known,
        Some(check::Verdict::Differs | check::Verdict::Slower)
    )
}

/// Whether loading `path` (a `kind` model) now would make a CPU session
/// that optimizes the graph and saves it (`optimized`): CPU sessions keep
/// this model's graph, the cache folder is set, none is saved for this
/// file, runtime and CPU yet, and the model would load on the CPU (no GPU
/// whose check found it faster; a GPU not checked yet loads it on the CPU
/// first). On the 680M's CPU the first Subject session took 8.9 s to build
/// and 1.6 s to save against 3.6 s from the saved graph (G76 WAIW2/WAIW3),
/// so the app prepares it ahead (AIMW1). Loads ONNX Runtime for the key;
/// looks at files only, loads no model.
pub fn optimized_graph_pending(path: &Path, kind: ModelKind) -> bool {
    let settings = settings();
    let Some(dir) = settings.optimized_graphs.as_ref() else {
        return false;
    };
    if !kind.keeps_optimized_graph() || !path.is_file() {
        return false;
    }
    // Every GPU candidate a plugin offers is looked at, not only the first:
    // the loader takes any whose check found it faster.
    let on_cpu = match forced_provider() {
        Some(provider) => provider == Provider::Cpu,
        None => {
            models_run_on_cpu_only()
                || !candidates(kind, &settings, None)
                    .into_iter()
                    .filter(|&provider| provider != Provider::Cpu)
                    .filter_map(|provider| device(provider, &settings.plugin_dirs).ok())
                    .any(|device| {
                        let (known, _) =
                            check::known(path, kind, &device, settings.checks_file.as_ref());
                        known == Some(check::Verdict::Faster)
                    })
        }
    };
    on_cpu && optimized::Entry::new(dir, path, kind).is_ok_and(|entry| entry.pending())
}

/// Whether CPU sessions of `path` (a `kind` model) find their optimized
/// graph saved (or a manifest saying the model optimizes quickly): false
/// when the graph cache is off, for kinds that keep none, and after a save
/// that failed (a full or read-only cache), so the next session optimizes
/// the graph again.
pub fn optimized_graph_saved(path: &Path, kind: ModelKind) -> bool {
    let settings = settings();
    let Some(dir) = settings.optimized_graphs.as_ref() else {
        return false;
    };
    kind.keeps_optimized_graph()
        && optimized::Entry::new(dir, path, kind).is_ok_and(|entry| entry.saved())
}

/// `RAWTONIC_AI_PROVIDER`, if set to a provider's name.
pub fn forced_provider() -> Option<Provider> {
    std::env::var("RAWTONIC_AI_PROVIDER")
        .ok()
        .and_then(|v| Provider::parse(&v))
}

/// Whether every model runs on ONNX Runtime's CPU provider in this process:
/// `RAWTONIC_AI_PROVIDER=cpu`, or no forced provider and either
/// `keep_models_on_cpu` was called or the user turned GPU AI off
/// (`Settings::gpu`; `candidates` then lists the CPU only). The app uses it
/// to keep the CPU path's memory down (one model at a time instead of both
/// masking models).
pub fn models_run_on_cpu_only() -> bool {
    cpu_only_of(forced_provider(), models_kept_on_cpu(), settings().gpu)
}

fn cpu_only_of(forced: Option<Provider>, kept_on_cpu: bool, gpu: bool) -> bool {
    match forced {
        Some(provider) => provider == Provider::Cpu,
        // Core ML loads first on macOS whatever the preference (the
        // preference governs ONNX Runtime's GPU providers only), so there
        // the preference alone does not make the CPU path.
        None => kept_on_cpu || (!gpu && !cfg!(target_os = "macos")),
    }
}

/// A GPU device a plugin offers.
#[derive(Clone, Debug)]
pub struct Device {
    pub provider: Provider,
    /// Vendor and device as ONNX Runtime reports them.
    pub label: String,
    /// What ONNX Runtime reports about the device and its provider (`k=v`,
    /// sorted; e.g. the plugin's version and the PCI slot; on Linux with
    /// the WebGPU plugin 0.4.0 no driver version).
    pub identity: String,
    pub library: PathBuf,
    ep_device: EpDevice,
    environment: &'static ort::environment::Environment,
}

#[derive(Clone, Copy, Debug)]
struct EpDevice(*const ort::sys::OrtEpDevice);
// Device retains its environment, so the read-only pointer remains valid.
unsafe impl Send for EpDevice {}
unsafe impl Sync for EpDevice {}

enum Registration {
    Ready(Weak<Device>),
    /// Registered or tried without a usable device; not tried again.
    Unusable(String),
}

static REGISTRY: Mutex<Vec<(Provider, Registration)>> = Mutex::new(Vec::new());

/// The device of `provider`, registering its plugin library on first use.
/// `Err` says why it is not usable (no library, no device, a failed
/// registration).
pub fn device(provider: Provider, dirs: &[PathBuf]) -> Result<Arc<Device>> {
    let file = provider
        .library_file()
        .ok_or_else(|| anyhow!("the CPU needs no plugin"))?;
    let mut registry = REGISTRY.lock().unwrap();
    if let Some(index) = registry.iter().position(|(p, _)| *p == provider) {
        match &registry[index].1 {
            Registration::Ready(device) => {
                if let Some(device) = device.upgrade() {
                    return Ok(device);
                }
            }
            Registration::Unusable(why) => return Err(anyhow!("{why}")),
        }
        registry.remove(index);
    }
    // Not registered yet: a missing library may still be installed later.
    let Some(library) = plugin_library(dirs, file) else {
        return Err(anyhow!("{file} is not installed"));
    };
    let registration = match register(provider, &library) {
        Ok(device) => {
            log::info!(
                "AI: {} provider registered ({}), device {}",
                provider,
                library.display(),
                device.label
            );
            let device = Arc::new(device);
            registry.push((provider, Registration::Ready(Arc::downgrade(&device))));
            return Ok(device);
        }
        Err(e) => {
            log::warn!(
                "AI: {} provider not usable ({}): {e:#}",
                provider,
                library.display()
            );
            Registration::Unusable(format!("{e:#}"))
        }
    };
    let result = match &registration {
        Registration::Ready(_) => unreachable!(),
        Registration::Unusable(why) => Err(anyhow!("{why}")),
    };
    registry.push((provider, registration));
    result
}

/// The first `file` in `dirs`, as an absolute path: ONNX Runtime resolves a
/// relative plugin path against its own library's folder, not the working
/// directory this lookup used, so a relative folder (`--plugins`,
/// `RAWTONIC_ORT_PLUGIN_DIR`) found the plugin here but failed to register
/// it, and the model moved on to the next provider.
fn plugin_library(dirs: &[PathBuf], file: &str) -> Option<PathBuf> {
    let library = dirs.iter().map(|d| d.join(file)).find(|p| p.is_file())?;
    Some(std::path::absolute(&library).unwrap_or(library))
}

fn register(provider: Provider, library: &Path) -> Result<Device> {
    ensure_runtime()?;
    let api = ort::api();
    let env = runtime::environment()?;
    let name = CString::new(provider.ep_name())?;
    let path = ort_path(library);
    unsafe {
        let registered = check((api.RegisterExecutionProviderLibrary)(
            env.ptr().cast_mut(),
            name.as_ptr(),
            path.as_ptr(),
        ));
        // Newer runtimes register plugins found beside themselves when the
        // environment is created; then the devices are there already.
        if let Err(e) = registered
            && !e.to_string().contains("already registered")
        {
            return Err(e.context("registering the plugin library"));
        }
        let mut devices: *const *const ort::sys::OrtEpDevice = std::ptr::null();
        let mut count = 0usize;
        check((api.GetEpDevices)(env.ptr(), &mut devices, &mut count))
            .context("listing devices")?;
        let all = if devices.is_null() {
            &[][..]
        } else {
            std::slice::from_raw_parts(devices, count)
        };
        for &device in all {
            if c_str((api.EpDevice_EpName)(device)) != provider.ep_name() {
                continue;
            }
            let hardware = (api.EpDevice_Device)(device);
            let label = if hardware.is_null() {
                "unknown device".to_string()
            } else {
                let kind = match (api.HardwareDevice_Type)(hardware) {
                    ort::sys::OrtHardwareDeviceType::OrtHardwareDeviceType_GPU => "GPU",
                    ort::sys::OrtHardwareDeviceType::OrtHardwareDeviceType_CPU => "CPU",
                    ort::sys::OrtHardwareDeviceType::OrtHardwareDeviceType_NPU => "NPU",
                };
                let description = key_value((api.HardwareDevice_Metadata)(hardware), "Description");
                format!(
                    "{} {kind} {:04x}:{:04x}{}",
                    c_str((api.HardwareDevice_Vendor)(hardware)),
                    (api.HardwareDevice_VendorId)(hardware),
                    (api.HardwareDevice_DeviceId)(hardware),
                    description.map(|d| format!(" ({d})")).unwrap_or_default()
                )
            };
            let mut identity = key_values((api.EpDevice_EpMetadata)(device));
            if !hardware.is_null() {
                identity.extend(key_values((api.HardwareDevice_Metadata)(hardware)));
            }
            // Not where the plugin lies: an AppImage mounts it at a new path
            // each launch (the check key has the plugin's name and size).
            identity.retain(|pair| !pair.starts_with("library_path="));
            identity.sort();
            return Ok(Device {
                provider,
                label,
                identity: identity.join(" "),
                library: library.to_path_buf(),
                ep_device: EpDevice(device),
                environment: env,
            });
        }
    }
    Err(anyhow!("the plugin found no device"))
}

/// Adds `device`'s provider, with `kind`'s options for it, to a session's
/// options.
fn append(builder: &mut SessionBuilder, device: &Device, kind: ModelKind) -> Result<()> {
    let api = ort::api();
    let env = &device.environment;
    let devices = [device.ep_device.0];
    let options = kind.provider_options(device.provider);
    let text = |s: &str| CString::new(s).map_err(|e| anyhow!("provider option: {e}"));
    let keys = options
        .iter()
        .map(|(k, _)| text(k))
        .collect::<Result<Vec<_>>>()?;
    let values = options
        .iter()
        .map(|(_, v)| text(v))
        .collect::<Result<Vec<_>>>()?;
    let key_ptrs: Vec<*const c_char> = keys.iter().map(|k| k.as_ptr()).collect();
    let value_ptrs: Vec<*const c_char> = values.iter().map(|v| v.as_ptr()).collect();
    unsafe {
        check((api.SessionOptionsAppendExecutionProvider_V2)(
            builder.ptr_mut(),
            env.ptr().cast_mut(),
            devices.as_ptr(),
            devices.len(),
            key_ptrs.as_ptr(),
            value_ptrs.as_ptr(),
            key_ptrs.len(),
        ))
    }
}

/// Turns an `OrtStatus` into a `Result`, releasing it.
unsafe fn check(status: ort::sys::OrtStatusPtr) -> Result<()> {
    if status.0.is_null() {
        return Ok(());
    }
    let api = ort::api();
    let message = unsafe { c_str((api.GetErrorMessage)(status.0)) };
    unsafe { (api.ReleaseStatus)(status.0) };
    Err(anyhow!("{message}"))
}

unsafe fn c_str(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

unsafe fn key_value(pairs: *const ort::sys::OrtKeyValuePairs, key: &str) -> Option<String> {
    if pairs.is_null() {
        return None;
    }
    let key = CString::new(key).ok()?;
    let value = unsafe { (ort::api().GetKeyValue)(pairs, key.as_ptr()) };
    (!value.is_null()).then(|| unsafe { c_str(value) })
}

/// All pairs of `pairs` as `key=value`.
unsafe fn key_values(pairs: *const ort::sys::OrtKeyValuePairs) -> Vec<String> {
    if pairs.is_null() {
        return Vec::new();
    }
    let mut keys: *const *const c_char = std::ptr::null();
    let mut values: *const *const c_char = std::ptr::null();
    let mut count = 0usize;
    unsafe {
        (ort::api().GetKeyValuePairs)(pairs, &mut keys, &mut values, &mut count);
        if keys.is_null() || values.is_null() {
            return Vec::new();
        }
        (0..count)
            .map(|i| format!("{}={}", c_str(*keys.add(i)), c_str(*values.add(i))))
            .collect()
    }
}

#[cfg(windows)]
fn ort_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

#[cfg(not(windows))]
fn ort_path(path: &Path) -> Vec<c_char> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str()
        .as_bytes()
        .iter()
        .map(|&b| b as c_char)
        .chain(Some(0))
        .collect()
}

/// Creates a session for `path` (a `kind` model) on `device` (`None` = the
/// CPU).
pub(crate) fn session(path: &Path, kind: ModelKind, device: Option<&Device>) -> Result<Session> {
    session_with(path, kind, device, Tuning::default())
}

/// How a session plans the memory of a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MemoryPlan {
    /// ONNX Runtime's sequential plan, no CPU memory arena (every model):
    /// a buffer whose tensor ended is reused for a later tensor of the same
    /// shape, and in-place operators (Reshape) copy nothing. The buffer
    /// stays allocated, unused, until that later tensor ends: in BiRefNet's
    /// backbone each block's buffers wait for the next block's, +2.1 GB on
    /// x86 for 234 MB of tensors alive (notes:
    /// benchmark-results/mem21-2026-11-26).
    #[default]
    Reuse,
    /// The lowest peak, on the CPU only: ONNX Runtime's parallel execution
    /// mode, whose plan reuses no buffer (so each tensor's memory goes when
    /// it ends; Reshape then copies), with the CPU memory arena so the run
    /// does not fault every buffer's pages in fresh, shrunk at the end of
    /// each run (`Model::run_options`). BiRefNet's low-peak graph: +1.36 GB
    /// on x86 for a session's first run instead of +2.13 GB, 22 % slower.
    LowPeak,
    /// The parallel execution mode of `LowPeak` without the CPU memory
    /// arena: each tensor's memory goes back when it ends and nothing is
    /// reserved beyond it. BiRefNet's low-peak graph: +643 MB on x86
    /// (+770–800 MB arm) instead of `LowPeak`'s +1362 MB first run, 16.4–16.7
    /// s instead of 12.3–12.6 s (+30 %; page faults per tensor), same masks
    /// (MEM21 option B, notes: benchmark-results/mem21-2026-11-26). The
    /// reduced plan of a Subject run the memory budget cannot give
    /// `LowPeak`'s room (G74/BRK1).
    LowPeakNoArena,
}

impl MemoryPlan {
    /// ONNX Runtime's parallel execution mode (no buffer reuse).
    fn parallel(self) -> bool {
        matches!(self, MemoryPlan::LowPeak | MemoryPlan::LowPeakNoArena)
    }
}

/// The CPU options of a session: `threads` (as `session_with`) and its
/// memory plan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tuning {
    pub(crate) threads: Option<usize>,
    pub(crate) plan: MemoryPlan,
}

/// The run option that shrinks a session's CPU arena at the end of a run.
const SHRINK_ARENA: (&str, &str) = ("memory.enable_memory_arena_shrinkage", "cpu:0");

/// `session` with at most `threads` threads inside each operator (`None`:
/// ONNX Runtime's default, one per core) that sleep instead of spinning
/// between operators: for background work beside the photographer's.
///
/// On the CPU with `Settings::optimized_graphs` set, the session comes from
/// the model's saved optimized graph when there is one, else the graph is
/// saved while this session is created (`optimized`).
fn session_with(
    path: &Path,
    kind: ModelKind,
    device: Option<&Device>,
    tuning: Tuning,
) -> Result<Session> {
    if device.is_none()
        && kind.keeps_optimized_graph()
        && let Some(dir) = settings().optimized_graphs
    {
        let started = Instant::now();
        let entry = optimized::Entry::new(&dir, path, kind);
        log_subject_load_step(kind, "optimized graph cache key", started);
        match entry {
            Ok(entry) => {
                return cpu_session_cached(path, kind, tuning, &entry, optimized::KEEP_FROM);
            }
            Err(e) if e.is::<optimized::LinkedCache>() => {}
            Err(e) => log::info!("AI {}: no optimized graph: {e:#}", kind.name()),
        }
    }
    build_session(path, kind, device, tuning)
}

fn log_subject_load_step(kind: ModelKind, step: &str, started: Instant) {
    if kind == ModelKind::Subject {
        log::info!("AI subject: {step} in {} ms", started.elapsed().as_millis());
    }
}

fn build_session(
    path: &Path,
    kind: ModelKind,
    device: Option<&Device>,
    tuning: Tuning,
) -> Result<Session> {
    let started = Instant::now();
    let result = builder(kind, device, tuning).and_then(|mut b| Ok(b.commit_from_file(path)?));
    log_subject_load_step(kind, "session build", started);
    result
}

/// A CPU session of `path` through its optimized-graph cache `entry`; a
/// graph saved by a session that took less than `keep_from` is not kept.
fn cpu_session_cached(
    path: &Path,
    kind: ModelKind,
    tuning: Tuning,
    entry: &optimized::Entry,
    keep_from: std::time::Duration,
) -> Result<Session> {
    let started = Instant::now();
    let lookup = entry.lookup();
    log_subject_load_step(
        kind,
        "optimized graph cache lookup and verification",
        started,
    );
    match lookup {
        Ok(optimized::Lookup::NotKept) => {
            return build_session(path, kind, None, tuning);
        }
        Ok(optimized::Lookup::Graph(graph)) => {
            let session = session_from_graph(kind, tuning, &graph);
            match session {
                Ok(session) => {
                    log::info!(
                        "AI {}: CPU session from the saved optimized graph in {} ms",
                        kind.name(),
                        started.elapsed().as_millis()
                    );
                    return Ok(session);
                }
                Err(e) => {
                    log::warn!(
                        "AI {}: saved optimized graph not usable, rebuilt: {e}",
                        kind.name()
                    );
                    entry.discard();
                }
            }
        }
        Ok(optimized::Lookup::Missing) => {}
        Err(e) => {
            log::warn!(
                "AI {}: saved optimized graph not used, rebuilt: {e:#}",
                kind.name()
            );
            entry.discard();
        }
    }
    let started = Instant::now();
    let save = entry.start_save();
    log_subject_load_step(kind, "optimized graph cache save setup", started);
    let save = match save {
        Ok(save) => save,
        Err(e) => {
            if !e.is::<optimized::LinkedCache>() {
                log::info!("AI {}: optimized graph not saved: {e:#}", kind.name());
            }
            return build_session(path, kind, None, tuning);
        }
    };
    let started = Instant::now();
    let saving =
        saving_builder(kind, tuning, &save).and_then(|mut b| Ok(b.commit_from_file(path)?));
    match saving {
        Ok(session) => {
            let created = started.elapsed();
            let publish = Instant::now();
            let saved = save.publish(entry, created >= keep_from);
            log_subject_load_step(kind, "optimized graph cache publication", publish);
            match saved {
                Ok(optimized::Kept::Yes) => {
                    log::info!(
                        "AI {}: CPU session in {} ms, optimized graph saved in {} ms more",
                        kind.name(),
                        created.as_millis(),
                        (started.elapsed() - created).as_millis()
                    );
                    // The session that optimized and saved the graph keeps
                    // what that took: on x86 (Ryzen 5 3600X, glibc with
                    // MALLOC_MMAP_THRESHOLD_=128K as on Windows) Subject's
                    // low-peak graph held 1861 MB resident after it was
                    // created against 851 MB for a session from the saved
                    // graph, and its first run peaked at 2545 against
                    // 1953 MB; dropped and loaded from the saved graph it
                    // peaked at 1999 MB (process VmHWM, ONNX Runtime 1.30,
                    // parallel, no arena; notes: benchmark-results/
                    // brk5-2026-11-27). On a 14 GB laptop that first run
                    // took the app 1.3 GB past its 2.6 GB grant within 9 s
                    // (WBRK4). So it goes, and the session comes from the
                    // graph as every later one does: same bits (the real
                    // models' test), 1–3 s more once.
                    drop(session);
                    return reloaded_from_saved_graph(path, kind, tuning, entry);
                }
                Ok(optimized::Kept::No) => log::info!(
                    "AI {}: CPU session in {} ms, quick enough without a saved graph",
                    kind.name(),
                    created.as_millis()
                ),
                Err(e) => {
                    entry.failed();
                    log::info!("AI {}: optimized graph not saved: {e:#}", kind.name());
                }
            }
            Ok(session)
        }
        // A save that fails (a full disk while ONNX Runtime writes) fails
        // the session: created again without saving.
        Err(e) => {
            log_subject_load_step(kind, "failed session build with graph save", started);
            save.abandon();
            entry.failed();
            log::info!("AI {}: optimized graph not saved: {e:#}", kind.name());
            build_session(path, kind, None, tuning)
        }
    }
}

/// A CPU session of `kind` from its saved optimized `graph`, which needs no
/// optimization.
fn session_from_graph(kind: ModelKind, tuning: Tuning, graph: &Path) -> Result<Session> {
    let load = Instant::now();
    let session = builder(kind, None, tuning)?
        .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Disable)
        .map_err(|e| anyhow!("optimization level: {e}"))?
        .commit_from_file(graph);
    log_subject_load_step(kind, "session build from optimized graph", load);
    Ok(session?)
}

/// The session for `path` from the graph its first session just saved in
/// `entry` (`cpu_session_cached`); built as before, without saving, when
/// the saved graph cannot be used.
fn reloaded_from_saved_graph(
    path: &Path,
    kind: ModelKind,
    tuning: Tuning,
    entry: &optimized::Entry,
) -> Result<Session> {
    let started = Instant::now();
    let session = match entry.lookup() {
        Ok(optimized::Lookup::Graph(graph)) => session_from_graph(kind, tuning, &graph),
        Ok(_) => Err(anyhow!("the saved graph is not in the cache")),
        Err(e) => Err(e),
    };
    match session {
        Ok(session) => {
            log::info!(
                "AI {}: CPU session loaded again from the graph it saved in {} ms",
                kind.name(),
                started.elapsed().as_millis()
            );
            Ok(session)
        }
        Err(e) => {
            log::warn!(
                "AI {}: saved optimized graph not usable after its save, rebuilt: {e:#}",
                kind.name()
            );
            entry.discard();
            build_session(path, kind, None, tuning)
        }
    }
}

/// `builder` for the CPU that saves the optimized graph and its weights
/// where `save` says.
fn saving_builder(
    kind: ModelKind,
    tuning: Tuning,
    save: &optimized::Save,
) -> Result<SessionBuilder> {
    let options = |e: ort::Error<SessionBuilder>| anyhow!("optimized graph options: {e}");
    let builder = builder(kind, None, tuning)?
        .with_optimized_model_path(&save.graph_temp)
        .map_err(options)?
        .with_config_entry("session.save_model_format", "ONNX")
        .map_err(options)?
        .with_config_entry(
            "session.optimized_model_external_initializers_file_name",
            &save.data_name,
        )
        .map_err(options)?
        .with_config_entry(
            "session.optimized_model_external_initializers_min_size_in_bytes",
            optimized::EXTERNAL_MIN_BYTES,
        )
        .map_err(options)?;
    Ok(builder)
}

/// The session options every session has: `tuning`'s threads (as
/// `session_with`), no CPU memory arena (`MemoryPlan::Reuse`; the low-peak
/// plan's on the CPU), `device`'s provider or the CPU.
fn builder(kind: ModelKind, device: Option<&Device>, tuning: Tuning) -> Result<SessionBuilder> {
    let mut builder = Session::builder(runtime::environment()?)?;
    let low_peak = device.is_none() && tuning.plan == MemoryPlan::LowPeak;
    if device.is_none() && tuning.plan.parallel() {
        builder = builder
            .with_parallel_execution(true)
            .map_err(|e| anyhow!("parallel execution: {e}"))?
            .with_config_entry("session.inter_op.allow_spinning", "0")
            .map_err(|e| anyhow!("session spinning: {e}"))?;
    }
    if let Some(threads) = tuning.threads {
        builder = builder
            .with_intra_threads(threads.max(1))
            .map_err(|e| anyhow!("session threads: {e}"))?
            .with_config_entry("session.intra_op.allow_spinning", "0")
            .map_err(|e| anyhow!("session spinning: {e}"))?;
    }
    // No CPU memory arena: it keeps a session's largest intermediate
    // tensors (SAM's encoder about 1 GB, Relight's models about 1 GB more)
    // for as long as the model stays loaded; without it they are freed
    // after each run (notes: benchmark-results/mem-ai-footprint-2026-10-27).
    // The low-peak plan keeps it and shrinks it after each run instead.
    if !low_peak {
        unsafe { check((ort::api().DisableCpuMemArena)(builder.ptr_mut()))? };
    }
    if let Some(device) = device {
        append(&mut builder, device, kind)?;
    } else {
        // Explicit CPU registration bypasses ort's default NPU discovery.
        // Runtime 1.22 has no discoverable CPU device on macOS.
        unsafe {
            let library = libloading::Library::new(runtime::library_path())?;
            let append_cpu: libloading::Symbol<
                unsafe extern "system" fn(
                    *mut ort::sys::OrtSessionOptions,
                    i32,
                ) -> ort::sys::OrtStatusPtr,
            > = library.get(b"OrtSessionOptionsAppendExecutionProvider_CPU\0")?;
            check(append_cpu(builder.ptr_mut(), i32::from(low_peak)))?;
        }
    }
    Ok(builder)
}

/// Run options for a session with `plan` (`Model::run_options`).
fn run_options_for(plan: MemoryPlan) -> Result<ort::session::RunOptions> {
    let mut options = ort::session::RunOptions::new().map_err(|e| anyhow!("run options: {e}"))?;
    if plan == MemoryPlan::LowPeak {
        options
            .set(SHRINK_ARENA.0, SHRINK_ARENA.1)
            .map_err(|e| anyhow!("run options: {e}"))?;
    }
    Ok(options)
}

/// An error if any value is NaN or infinite: a GPU kernel that went wrong
/// (for example an fp16 overflow) makes `Model::run` repeat on the CPU.
pub fn ensure_finite<'a>(values: impl IntoIterator<Item = &'a f32>) -> Result<()> {
    if values.into_iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(anyhow!("the output has non-finite values"))
    }
}

/// True for ONNX Runtime's error after a run was stopped on purpose
/// (`RunOptions::terminate`): not a reason to leave the GPU.
pub fn is_termination(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("terminate flag")
}

/// A loaded model: its session and the provider it runs on.
pub struct Model {
    kind: ModelKind,
    path: PathBuf,
    state: Arc<watch::Slot<Session>>,
    /// The CPU sessions' memory plan (also of one made after a GPU failed).
    plan: MemoryPlan,
}

impl Model {
    /// Loads `path` on the first provider of `candidates(kind, …)` that
    /// accepts it.
    pub fn load(path: &Path, kind: ModelKind) -> Result<Self> {
        let started = Instant::now();
        let settings = settings();
        let forced = forced_provider();
        let providers = candidates(kind, &settings, forced);
        let checks = checks_for(&settings, forced);
        log_subject_load_step(kind, "provider candidate selection", started);
        Self::load_checked(path, kind, &providers, &settings.plugin_dirs, checks)
    }

    /// Loads `path` on the CPU with at most `threads` threads per operator,
    /// which sleep between operators (`session_with`): a model that runs in
    /// the background beside the photographer's work. Its threads take the
    /// calling thread's priority (macOS QoS), so load it on the thread
    /// that runs it.
    pub fn load_cpu_threads(path: &Path, kind: ModelKind, threads: usize) -> Result<Self> {
        ensure_runtime()?;
        let started = Instant::now();
        let tuning = Tuning {
            threads: Some(threads),
            plan: MemoryPlan::Reuse,
        };
        let session = session_with(path, kind, None, tuning)
            .map_err(|e| e.context(format!("loading {} on CPU", path.display())))?;
        log::info!(
            "AI {}: loaded on CPU ({threads} threads) in {} ms",
            kind.name(),
            started.elapsed().as_millis()
        );
        Ok(Self {
            kind,
            path: path.to_path_buf(),
            state: Arc::new(watch::Slot::new(kind.name(), session, Provider::Cpu)),
            plan: MemoryPlan::Reuse,
        })
    }

    /// Loads `path` on the CPU with the low-peak memory plan
    /// (`MemoryPlan::LowPeak`), never on a GPU: for a graph made for it
    /// (BiRefNet's low-peak graph) on a machine short of memory. Runs need
    /// `run_options` to give the arena back after each run.
    pub fn load_cpu_low_peak(path: &Path, kind: ModelKind) -> Result<Self> {
        Self::load_cpu_planned(path, kind, MemoryPlan::LowPeak)
    }

    /// Loads `path` on the CPU with `plan` (`LowPeak` or `LowPeakNoArena`
    /// for a graph made for them; `Reuse` as every CPU session), never on a
    /// GPU. The saved optimized graph serves every plan (its key does not
    /// depend on it).
    pub fn load_cpu_planned(path: &Path, kind: ModelKind, plan: MemoryPlan) -> Result<Self> {
        ensure_runtime()?;
        let started = Instant::now();
        let tuning = Tuning {
            threads: None,
            plan,
        };
        let session = session_with(path, kind, None, tuning)
            .map_err(|e| e.context(format!("loading {} on CPU", path.display())))?;
        let what = match plan {
            MemoryPlan::Reuse => "",
            MemoryPlan::LowPeak => " (low-peak memory plan)",
            MemoryPlan::LowPeakNoArena => " (low-peak memory plan without arena)",
        };
        log::info!(
            "AI {}: loaded on CPU{what} in {} ms",
            kind.name(),
            started.elapsed().as_millis()
        );
        Ok(Self {
            kind,
            path: path.to_path_buf(),
            state: Arc::new(watch::Slot::new(kind.name(), session, Provider::Cpu)),
            plan,
        })
    }

    /// The memory plan of the model's CPU sessions.
    pub fn memory_plan(&self) -> MemoryPlan {
        self.plan
    }

    /// New run options for a run of this model (`RunOptions::terminate`
    /// stops it from another thread): with the low-peak plan they also give
    /// the session's CPU arena back at the end of the run. Pass them to
    /// every run of such a model.
    pub fn run_options(&self) -> Result<ort::session::RunOptions> {
        run_options_for(self.plan)
    }

    /// `load`, but a GPU not checked yet is checked before the model is
    /// returned, as for the CLI and a forced provider, instead of when the
    /// app is idle: for a network whose CPU run takes minutes (AI Denoise's
    /// Full network: 515 s for 24 MP on a Ryzen 5 3600X against 12.5 s on
    /// CUDA, whose check takes 6 s once; GPUCHK1), so its first run is
    /// already on the GPU. A known verdict decides as in `load`, and the
    /// provider candidates (integrated-GPU exception, GPU AI off, a forced
    /// CPU) are the same.
    pub fn load_checking_now(path: &Path, kind: ModelKind) -> Result<Self> {
        Self::load_checking_now_reserved(path, kind, None)
    }

    /// Like `load_checking_now`, sharing the caller's reservation with the
    /// GPU check worker. A timed-out worker keeps it until it exits.
    pub fn load_checking_now_reserved(
        path: &Path,
        kind: ModelKind,
        reservation: Option<CheckReservation>,
    ) -> Result<Self> {
        let settings = settings();
        let forced = forced_provider();
        let providers = candidates(kind, &settings, forced);
        let checks = now_for(checks_for(&settings, forced));
        Self::load_checked_reserved(
            path,
            kind,
            &providers,
            &settings.plugin_dirs,
            checks,
            reservation,
        )
    }

    /// Whether `load_checking_now` of `path` would run a GPU check first: a
    /// candidate GPU offers a device whose verdict for `path` is not known
    /// yet, and no earlier candidate has one that makes it the GPU. Loads
    /// and queues nothing; the caller reserves the check's memory
    /// (`memory_broker`) before the load.
    pub fn gpu_check_pending(path: &Path, kind: ModelKind) -> bool {
        if ensure_runtime().is_err() {
            return false;
        }
        let settings = settings();
        let checks_file = settings.checks_file.as_ref();
        for provider in candidates(kind, &settings, forced_provider()) {
            if provider == Provider::Cpu {
                continue;
            }
            let Ok(device) = device(provider, &settings.plugin_dirs) else {
                continue;
            };
            match check::known(path, kind, &device, checks_file).0 {
                None => return true,
                Some(check::Verdict::Faster) => return false,
                Some(_) => {}
            }
        }
        false
    }

    /// `load` for a file of the model pack, the model known by its name.
    pub fn load_file(path: &Path) -> Result<Self> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let kind = ModelKind::from_file_name(name)
            .ok_or_else(|| anyhow!("{} is not a file of the model pack", path.display()))?;
        Self::load(path, kind)
    }

    /// Loads `path` on the first of `providers` that works and, for a GPU,
    /// whose output matched the CPU's and that ran faster (`check`; the CPU
    /// only if listed). A GPU not checked yet is checked when the app is
    /// idle (`Settings::check_when_idle`, meanwhile the next provider) or
    /// before the model is used.
    pub fn load_on(
        path: &Path,
        kind: ModelKind,
        providers: &[Provider],
        dirs: &[PathBuf],
    ) -> Result<Self> {
        let checks = checks_for(&settings(), forced_provider());
        Self::load_checked(path, kind, providers, dirs, checks)
    }

    /// `load_on`, but a GPU not checked yet for `path` is checked now, before
    /// the model is returned, instead of when the app is idle: for a graph
    /// prepared on the user's request ahead of a batch that holds checks back
    /// (Super Resolution's Fast graph, prepared in the Export dialog), which
    /// would otherwise run the whole batch on the CPU. A known verdict is used
    /// as `load_on` uses it.
    pub fn load_on_checked_now(
        path: &Path,
        kind: ModelKind,
        providers: &[Provider],
        dirs: &[PathBuf],
    ) -> Result<Self> {
        let checks = now_for(checks_for(&settings(), forced_provider()));
        Self::load_checked(path, kind, providers, dirs, checks)
    }

    /// Loads `path` on the first GPU provider of `candidates(kind, …)` that
    /// registers, only when it may run there now: its check on that device
    /// found it matching the CPU and faster (checks off, or run at once as
    /// for the CLI and a forced provider: checked now). Otherwise `None`,
    /// and a GPU not checked yet gets its check queued for when the app is
    /// idle, so a later load can use the file. Never the CPU: for a GPU-only
    /// variant of a model whose caller then loads the usual graph
    /// (Super Resolution's fp16 graph beside its fp32 graph).
    pub fn load_on_checked_gpu(path: &Path, kind: ModelKind) -> Option<Self> {
        ensure_runtime().ok()?;
        let settings = settings();
        let forced = forced_provider();
        let checks = checks_for(&settings, forced);
        let device = first_gpu(kind, &settings, forced)?;
        if checks != check::Checks::Off {
            check::CHECKS.activity();
        }
        let started = Instant::now();
        let file = settings.checks_file.as_ref();
        let (known, _) = check::known(path, kind, &device, file);
        let session = match check::plan(known, checks, true) {
            Plan::Use => session(path, kind, Some(&device)),
            Plan::CheckNow => check::check_once(path, kind, &device, file, None),
            Plan::Skip => Err(anyhow!("its check on this device did not pass")),
            Plan::Queue => {
                check::queue(path, kind, &device, file);
                Err(anyhow!("its check on this device has not run yet"))
            }
        };
        match session {
            Ok(session) => {
                log::info!(
                    "AI {}: {} loaded on {} ({}) in {} ms",
                    kind.name(),
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    device.provider,
                    device.label,
                    started.elapsed().as_millis()
                );
                Some(Self {
                    kind,
                    path: path.to_path_buf(),
                    state: Arc::new(watch::Slot::new(kind.name(), session, device.provider)),
                    plan: MemoryPlan::Reuse,
                })
            }
            Err(e) => {
                log::info!(
                    "AI {}: {} not on {}: {e:#}",
                    kind.name(),
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    device.provider
                );
                None
            }
        }
    }

    /// Whether `load_on_checked_gpu` would load `path` on a GPU now without
    /// a check: its check on that GPU found it matching the CPU and faster.
    /// Loads nothing and queues nothing (a cheap lookup), so a caller that
    /// keeps a model loaded can switch to `path` once its idle check passed.
    pub fn passed_gpu_check(path: &Path, kind: ModelKind) -> bool {
        if ensure_runtime().is_err() {
            return false;
        }
        let settings = settings();
        let forced = forced_provider();
        first_gpu(kind, &settings, forced).is_some_and(|device| {
            let (known, _) = check::known(path, kind, &device, settings.checks_file.as_ref());
            known == Some(check::Verdict::Faster)
        })
    }

    /// `load_on` with `checks` (`Off`: benchmarks report the GPU's output
    /// as it is).
    pub(crate) fn load_checked(
        path: &Path,
        kind: ModelKind,
        providers: &[Provider],
        dirs: &[PathBuf],
        checks: check::Checks,
    ) -> Result<Self> {
        Self::load_checked_reserved(path, kind, providers, dirs, checks, None)
    }

    fn load_checked_reserved(
        path: &Path,
        kind: ModelKind,
        providers: &[Provider],
        dirs: &[PathBuf],
        checks: check::Checks,
        reservation: Option<CheckReservation>,
    ) -> Result<Self> {
        // Only one check can share the load's reservation. A timed-out
        // worker may still hold it while the next provider checks.
        let mut reservation = reservation;
        // ONNX Runtime missing or broken: an error saying so, not a panic.
        let setup = Instant::now();
        ensure_runtime()?;
        // A load is the photographer's work too: a running check gives way.
        if checks != check::Checks::Off {
            check::CHECKS.activity();
        }
        let checks_file = settings().checks_file;
        log_subject_load_step(kind, "provider setup", setup);
        let mut last_error = anyhow!("no provider to try");
        // Checks for this load: queued, and the model waits for their
        // verdicts, once it is loaded.
        let mut queued = Vec::new();
        for &provider in providers {
            let started = Instant::now();
            let attempt = if provider == Provider::Cpu {
                session(path, kind, None).map(|s| (s, "CPU".to_string()))
            } else {
                device(provider, dirs).and_then(|device| {
                    let (known, key) = check::known(path, kind, &device, checks_file.as_ref());
                    let cpu_after = providers.contains(&Provider::Cpu);
                    log_subject_load_step(
                        kind,
                        "GPU provider registration and check lookup",
                        started,
                    );
                    let gpu = match check::plan(known, checks, cpu_after) {
                        Plan::Use => session(path, kind, Some(&device))?,
                        // A known "differs" or "slower" needs no GPU session
                        // (its creation alone compiles shaders).
                        Plan::Skip => {
                            return Err(check::outcome(known.unwrap(), &key).unwrap_err());
                        }
                        Plan::CheckNow => check::check_once(
                            path,
                            kind,
                            &device,
                            checks_file.as_ref(),
                            reservation.take(),
                        )?,
                        // The first click does not wait for a measurement
                        // (gap G76): the CPU now, the check when idle.
                        // Queued once the CPU model is registered for its
                        // verdict, so the check finds that model's session
                        // and makes no CPU session of its own beside it.
                        Plan::Queue => {
                            queued.push((key, device.clone()));
                            return Err(anyhow!("its check on this device has not run yet"));
                        }
                    };
                    Ok((gpu, device.label.clone()))
                })
            };
            match attempt {
                Ok((session, label)) => {
                    log::info!(
                        "AI {}: loaded on {provider} ({label}) in {} ms",
                        kind.name(),
                        started.elapsed().as_millis()
                    );
                    let state = Arc::new(watch::Slot::new(kind.name(), session, provider));
                    for (key, device) in queued {
                        check::wait_for(key, &state);
                        check::queue(path, kind, &device, checks_file.as_ref());
                    }
                    return Ok(Self {
                        kind,
                        path: path.to_path_buf(),
                        state,
                        plan: MemoryPlan::Reuse,
                    });
                }
                Err(e) => {
                    if provider != Provider::Cpu {
                        log::info!(
                            "AI {}: not on {provider} after {} ms: {e:#}",
                            kind.name(),
                            started.elapsed().as_millis()
                        );
                    }
                    last_error = e.context(format!("loading {} on {provider}", path.display()));
                }
            }
        }
        Err(last_error)
    }

    pub fn kind(&self) -> ModelKind {
        self.kind
    }

    /// The model file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// While any model runs, also background tagging on a few CPU threads,
    /// no GPU check runs (`background`): it would compete with the run and
    /// time the CPU too slow.
    fn busy(&self) -> background::Busy<check::Job> {
        check::CHECKS.busy()
    }

    /// A new CPU session of this model, after a GPU failed.
    fn cpu_session(&self) -> Result<Session> {
        let tuning = Tuning {
            threads: None,
            plan: self.plan,
        };
        session_with(&self.path, self.kind, None, tuning)
    }

    /// `run` that never waits for a hung GPU (`watch`): on a GPU, `f` runs
    /// on a thread of its own, and a run that takes longer than its limit
    /// is left behind with its session while the model, and every caller
    /// waiting for it, moves to a new CPU session for good.
    pub fn run_watched<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: Fn(&mut Session) -> Result<T> + Send + Sync + 'static,
    {
        self.run_watched_observed(&|| {}, f)
    }

    /// Like `run_watched`, notifying the caller before a CPU session is
    /// created or run. The callback runs on the original thread.
    pub fn run_watched_observed<T, F>(&self, before_cpu: &dyn Fn(), f: F) -> Result<T>
    where
        T: Send + 'static,
        F: Fn(&mut Session) -> Result<T> + Send + Sync + 'static,
    {
        let _busy = self.busy();
        self.state
            .run_watched_observed(f, is_termination, || self.cpu_session(), before_cpu)
    }

    /// The provider the model runs on now (never waits for a run).
    pub fn provider(&self) -> Provider {
        self.state.provider()
    }

    /// Runs `f` on the session where it is, never moving to the CPU (for
    /// benchmarks and tests).
    pub fn run_without_fallback<T>(&self, f: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
        // Moebius runs this way too: a GPU check must not run beside it.
        let _busy = self.busy();
        self.state.session().with(f)
    }

    /// Runs `f` on the session. When it fails on a GPU (other than being
    /// stopped on purpose), the model moves to the CPU for good and `f`
    /// runs again there; `f` should return an error for unusable output
    /// (`ensure_finite`).
    pub fn run<T>(&self, f: impl FnMut(&mut Session) -> Result<T>) -> Result<T> {
        let _busy = self.busy();
        self.state.run(f, is_termination, || self.cpu_session())
    }
}

#[cfg(test)]
mod tests {
    /// GPUCHK1: the idle check is brought forward to before the first use;
    /// the other modes stay as they are, and a model without a verdict then
    /// checks first, with the CPU only after it.
    #[test]
    fn checking_now_turns_the_idle_check_into_a_check_before_use() {
        use super::check::{Checks, Plan, plan};
        assert_eq!(super::now_for(Checks::Idle), Checks::Now);
        assert_eq!(super::now_for(Checks::Now), Checks::Now);
        assert_eq!(super::now_for(Checks::Off), Checks::Off);
        assert_eq!(plan(None, Checks::Idle, true), Plan::Queue);
        assert_eq!(
            plan(None, super::now_for(Checks::Idle), true),
            Plan::CheckNow
        );
    }

    use super::*;

    fn settings(gpu: bool) -> Settings {
        Settings {
            gpu,
            plugin_dirs: Vec::new(),
            checks_file: None,
            check_when_idle: false,
            optimized_graphs: None,
        }
    }

    #[test]
    fn a_rejected_gpu_check_keeps_a_model_off_the_gpu_and_a_pending_one_does_not() {
        use check::Verdict;
        assert!(gpu_verdict_allows(Some(Verdict::Faster)));
        assert!(
            gpu_verdict_allows(None),
            "not checked yet: checked or queued at load"
        );
        assert!(!gpu_verdict_allows(Some(Verdict::Differs)));
        assert!(!gpu_verdict_allows(Some(Verdict::Slower)));
    }

    #[test]
    fn the_denoise_networks_are_files_of_the_pack() {
        assert_eq!(
            ModelKind::from_file_name("nlmf.onnx"),
            Some(ModelKind::Denoise)
        );
        assert_eq!(
            ModelKind::from_file_name("fast_denoise_v1.onnx"),
            Some(ModelKind::Denoise)
        );
        assert_eq!(
            ModelKind::from_file_name("xtrans_denoise_v1.onnx"),
            Some(ModelKind::Denoise)
        );
    }

    #[test]
    fn gpu_ai_off_in_preferences_is_the_cpu_path() {
        assert_eq!(cpu_only_of(None, false, false), !cfg!(target_os = "macos"));
        assert!(cpu_only_of(None, true, true));
        assert!(!cpu_only_of(None, false, true));
        // A forced provider wins over the preference.
        assert!(!cpu_only_of(Some(Provider::WebGpu), false, false));
        assert!(cpu_only_of(Some(Provider::Cpu), false, true));
    }

    #[test]
    fn the_cpu_is_always_last() {
        for kind in ModelKind::ALL {
            for gpu in [false, true] {
                for forced in [
                    None,
                    Some(Provider::Cpu),
                    Some(Provider::WebGpu),
                    Some(Provider::Cuda),
                ] {
                    let list = candidates(kind, &settings(gpu), forced);
                    assert_eq!(
                        list.last(),
                        Some(&Provider::Cpu),
                        "{kind:?} {gpu} {forced:?}"
                    );
                    assert_eq!(list.iter().filter(|p| **p == Provider::Cpu).count(), 1);
                }
            }
        }
    }

    #[test]
    fn the_preference_turns_the_gpu_off() {
        assert_eq!(
            candidates(ModelKind::Subject, &settings(false), None),
            vec![Provider::Cpu]
        );
        assert_eq!(
            candidates(ModelKind::Subject, &settings(true), None),
            vec![Provider::Cuda, Provider::WebGpu, Provider::Cpu]
        );
    }

    /// `keep_models_on_cpu` (an integrated GPU under a compile limit): the
    /// CPU only whatever the preference; a forced provider still wins.
    #[test]
    fn models_kept_on_the_cpu_try_no_gpu() {
        for kind in ModelKind::ALL {
            assert_eq!(
                candidates_of(kind, &settings(true), None, true, || panic!("unused probe")),
                vec![Provider::Cpu]
            );
        }
        assert_eq!(
            candidates_of(
                ModelKind::Subject,
                &settings(true),
                Some(Provider::WebGpu),
                true,
                || panic!("unused probe"),
            ),
            vec![Provider::WebGpu, Provider::Cpu]
        );
    }

    #[test]
    fn large_models_stay_on_cpu_with_integrated_graphics() {
        use wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, Other};
        for (adapters, integrated) in [
            (&[IntegratedGpu, Cpu][..], true),
            (&[DiscreteGpu][..], false),
            (&[IntegratedGpu, DiscreteGpu][..], false),
            (&[Other][..], false),
            (&[][..], false),
        ] {
            for (kind, large) in [(ModelKind::Subject, true), (ModelKind::Sky, false)] {
                let providers = candidates_of(kind, &settings(true), None, false, || {
                    integrated_only(adapters.iter().copied())
                });
                let expected = if integrated && large {
                    vec![Provider::Cpu]
                } else {
                    vec![Provider::Cuda, Provider::WebGpu, Provider::Cpu]
                };
                assert_eq!(providers, expected, "{adapters:?} {kind:?}");
            }
        }
        assert_eq!(ai_backend("macos"), None);
    }

    #[test]
    fn forced_provider_bypasses_the_integrated_gpu_rule() {
        for forced in [Provider::Cpu, Provider::WebGpu, Provider::Cuda] {
            let providers = candidates_of(
                ModelKind::Subject,
                &settings(true),
                Some(forced),
                false,
                || panic!("a forced provider skips adapter discovery"),
            );
            assert_eq!(providers.first(), Some(&forced));
            assert_eq!(providers.last(), Some(&Provider::Cpu));
        }
    }

    #[test]
    fn measured_exceptions_stay_on_the_cpu_unless_forced() {
        assert_eq!(
            candidates(ModelKind::FaceMesh, &settings(true), None),
            vec![Provider::Cpu]
        );
        assert_eq!(
            candidates(ModelKind::FaceMesh, &settings(true), Some(Provider::WebGpu)),
            vec![Provider::WebGpu, Provider::Cpu]
        );
        assert_eq!(
            candidates(ModelKind::Subject, &settings(false), Some(Provider::Cpu)),
            vec![Provider::Cpu]
        );
    }

    #[test]
    fn models_with_unmeasured_or_external_weights_keep_no_optimized_graph() {
        let excluded: Vec<ModelKind> = ModelKind::ALL
            .into_iter()
            .filter(|k| !k.keeps_optimized_graph())
            .collect();
        assert_eq!(
            excluded,
            [
                ModelKind::TagText,
                ModelKind::Denoise,
                ModelKind::MoebiusUnet,
                ModelKind::MoebiusEncoder,
                ModelKind::MoebiusDecoder,
                ModelKind::SuperResolution
            ]
        );
    }

    #[test]
    fn only_subject_on_webgpu_runs_without_the_buffer_cache() {
        for kind in ModelKind::ALL {
            for provider in [Provider::Cpu, Provider::WebGpu, Provider::Cuda] {
                let options = kind.provider_options(provider);
                if (kind, provider) == (ModelKind::Subject, Provider::WebGpu) {
                    assert_eq!(options, &[("storageBufferCacheMode", "disabled")]);
                } else {
                    assert!(options.is_empty(), "{kind:?} {provider}");
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_face_parser_avoids_the_crashing_webgpu_provider() {
        assert_eq!(
            candidates(ModelKind::FaceParser, &settings(true), None),
            vec![Provider::Cuda, Provider::Cpu]
        );
        // Explicit benchmarks may still measure the provider.
        assert_eq!(
            candidates(
                ModelKind::FaceParser,
                &settings(true),
                Some(Provider::WebGpu)
            ),
            vec![Provider::WebGpu, Provider::Cpu]
        );
    }

    #[test]
    fn names_round_trip() {
        for kind in ModelKind::ALL {
            assert_eq!(ModelKind::parse(kind.name()), Some(kind));
        }
        for provider in [Provider::Cpu, Provider::WebGpu, Provider::Cuda] {
            assert_eq!(Provider::parse(provider.name()), Some(provider));
        }
        assert_eq!(Provider::parse("metal"), None);
    }

    #[test]
    fn a_missing_plugin_is_an_error_not_a_panic() {
        let dir = std::env::temp_dir().join("rawtonic-onnx-no-plugins");
        let error = device(Provider::WebGpu, &[dir]).unwrap_err();
        assert!(error.to_string().contains("not installed"), "{error}");
    }

    #[test]
    fn a_plugin_in_a_relative_folder_is_registered_by_its_absolute_path() {
        // Tests run in the crate's folder, which holds src/lib.rs.
        let found = plugin_library(&[PathBuf::from("missing"), PathBuf::from("src")], "lib.rs")
            .expect("src/lib.rs is found");
        assert!(found.is_absolute(), "{}", found.display());
        assert_eq!(
            found,
            std::env::current_dir().unwrap().join("src").join("lib.rs")
        );
    }

    #[test]
    fn non_finite_output_is_an_error() {
        assert!(ensure_finite(&[0.0, 1.0, -2.5]).is_ok());
        assert!(ensure_finite(&[0.0, f32::NAN]).is_err());
        assert!(ensure_finite(&[f32::INFINITY]).is_err());
    }

    #[test]
    fn only_a_stopped_run_counts_as_termination() {
        assert!(is_termination(&anyhow!(
            "Exiting due to terminate flag being set to true."
        )));
        assert!(!is_termination(&anyhow!("D3D12 device lost")));
    }
}
