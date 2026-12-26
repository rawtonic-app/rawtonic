mod relight;
use crate::state::ai::AiState;
use crate::state::lock::lock_recover;
pub use rawtonic_engine::masks::{
    AiDepthMaskParameters, AiForegroundMaskParameters, AiPeopleMaskParameters, AiSkyMaskParameters,
    AiSubjectMaskParameters,
};
pub use relight::{
    SubjectContext, analyze_subject, get_or_init_people_normals_model, get_or_init_relight_model,
    run_relight_model,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use image::imageops::{self, FilterType};
use image::{DynamicImage, GenericImageView, GrayImage, ImageBuffer, Luma, Rgba, RgbaImage};
use ndarray::{Array, IxDyn};
use ort::value::Tensor;
use rayon::prelude::*;
use tauri::Emitter;
use tauri::Manager;
use tokenizers::Tokenizer;

// The Sky and Subject networks and their masks live in `rawtonic_segment`
// (the CLI's exports compute the same masks).
#[cfg(target_os = "macos")]
use rawtonic_segment::{
    CORE_ML_UNITS, SKY_CORE_ML_FILES, SKY_CORE_ML_PACKAGE, SUBJECT_CORE_ML_FILES,
    SUBJECT_CORE_ML_PACKAGE,
};
use rawtonic_segment::{
    LANDSCAPE_FILENAME, LANDSCAPE_SHA256, SKYSEG_FILENAME, SKYSEG_SHA256, SUBJECT_FILENAME,
    SUBJECT_SHA256, box_filter_opt, display_rgb8, fast_guided_filter, file_has_sha256,
    resize_exact_triangle, run_single,
};
pub use rawtonic_segment::{
    LandscapeModel, LandscapeProbabilities, SkyModel, SubjectModel, run_sky_seg_model,
    run_subject_model, subject_selection,
};

/// Rawtonic's model pack: files rebuilt from their authors' releases, with
/// licenses (docs/MODELS.md, scripts/models/build_model_pack.py);
/// `scripts/models/install_models.sh` installs them ahead with `gh`.
const MODEL_PACK_URL: &str =
    "https://github.com/rawtonic-app/models/releases/download/pack-2026-11-26";

// SAM 2.1 Hiera-T (Meta, Apache-2.0 weights), exported by
// scripts/models/export_sam2.py: the photo stretched to 1024 x 1024 in,
// point/box masks out. It replaced SAM ViT-B on 2026-10-09 (docs/MODELS.md).
const ENCODER_FILENAME: &str = "sam2.1_tiny_encoder.onnx";
const DECODER_FILENAME: &str = "sam2.1_tiny_decoder.onnx";
const SAM_INPUT_SIZE: u32 = 1024;
/// Long edge of the decoder's first-pass mask, which only places the second
/// pass's prompt points (four pixels per cell of its 256 × 256 mask).
const SAM_FIRST_PASS_EDGE: u32 = 1024;
/// Long edge up to which the final mask and its edge refinement run at the
/// photo's size; above it they run on a grid that many times coarser and
/// the refinement's coefficients are applied to the full-size photo.
const SAM_REFINE_EDGE: u32 = 2048;
const ENCODER_SHA256: &str = "b6249b5dfb882d3eaf447d57273340005cd6efd9645c0004f86ab197a7170226";
const DECODER_SHA256: &str = "998c1cc053a2aad703fd2519fe890a1f80115b238a0da6d7b5fba70b210131d7";
// The same encoder as a Core ML program (scripts/models/convert_sam2_coreml.py,
// fp32), macOS's fast path: about 0.07 s on an M5 Pro's GPU instead of
// 0.48-0.68 s on ONNX Runtime's CPU; through the decoder and refinement 186
// of 192 click and box masks on 32 RAWs agree with the ONNX model's on
// every pixel at their 50 % threshold, the lowest IoU there 0.99995
// (docs/MODELS.md). Input the same values as float. Its
// three files are put back together into the package Core ML compiles.
#[cfg(target_os = "macos")]
const SAM_ENCODER_CORE_ML_PACKAGE: &str = "sam2.1_tiny_encoder.mlpackage";
#[cfg(target_os = "macos")]
const SAM_ENCODER_CORE_ML_FILES: [(&str, &str, &str); 3] = [
    (
        "sam2_tiny_encoder_coreml_Manifest.json",
        "Manifest.json",
        "935b1ef0c97fe51b4999919c28b9c91151c648c72571c1d5c3c49dd6e9b3b184",
    ),
    (
        "sam2_tiny_encoder_coreml_model.mlmodel",
        "Data/com.apple.CoreML/model.mlmodel",
        "b162a38bf7f49516a7b2ad61d05040d01299f039f7e9e88efc6b79ac02b067ac",
    ),
    (
        "sam2_tiny_encoder_coreml_weight.bin",
        "Data/com.apple.CoreML/weights/weight.bin",
        "c57153f55bd4cfabbd31de6807025c996222e9cb1c575b6fec160f43e17adfa0",
    ),
];
const SAM_ENCODER_OUTPUTS: [&str; 3] = ["image_embed", "high_res_feats_0", "high_res_feats_1"];

// SigLIP 2 B/16 for automatic tags (scripts/models/export_siglip2.py). The
// built-in tags need only the image encoder and their precomputed text
// embeddings; the text encoder and tokenizer load for the user's own tags.
pub(crate) const SIGLIP_VISION_FILENAME: &str = "siglip2_vision.onnx";
pub(crate) const SIGLIP_VISION_SHA256: &str =
    "d6e4f91fd3779a524d912eef6113ccc816e2c01044e2e27cc166493b0e730fe8";
const SIGLIP_TAGS_FILENAME: &str = "siglip2_tags.bin";
const SIGLIP_TAGS_SHA256: &str = "625a8fd388c3cc762ce20818df1cacf478b6d6747a0c3664c9fe13776479c449";
const SIGLIP_TEXT_FILENAME: &str = "siglip2_text.onnx";
const SIGLIP_TEXT_SHA256: &str = "1ee7842ea9a96bf8e19951d237db8ee00ca482bf1745027967be976420acc557";
pub(crate) const SIGLIP_TOKENIZER_FILENAME: &str = "siglip2_tokenizer.json";
pub(crate) const SIGLIP_TOKENIZER_SHA256: &str =
    "1de36bea24b2b16b25cc27a4b5ea9c86e2e2ecc3c018cb7d5338f0030d84e4bb";
/// Width of a SigLIP 2 B/16 embedding.
pub const SIGLIP_EMBED_DIM: usize = 768;

// MI-GAN (Picsart AI Research, MIT weights): the authors' ONNX pipeline,
// which crops around the hole, inpaints at 512 × 512 and blends back.
const INPAINT_FILENAME: &str = "migan_pipeline_v2.onnx";
const INPAINT_SHA256: &str = "6f1f3530a1a2324b19752018ce756088b07973cda8d7d890034ace5c8a48c40b";

const DEPTH_FILENAME: &str = "depth_anything_v2_vits.onnx";
const DEPTH_INPUT_SIZE: u32 = 518;
const DEPTH_SHA256: &str = "d2b11a11c1d4a12b47608fa65a17ee9a4c605b55ee1730c8e3b526304f2562be";

/// SAM 2.1 for object (click and box) masks and Quick Erase, loaded on its
/// own: a first object mask after a launch waits only for these 64 MB, not
/// for BiRefNet (470 MB), sky and depth.
pub struct SamModels {
    pub encoder: SamEncoder,
    /// Shared with the models that take the Core ML encoder's place
    /// (`prepare_sam_core_ml`).
    pub decoder: Arc<rawtonic_onnx::Model>,
}

/// SAM 2.1's image encoder: the Core ML program on macOS when it loads,
/// else the ONNX model on ONNX Runtime.
pub enum SamEncoder {
    Onnx(rawtonic_onnx::Model),
    #[cfg(target_os = "macos")]
    CoreMl(rawtonic_denoise::coreml::CoreMlModel),
}

impl SamEncoder {
    /// Runs the Core ML program.
    pub fn on_core_ml(&self) -> bool {
        match self {
            SamEncoder::Onnx(_) => false,
            #[cfg(target_os = "macos")]
            SamEncoder::CoreMl(_) => true,
        }
    }

    pub fn backend_name(&self) -> String {
        match self {
            SamEncoder::Onnx(model) => format!("ONNX Runtime ({})", model.provider()),
            #[cfg(target_os = "macos")]
            SamEncoder::CoreMl(_) => "Core ML".to_string(),
        }
    }
}

pub struct TagModels {
    pub vision: rawtonic_onnx::Model,
    /// `SIGLIP_EMBED_DIM` values per entry of `TAG_CANDIDATES`, in its order.
    pub tag_embeddings: Vec<f32>,
    /// Loaded only when the user has their own tags.
    pub text: Option<TextEncoder>,
}

pub struct TextEncoder {
    pub session: rawtonic_onnx::Model,
    pub tokenizer: Tokenizer,
}

/// Not `Clone`: 16 MiB of features, shared through an `Arc` (`AiModels::embeddings`)
/// so a click holding it holds no second copy (the decoder copies it into
/// its input tensors per run, as before; G74 OBJW3).
pub struct ImageEmbeddings {
    pub path_hash: String,
    /// SAM 2's image embedding [1, 256, 64, 64].
    pub embeddings: Array<f32, IxDyn>,
    /// SAM 2's high-resolution features [1, 32, 256, 256] and [1, 64, 128, 128].
    pub high_res_feats: [Array<f32, IxDyn>; 2],
    pub original_size: (u32, u32),
}

/// A finished Subject or Sky mask: the network's probability at the size of
/// the photo with its geometry, as the PNG data URL the recipe stores.
#[derive(Clone)]
pub struct CachedMask {
    /// The photo and its geometry (`ai_commands::geometry_key`).
    pub key: String,
    pub mask_data_base64: Arc<String>,
}

/// Subject and Sky masks kept, each (the photos last worked on, at about
/// 0.1-2 MB each).
pub const AI_MASKS_KEPT: usize = 4;

#[derive(Clone)]
pub struct CachedDepthMap {
    pub path_hash: String,
    pub depth_image: GrayImage,
    pub original_size: (u32, u32),
}

#[derive(Default)]
pub struct AiModels {
    /// UperNet for Sky masks, loaded on its own (119 MB): Sky does not wait
    /// for the depth model.
    pub sky_model: Option<Arc<SkyModel>>,
    pub depth_model: Option<Arc<rawtonic_onnx::Model>>,
    pub relight_model: Option<Arc<rawtonic_onnx::Model>>,
    /// DAViD people normals for Relight (`relight::run_people_normals`).
    pub people_normals_model: Option<Arc<rawtonic_onnx::Model>>,
    pub sam_models: Option<Arc<SamModels>>,
    pub tag_models: Option<Arc<TagModels>>,
    pub inpaint_model: Option<Arc<rawtonic_onnx::Model>>,
    /// Moebius, the guide of Remove's large holes (`moebius`).
    pub moebius: Option<Arc<crate::moebius::Moebius>>,
    /// The open photo's SAM encoding with its geometry, shared with the
    /// clicks that use it.
    pub embeddings: Option<Arc<ImageEmbeddings>>,
    pub depth_map: Option<CachedDepthMap>,
    pub subject_model: Option<Arc<SubjectModel>>,
    /// Finished Subject masks, newest last (`AI_MASKS_KEPT`).
    pub subject_masks: Vec<CachedMask>,
    /// Finished Sky masks, newest last (`AI_MASKS_KEPT`).
    pub sky_masks: Vec<CachedMask>,
    /// UperNet with the landscape-parts head, loaded on its own (119 MB).
    pub landscape_model: Option<Arc<LandscapeModel>>,
    /// The landscape model's part probabilities of the photos last worked
    /// on, newest last (`AI_MASKS_KEPT`; 6 × at most 512² bytes each): every
    /// part of a photo comes from one run.
    pub landscape_runs: Vec<CachedLandscape>,
}

/// One run of the landscape model on a photo with its geometry.
#[derive(Clone)]
pub struct CachedLandscape {
    /// The photo and its geometry (`ai_commands::geometry_key`).
    pub key: String,
    /// The size of the photo with its geometry (the masks' size).
    pub size: (u32, u32),
    pub probabilities: Arc<LandscapeProbabilities>,
}

/// Puts a freshly loaded model into the state with `store`, unless the
/// models were unloaded since its load began (`generation`): then its caller
/// uses it once and the next use loads again (`ai_lifecycle`).
fn keep_model(ai_state: &AiState, generation: u64, store: impl FnOnce(&mut AiModels)) {
    let mut ai = lock_recover(&ai_state.models);
    if ai_state.lifecycle.keep(generation) {
        store(ai.get_or_insert_with(AiModels::default));
    } else {
        log::info!("AI: a model loaded during an unload is not kept");
    }
}

fn edt_1d(f: &mut [f32], v: &mut [usize], z: &mut [f32], d: &mut [f32]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    for q in 1..n {
        let mut s = ((f[q] + (q * q) as f32) - (f[v[k]] + (v[k] * v[k]) as f32))
            / (2.0 * (q as f32 - v[k] as f32));
        while s <= z[k] {
            if k == 0 {
                break;
            }
            k -= 1;
            s = ((f[q] + (q * q) as f32) - (f[v[k]] + (v[k] * v[k]) as f32))
                / (2.0 * (q as f32 - v[k] as f32));
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f32::INFINITY;
    }
    k = 0;
    for (q, d_q) in d[..n].iter_mut().enumerate() {
        while z[k + 1] < q as f32 {
            k += 1;
        }
        let diff = q as f32 - v[k] as f32;
        *d_q = diff * diff + f[v[k]];
    }
    f.copy_from_slice(&d[..n]);
}

/// Euclidean distance of every `true` cell of `grid` to the nearest `false`
/// one (0 for `false` cells).
pub(crate) fn edt_2d(grid: &[bool], width: usize, height: usize) -> Vec<f32> {
    let area = width * height;
    let mut f = vec![0.0; area];
    for i in 0..area {
        f[i] = if grid[i] { 1e10 } else { 0.0 };
    }

    let max_dim = width.max(height);
    let mut v = vec![0; max_dim];
    let mut z = vec![0.0; max_dim + 1];
    let mut d = vec![0.0; max_dim];

    for y in 0..height {
        let start = y * width;
        let end = start + width;
        edt_1d(&mut f[start..end], &mut v, &mut z, &mut d);
    }

    let mut col = vec![0.0; height];
    for x in 0..width {
        for y in 0..height {
            col[y] = f[y * width + x];
        }
        edt_1d(&mut col, &mut v, &mut z, &mut d);
        for y in 0..height {
            f[y * width + x] = col[y];
        }
    }

    f.into_iter().map(|v| v.sqrt()).collect()
}

/// The app's model folder (`<app data>/models`).
pub(crate) fn models_dir(app_handle: &tauri::AppHandle) -> Result<PathBuf> {
    get_models_dir(app_handle)
}

/// GPU execution providers for the AI models (rawtonic-onnx): the plugin
/// libraries bundled beside ONNX Runtime in `resources` (WebGPU), then the
/// model folder (where `install_models.sh --cuda` puts NVIDIA's CUDA
/// plugin). `gpu` is the preference; off, every model runs on the CPU.
/// Nothing is downloaded here.
pub fn configure_acceleration(app_handle: &tauri::AppHandle, resources: &Path, gpu: bool) {
    let mut plugin_dirs = rawtonic_onnx::default_plugin_dirs();
    plugin_dirs.push(resources.to_path_buf());
    if let Ok(models) = app_handle.path().app_data_dir().map(|d| d.join("models")) {
        plugin_dirs.push(models);
    }
    plugin_dirs.dedup();
    // Runs before the logger is set up, like the ORT_DYLIB_PATH line.
    rawtonic_runtime::cli_println!(
        "AI: GPU providers {} (plugin folders {:?})",
        if gpu { "allowed" } else { "off by preference" },
        plugin_dirs
    );
    // A model runs on a GPU only after its output there matched the CPU's
    // and ran faster, measured once per device when the app is idle (the
    // model on the CPU until then, so the first AI click never waits for
    // the measurement, gap G76); the verdicts are kept per device.
    let checks_file = app_handle
        .path()
        .app_data_dir()
        .ok()
        .map(|d| d.join("ai-gpu-checks.tsv"));
    // CPU sessions keep their models' optimized graphs in the app's cache
    // (Storage: "Prepared AI models", under the AI cache limit), so later
    // sessions skip the graph optimization (gap G76, AIW2).
    let optimized_graphs = crate::storage::optimized_graphs_dir(app_handle);
    rawtonic_onnx::configure(rawtonic_onnx::Settings {
        gpu,
        plugin_dirs,
        checks_file,
        check_when_idle: true,
        optimized_graphs,
    });
}

/// The local ONNX Runtime, or an error saying it is missing or broken.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn ensure_runtime() -> Result<()> {
    ensure_local_runtime()
}

pub(crate) fn get_models_dir(app_handle: &tauri::AppHandle) -> Result<PathBuf> {
    let models_dir = app_handle.path().app_data_dir()?.join("models");
    if !models_dir.exists() {
        fs::create_dir_all(&models_dir)?;
    }
    Ok(models_dir)
}

/// A model download streamed to disk (G74/FET1): its bytes go to a
/// temporary file of its own beside `dest` (`rawtonic_fs::AtomicWriter`)
/// and into a SHA-256 as they arrive, so a fetch holds only the piece in
/// flight in memory, never the whole file. Only `finish` with the pinned
/// SHA-256 renames it over `dest` (never deleted first, never a name another
/// load or the CLI writes at the same time); dropped before (a cut
/// connection, an error) or with the wrong SHA-256, the temporary file goes
/// and `dest` stays as it was.
struct VerifiedDownload {
    file: rawtonic_fs::AtomicWriter,
    hash: sha2::Sha256,
    received: u64,
    dest: PathBuf,
}

impl VerifiedDownload {
    fn new(dest: &Path) -> Result<Self> {
        use sha2::Digest as _;
        let parent = dest.parent().ok_or_else(|| {
            anyhow::anyhow!(
                "Cannot determine parent directory for downloaded asset {}",
                dest.display()
            )
        })?;
        fs::create_dir_all(parent)?;
        // Temporary files of an earlier download a crash or a kill left (a
        // live download writes its own all along).
        remove_download_leftovers(parent, std::time::SystemTime::now());
        let file = rawtonic_fs::AtomicWriter::new(dest)?;
        // Held while it is written: a sweep of another process (or after a
        // sleep that aged the file) sees a live download (MODELDL1).
        file.temp_file().try_lock().map_err(std::io::Error::other)?;
        Ok(Self {
            file,
            hash: sha2::Sha256::new(),
            received: 0,
            dest: dest.to_path_buf(),
        })
    }

    fn write(&mut self, piece: &[u8]) -> Result<()> {
        use sha2::Digest as _;
        self.hash.update(piece);
        self.file.write_all(piece)?;
        self.received += piece.len() as u64;
        Ok(())
    }

    fn finish(self, expected_hash: &str) -> Result<()> {
        use sha2::Digest as _;
        if self.received == 0 {
            return Err(anyhow::anyhow!(
                "Downloaded asset for {} was empty",
                self.dest.display()
            ));
        }
        let hash = rawtonic_fs::hex(self.hash.finalize());
        if hash != expected_hash {
            return Err(anyhow::anyhow!(
                "download has SHA-256 {hash}, expected {expected_hash}"
            ));
        }
        self.file.commit()
    }
}

/// A temporary download file of ours not written to for this long belongs
/// to no running download (MODELDL1): a live one receives a piece at least
/// every `MODEL_READ_TIMEOUT` or ends with an error, in this app or in
/// another process on the same models folder (a headless export).
const DOWNLOAD_ABANDONED_AGE: std::time::Duration =
    std::time::Duration::from_secs(2 * MODEL_READ_TIMEOUT.as_secs());

/// Removes the temporary download files of ours directly in `models_dir`
/// that no download writes to any more: idle for `DOWNLOAD_ABANDONED_AGE`
/// as of `now` and not locked by a download (`VerifiedDownload` holds its
/// file's lock while it runs, in any process; a quit, kill or crash
/// releases it). Run at the start of the app and before each download.
/// Other files are never touched (our `rawtonic_fs::temp::TEMP_PREFIX`,
/// plain files only).
pub(crate) fn remove_download_leftovers(
    models_dir: &Path,
    now: std::time::SystemTime,
) -> rawtonic_fs::temp::Removed {
    let mut removed = rawtonic_fs::temp::Removed::default();
    let Ok(entries) = fs::read_dir(models_dir) else {
        return removed;
    };
    for entry in entries.flatten() {
        if !rawtonic_fs::temp::is_temp_name(&entry.file_name()) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        let idle = meta
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok());
        if meta.file_type().is_file()
            && idle.is_some_and(|idle| idle >= DOWNLOAD_ABANDONED_AGE)
            && unlocked(&entry.path())
            && fs::remove_file(entry.path()).is_ok()
        {
            removed.add(rawtonic_fs::temp::Removed {
                files: 1,
                bytes: meta.len(),
            });
        }
    }
    if removed.files > 0 {
        log::info!(
            "AI: removed {} unfinished model download file(s) ({} bytes) in {}",
            removed.files,
            removed.bytes,
            models_dir.display()
        );
    }
    removed
}

/// Whether no download holds the lock of the file at `path` (checked by
/// taking it for a moment).
fn unlocked(path: &Path) -> bool {
    fs::File::open(path).is_ok_and(|file| file.try_lock().is_ok())
}

/// The download URL of a file of the model pack.
fn model_url(source: &str) -> String {
    format!("{MODEL_PACK_URL}/{source}")
}

/// A model download whose connection sends nothing for this long ends with
/// an error (a stalled transfer would otherwise wait for good, and the
/// low-peak Subject model's background fetch never try again).
const MODEL_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Downloads `url` piece by piece into `sink`, calling
/// `progress(received, total)` as its bytes arrive (`total` 0 when the
/// server does not say), failing when no byte arrives for `read_timeout`.
/// Returns the bytes received.
async fn fetch_url(
    url: &str,
    read_timeout: std::time::Duration,
    progress: &mut (dyn FnMut(u64, u64) + Send),
    sink: &mut (dyn FnMut(&[u8]) -> Result<()> + Send),
) -> Result<u64> {
    let client = reqwest::Client::builder()
        .connect_timeout(read_timeout)
        .read_timeout(read_timeout)
        .build()?;
    let mut response = client.get(url).send().await?;
    if !response.status().is_success() {
        return Err(anyhow::anyhow!(
            "Could not download {url} (HTTP {}). Check the internet connection and try again.",
            response.status()
        ));
    }
    let total = response.content_length().unwrap_or(0);
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await? {
        sink(&chunk)?;
        received += chunk.len() as u64;
        progress(received, total);
    }
    Ok(received)
}

/// Replaces `dest` only with a download whose SHA-256 matches, streamed to
/// disk (`VerifiedDownload`): a failed, cut or corrupt download leaves the
/// file that was there and no partial file.
async fn download_verified_model(
    source: &str,
    dest: &Path,
    expected_hash: &str,
    progress: &mut (dyn FnMut(u64, u64) + Send),
) -> Result<()> {
    download_verified_from(
        &model_url(source),
        dest,
        expected_hash,
        MODEL_READ_TIMEOUT,
        progress,
    )
    .await
}

/// `download_verified_model` from `url`.
async fn download_verified_from(
    url: &str,
    dest: &Path,
    expected_hash: &str,
    read_timeout: std::time::Duration,
    progress: &mut (dyn FnMut(u64, u64) + Send),
) -> Result<()> {
    let mut download = VerifiedDownload::new(dest)?;
    fetch_url(url, read_timeout, progress, &mut |piece| {
        download.write(piece)
    })
    .await?;
    download
        .finish(expected_hash)
        .map_err(|e| anyhow::anyhow!("{url}: {e}"))
}

/// `VerifiedDownload` of `bytes` at once (tests).
#[cfg(test)]
fn persist_verified_asset(dest: &Path, bytes: &[u8], expected_hash: &str) -> Result<()> {
    let mut download = VerifiedDownload::new(dest)?;
    download.write(bytes)?;
    download.finish(expected_hash)
}

/// `true` when the installed model file at `path` has the SHA-256
/// `expected_hash`. A file is read and hashed once; after that, as long as it
/// looks the same (`verified_files`: size, modification and change time,
/// inode), the earlier result stands. Hashing every launch cost about 1 s
/// for BiRefNet's Core ML weights (then 927 MB) alone.
pub(crate) fn verify_sha256(path: &Path, expected_hash: &str) -> Result<bool> {
    let Ok(meta) = fs::metadata(path) else {
        return Ok(false);
    };
    if !meta.is_file() {
        return Ok(false);
    }
    let seen = verified_files::Fingerprint::of(&meta);
    if verified_files::known(path, expected_hash, &seen) {
        return Ok(true);
    }
    let start = std::time::Instant::now();
    let matches = file_has_sha256(path, expected_hash)?;
    log::info!(
        "AI: SHA-256 of {} {} in {} ms",
        path.display(),
        if matches { "verified" } else { "differs" },
        start.elapsed().as_millis()
    );
    if matches {
        verified_files::record(path, expected_hash, seen);
    } else {
        verified_files::forget(path);
    }
    Ok(matches)
}

/// Results of `verify_sha256`, kept per models folder in
/// `verified-files.tsv` (written atomically) and in memory.
///
/// What a file looked like when it was hashed: its size, modification time,
/// status-change time and inode/device (Unix; creation time on Windows).
/// Writing to a file or replacing it changes these; the status-change time
/// cannot be set back by tools that preserve modification times, so a file
/// changed after the check is hashed again before use.
mod verified_files {
    use std::collections::HashMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    pub const FILE_NAME: &str = "verified-files.tsv";

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Fingerprint {
        len: u64,
        modified_ns: i128,
        changed_ns: i128,
        inode: u64,
        device: u64,
    }

    impl Fingerprint {
        pub fn of(meta: &fs::Metadata) -> Self {
            let ns = |t: std::io::Result<std::time::SystemTime>| {
                t.ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos() as i128)
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                Self {
                    len: meta.len(),
                    modified_ns: ns(meta.modified()),
                    changed_ns: meta.ctime() as i128 * 1_000_000_000 + meta.ctime_nsec() as i128,
                    inode: meta.ino(),
                    device: meta.dev(),
                }
            }
            #[cfg(not(unix))]
            {
                Self {
                    len: meta.len(),
                    modified_ns: ns(meta.modified()),
                    changed_ns: ns(meta.created()),
                    inode: 0,
                    device: 0,
                }
            }
        }

        fn fields(&self) -> String {
            format!(
                "{}\t{}\t{}\t{}\t{}",
                self.len, self.modified_ns, self.changed_ns, self.inode, self.device
            )
        }

        fn parse(fields: &[&str]) -> Option<Self> {
            Some(Self {
                len: fields.first()?.parse().ok()?,
                modified_ns: fields.get(1)?.parse().ok()?,
                changed_ns: fields.get(2)?.parse().ok()?,
                inode: fields.get(3)?.parse().ok()?,
                device: fields.get(4)?.parse().ok()?,
            })
        }
    }

    /// Per folder: file name → (SHA-256, fingerprint when it was hashed).
    type Folder = HashMap<String, (String, Fingerprint)>;
    static FOLDERS: Mutex<Option<HashMap<PathBuf, Folder>>> = Mutex::new(None);

    fn split(path: &Path) -> Option<(PathBuf, String)> {
        Some((
            path.parent()?.to_path_buf(),
            path.file_name()?.to_str()?.to_string(),
        ))
    }

    fn load(dir: &Path) -> Folder {
        let Ok(text) = fs::read_to_string(dir.join(FILE_NAME)) else {
            return Folder::new();
        };
        text.lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split('\t').collect();
                let (sha, rest) = fields.split_first()?;
                let (name, rest) = rest.split_last()?;
                Some((
                    name.to_string(),
                    (sha.to_string(), Fingerprint::parse(rest)?),
                ))
            })
            .collect()
    }

    fn save(dir: &Path, folder: &Folder) {
        let mut lines: Vec<String> = folder
            .iter()
            .map(|(name, (sha, seen))| format!("{sha}\t{}\t{name}", seen.fields()))
            .collect();
        lines.sort();
        let text = lines.join("\n") + "\n";
        if let Err(e) = rawtonic_fs::atomic_write(&dir.join(FILE_NAME), text) {
            log::warn!("AI: {FILE_NAME} not saved in {}: {e}", dir.display());
        }
    }

    fn with_folder<T>(dir: &Path, f: impl FnOnce(&mut Folder) -> T) -> T {
        let mut folders = FOLDERS.lock().unwrap_or_else(|e| e.into_inner());
        let folders = folders.get_or_insert_with(HashMap::new);
        let folder = folders
            .entry(dir.to_path_buf())
            .or_insert_with(|| load(dir));
        f(folder)
    }

    /// `true` when `path` was hashed to `sha` and looks the same now.
    pub fn known(path: &Path, sha: &str, seen: &Fingerprint) -> bool {
        let Some((dir, name)) = split(path) else {
            return false;
        };
        with_folder(&dir, |folder| {
            folder
                .get(&name)
                .is_some_and(|(known_sha, known)| known_sha == sha && known == seen)
        })
    }

    pub fn record(path: &Path, sha: &str, seen: Fingerprint) {
        let Some((dir, name)) = split(path) else {
            return;
        };
        with_folder(&dir, |folder| {
            if folder.get(&name) == Some(&(sha.to_string(), seen.clone())) {
                return;
            }
            folder.insert(name, (sha.to_string(), seen));
            save(&dir, folder);
        });
    }

    /// Keeps a file's recorded check after a change of its metadata alone
    /// (a new hard link): only right after `path` was checked against `sha`.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn refresh(path: &Path, sha: &str) {
        if let Ok(meta) = fs::metadata(path) {
            record(path, sha, Fingerprint::of(&meta));
        }
    }

    pub fn forget(path: &Path) {
        let Some((dir, name)) = split(path) else {
            return;
        };
        with_folder(&dir, |folder| {
            if folder.remove(&name).is_some() {
                save(&dir, folder);
            }
        });
    }

    /// Drops what is kept in memory (tests: a new launch).
    #[cfg(test)]
    pub fn reset_memory() {
        *FOLDERS.lock().unwrap() = None;
    }
}

/// Downloads `file` of the model pack into `models_dir` unless it is there
/// with `expected_hash`.
pub(crate) async fn download_verified(
    app_handle: &tauri::AppHandle,
    models_dir: &Path,
    file: &str,
    expected_hash: &str,
    model_name: &str,
) -> Result<()> {
    download_verified_in(
        app_handle,
        models_dir,
        file,
        expected_hash,
        model_name,
        None,
    )
    .await
}

/// The bytes of a model of several pack files being downloaded: its
/// progress events report all of them (`batchReceived` of `batchTotal`),
/// so the percent runs once from 0 to 100 instead of once per file.
#[derive(Default)]
pub(crate) struct DownloadBatch {
    pub done: u64,
    pub total: u64,
    /// The model whose download this batch started: its start event goes
    /// out with the first file fetched and its one finish event when the
    /// batch is dropped (all done, failed or cancelled), so the Activity
    /// shows one entry from the first file to the last. Its Cancel
    /// (`model_cancel`) stops the batch's download.
    pub started: Option<(tauri::AppHandle, String, crate::model_cancel::Active)>,
}

impl DownloadBatch {
    /// A batch of `total` bytes still to download.
    pub fn of(total: u64) -> Self {
        Self {
            done: 0,
            total,
            started: None,
        }
    }
}

impl Drop for DownloadBatch {
    fn drop(&mut self) {
        if let Some((app_handle, model_name, _active)) = self.started.take() {
            let _ = app_handle.emit("ai-model-download-finish", model_name);
        }
    }
}

/// A model file could not be downloaded or did not match its SHA-256
/// (offline, server unreachable): the context of `download_verified`'s
/// error, so a tool can say why it fell back to another model.
/// Its text is the download's own error (URL, status, hint).
#[derive(Debug)]
pub struct DownloadFailed(pub String);

impl std::fmt::Display for DownloadFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DownloadFailed {}

/// `download_verified`, counting the download into `batch`.
pub(crate) async fn download_verified_in(
    app_handle: &tauri::AppHandle,
    models_dir: &Path,
    file: &str,
    expected_hash: &str,
    model_name: &str,
    mut batch: Option<&mut DownloadBatch>,
) -> Result<()> {
    let dest_path = models_dir.join(file);
    let is_valid = verify_sha256(&dest_path, expected_hash)?;

    if !is_valid {
        if dest_path.exists() {
            rawtonic_runtime::cli_println!(
                "Model {} has incorrect hash. Re-downloading.",
                model_name
            );
        }
        // The finish event also when the download is dropped (a cancelled
        // removal stops waiting for it); in a batch, once for all its
        // files (`DownloadBatch::started`).
        struct Finish<'a>(&'a tauri::AppHandle, &'a str, crate::model_cancel::Active);
        impl Drop for Finish<'_> {
            fn drop(&mut self) {
                let _ = self.0.emit("ai-model-download-finish", self.1);
            }
        }
        let finish = match batch.as_deref_mut() {
            Some(batch) => {
                if batch.started.is_none() {
                    let active = crate::model_cancel::Active::begin(model_name);
                    let _ = app_handle.emit("ai-model-download-start", model_name);
                    batch.started = Some((app_handle.clone(), model_name.to_string(), active));
                }
                None
            }
            None => {
                let active = crate::model_cancel::Active::begin(model_name);
                let _ = app_handle.emit("ai-model-download-start", model_name);
                Some(Finish(app_handle, model_name, active))
            }
        };
        let (before, batch_total) = batch.as_ref().map_or((0, 0), |b| (b.done, b.total));
        let mut fetched = 0;
        // At most one event per percent (of the batch, when there is one).
        let mut shown = u64::MAX;
        let mut progress = |received: u64, total: u64| {
            fetched = received;
            let percent = if batch_total > 0 {
                ((before + received) * 100).checked_div(batch_total)
            } else {
                (received * 100).checked_div(total)
            }
            .unwrap_or(0);
            if percent != shown {
                shown = percent;
                let mut payload = serde_json::json!({ "model": model_name, "file": file, "received": received, "total": total });
                if batch_total > 0 {
                    payload["batchReceived"] = (before + received).into();
                    payload["batchTotal"] = batch_total.into();
                }
                let _ = app_handle.emit("ai-model-download-progress", payload);
            }
        };
        // Dropped when the export that waits for it is cancelled
        // (`load_cancel`) or on the Activity entry's Cancel (`model_cancel`):
        // a dropped download leaves no partial file (`VerifiedDownload`).
        let active = match (&finish, batch.as_deref()) {
            (Some(finish), _) => finish.2.cancelled_flag(),
            (
                None,
                Some(DownloadBatch {
                    started: Some((.., active)),
                    ..
                }),
            ) => active.cancelled_flag(),
            (None, _) => unreachable!("a download is either alone or in a started batch"),
        };
        let download_result = cancellable_download(
            download_verified_model(file, &dest_path, expected_hash, &mut progress),
            active,
            crate::load_cancel::load_cancelled,
            crate::load_cancel::POLL,
        )
        .await;
        drop(finish);
        if let Some(batch) = batch {
            batch.done += fetched;
        }
        download_result?;
    }
    Ok(())
}

/// `download`, unless the photographer cancels it (`by_user`, the Activity
/// entry's Cancel: a `rawtonic_runtime::Cancelled` error, which the tools
/// show as no failure) or the export waiting for it is cancelled
/// (`for_export`); either drops it, and a dropped download leaves no
/// partial file (`VerifiedDownload`). A failed download is a
/// `DownloadFailed`.
async fn cancellable_download(
    download: impl std::future::Future<Output = Result<()>>,
    by_user: impl Fn() -> bool,
    for_export: impl Fn() -> bool,
    poll: std::time::Duration,
) -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let stopped_by_user = AtomicBool::new(false);
    let result = crate::load_cancel::unless_cancelled(
        download,
        || {
            if by_user() {
                stopped_by_user.store(true, Ordering::Relaxed);
            }
            stopped_by_user.load(Ordering::Relaxed) || for_export()
        },
        poll,
    )
    .await;
    match result {
        Some(result) => result.map_err(|e| anyhow::Error::new(DownloadFailed(format!("{e:#}")))),
        None if stopped_by_user.load(Ordering::Relaxed) => Err(anyhow::Error::new(
            rawtonic_runtime::Cancelled::new("The download was cancelled"),
        )),
        None => Err(anyhow::Error::new(DownloadFailed(
            "the download was cancelled".into(),
        ))),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum MaskModelSkip {
    RuntimeUnavailable,
    ModelFilesUnavailable,
}

impl MaskModelSkip {
    fn reason(&self) -> &'static str {
        match self {
            Self::RuntimeUnavailable => "ONNX Runtime is unavailable",
            Self::ModelFilesUnavailable => "model files are missing or failed verification",
        }
    }
}

/// Checks the ONNX prerequisites for a background request without downloading.
fn mask_model_skip(
    runtime_available: bool,
    verified: impl FnOnce() -> Result<bool>,
) -> Result<Option<MaskModelSkip>> {
    if !runtime_available {
        Ok(Some(MaskModelSkip::RuntimeUnavailable))
    } else if !verified()? {
        Ok(Some(MaskModelSkip::ModelFilesUnavailable))
    } else {
        Ok(None)
    }
}

fn log_mask_model_skip(mask: &str, reason: MaskModelSkip) {
    log::info!(
        "AI {mask} mask: model unavailable for ahead work, {}",
        reason.reason()
    );
}

/// The sky model (UperNet), loaded on its own. With `download` false (a
/// background request) only an installed model is loaded: `None` when it
/// is not installed or the runtime is missing.
pub async fn get_or_init_sky_model(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
    download: bool,
) -> Result<Option<Arc<SkyModel>>> {
    let loaded = || {
        lock_recover(&ai_state.models)
            .as_ref()
            .and_then(|state| state.sky_model.clone())
    };
    if let Some(model) = loaded() {
        return Ok(Some(model));
    }
    let _guard = ai_state.sky_init_lock.lock().await;
    if let Some(model) = loaded() {
        return Ok(Some(model));
    }
    let generation = ai_state.lifecycle.generation();
    let models_dir = get_models_dir(app_handle)?;
    let path = models_dir.join(SKYSEG_FILENAME);
    let start = std::time::Instant::now();
    // Core ML on macOS: its files (in the model pack) are fetched on a
    // request that may download, like the ONNX model elsewhere.
    #[cfg(target_os = "macos")]
    if let Some(model) = load_core_ml(
        app_handle,
        &models_dir,
        SKY_CORE_ML_PACKAGE,
        &SKY_CORE_ML_FILES,
        download,
        "sky",
        "Sky Model",
    )
    .await
    {
        log::info!(
            "AI sky mask: Core ML model loaded in {} ms",
            start.elapsed().as_millis()
        );
        let model = Arc::new(SkyModel::core_ml(model));
        keep_model(ai_state, generation, |ai| {
            ai.sky_model = Some(model.clone())
        });
        return Ok(Some(model));
    }
    crate::model_cancel::stop_if_cancelled()?;
    if download {
        ensure_local_runtime()?;
        download_verified(
            app_handle,
            &models_dir,
            SKYSEG_FILENAME,
            SKYSEG_SHA256,
            "Sky Model",
        )
        .await?;
    } else if let Some(reason) = mask_model_skip(ensure_local_runtime().is_ok(), || {
        verify_sha256(&path, SKYSEG_SHA256)
    })? {
        log_mask_model_skip("sky", reason);
        return Ok(None);
    }
    let model = tokio::task::spawn_blocking(move || SkyModel::onnx(&path)).await??;
    log::info!(
        "AI sky mask: model loaded on {} in {} ms",
        model.backend_name(),
        start.elapsed().as_millis()
    );
    crate::register_exit_handler();
    let model = Arc::new(model);
    keep_model(ai_state, generation, |ai| {
        ai.sky_model = Some(model.clone())
    });
    Ok(Some(model))
}

/// The landscape-parts model (UperNet, ONNX Runtime), loaded on its own and
/// downloaded on first use. With `download` false (an export) only an
/// installed model is loaded: `None` when it is not installed or the runtime
/// is missing.
pub async fn get_or_init_landscape_model(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
    download: bool,
) -> Result<Option<Arc<LandscapeModel>>> {
    let loaded = || {
        lock_recover(&ai_state.models)
            .as_ref()
            .and_then(|state| state.landscape_model.clone())
    };
    if let Some(model) = loaded() {
        return Ok(Some(model));
    }
    let _guard = ai_state.landscape_init_lock.lock().await;
    if let Some(model) = loaded() {
        return Ok(Some(model));
    }
    let generation = ai_state.lifecycle.generation();
    let models_dir = get_models_dir(app_handle)?;
    let path = models_dir.join(LANDSCAPE_FILENAME);
    let start = std::time::Instant::now();
    if download {
        ensure_local_runtime()?;
        download_verified(
            app_handle,
            &models_dir,
            LANDSCAPE_FILENAME,
            LANDSCAPE_SHA256,
            "Landscape Model",
        )
        .await?;
    } else if let Some(reason) = mask_model_skip(ensure_local_runtime().is_ok(), || {
        verify_sha256(&path, LANDSCAPE_SHA256)
    })? {
        log_mask_model_skip("landscape", reason);
        return Ok(None);
    }
    let model = tokio::task::spawn_blocking(move || LandscapeModel::onnx(&path)).await??;
    log::info!(
        "AI landscape mask: model loaded on {} in {} ms",
        model.backend_name(),
        start.elapsed().as_millis()
    );
    crate::register_exit_handler();
    let model = Arc::new(model);
    keep_model(ai_state, generation, |ai| {
        ai.landscape_model = Some(model.clone())
    });
    Ok(Some(model))
}

/// Whether Depth Anything V2 is installed (verified): exports and the
/// selection queue download nothing.
pub fn depth_model_installed(app_handle: &tauri::AppHandle) -> bool {
    get_models_dir(app_handle)
        .is_ok_and(|dir| verify_sha256(&dir.join(DEPTH_FILENAME), DEPTH_SHA256).unwrap_or(false))
}

/// Depth Anything V2 for depth masks, downloaded and loaded on first use.
pub async fn get_or_init_depth_model(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
) -> Result<Arc<rawtonic_onnx::Model>> {
    ensure_local_runtime()?;
    let loaded = || {
        lock_recover(&ai_state.models)
            .as_ref()
            .and_then(|state| state.depth_model.clone())
    };
    if let Some(model) = loaded() {
        return Ok(model);
    }
    let _guard = ai_state.init_lock.lock().await;
    if let Some(model) = loaded() {
        return Ok(model);
    }
    let generation = ai_state.lifecycle.generation();
    let models_dir = get_models_dir(app_handle)?;
    download_verified(
        app_handle,
        &models_dir,
        DEPTH_FILENAME,
        DEPTH_SHA256,
        "Depth Model",
    )
    .await?;
    let path = models_dir.join(DEPTH_FILENAME);
    let model = tokio::task::spawn_blocking(move || {
        rawtonic_onnx::Model::load(&path, rawtonic_onnx::ModelKind::Depth)
    })
    .await??;
    crate::register_exit_handler();
    let model = Arc::new(model);
    keep_model(ai_state, generation, |ai| {
        ai.depth_model = Some(model.clone())
    });
    Ok(model)
}

/// Loads SAM 2.1 ahead of the first object mask when its files are already
/// installed (never downloads).
pub async fn preload_sam_models(app_handle: &tauri::AppHandle, ai_state: &AiState) -> Result<()> {
    let already = lock_recover(&ai_state.models)
        .as_ref()
        .is_some_and(|state| state.sam_models.is_some());
    if already {
        return Ok(());
    }
    if let Some(reason) = sam_model_skip(app_handle)? {
        log_mask_model_skip("object", reason);
        return Ok(());
    }
    sam_models(app_handle, ai_state, false, false).await?;
    Ok(())
}

/// Why a background request would not load the object masks' models: the
/// runtime or their files are missing (`preload_sam_models`).
fn sam_model_skip(app_handle: &tauri::AppHandle) -> Result<Option<MaskModelSkip>> {
    mask_model_skip(ensure_local_runtime().is_ok(), || {
        let models_dir = get_models_dir(app_handle)?;
        Ok(sam_encoder_installed(app_handle, &models_dir)?
            && verify_sha256(&models_dir.join(DECODER_FILENAME), DECODER_SHA256)?)
    })
}

/// Whether a background request would load the object masks' models
/// without downloading (`preload_sam_models`): checked before the encoding
/// the masking tools ask for reserves memory (MEMOE1). Files already
/// checked are only looked at.
pub fn sam_model_installed(app_handle: &tauri::AppHandle) -> bool {
    matches!(sam_model_skip(app_handle), Ok(None))
}

/// Whether an encoder a preload would load without downloading is
/// installed: the Core ML program when it is ready (`sam_core_ml_ready`),
/// else the ONNX model.
fn sam_encoder_installed(app_handle: &tauri::AppHandle, models_dir: &Path) -> Result<bool> {
    #[cfg(target_os = "macos")]
    if sam_core_ml_ready(app_handle, models_dir) {
        return Ok(true);
    }
    let _ = app_handle;
    verify_sha256(&models_dir.join(ENCODER_FILENAME), ENCODER_SHA256)
}

/// Whether the encoder's Core ML program can take a click at once: its
/// files are installed and it has run once in this app on this macOS build
/// (`FirstRunMarker`). Its first run waits for Metal to build its GPU
/// kernels (11 s on an M5 Pro under load, then 0.3 s in a new launch), so
/// until then the ONNX encoder serves clicks and the program is prepared in
/// the background (`prepare_sam_core_ml`).
#[cfg(target_os = "macos")]
fn sam_core_ml_ready(app_handle: &tauri::AppHandle, models_dir: &Path) -> bool {
    !SAM_CORE_ML_FAILED.load(std::sync::atomic::Ordering::Acquire)
        && SAM_ENCODER_CORE_ML_FILES
            .iter()
            .all(|&(file, _, sha)| verify_sha256(&models_dir.join(file), sha).unwrap_or(false))
        && first_run_marker(app_handle, "object", &SAM_ENCODER_CORE_ML_FILES)
            .is_some_and(|marker| marker.is_set())
}

/// `prepare_sam_core_ml`'s state in this process: idle, running, or done
/// (ready, or Core ML failed: not tried again until the app starts again).
#[cfg(target_os = "macos")]
static SAM_CORE_ML_PREPARATION: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// A run of the encoder's Core ML program failed in this process
/// (`sam_models_on_onnx`): the ONNX encoder serves the rest of it.
static SAM_CORE_ML_FAILED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// `run` on `models`; when it fails on the encoder's Core ML program
/// (`on_core_ml`), once more on the models `fallback` gives (the ONNX
/// encoder, `sam_models_on_onnx`).
pub(crate) async fn retry_on_onnx<M, T, Run, Ran, Fallback, FellBack>(
    models: M,
    on_core_ml: impl Fn(&M) -> bool,
    run: Run,
    fallback: Fallback,
) -> Result<T, String>
where
    M: Clone,
    Run: Fn(M) -> Ran,
    Ran: std::future::Future<Output = Result<T, String>>,
    Fallback: FnOnce(M) -> FellBack,
    FellBack: std::future::Future<Output = Result<M, String>>,
{
    match run(models.clone()).await {
        Err(e) if on_core_ml(&models) => {
            log::warn!("AI object mask: Core ML encoder failed ({e}); using ONNX Runtime");
            let onnx = fallback(models).await?;
            run(onnx).await
        }
        other => other,
    }
}

/// Models like `failed` with the ONNX encoder in place of its Core ML
/// program after a run of the program failed: the ONNX model fetched first
/// when it is missing (with `download`), put in place of `failed` among the
/// loaded models, and the program not used again in this process.
///
/// `generation`: the lifecycle generation the failed request started in;
/// after an unload since (the Library, memory pressure) the new models are
/// used once, not kept.
pub(crate) async fn sam_models_on_onnx(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
    failed: &Arc<SamModels>,
    download: bool,
    generation: u64,
) -> Result<Arc<SamModels>> {
    SAM_CORE_ML_FAILED.store(true, std::sync::atomic::Ordering::Release);
    // Out of the loaded models at once: if the ONNX encoder cannot be
    // loaded now (not installed for an encoding ahead), the next request
    // loads the models again, on ONNX Runtime (`sam_core_ml_ready`).
    if let Some(state) = lock_recover(&ai_state.models).as_mut() {
        take_if_same(&mut state.sam_models, failed);
    }
    let models_dir = get_models_dir(app_handle)?;
    if download {
        download_verified(
            app_handle,
            &models_dir,
            ENCODER_FILENAME,
            ENCODER_SHA256,
            "SAM Encoder",
        )
        .await?;
    } else {
        anyhow::ensure!(
            verify_sha256(&models_dir.join(ENCODER_FILENAME), ENCODER_SHA256)?,
            "SAM Encoder is not installed"
        );
    }
    let path = models_dir.join(ENCODER_FILENAME);
    let encoder = tokio::task::spawn_blocking(move || {
        rawtonic_onnx::Model::load(&path, rawtonic_onnx::ModelKind::SamEncoder)
    })
    .await??;
    let models = Arc::new(SamModels {
        encoder: SamEncoder::Onnx(encoder),
        decoder: failed.decoder.clone(),
    });
    keep_model(ai_state, generation, |ai| {
        // Unless a request loaded them again meanwhile.
        ai.sam_models.get_or_insert_with(|| models.clone());
    });
    Ok(models)
}

/// Empties `slot` when it holds `failed` itself.
fn take_if_same<T>(slot: &mut Option<Arc<T>>, failed: &Arc<T>) {
    if slot.as_ref().is_some_and(|m| Arc::ptr_eq(m, failed)) {
        *slot = None;
    }
}

/// In the background: fetches the encoder's Core ML files when they are
/// missing (only with `download`, i.e. for an object mask the photographer
/// asked for), runs the program once on a constant input at utility QoS
/// (which builds its GPU kernels and sets its first-run marker) and then
/// puts it in place of the ONNX encoder of the loaded models. Once per
/// process; nothing when the system is short of memory or the files are
/// missing without `download` (a later request tries again).
#[cfg(target_os = "macos")]
fn prepare_sam_core_ml(app_handle: &tauri::AppHandle, download: bool) {
    use std::sync::atomic::Ordering;
    if SAM_CORE_ML_PREPARATION
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let app = app_handle.clone();
    tauri::async_runtime::spawn(async move {
        let done = prepare_sam_core_ml_now(&app, download).await;
        SAM_CORE_ML_PREPARATION.store(if done { 2 } else { 0 }, Ordering::Release);
    });
}

/// `prepare_sam_core_ml`'s work; `false` when it should be tried again later.
#[cfg(target_os = "macos")]
async fn prepare_sam_core_ml_now(app: &tauri::AppHandle, download: bool) -> bool {
    use std::sync::atomic::Ordering;
    let ai_state = app.state::<AiState>();
    let Ok(models_dir) = get_models_dir(app) else {
        return false;
    };
    let installed = || {
        SAM_ENCODER_CORE_ML_FILES
            .iter()
            .all(|&(file, _, sha)| verify_sha256(&models_dir.join(file), sha).unwrap_or(false))
    };
    let failed = || SAM_CORE_ML_FAILED.load(Ordering::Acquire);
    if failed() {
        return true;
    }
    if (!download && !installed()) || crate::memory_pressure::under_pressure() {
        return false;
    }
    let _running = ai_state.lifecycle.run();
    let generation = ai_state.lifecycle.generation();
    let Some(model) = load_core_ml(
        app,
        &models_dir,
        SAM_ENCODER_CORE_ML_PACKAGE,
        &SAM_ENCODER_CORE_ML_FILES,
        download,
        "object",
        "SAM Encoder",
    )
    .await
    else {
        // A failed download is tried again; a failed Core ML load is not.
        return installed();
    };
    let _turn = if rawtonic_gpu::memory_turns::takes_turns() {
        Some(crate::ai_lifecycle::turn(false).await)
    } else {
        None
    };
    // The download and the turn may take a while: the models may have been
    // let go (the Library, memory pressure) or memory become short since;
    // the kernels are then built at a later request.
    if crate::memory_pressure::under_pressure() || !ai_state.lifecycle.keep(generation) {
        return false;
    }
    let start = std::time::Instant::now();
    let side = SAM_INPUT_SIZE as usize;
    let run = tokio::task::spawn_blocking(move || {
        let result =
            at_utility_qos(|| model.warm_up("image", &[1, 3, side, side], SAM_ENCODER_OUTPUTS[0]));
        (model, result)
    })
    .await;
    let model = match run {
        Ok((model, Ok(()))) => model,
        Ok((_, Err(e))) => {
            log::warn!("AI object mask: Core ML encoder failed ({e}); using ONNX Runtime");
            return true;
        }
        Err(e) => {
            log::warn!("AI object mask: Core ML encoder failed ({e}); using ONNX Runtime");
            return true;
        }
    };
    log::info!(
        "AI object mask: Core ML encoder's GPU kernels built in {} ms",
        start.elapsed().as_millis()
    );
    let mut ai = lock_recover(&ai_state.models);
    if ai_state.lifecycle.keep(generation)
        && !failed()
        && let Some(state) = ai.as_mut()
        && let Some(current) = &state.sam_models
        && matches!(current.encoder, SamEncoder::Onnx(_))
    {
        state.sam_models = Some(Arc::new(SamModels {
            encoder: SamEncoder::CoreMl(model),
            decoder: current.decoder.clone(),
        }));
        log::info!("AI object mask: the encoder now runs on Core ML");
    }
    true
}

/// SAM 2.1's encoder and decoder (`SamModels`), downloaded and loaded on
/// first use.
///
/// For an object selection the photographer makes (a click or a box): on
/// macOS also the files of the encoder's Core ML program may be fetched
/// (`prepare_sam_core_ml`).
pub async fn get_or_init_sam_models(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
) -> Result<Arc<SamModels>> {
    sam_models(app_handle, ai_state, true, true).await
}

/// `get_or_init_sam_models` for a click that holds the models its memory
/// grant counted as loaded (`held`): those, even when the cache let them go
/// meanwhile, so it loads nothing beyond its grant (G74 OBJW2).
pub async fn sam_models_held(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
    held: Option<Arc<SamModels>>,
) -> Result<Arc<SamModels>> {
    match held {
        Some(models) => {
            prepare_beside(app_handle, &models, true);
            Ok(models)
        }
        None => get_or_init_sam_models(app_handle, ai_state).await,
    }
}

/// On the ONNX encoder (macOS): its Core ML program is prepared beside the
/// loaded `models` (`prepare_sam_core_ml`; `fetch`: its files may be
/// downloaded).
fn prepare_beside(app_handle: &tauri::AppHandle, models: &SamModels, fetch: bool) {
    #[cfg(target_os = "macos")]
    if matches!(models.encoder, SamEncoder::Onnx(_)) {
        prepare_sam_core_ml(app_handle, fetch);
    }
    let _ = (app_handle, models, fetch);
}

/// `get_or_init_sam_models`; with `download` false only installed files
/// are loaded (an error when one is missing), with `fetch_core_ml` false
/// the Core ML program is prepared only from installed files.
pub(crate) async fn sam_models(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
    download: bool,
    fetch_core_ml: bool,
) -> Result<Arc<SamModels>> {
    ensure_local_runtime()?;
    let loaded = || {
        lock_recover(&ai_state.models)
            .as_ref()
            .and_then(|state| state.sam_models.clone())
    };
    let prepare =
        |models: &SamModels| prepare_beside(app_handle, models, download && fetch_core_ml);
    if let Some(models) = loaded() {
        prepare(&models);
        return Ok(models);
    }
    let _guard = ai_state.init_lock.lock().await;
    if let Some(models) = loaded() {
        prepare(&models);
        return Ok(models);
    }
    let generation = ai_state.lifecycle.generation();
    let models_dir = get_models_dir(app_handle)?;
    let start = std::time::Instant::now();
    #[cfg(target_os = "macos")]
    let core_ml = if sam_core_ml_ready(app_handle, &models_dir) {
        load_core_ml(
            app_handle,
            &models_dir,
            SAM_ENCODER_CORE_ML_PACKAGE,
            &SAM_ENCODER_CORE_ML_FILES,
            false,
            "object",
            "SAM Encoder",
        )
        .await
        .map(SamEncoder::CoreMl)
    } else {
        None
    };
    #[cfg(not(target_os = "macos"))]
    let core_ml: Option<SamEncoder> = None;
    let mut files = vec![(DECODER_FILENAME, DECODER_SHA256, "SAM Decoder")];
    if core_ml.is_none() {
        files.insert(0, (ENCODER_FILENAME, ENCODER_SHA256, "SAM Encoder"));
    }
    for (file, hash, name) in files {
        if download {
            download_verified(app_handle, &models_dir, file, hash, name).await?;
        } else {
            anyhow::ensure!(
                verify_sha256(&models_dir.join(file), hash)?,
                "{name} is not installed"
            );
        }
    }
    let encoder = match core_ml {
        Some(encoder) => encoder,
        None => SamEncoder::Onnx(rawtonic_onnx::Model::load(
            &models_dir.join(ENCODER_FILENAME),
            rawtonic_onnx::ModelKind::SamEncoder,
        )?),
    };
    let models = Arc::new(SamModels {
        encoder,
        decoder: Arc::new(rawtonic_onnx::Model::load(
            &models_dir.join(DECODER_FILENAME),
            rawtonic_onnx::ModelKind::SamDecoder,
        )?),
    });
    log::info!(
        "AI object mask: models loaded in {} ms, encoder on {}",
        start.elapsed().as_millis(),
        models.encoder.backend_name()
    );
    crate::register_exit_handler();
    keep_model(ai_state, generation, |ai| {
        ai.sam_models = Some(models.clone())
    });
    prepare(&models);
    Ok(models)
}

/// Whether the Subject (`sky` false) or Sky model is installed, so that a
/// background request would load it: its Core ML files (macOS), else its
/// ONNX model and the runtime. Files already checked are only looked at.
pub fn mask_model_installed(app_handle: &tauri::AppHandle, sky: bool) -> bool {
    let Ok(models_dir) = get_models_dir(app_handle) else {
        return false;
    };
    let verified =
        |file: &str, sha: &str| verify_sha256(&models_dir.join(file), sha).unwrap_or(false);
    #[cfg(target_os = "macos")]
    {
        let core_ml: &[(&str, &str, &str)] = if sky {
            &SKY_CORE_ML_FILES
        } else {
            &SUBJECT_CORE_ML_FILES
        };
        if core_ml.iter().all(|&(file, _, sha)| verified(file, sha)) {
            return true;
        }
    }
    let installed = if sky {
        verified(SKYSEG_FILENAME, SKYSEG_SHA256)
    } else {
        // Either Subject graph serves (`get_or_init_subject_model`).
        let file = subject_onnx_file(&models_dir);
        verified(file.name, file.sha256) || verified(SUBJECT_FILENAME, SUBJECT_SHA256)
    };
    installed && ensure_local_runtime().is_ok()
}

/// The Subject ONNX graph this machine runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SubjectOnnxFile {
    name: &'static str,
    sha256: &'static str,
    /// The low-peak graph, loaded with the low-peak memory plan.
    low_peak: bool,
}

/// BiRefNet's low-peak graph where it runs on the CPU of a machine with at
/// most 16 GB (`rawtonic_segment::use_low_peak_subject`; downloaded on its
/// first use as every model), else the usual one.
fn subject_onnx_file(models_dir: &Path) -> SubjectOnnxFile {
    let low_peak =
        rawtonic_segment::use_low_peak_subject(crate::memory_pressure::total_memory(), || {
            rawtonic_segment::subject_onnx_on_cpu(&models_dir.join(SUBJECT_FILENAME))
        });
    if low_peak {
        SubjectOnnxFile {
            name: rawtonic_segment::SUBJECT_LOW_PEAK_FILENAME,
            sha256: rawtonic_segment::SUBJECT_LOW_PEAK_SHA256,
            low_peak: true,
        }
    } else {
        SubjectOnnxFile::USUAL
    }
}

/// The ONNX file a Subject load takes (`get_or_init_subject_model_planned`;
/// the memory budget's estimate asks the same, `subject_low_peak_ready`):
/// the low-peak file once installed; until then the usual one if installed
/// (offline, or before the background fetch ends: an update must not make
/// masking wait for a download); with neither, the preferred one (a load
/// that may download fetches it).
fn subject_onnx_to_load(models_dir: &Path) -> SubjectOnnxFile {
    let preferred = subject_onnx_file(models_dir);
    subject_file_to_load(
        preferred,
        || preferred.installed(models_dir),
        || SubjectOnnxFile::USUAL.installed(models_dir),
    )
}

/// `subject_onnx_to_load` of the `preferred` file (installed checks asked
/// only when needed): the usual file while the background fetch still has
/// the low-peak one to get (`low_peak_fetch_needed`), else `preferred`. So
/// a model install (the first request that may download, or a Relight
/// light) on a machine that prefers the low-peak graph downloads the
/// low-peak file itself, not the usual one first (G74/AILP1).
fn subject_file_to_load(
    preferred: SubjectOnnxFile,
    preferred_installed: impl FnOnce() -> bool,
    usual_installed: impl FnOnce() -> bool,
) -> SubjectOnnxFile {
    if low_peak_fetch_needed(preferred, preferred_installed, usual_installed) {
        SubjectOnnxFile::USUAL
    } else {
        preferred
    }
}

/// Whether the background fetch (`fetch_low_peak_subject_in_background`)
/// has the low-peak file to get: the machine prefers it (`preferred`), it
/// is not installed and the usual one is (an install from before the
/// low-peak file, or from before the GPU check sent Subject to the CPU).
/// With neither installed, the request that may download fetches the
/// preferred file itself (`subject_file_to_load`).
fn low_peak_fetch_needed(
    preferred: SubjectOnnxFile,
    preferred_installed: impl FnOnce() -> bool,
    usual_installed: impl FnOnce() -> bool,
) -> bool {
    preferred.low_peak && !preferred_installed() && usual_installed()
}

impl SubjectOnnxFile {
    const USUAL: Self = Self {
        name: SUBJECT_FILENAME,
        sha256: SUBJECT_SHA256,
        low_peak: false,
    };

    fn installed(self, models_dir: &Path) -> bool {
        verify_sha256(&models_dir.join(self.name), self.sha256).unwrap_or(false)
    }
}

/// The background fetch of the low-peak Subject file.
#[derive(Clone, Copy)]
enum LowPeakFetch {
    Idle,
    Running,
    Failed(std::time::Instant),
}

impl LowPeakFetch {
    fn try_start(&mut self, needed: impl FnOnce() -> bool) -> bool {
        match *self {
            Self::Running => return false,
            Self::Failed(at) if at.elapsed() < LOW_PEAK_FETCH_RETRY => return false,
            _ => {}
        }
        if !needed() {
            return false;
        }
        *self = Self::Running;
        true
    }
}

static LOW_PEAK_FETCH: std::sync::Mutex<LowPeakFetch> = std::sync::Mutex::new(LowPeakFetch::Idle);

/// After a failed fetch, the next one waits this long.
const LOW_PEAK_FETCH_RETRY: std::time::Duration = std::time::Duration::from_secs(600);

/// The background fetch's ends that installed the low-peak Subject file
/// (`fetched`) and those a missing file has cleared again (`cleared`): while
/// `fetched` is ahead, a cached usual ONNX model is superseded. The fetch
/// never touches a cached or loading model itself (G74/FET1: a fetch that
/// ended while the usual model was being loaded left it cached for good);
/// `settle_superseded_subject` swaps it. Counters, not a flag, so a check
/// of the file that a newer fetch overtook cannot clear that fetch's mark.
struct Superseded {
    fetched: std::sync::atomic::AtomicU64,
    cleared: std::sync::atomic::AtomicU64,
}

impl Superseded {
    const fn new() -> Self {
        Self {
            fetched: std::sync::atomic::AtomicU64::new(0),
            cleared: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// The fetch's end: a cached usual model, or one being loaded, is
    /// superseded.
    fn mark(&self) {
        self.fetched
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// The fetch ends seen, while they supersede a usual model.
    fn pending(&self) -> Option<u64> {
        let fetched = self.fetched.load(std::sync::atomic::Ordering::SeqCst);
        (fetched > self.cleared.load(std::sync::atomic::Ordering::SeqCst)).then_some(fetched)
    }

    /// The low-peak file was found missing after the fetch ends `seen`
    /// (`pending`): those no longer supersede; a later one still does.
    fn clear(&self, seen: u64) {
        self.cleared
            .fetch_max(seen, std::sync::atomic::Ordering::SeqCst);
    }
}

static USUAL_SUBJECT_SUPERSEDED: Superseded = Superseded::new();

/// The cached model `slot` stays, or (`None`) is dropped from the cache so
/// that the next load takes the fetched low-peak file: a usual ONNX model
/// that is `superseded` with the low-peak file installed goes unless a run
/// still holds it (`Arc::strong_count` beyond the cache and this copy);
/// then it keeps serving, so two Subject sessions never live at once, and
/// a later request swaps it.
fn cached_subject<M>(
    slot: &mut Option<Arc<M>>,
    superseded: bool,
    usual: impl Fn(&M) -> bool,
    low_peak_installed: bool,
) -> Option<Arc<M>> {
    let model = slot.clone()?;
    if !usual(&model) || !superseded || !low_peak_installed {
        return Some(model);
    }
    // The cache and `model` here; more is a run holding it.
    if Arc::strong_count(&model) > 2 {
        return Some(model);
    }
    *slot = None;
    None
}

/// A loaded Subject model of the usual ONNX graph.
fn usual_onnx(model: &SubjectModel) -> bool {
    model.on_onnx() && !model.low_peak()
}

/// Whether the cached Subject model `model` is the usual graph the fetched
/// low-peak file supersedes: the next load replaces it, so the memory
/// budget counts that load and the low-peak plan, not the cached model
/// (`model_loaded`, `subject_low_peak_ready`).
pub(crate) fn subject_superseded(model: &SubjectModel) -> bool {
    usual_onnx(model) && USUAL_SUBJECT_SUPERSEDED.pending().is_some()
}

/// Lets a cached usual Subject model the fetched low-peak file supersedes
/// go when no run holds it (`cached_subject`), before a Subject request's
/// admission (its memory counts for the new plan, G74/FET1) and in the
/// loader. When the low-peak file is missing again, the usual model stays
/// and counts as loaded again.
pub(crate) fn settle_superseded_subject(app_handle: &tauri::AppHandle, ai_state: &AiState) {
    let Some(seen) = USUAL_SUBJECT_SUPERSEDED.pending() else {
        return;
    };
    let cached_usual = lock_recover(&ai_state.models)
        .as_ref()
        .and_then(|ai| ai.subject_model.as_deref().map(usual_onnx))
        .unwrap_or(false);
    if !cached_usual {
        return;
    }
    // Looked at outside the models' lock.
    let installed = get_models_dir(app_handle).is_ok_and(|dir| subject_onnx_to_load(&dir).low_peak);
    if !installed {
        USUAL_SUBJECT_SUPERSEDED.clear(seen);
        return;
    }
    let released = lock_recover(&ai_state.models)
        .as_mut()
        .is_some_and(|ai| cached_subject(&mut ai.subject_model, true, usual_onnx, true).is_none());
    if released {
        log::info!(
            "AI subject mask: usual model let go; the next load takes the fetched low-peak model"
        );
    }
}

/// For a Subject request that may download, or the photographer's click on
/// another AI mask tool that may download its model (`ai_commands::
/// starts_low_peak_fetch`, the object selection), on a machine that prefers
/// the low-peak graph (`subject_onnx_file`) with only the usual one
/// installed (`low_peak_fetch_needed`): fetches the low-peak file in the
/// background, one fetch at a time and at most every 10 minutes after a
/// failure, while the installed model serves (masking never waits for it).
/// Once fetched, the next mask loads the low-peak graph in place of a
/// cached usual model (also one whose load the fetch's end overtook) as
/// soon as no run holds it (`cached_subject`; never two sessions at once),
/// and its optimized CPU graph is built ahead once the app is quiet
/// (`ai_commands::build_fetched_low_peak_graph_ahead`). With no Subject
/// model installed the request downloads the low-peak file itself, as any
/// model on its first use. Explicitly opening the masking tools also starts
/// the upgrade. Launch and automatic mask precomputes never start it
/// (PRIVACY.md).
pub(crate) fn fetch_low_peak_subject_in_background(app_handle: &tauri::AppHandle) {
    let Ok(models_dir) = get_models_dir(app_handle) else {
        return;
    };
    // Core ML comes first on macOS: its files installed, no ONNX graph runs.
    #[cfg(target_os = "macos")]
    if SUBJECT_CORE_ML_FILES
        .iter()
        .all(|&(file, _, sha)| verify_sha256(&models_dir.join(file), sha).unwrap_or(false))
    {
        return;
    }
    let preferred = subject_onnx_file(&models_dir);
    if !lock_recover(&LOW_PEAK_FETCH).try_start(|| {
        low_peak_fetch_needed(
            preferred,
            || preferred.installed(&models_dir),
            || SubjectOnnxFile::USUAL.installed(&models_dir),
        )
    }) {
        return;
    }
    let app = app_handle.clone();
    tauri::async_runtime::spawn(async move {
        // Speculative work of the memory budget (G74, BRK1): with room
        // for the streamed download and the click reserve, not beside
        // the photo's decode or a request of the photographer (a Subject
        // click's run); its reservation is held until the download ends.
        // Not admitted within a minute: a later request tries again.
        let job = crate::ai_ahead::AheadJob::ModelFetch;
        let need = crate::ai_ahead::estimated_peak(job, true, false);
        let _reservation = match crate::ai_ahead::admit(&app, job, || false, need, || None).await {
            Ok(reservation) => reservation,
            Err(_) => {
                *lock_recover(&LOW_PEAK_FETCH) = LowPeakFetch::Idle;
                return;
            }
        };
        log::info!("AI subject mask: fetching the low-peak model in the background");
        let result = download_verified(
            &app,
            &models_dir,
            preferred.name,
            preferred.sha256,
            "Subject Model",
        )
        .await;
        let next = match result {
            Ok(()) => {
                USUAL_SUBJECT_SUPERSEDED.mark();
                log::info!(
                    "AI subject mask: low-peak model fetched; the next mask loads it once no run holds the usual one"
                );
                // Its optimized graph is built ahead once the app is quiet,
                // as at launch, not by the first Subject click.
                crate::ai_commands::build_fetched_low_peak_graph_ahead(&app);
                LowPeakFetch::Idle
            }
            Err(e) => {
                log::warn!(
                    "AI subject mask: low-peak model not fetched ({e:#}); the installed model keeps running"
                );
                LowPeakFetch::Failed(std::time::Instant::now())
            }
        };
        *lock_recover(&LOW_PEAK_FETCH) = next;
    });
}

/// BiRefNet for Subject and Background masks. With `download` false (a
/// background request) only an installed model is loaded: `None` when it
/// is not installed.
pub async fn get_or_init_subject_model(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
    download: bool,
) -> Result<Option<Arc<SubjectModel>>> {
    get_or_init_subject_model_planned(app_handle, ai_state, download, false).await
}

/// Whether a loaded Subject model serves a run with the `reduced` plan: any
/// model for the full plan; for the reduced one not the low-peak graph with
/// its arena (`MemoryPlan::LowPeak`), which is loaded again without it.
fn serves(model: &SubjectModel, reduced: bool) -> bool {
    !(reduced && model.memory_plan() == Some(rawtonic_onnx::MemoryPlan::LowPeak))
}

/// Whether a Subject run (`download`: one that may download) takes
/// BiRefNet's low-peak graph here: the loaded model's plan, else what the
/// loader would load (`subject_onnx_to_load`, also on a fresh install that
/// downloads it), unless Core ML comes first (macOS: its files installed,
/// or fetched by a run that may download). For the memory budget's estimate
/// of a Subject run asked for (`ai_commands::asked_request`).
pub(crate) fn subject_low_peak_ready(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
    download: bool,
) -> bool {
    if let Some(model) = lock_recover(&ai_state.models)
        .as_ref()
        .and_then(|state| state.subject_model.clone())
        .filter(|model| !subject_superseded(model))
    {
        return model.low_peak();
    }
    let Ok(models_dir) = get_models_dir(app_handle) else {
        return false;
    };
    #[cfg(target_os = "macos")]
    if download
        || SUBJECT_CORE_ML_FILES
            .iter()
            .all(|&(file, _, sha)| verify_sha256(&models_dir.join(file), sha).unwrap_or(false))
    {
        return false;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = download;
    subject_onnx_to_load(&models_dir).low_peak
}

/// `get_or_init_subject_model`; `reduced`: the low-peak graph runs with the
/// reduced memory plan (`MemoryPlan::LowPeakNoArena`: same masks, ~30 %
/// slower, −0.7 GB; the memory budget could not give the full plan's room,
/// G74/BRK1). A loaded model with the full low-peak plan is loaded again
/// without its arena for it; one without it serves either plan.
pub async fn get_or_init_subject_model_planned(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
    download: bool,
    reduced: bool,
) -> Result<Option<Arc<SubjectModel>>> {
    let loaded = || {
        lock_recover(&ai_state.models)
            .as_ref()
            .and_then(|state| state.subject_model.clone())
    };
    if download {
        fetch_low_peak_subject_in_background(app_handle);
    }
    // A usual model the fetched low-peak file supersedes goes to the lock
    // (`settle_superseded_subject`), so no request takes it past a swap.
    if let Some(model) = loaded().filter(|m| serves(m, reduced) && !subject_superseded(m)) {
        return Ok(Some(model));
    }
    let lock_wait = std::time::Instant::now();
    let _guard = ai_state.init_lock.lock().await;
    log::info!(
        "AI subject mask: init lock wait {} ms",
        lock_wait.elapsed().as_millis()
    );
    settle_superseded_subject(app_handle, ai_state);
    let cached = loaded();
    if let Some(model) = cached {
        if serves(&model, reduced) {
            return Ok(Some(model));
        }
        // A run holding it ends with it.
        if let Some(ai) = lock_recover(&ai_state.models).as_mut() {
            ai.subject_model = None;
        }
        log::info!(
            "AI subject mask: loading the low-peak model again without its arena (reduced memory plan)"
        );
    }
    let generation = ai_state.lifecycle.generation();
    let models_dir = get_models_dir(app_handle)?;
    let start = std::time::Instant::now();
    #[cfg(target_os = "macos")]
    let core_ml = load_subject_core_ml(app_handle, &models_dir, download).await;
    #[cfg(not(target_os = "macos"))]
    let core_ml: Option<SubjectModel> = None;
    if core_ml.is_none() {
        crate::model_cancel::stop_if_cancelled()?;
    }
    let model = match core_ml {
        Some(model) => model,
        None => {
            let runtime_start = std::time::Instant::now();
            let runtime = ensure_local_runtime();
            log::info!(
                "AI subject mask: ONNX Runtime check {} ms",
                runtime_start.elapsed().as_millis()
            );
            let file = subject_onnx_to_load(&models_dir);
            if file != subject_onnx_file(&models_dir) {
                log::info!(
                    "AI subject mask: low-peak model not installed yet; the installed usual model runs"
                );
            }
            let path = models_dir.join(file.name);
            let file_start = std::time::Instant::now();
            let skip = if download {
                runtime?;
                let result = download_verified(
                    app_handle,
                    &models_dir,
                    file.name,
                    file.sha256,
                    "Subject Model",
                )
                .await;
                log::info!(
                    "AI subject mask: model file check/hash (including download if needed) {} ms",
                    file_start.elapsed().as_millis()
                );
                result?;
                None
            } else {
                let skip = mask_model_skip(runtime.is_ok(), || verify_sha256(&path, file.sha256));
                if runtime.is_ok() {
                    log::info!(
                        "AI subject mask: model file check/hash {} ms",
                        file_start.elapsed().as_millis()
                    );
                }
                skip?
            };
            if let Some(reason) = skip {
                log_mask_model_skip("subject", reason);
                return Ok(None);
            }
            let queued = std::time::Instant::now();
            tokio::task::spawn_blocking(move || {
                log::info!(
                    "AI subject mask: model loader queue wait {} ms",
                    queued.elapsed().as_millis()
                );
                if file.low_peak {
                    SubjectModel::onnx_low_peak_planned(
                        &path,
                        if reduced {
                            rawtonic_onnx::MemoryPlan::LowPeakNoArena
                        } else {
                            rawtonic_onnx::MemoryPlan::LowPeak
                        },
                    )
                } else {
                    SubjectModel::onnx(&path)
                }
            })
            .await??
        }
    };
    log::info!(
        "AI subject mask: {} model loaded in {} ms",
        model.backend_name(),
        start.elapsed().as_millis()
    );
    crate::register_exit_handler();
    let model = Arc::new(model);
    keep_model(ai_state, generation, |ai| {
        ai.subject_model = Some(model.clone())
    });
    Ok(Some(model))
}

/// BiRefNet on Core ML when its files are installed (with `download`,
/// fetched first): `None` when they are missing or Core ML fails, and the
/// ONNX model is used instead. The files are linked into the package, which
/// Core ML compiles once into `birefnet_fp16.mlmodelc` beside it.
#[cfg(target_os = "macos")]
async fn load_subject_core_ml(
    app_handle: &tauri::AppHandle,
    models_dir: &Path,
    download: bool,
) -> Option<SubjectModel> {
    load_core_ml(
        app_handle,
        models_dir,
        SUBJECT_CORE_ML_PACKAGE,
        &SUBJECT_CORE_ML_FILES,
        download,
        "subject",
        "Subject Model",
    )
    .await
    .map(SubjectModel::core_ml)
}

/// Puts the files of a Core ML program of the model pack (`files`: pack
/// file, place in the package, SHA-256) into `package`, each checked by its
/// SHA-256 (with `download`, fetched first when missing). `Ok(false)` when
/// a file is missing and `download` is false.
#[cfg(target_os = "macos")]
pub(crate) async fn assemble_package(
    app_handle: &tauri::AppHandle,
    models_dir: &Path,
    package: &Path,
    files: &[(&str, &str, &str)],
    download: bool,
    model_name: &str,
    mut batch: Option<&mut DownloadBatch>,
) -> Result<bool> {
    for &(file, inner, sha) in files {
        let source = models_dir.join(file);
        if !verify_sha256(&source, sha).unwrap_or(false) {
            if !download {
                return Ok(false);
            }
            download_verified_in(
                app_handle,
                models_dir,
                file,
                sha,
                model_name,
                batch.as_deref_mut(),
            )
            .await?;
        }
        // A new hard link changes the file's status-change time: keep the
        // check just made, or the next launch hashes it again.
        if link_into_package(&source, &package.join(inner), sha)? {
            verified_files::refresh(&source, sha);
        }
    }
    Ok(true)
}

/// A Core ML program of the model pack (`files`: pack file, place in the
/// package, SHA-256), assembled into `package` in the models folder and
/// loaded on the CPU and GPU: `None` when its files are missing (with
/// `download`, fetched first) or Core ML fails, and the ONNX model is used.
#[cfg(target_os = "macos")]
pub(crate) async fn load_core_ml(
    app_handle: &tauri::AppHandle,
    models_dir: &Path,
    package: &str,
    files: &[(&str, &str, &str)],
    download: bool,
    label: &str,
    model_name: &str,
) -> Option<rawtonic_denoise::coreml::CoreMlModel> {
    load_core_ml_in(
        app_handle, models_dir, package, files, download, label, model_name, None,
    )
    .await
}

/// `load_core_ml`, counting its download into `batch`.
#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn load_core_ml_in(
    app_handle: &tauri::AppHandle,
    models_dir: &Path,
    package: &str,
    files: &[(&str, &str, &str)],
    download: bool,
    label: &str,
    model_name: &str,
    batch: Option<&mut DownloadBatch>,
) -> Option<rawtonic_denoise::coreml::CoreMlModel> {
    let package = models_dir.join(package);
    let start = std::time::Instant::now();
    match assemble_package(
        app_handle, models_dir, &package, files, download, model_name, batch,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => return None,
        Err(e)
            if e.chain()
                .any(|cause| cause.is::<rawtonic_runtime::Cancelled>()) =>
        {
            log::info!("AI {label}: {e}");
            return None;
        }
        Err(e) => {
            log::warn!("AI {label} mask: no Core ML model ({e}); using ONNX Runtime");
            return None;
        }
    }
    let files_ms = start.elapsed().as_millis();
    let marker = first_run_marker(app_handle, label, files);
    let loaded = tokio::task::spawn_blocking(move || {
        let compiled = rawtonic_denoise::coreml::compiled_path(&package)
            .join("coremldata.bin")
            .exists();
        // Core ML's copy of the weights read into the page cache while it
        // parses the program: a load after a while no longer waits for its
        // page-by-page reads (0.53-0.67 s instead of 0.26 s for Subject).
        let prefetch = rawtonic_denoise::coreml::prefetch_device_cache(&package);
        let load = std::time::Instant::now();
        let model = rawtonic_denoise::coreml::CoreMlModel::load(&package, CORE_ML_UNITS)
            .map(|model| model.with_first_run_marker(marker));
        let load_ms = load.elapsed().as_millis();
        let prefetched = match prefetch {
            Some(reader) if reader.is_finished() => match reader.join() {
                Ok((bytes, seconds)) => format!(
                    "{:.0} MB of its cache read ahead in {:.0} ms",
                    bytes as f64 / 1e6,
                    seconds * 1e3
                ),
                Err(_) => "reading its cache ahead failed".to_string(),
            },
            Some(_) => "its cache still being read ahead".to_string(),
            None => "no cache to read ahead".to_string(),
        };
        (model, compiled, load_ms, prefetched, thread_qos())
    })
    .await;
    if let Ok((_, compiled, load_ms, prefetched, qos)) = &loaded {
        log::info!(
            "AI {label} mask: Core ML load: package files {files_ms} ms, \
             Core ML {load_ms} ms ({}, {prefetched}, thread QoS {qos}), total {} ms",
            if *compiled {
                "compiled model found"
            } else {
                "compiled first"
            },
            start.elapsed().as_millis()
        );
    }
    match loaded.map(|(model, ..)| model) {
        Ok(Ok(model)) => Some(model),
        Ok(Err(e)) => {
            log::warn!("AI {label} mask: Core ML failed ({e}); using ONNX Runtime");
            None
        }
        Err(e) => {
            log::warn!("AI {label} mask: Core ML failed ({e}); using ONNX Runtime");
            None
        }
    }
}

/// Whether the Subject (`sky` false) or Sky model's Core ML files are
/// installed and it has never run in this app on this macOS build
/// (`FirstRunMarker`), so its first use would wait for Metal to build its
/// GPU kernels. Always false away from macOS, and without the Core ML files
/// (an ONNX model alone needs no warm-up and would only be loaded for
/// nothing).
pub fn core_ml_first_run_pending(app_handle: &tauri::AppHandle, sky: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        let (label, files) = if sky {
            ("sky", &SKY_CORE_ML_FILES)
        } else {
            ("subject", &SUBJECT_CORE_ML_FILES)
        };
        let Ok(models_dir) = get_models_dir(app_handle) else {
            return false;
        };
        first_run_pending(
            &models_dir,
            files,
            first_run_marker(app_handle, label, files).as_ref(),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app_handle, sky);
        false
    }
}

/// Whether the Subject (`sky` false) or Sky model's Core ML program has
/// never run in this app on this macOS build (`FirstRunMarker`), installed
/// or not: a click that downloads it waits for that first run too. Always
/// false away from macOS.
pub fn core_ml_never_run(app_handle: &tauri::AppHandle, sky: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        let (label, files) = if sky {
            ("sky", &SKY_CORE_ML_FILES)
        } else {
            ("subject", &SUBJECT_CORE_ML_FILES)
        };
        first_run_marker(app_handle, label, files).is_some_and(|marker| !marker.is_set())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app_handle, sky);
        false
    }
}

/// Whether the Subject (`sky` false) or Sky model's ONNX graph is
/// installed, would load on the CPU and has no saved optimized graph yet
/// (`rawtonic_onnx::optimized_graph_pending`): its first session would
/// optimize and save it, 8.9 + 1.6 s for Subject on the 680M's CPU against
/// 3.6 s from the saved graph (G76 WAIW2/WAIW3), which the first click
/// would wait for. Away from macOS only: there Core ML comes first, and a
/// click that may download fetches its files rather than load this graph.
pub fn onnx_graph_pending(app_handle: &tauri::AppHandle, sky: bool) -> bool {
    // Checked (not compiled out) so the path type-checks on every host.
    if cfg!(target_os = "macos") {
        return false;
    }
    {
        let Ok(models_dir) = get_models_dir(app_handle) else {
            return false;
        };
        let files: &[&str] = if sky {
            &[SKYSEG_FILENAME]
        } else {
            &[
                SUBJECT_FILENAME,
                rawtonic_segment::SUBJECT_LOW_PEAK_FILENAME,
            ]
        };
        // Looked at before ONNX Runtime is loaded (for the GPU's verdict
        // and the key): without the models nothing is loaded.
        if !files.iter().any(|file| models_dir.join(file).is_file())
            || ensure_local_runtime().is_err()
        {
            return false;
        }
        let (path, kind) = if sky {
            (
                models_dir.join(SKYSEG_FILENAME),
                rawtonic_onnx::ModelKind::Sky,
            )
        } else {
            (
                models_dir.join(subject_onnx_to_load(&models_dir).name),
                rawtonic_onnx::ModelKind::Subject,
            )
        };
        rawtonic_onnx::optimized_graph_pending(&path, kind)
    }
}

/// Whether the Subject (`sky` false) or Sky model's ONNX graph that loads
/// here has its optimized CPU graph saved (`rawtonic_onnx::
/// optimized_graph_saved`): after a warm-up's load, false when the save
/// failed and the next session optimizes the graph again.
pub fn onnx_graph_saved(app_handle: &tauri::AppHandle, sky: bool) -> bool {
    let Ok(models_dir) = get_models_dir(app_handle) else {
        return false;
    };
    let (path, kind) = if sky {
        (
            models_dir.join(SKYSEG_FILENAME),
            rawtonic_onnx::ModelKind::Sky,
        )
    } else {
        (
            models_dir.join(subject_onnx_to_load(&models_dir).name),
            rawtonic_onnx::ModelKind::Subject,
        )
    };
    rawtonic_onnx::optimized_graph_saved(&path, kind)
}

/// `core_ml_first_run_pending` for the files of a Core ML program in
/// `models_dir` (only looked at; the load checks their hashes) and its
/// marker.
#[cfg(target_os = "macos")]
fn first_run_pending(
    models_dir: &Path,
    files: &[(&str, &str, &str)],
    marker: Option<&rawtonic_denoise::coreml::FirstRunMarker>,
) -> bool {
    files
        .iter()
        .all(|&(file, _, _)| models_dir.join(file).is_file())
        && marker.is_some_and(|marker| !marker.is_set())
}

/// The first-run marker of a Core ML program of the model pack, named after
/// `label` and its files' hashes, in the app's cache folder.
#[cfg(target_os = "macos")]
fn first_run_marker(
    app_handle: &tauri::AppHandle,
    label: &str,
    files: &[(&str, &str, &str)],
) -> Option<rawtonic_denoise::coreml::FirstRunMarker> {
    let dir = app_handle
        .path()
        .app_cache_dir()
        .ok()?
        .join("ai-first-runs");
    let hashes: String = files.iter().map(|&(_, _, sha)| &sha[..8]).collect();
    rawtonic_denoise::coreml::FirstRunMarker::new(&dir, &format!("{label}-{hashes}"))
}

/// Runs `f` on a thread of its own at utility QoS (macOS): below the
/// photo's decoding and rendering. Core ML's first run of BiRefNet took as
/// long as at the default class (11.3 vs 14.3 s, a busy machine), at
/// background QoS 34 s.
pub(crate) fn at_utility_qos<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("ai-warm-up".into())
            .spawn_scoped(scope, || {
                #[cfg(target_os = "macos")]
                unsafe {
                    libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
                }
                f()
            })
            .expect("a thread for the warm-up");
        worker
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// Whether macOS runs in Low Power Mode (System Settings → Battery, or set
/// by the system on a low battery): background work that only saves a
/// later wait (the masking models' warm-up) does not start then. Always
/// false elsewhere.
pub(crate) fn low_power_mode() -> bool {
    #[cfg(target_os = "macos")]
    {
        objc2_foundation::NSProcessInfo::processInfo().isLowPowerModeEnabled()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// The calling thread's quality-of-service class (logged with model loads:
/// Core ML loads about 4x slower at background QoS).
pub(crate) fn thread_qos() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
        let mut relative = 0;
        unsafe { libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut relative) };
        match class {
            libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE => "user-interactive",
            libc::qos_class_t::QOS_CLASS_USER_INITIATED => "user-initiated",
            libc::qos_class_t::QOS_CLASS_DEFAULT => "default",
            libc::qos_class_t::QOS_CLASS_UTILITY => "utility",
            libc::qos_class_t::QOS_CLASS_BACKGROUND => "background",
            _ => "unspecified",
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        "n/a"
    }
}

/// Puts a verified model file at `target` inside a package (a hard link,
/// else a copy); a changed package loses its compiled model. `true` when
/// the file was put there now.
#[cfg(target_os = "macos")]
fn link_into_package(source: &Path, target: &Path, sha: &str) -> Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (same_file, same_content) = match (fs::metadata(source), fs::metadata(target)) {
        (Ok(a), Ok(b)) => {
            let same_file = (a.dev(), a.ino()) == (b.dev(), b.ino());
            let same_content = same_file || (a.len() == b.len() && file_has_sha256(target, sha)?);
            (same_file, same_content)
        }
        _ => (false, false),
    };
    if same_file {
        return Ok(false);
    }
    if same_content {
        // A copy of the checked file (a models folder copied or migrated,
        // `install_models.sh`): made a link of it once, so later loads see
        // the same file instead of hashing the copy at every load (Subject's
        // weights are 464 MB). Same content, so the compiled model stays. Where no link can be made the copy
        // stays and is hashed as before.
        let staging = target.with_extension("partial");
        let _ = fs::remove_file(&staging);
        if fs::hard_link(source, &staging).is_err() {
            return Ok(false);
        }
        fs::rename(&staging, target)?;
        return Ok(true);
    }
    let package = target
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "mlpackage"))
        .ok_or_else(|| anyhow::anyhow!("{} is not inside a package", target.display()))?;
    let _ = fs::remove_dir_all(package.with_extension("mlmodelc"));
    fs::create_dir_all(target.parent().unwrap())?;
    let staging = target.with_extension("partial");
    let _ = fs::remove_file(&staging);
    if fs::hard_link(source, &staging).is_err() {
        fs::copy(source, &staging)?;
    }
    fs::rename(&staging, target)?;
    Ok(true)
}

/// The tagging models; `with_text` also loads the text encoder for the
/// user's own tags (a 1.1 GB download, only then).
pub async fn get_or_init_tag_models(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
    with_text: bool,
) -> Result<Arc<TagModels>> {
    ensure_local_runtime()?;
    let cached = || {
        lock_recover(&ai_state.models)
            .as_ref()
            .and_then(|state| state.tag_models.clone())
            .filter(|models| !with_text || models.text.is_some())
    };
    if let Some(models) = cached() {
        return Ok(models);
    }

    let _guard = ai_state.init_lock.lock().await;
    if let Some(models) = cached() {
        return Ok(models);
    }
    let pressure_generation = ai_state.lifecycle.pressure_generation();

    let models_dir = get_models_dir(app_handle)?;
    let mut files = vec![
        (
            SIGLIP_VISION_FILENAME,
            SIGLIP_VISION_SHA256,
            "Tagging Model",
        ),
        (SIGLIP_TAGS_FILENAME, SIGLIP_TAGS_SHA256, "Tag List"),
    ];
    if with_text {
        files.push((
            SIGLIP_TEXT_FILENAME,
            SIGLIP_TEXT_SHA256,
            "Tagging Text Model",
        ));
        files.push((
            SIGLIP_TOKENIZER_FILENAME,
            SIGLIP_TOKENIZER_SHA256,
            "Tagging Tokenizer",
        ));
    }
    for (file, hash, name) in files {
        download_verified(app_handle, &models_dir, file, hash, name).await?;
    }

    let vision = rawtonic_onnx::Model::load(
        &models_dir.join(SIGLIP_VISION_FILENAME),
        rawtonic_onnx::ModelKind::TagVision,
    )?;
    let tag_embeddings = read_tag_embeddings(
        &fs::read(models_dir.join(SIGLIP_TAGS_FILENAME))?,
        crate::tagging_utils::candidates::TAG_CANDIDATES.len(),
    )?;
    let text = if with_text {
        Some(TextEncoder {
            session: rawtonic_onnx::Model::load(
                &models_dir.join(SIGLIP_TEXT_FILENAME),
                rawtonic_onnx::ModelKind::TagText,
            )?,
            tokenizer: Tokenizer::from_file(models_dir.join(SIGLIP_TOKENIZER_FILENAME))
                .map_err(|e| anyhow::anyhow!(e.to_string()))?,
        })
    } else {
        None
    };

    crate::register_exit_handler();

    let models = Arc::new(TagModels {
        vision,
        tag_embeddings,
        text,
    });

    // Dropped only under memory pressure (`ai_lifecycle`): tagging runs in
    // the Library, where the masking models are unloaded. A load that
    // overlapped such an unload is used once and not kept.
    let mut ai = lock_recover(&ai_state.models);
    if ai_state.lifecycle.keep_tag_models(pressure_generation) {
        ai.get_or_insert_with(AiModels::default).tag_models = Some(models.clone());
    } else {
        log::info!("AI: tagging models loaded during a memory-pressure unload are not kept");
    }
    Ok(models)
}

/// Little-endian f32 embeddings, `SIGLIP_EMBED_DIM` per tag.
pub(crate) fn read_tag_embeddings(bytes: &[u8], tags: usize) -> Result<Vec<f32>> {
    let expected = tags * SIGLIP_EMBED_DIM * 4;
    if bytes.len() != expected {
        return Err(anyhow::anyhow!(
            "{SIGLIP_TAGS_FILENAME} has {} bytes, expected {expected} for {tags} tags",
            bytes.len()
        ));
    }
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&b| f32::from_le_bytes(b))
        .collect())
}

pub async fn get_or_init_inpaint_model(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
) -> Result<Arc<rawtonic_onnx::Model>> {
    ensure_local_runtime()?;
    if let Some(model) = lock_recover(&ai_state.models)
        .as_ref()
        .and_then(|state| state.inpaint_model.clone())
    {
        return Ok(model);
    }

    let _guard = ai_state.init_lock.lock().await;
    let generation = ai_state.lifecycle.generation();

    if let Some(model) = lock_recover(&ai_state.models)
        .as_ref()
        .and_then(|state| state.inpaint_model.clone())
    {
        return Ok(model);
    }

    let models_dir = get_models_dir(app_handle)?;
    download_verified(
        app_handle,
        &models_dir,
        INPAINT_FILENAME,
        INPAINT_SHA256,
        "Inpainting Model",
    )
    .await?;

    let model_path = models_dir.join(INPAINT_FILENAME);
    let model = Arc::new(rawtonic_onnx::Model::load(
        &model_path,
        rawtonic_onnx::ModelKind::Inpaint,
    )?);

    crate::register_exit_handler();

    keep_model(ai_state, generation, |ai| {
        ai.inpaint_model = Some(model.clone())
    });
    Ok(model)
}

/// Moebius (`moebius`), downloaded on first use.
pub async fn get_or_init_moebius(
    app_handle: &tauri::AppHandle,
    ai_state: &AiState,
    preparing: &(dyn Fn() + Send + Sync),
) -> Result<Arc<crate::moebius::Moebius>> {
    let loaded = || {
        lock_recover(&ai_state.models)
            .as_ref()
            .and_then(|state| state.moebius.clone())
    };
    if let Some(model) = loaded() {
        return Ok(model);
    }
    preparing();
    let _guard = ai_state.moebius_init_lock.lock().await;
    if let Some(model) = loaded() {
        return Ok(model);
    }
    let generation = ai_state.lifecycle.generation();
    let models_dir = get_models_dir(app_handle)?;
    let start = std::time::Instant::now();
    let model = Arc::new(crate::moebius::load(app_handle, &models_dir, preparing).await?);
    log::info!(
        "AI fill: Moebius loaded in {} ms",
        start.elapsed().as_millis()
    );
    keep_model(ai_state, generation, |ai| ai.moebius = Some(model.clone()));
    Ok(model)
}

/// Fills the masked area (mask > 0) of `image` with MI-GAN. Only a crop
/// around the mask goes to the network; the mask's grey levels blend the
/// result into the photo.
pub fn run_inpainting(
    image: &DynamicImage,
    mask: &GrayImage,
    session: &rawtonic_onnx::Model,
) -> Result<RgbaImage> {
    let (w, h) = image.dimensions();

    let (mut min_x, mut min_y) = (w, h);
    let (mut max_x, mut max_y) = (0u32, 0u32);
    let mut has_mask = false;

    for (x, y, p) in mask.enumerate_pixels() {
        if p[0] > 0 {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
            has_mask = true;
        }
    }

    if !has_mask {
        return Ok(image.to_rgba8());
    }

    let mask_w = max_x - min_x + 1;
    let mask_h = max_y - min_y + 1;

    let pad_x = 128.max((mask_w as f32 * 1.5) as u32);
    let pad_y = 128.max((mask_h as f32 * 1.5) as u32);

    let x0 = min_x.saturating_sub(pad_x);
    let y0 = min_y.saturating_sub(pad_y);
    let x1 = (max_x + pad_x).min(w.saturating_sub(1));
    let y1 = (max_y + pad_y).min(h.saturating_sub(1));

    let crop_w = x1 - x0 + 1;
    let crop_h = y1 - y0 + 1;

    let rgba = image.to_rgba8();
    let cropped_img = imageops::crop_imm(&rgba, x0, y0, crop_w, crop_h).to_image();
    let cropped_mask = imageops::crop_imm(mask, x0, y0, crop_w, crop_h).to_image();

    // The pipeline takes uint8 RGB and a binary mask with 255 = keep.
    let (cw, ch) = (crop_w as usize, crop_h as usize);
    let mut img_tensor = Array::<u8, _>::zeros((1, 3, ch, cw));
    let mut msk_tensor = Array::<u8, _>::zeros((1, 1, ch, cw));
    for (x, y, p) in cropped_img.enumerate_pixels() {
        let (x, y) = (x as usize, y as usize);
        for c in 0..3 {
            img_tensor[[0, c, y, x]] = p[c];
        }
        msk_tensor[[0, 0, y, x]] = if cropped_mask.get_pixel(x as u32, y as u32)[0] > 0 {
            0
        } else {
            255
        };
    }
    // The pipeline crops tightly around its hole before scaling to 512 px,
    // so a large hole filled nearly all of the model's view and came back
    // as an invented object (a yellow blot where a potato in a fruit bowl
    // was). Four 2 × 2 px marks at the corners of a box 2.5 × the hole's
    // size widen that crop to it; the model fills them too, but only the
    // real hole is taken from its result. Measured on 27 objects in 21 RAW
    // photos, 10 of them held out (docs/MODELS.md, "Object removal").
    const CONTEXT: f32 = 2.5;
    if crop_w >= 2 && crop_h >= 2 {
        let marks = |lo: u32, hi: u32, origin: u32, size: u32| {
            let centre = (lo + hi - 2 * origin) as f32 / 2.0;
            let half = (hi - lo + 1) as f32 * CONTEXT / 2.0;
            let max = (size - 2) as f32;
            [
                (centre - half).clamp(0.0, max) as usize,
                (centre + half).clamp(0.0, max) as usize,
            ]
        };
        let mark_x = marks(min_x, max_x, x0, crop_w);
        let mark_y = marks(min_y, max_y, y0, crop_h);
        for &mx in &mark_x {
            for &my in &mark_y {
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    msk_tensor[[0, 0, my + dy, mx + dx]] = 0;
                }
            }
        }
    }

    let output = session.run(|session| {
        let outputs = session.run(ort::inputs![
            "image" => Tensor::from_array(img_tensor.clone().into_dyn())?,
            "mask" => Tensor::from_array(msk_tensor.clone().into_dyn())?
        ])?;
        Ok(outputs[0].try_extract_array::<u8>()?.to_owned())
    })?;
    anyhow::ensure!(
        output.shape() == [1, 3, ch, cw],
        "inpainting returned shape {:?}",
        output.shape()
    );

    let mut final_image = rgba;
    for y in 0..crop_h {
        for x in 0..crop_w {
            let m = cropped_mask.get_pixel(x, y)[0];
            if m > 0 {
                let alpha = m as f32 / 255.0;
                let (gx, gy) = (x0 + x, y0 + y);
                let orig = *final_image.get_pixel(gx, gy);
                let mix = |c: usize| {
                    let filled = output[[0, c, y as usize, x as usize]] as f32;
                    (filled * alpha + orig[c] as f32 * (1.0 - alpha)) as u8
                };
                final_image.put_pixel(gx, gy, Rgba([mix(0), mix(1), mix(2), 255]));
            }
        }
    }

    Ok(final_image)
}

/// `options` can stop the run (`RunOptions::terminate`).
pub fn generate_image_embeddings(
    image: &DynamicImage,
    encoder: &SamEncoder,
    linear: bool,
    options: Option<&ort::session::RunOptions>,
) -> Result<ImageEmbeddings> {
    let (orig_width, orig_height) = image.dimensions();

    // SAM 2 sees the photo stretched to a square, as SAM2ImagePredictor
    // feeds it; prompts are scaled per axis (`sam_scale`).
    let resized_image = resize_exact_triangle(image, SAM_INPUT_SIZE, SAM_INPUT_SIZE);
    let rgb_image = display_rgb8(resized_image, linear);
    let raw_pixels = rgb_image.as_raw();
    let side = SAM_INPUT_SIZE as usize;
    let plane = side * side;
    let mut planar = vec![0u8; 3 * plane];
    for (i, pixel) in raw_pixels.as_chunks::<3>().0.iter().enumerate() {
        planar[i] = pixel[0];
        planar[plane + i] = pixel[1];
        planar[2 * plane + i] = pixel[2];
    }
    let start = std::time::Instant::now();
    let (embeddings, high_res_0, high_res_1) = match encoder {
        SamEncoder::Onnx(model) => {
            let input = Array::from_shape_vec((1, 3, side, side), planar)?;
            model.run(|session| {
                let inputs = ort::inputs!["image" => Tensor::from_array(input.clone())?];
                let outputs = match options {
                    Some(options) => session.run_with_options(inputs, options)?,
                    None => session.run(inputs)?,
                };
                let output = |name: &str| -> Result<Array<f32, IxDyn>> {
                    let array = outputs[name].try_extract_array::<f32>()?.to_owned();
                    rawtonic_onnx::ensure_finite(array.iter())?;
                    Ok(array)
                };
                let [embed, feats_0, feats_1] = SAM_ENCODER_OUTPUTS;
                Ok((output(embed)?, output(feats_0)?, output(feats_1)?))
            })?
        }
        // Core ML cannot be stopped mid-run (`options`); it takes about
        // 0.07 s.
        #[cfg(target_os = "macos")]
        SamEncoder::CoreMl(model) => {
            let input: Vec<f32> = planar.iter().map(|&v| v as f32).collect();
            let outputs = model.predict_outputs(
                &[("image", &[1, 3, side, side], &input)],
                &SAM_ENCODER_OUTPUTS,
            )?;
            let mut arrays = outputs.into_iter().map(|(shape, values)| {
                rawtonic_onnx::ensure_finite(&values)?;
                Ok::<_, anyhow::Error>(Array::from_shape_vec(IxDyn(&shape), values)?)
            });
            let mut next = || arrays.next().expect("three outputs");
            (next()?, next()?, next()?)
        }
    };
    log::info!(
        "AI object mask: encoder {} ms on {}",
        start.elapsed().as_millis(),
        encoder.backend_name()
    );

    Ok(ImageEmbeddings {
        path_hash: "".to_string(),
        embeddings,
        high_res_feats: [high_res_0, high_res_1],
        original_size: (orig_width, orig_height),
    })
}

/// Scale from photo pixels to SAM's stretched 1024 x 1024 input, per axis.
fn sam_scale(original_size: (u32, u32)) -> (f64, f64) {
    (
        SAM_INPUT_SIZE as f64 / original_size.0 as f64,
        SAM_INPUT_SIZE as f64 / original_size.1 as f64,
    )
}

/// The photo's lightness as the guided filter's guide: a linear RAW decode
/// is sRGB-encoded first, else its shadows collapse into a few levels and
/// the mask edge stops following the photo there.
fn guide_luma8(image: &DynamicImage, linear: bool) -> GrayImage {
    if !linear {
        return image.to_luma8();
    }
    let owned;
    let float = match image.as_rgb32f() {
        Some(f) => f,
        None => {
            owned = image.to_rgb32f();
            &owned
        }
    };
    let (w, h) = float.dimensions();
    let mut out = vec![0u8; (w * h) as usize];
    out.par_iter_mut()
        .zip(float.as_raw().par_chunks_exact(3))
        .for_each(|(o, p)| {
            let y = (0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]).clamp(0.0, 1.0);
            let e = if y <= 0.003_130_8 {
                12.92 * y
            } else {
                1.055 * y.powf(1.0 / 2.4) - 0.055
            };
            *o = (e * 255.0).round() as u8;
        });
    GrayImage::from_raw(w, h, out).unwrap()
}

/// Radius in photo pixels of the guided filter that fits a SAM mask to the
/// photo's edges: one cell of the decoder's 256 × 256 low-res mask, whose
/// edge is uncertain by about that much. On 500 DUTS-TE photos (300-400 px)
/// this lifts boundary F from 0.609 to 0.664 (click) and 0.790 to 0.863
/// (box) against the former 8-24 px; larger radii smear the edge
/// (docs/MODELS.md).
fn sam_refine_radius(long_edge: u32) -> f32 {
    (long_edge as f32 / 256.0).max(1.0)
}

/// `imageops::blur`, the same pixels, on bands of `band` rows in parallel:
/// each band is blurred with enough rows around it to cover the kernel
/// (`imageops::blur` is single-threaded; 0.64 s at 45 MP and sigma 10).
fn parallel_blur(image: &GrayImage, sigma: f32, band: u32) -> GrayImage {
    let (w, h) = image.dimensions();
    // The kernel is 2 * ((sigma - 0.8) / 0.3 + 1) + 1 wide at most + 1
    // (image's `kernel_size_from_sigma`), so half of it fits in this.
    let reach = (((sigma.max(0.8) - 0.8) / 0.3 + 1.0) * 2.0 + 3.0).ceil() as u32 / 2 + 2;
    if h <= band || w == 0 {
        return imageops::blur(image, sigma);
    }
    let bands: Vec<u32> = (0..h).step_by(band as usize).collect();
    let parts: Vec<GrayImage> = bands
        .par_iter()
        .map(|&y0| {
            let y1 = (y0 + band).min(h);
            let top = y0.saturating_sub(reach);
            let bottom = (y1 + reach).min(h);
            let view = imageops::crop_imm(image, 0, top, w, bottom - top).to_image();
            let blurred = imageops::blur(&view, sigma);
            imageops::crop_imm(&blurred, 0, y0 - top, w, y1 - y0).to_image()
        })
        .collect();
    let mut out = Vec::with_capacity((w * h) as usize);
    for part in parts {
        out.extend_from_slice(part.as_raw());
    }
    GrayImage::from_raw(w, h, out).unwrap()
}

/// Fits the decoder's hard mask (photo size) to the edges of `guide`: a
/// feather, a guided filter of `radius`, then a slight contrast curve.
///
/// With `step` 1 `mask` has the guide's size. With a larger `step` it is
/// `step` times smaller (rounded up): the feather and the guided filter's
/// coefficients are computed at that size against the guide averaged down,
/// and only the coefficients are interpolated back to apply them to the
/// full-size guide (He and Sun's fast guided filter), so the edge still
/// follows the photo's pixels.
fn refine_sam_mask(mask: &GrayImage, guide: &GrayImage, radius: f32, step: u32) -> GrayImage {
    let contrast = |v: f32| (((v - 0.03) / 0.94).clamp(0.0, 1.0) * 255.0).round() as u8;
    if step <= 1 {
        let feathered = parallel_blur(mask, radius / 3.0, 512);
        let mut refined = fast_guided_filter(guide, &feathered, radius as usize, 0.01);
        for p in refined.pixels_mut() {
            p[0] = contrast(p[0] as f32 / 255.0);
        }
        return refined;
    }
    let radius_lr = radius / step as f32;
    let feathered = parallel_blur(mask, radius_lr / 3.0, 512);
    let guide_lr = box_downsample(guide, step, mask.dimensions());
    let (a, b) = guided_coefficients(&guide_lr, &feathered, (radius_lr as usize).max(1), 0.01);
    let (lw, lh) = (mask.width() as usize, mask.height() as usize);
    let (w, h) = guide.dimensions();
    let s = step as f32;
    let mut out = vec![0u8; (w * h) as usize];
    out.par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let fy = ((y as f32 + 0.5) / s - 0.5).clamp(0.0, (lh - 1) as f32);
            let (y0, ty) = (fy.floor() as usize, fy.fract());
            let y1 = (y0 + 1).min(lh - 1);
            for (x, o) in row.iter_mut().enumerate() {
                let fx = ((x as f32 + 0.5) / s - 0.5).clamp(0.0, (lw - 1) as f32);
                let (x0, tx) = (fx.floor() as usize, fx.fract());
                let x1 = (x0 + 1).min(lw - 1);
                let lerp = |c: &[f32]| {
                    let top = c[y0 * lw + x0] * (1.0 - tx) + c[y0 * lw + x1] * tx;
                    let bottom = c[y1 * lw + x0] * (1.0 - tx) + c[y1 * lw + x1] * tx;
                    top * (1.0 - ty) + bottom * ty
                };
                let i = guide.as_raw()[y * w as usize + x] as f32 / 255.0;
                *o = contrast((lerp(&a) * i + lerp(&b)).clamp(0.0, 1.0));
            }
        });
    GrayImage::from_raw(w, h, out).unwrap()
}

/// The mean of each `step` × `step` block of `image` (blocks at the right
/// and bottom edges are clipped), an image of `size`.
fn box_downsample(image: &GrayImage, step: u32, size: (u32, u32)) -> GrayImage {
    let (w, h) = image.dimensions();
    let (lw, lh) = size;
    let mut out = vec![0u8; (lw * lh) as usize];
    out.par_chunks_mut(lw as usize)
        .enumerate()
        .for_each(|(ly, row)| {
            let (y0, y1) = (ly as u32 * step, ((ly as u32 + 1) * step).min(h));
            for (lx, o) in row.iter_mut().enumerate() {
                let (x0, x1) = (lx as u32 * step, ((lx as u32 + 1) * step).min(w));
                let mut sum = 0u32;
                for y in y0..y1 {
                    let start = (y * w) as usize;
                    sum += image.as_raw()[start + x0 as usize..start + x1 as usize]
                        .iter()
                        .map(|&v| v as u32)
                        .sum::<u32>();
                }
                let n = ((y1 - y0) * (x1 - x0)).max(1);
                *o = ((sum + n / 2) / n) as u8;
            }
        });
    GrayImage::from_raw(lw, lh, out).unwrap()
}

/// The guided filter's smoothed coefficients (mean a, mean b) of `mask`
/// against `guide` (same size).
fn guided_coefficients(
    guide: &GrayImage,
    mask: &GrayImage,
    r: usize,
    eps: f32,
) -> (Vec<f32>, Vec<f32>) {
    let (w, h) = (guide.width() as usize, guide.height() as usize);
    let area = w * h;
    // Value by value, in parallel (the same values as one after another).
    let i: Vec<f32> = guide
        .as_raw()
        .par_iter()
        .map(|&v| v as f32 / 255.0)
        .collect();
    let p: Vec<f32> = mask
        .as_raw()
        .par_iter()
        .map(|&v| v as f32 / 255.0)
        .collect();
    let ip: Vec<f32> = i.par_iter().zip(&p).map(|(a, b)| a * b).collect();
    let ii: Vec<f32> = i.par_iter().map(|a| a * a).collect();
    let (mut t1, mut t2) = (vec![0.0; area], vec![0.0; area]);
    let mut mean = |src: &[f32]| {
        let mut dest = vec![0.0; area];
        box_filter_opt(src, &mut dest, &mut t1, &mut t2, w, h, r);
        dest
    };
    let (mi, mp, mip, mii) = (mean(&i), mean(&p), mean(&ip), mean(&ii));
    let (a, b): (Vec<f32>, Vec<f32>) = (0..area)
        .into_par_iter()
        .map(|k| {
            let cov = mip[k] - mi[k] * mp[k];
            let var = mii[k] - mi[k] * mi[k];
            let a = cov / (var + eps);
            (a, mp[k] - a * mi[k])
        })
        .unzip();
    (mean(&a), mean(&b))
}

/// The factor by which the mask is refined below the photo's size: its
/// long edge stays at most `edge`.
fn refine_step(long_edge: u32, edge: u32) -> u32 {
    long_edge.div_ceil(edge).max(1)
}

/// A click (`start_point == end_point`) or box mask at the size of the
/// photo. With `original_image` the mask is fitted to its edges
/// (`linear`: the image is a linear RAW decode).
pub fn run_sam_decoder(
    decoder: &rawtonic_onnx::Model,
    embeddings: &ImageEmbeddings,
    start_point: (f64, f64),
    end_point: (f64, f64),
    original_image: Option<&DynamicImage>,
    linear: bool,
) -> Result<GrayImage> {
    run_sam_decoder_prompts(
        decoder,
        embeddings,
        &[SamPrompt::legacy(start_point, end_point)],
        original_image,
        linear,
    )
}

/// One prompt of an Object selection in photo pixels: a point, or a box by
/// its corners; `exclude` takes it out of the selection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SamPrompt {
    Point {
        at: (f64, f64),
        exclude: bool,
    },
    Box {
        min: (f64, f64),
        max: (f64, f64),
        exclude: bool,
    },
}

impl SamPrompt {
    /// The prompt of a recipe's one box or click (`start == end`).
    pub fn legacy(start: (f64, f64), end: (f64, f64)) -> Self {
        if (start.0 - end.0).abs() < 1e-6 && (start.1 - end.1).abs() < 1e-6 {
            SamPrompt::Point {
                at: start,
                exclude: false,
            }
        } else {
            SamPrompt::Box {
                min: (start.0.min(end.0), start.1.min(end.1)),
                max: (start.0.max(end.0), start.1.max(end.1)),
                exclude: false,
            }
        }
    }
}

/// One decoder call of an Object selection, in photo pixels: its points
/// and SAM's labels for them (1 include, 0 exclude, 2 and 3 a box's
/// corners), the exclude points the refining pass keeps, and whether its
/// mask is taken out of the selection.
#[derive(Debug, Clone, PartialEq)]
pub struct SamCall {
    pub points: Vec<(f64, f64)>,
    pub labels: Vec<f32>,
    pub excluded: Vec<(f64, f64)>,
    pub subtract: bool,
}

/// The decoder calls of an Object selection's prompts. SAM takes one box
/// per call and segments one object, so each included point or box is a
/// call of its own (the selection is their union), with every exclude point
/// as a negative point; an excluded box is segmented on its own and taken
/// out (SAM has no negative box). Exclude points alone select nothing.
pub fn sam_calls(prompts: &[SamPrompt]) -> Vec<SamCall> {
    let excluded: Vec<(f64, f64)> = prompts
        .iter()
        .filter_map(|p| match *p {
            SamPrompt::Point { at, exclude: true } => Some(at),
            _ => None,
        })
        .collect();
    let with_excluded = |mut points: Vec<(f64, f64)>, mut labels: Vec<f32>| {
        points.extend(&excluded);
        labels.extend(excluded.iter().map(|_| 0.0f32));
        SamCall {
            points,
            labels,
            excluded: excluded.clone(),
            subtract: false,
        }
    };
    prompts
        .iter()
        .filter_map(|p| match *p {
            SamPrompt::Point { exclude: true, .. } => None,
            SamPrompt::Point { at, .. } => Some(with_excluded(vec![at], vec![1.0])),
            SamPrompt::Box {
                min,
                max,
                exclude: false,
            } => Some(with_excluded(vec![min, max], vec![2.0, 3.0])),
            SamPrompt::Box { min, max, .. } => Some(SamCall {
                points: vec![min, max],
                labels: vec![2.0, 3.0],
                excluded: Vec::new(),
                subtract: true,
            }),
        })
        .collect()
}

/// The mask (0 or 255) of an Object selection's decoder calls: the union of
/// the included ones without the subtracted ones.
fn sam_selection_mask(
    decoder: &rawtonic_onnx::Model,
    embeddings: &ImageEmbeddings,
    calls: &[SamCall],
    out_size: (u32, u32),
) -> Result<GrayImage> {
    if let [call] = calls
        && !call.subtract
    {
        return sam_call_mask(decoder, embeddings, call, out_size);
    }
    let mut selection = GrayImage::new(out_size.0, out_size.1);
    let mut taken_out = GrayImage::new(out_size.0, out_size.1);
    for call in calls {
        let started = std::time::Instant::now();
        let mask = sam_call_mask(decoder, embeddings, call, out_size)?;
        log::info!(
            "AI object mask: decoder call ({} points{}) {} ms",
            call.points.len(),
            if call.subtract { ", subtracted" } else { "" },
            started.elapsed().as_millis()
        );
        let target = if call.subtract {
            &mut taken_out
        } else {
            &mut selection
        };
        for (t, m) in target.iter_mut().zip(mask.iter()) {
            *t = (*t).max(*m);
        }
    }
    for (s, out) in selection.iter_mut().zip(taken_out.iter()) {
        if *out > 0 {
            *s = 0;
        }
    }
    Ok(selection)
}

/// [`run_sam_decoder`] for a list of prompts (see [`sam_calls`]).
pub fn run_sam_decoder_prompts(
    decoder: &rawtonic_onnx::Model,
    embeddings: &ImageEmbeddings,
    prompts: &[SamPrompt],
    original_image: Option<&DynamicImage>,
    linear: bool,
) -> Result<GrayImage> {
    let calls = sam_calls(prompts);
    if let Some(img) = original_image {
        let guide = guide_luma8(img, linear);
        let (w, h) = guide.dimensions();
        let step = refine_step(w.max(h), SAM_REFINE_EDGE);
        let mask = sam_selection_mask(
            decoder,
            embeddings,
            &calls,
            (w.div_ceil(step), h.div_ceil(step)),
        )?;
        Ok(refine_sam_mask(
            &mask,
            &guide,
            sam_refine_radius(w.max(h)),
            step,
        ))
    } else {
        let gray_mask = sam_selection_mask(decoder, embeddings, &calls, embeddings.original_size)?;
        let feathered_mask = image::imageops::blur(&gray_mask, 2.0);
        let (orig_width, orig_height) = embeddings.original_size;
        Ok(image::imageops::resize(
            &feathered_mask,
            orig_width,
            orig_height,
            FilterType::Triangle,
        ))
    }
}

/// The decoder's `point_coords` (1 × N × 2, model input pixels) and
/// `point_labels` (1 × N) inputs.
fn sam_prompt_arrays(
    coords: &[(f32, f32)],
    labels: &[f32],
) -> Result<(Array<f32, IxDyn>, Array<f32, IxDyn>)> {
    let coords_flat: Vec<f32> = coords.iter().flat_map(|&(x, y)| [x, y]).collect();
    Ok((
        Array::from_shape_vec((1, coords.len(), 2), coords_flat)?.into_dyn(),
        Array::from_shape_vec((1, labels.len()), labels.to_vec())?.into_dyn(),
    ))
}

/// The decoder's mask (0 or 255) of one box or click at the size of the
/// photo (see [`sam_call_mask`]).
#[cfg(test)]
fn sam_hard_mask(
    decoder: &rawtonic_onnx::Model,
    embeddings: &ImageEmbeddings,
    start_point: (f64, f64),
    end_point: (f64, f64),
    out_size: (u32, u32),
) -> Result<GrayImage> {
    let calls = sam_calls(&[SamPrompt::legacy(start_point, end_point)]);
    sam_call_mask(decoder, embeddings, &calls[0], out_size)
}

/// The decoder's mask (0 or 255) of one call at the size of the photo: the
/// call's prompt, then a second pass with interior/exterior points, the
/// first mask's box, the call's exclude points and the mask as input.
fn sam_call_mask(
    decoder: &rawtonic_onnx::Model,
    embeddings: &ImageEmbeddings,
    call: &SamCall,
    out_size: (u32, u32),
) -> Result<GrayImage> {
    let (orig_width, orig_height) = embeddings.original_size;
    let (scale_x, scale_y) = sam_scale(embeddings.original_size);
    let to_input = |x: f64, y: f64| ((x * scale_x) as f32, (y * scale_y) as f32);

    let iters = 2;

    let mut point_coords: Vec<(f32, f32)> =
        call.points.iter().map(|&(x, y)| to_input(x, y)).collect();
    let mut point_labels = call.labels.clone();

    let mut mask_input = Array::zeros((1, 1, 256, 256)).into_dyn();
    let mut has_mask_input = 0.0f32;

    let orig_im_size =
        Array::from_shape_vec((2,), vec![out_size.1 as f32, out_size.0 as f32])?.into_dyn();
    let first_scale = (SAM_FIRST_PASS_EDGE as f64 / orig_width.max(orig_height) as f64).min(1.0);
    let first_w = ((orig_width as f64 * first_scale).round() as u32).max(1);
    let first_h = ((orig_height as f64 * first_scale).round() as u32).max(1);
    // From the first pass's mask pixels to photo pixels.
    let (back_x, back_y) = (
        orig_width as f64 / first_w as f64,
        orig_height as f64 / first_h as f64,
    );

    let mut final_mask_data: Vec<u8> = Vec::new();
    let mut final_w = 0;
    let mut final_h = 0;

    for i in 0..iters {
        let (coords_array, labels_array) = sam_prompt_arrays(&point_coords, &point_labels)?;

        // Only the last pass needs the photo's size; the first pass's mask
        // only yields prompt points, so it comes at most SAM_FIRST_PASS_EDGE
        // long (at the photo's size its EDT took about 2 s at 45 MP).
        let pass_size = if i == iters - 1 {
            orig_im_size.clone()
        } else {
            Array::from_shape_vec((2,), vec![first_h as f32, first_w as f32])?.into_dyn()
        };
        // The tensors are built inside the run, which repeats on the CPU
        // if the GPU fails (rawtonic_onnx::Model::run).
        let mask_tensor = decoder.run(|session| {
            let feature =
                |a: &Array<f32, IxDyn>| Tensor::from_array(a.as_standard_layout().into_owned());
            let outputs = session.run(ort::inputs![
                "image_embed" => feature(&embeddings.embeddings)?,
                "high_res_feats_0" => feature(&embeddings.high_res_feats[0])?,
                "high_res_feats_1" => feature(&embeddings.high_res_feats[1])?,
                "point_coords" => feature(&coords_array)?,
                "point_labels" => feature(&labels_array)?,
                "mask_input" => feature(&mask_input)?,
                "has_mask_input" => Tensor::from_array(Array::from_elem((1,), has_mask_input).into_dyn())?,
                "orig_im_size" => feature(&pass_size)?
            ])?;
            let masks = outputs["masks"].try_extract_array::<f32>()?.to_owned();
            rawtonic_onnx::ensure_finite(masks.iter())?;
            Ok(masks)
        })?;

        let mask_dims = mask_tensor.shape();
        let h = mask_dims[2];
        let w = mask_dims[3];
        let area = h * w;

        let mask_slice = mask_tensor.as_slice().unwrap();
        let first_mask_slice = &mask_slice[0..area];

        if i == iters - 1 {
            final_mask_data = first_mask_slice
                .iter()
                .map(|&val| if val > 0.0 { 255 } else { 0 })
                .collect();
            final_w = w;
            final_h = h;
            break;
        }

        let mut binary_mask = vec![false; area];
        let mut mask_area = 0.0;
        let mut min_x = w;
        let mut min_y = h;
        let mut max_x = 0;
        let mut max_y = 0;

        for (idx, &val) in first_mask_slice.iter().enumerate() {
            if val > 0.0 {
                binary_mask[idx] = true;
                let x = idx % w;
                let y = idx / w;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                mask_area += 1.0;
            }
        }

        if mask_area == 0.0 || min_x > max_x {
            final_w = out_size.0 as usize;
            final_h = out_size.1 as usize;
            final_mask_data = vec![0; final_w * final_h];
            break;
        }

        let dt_in = edt_2d(&binary_mask, w, h);
        let mut max_in = 0.0;
        let mut pos_idx = 0;
        for (idx, &v) in dt_in.iter().enumerate() {
            if v > max_in {
                max_in = v;
                pos_idx = idx;
            }
        }
        let pos_y = pos_idx / w;
        let pos_x = pos_idx % w;

        let mut rev_mask = vec![false; area];
        for (idx, is_true) in binary_mask.iter().enumerate() {
            rev_mask[idx] = !is_true;
        }
        let mut dt_out = edt_2d(&rev_mask, w, h);

        for y in 0..h {
            for x in 0..w {
                if x < min_x || x > max_x || y < min_y || y > max_y {
                    dt_out[y * w + x] = 0.0;
                }
            }
        }

        let mut max_out = 0.0;
        let mut neg_idx = 0;
        for (idx, &v) in dt_out.iter().enumerate() {
            if v > max_out {
                max_out = v;
                neg_idx = idx;
            }
        }
        let neg_y = neg_idx / w;
        let neg_x = neg_idx % w;

        point_coords.clear();
        point_labels.clear();

        let photo = |x: usize, y: usize| to_input(x as f64 * back_x, y as f64 * back_y);
        point_coords.push(photo(pos_x, pos_y));
        point_labels.push(1.0);
        point_coords.push(photo(neg_x, neg_y));
        point_labels.push(0.0);
        point_coords.push(photo(min_x, min_y));
        point_labels.push(2.0);
        point_coords.push(photo(max_x, max_y));
        point_labels.push(3.0);
        for &(x, y) in &call.excluded {
            point_coords.push(to_input(x, y));
            point_labels.push(0.0);
        }

        let mut gaus_dt = vec![0.0f32; area];
        let variance = (mask_area / 4.0_f32).max(1.0_f32);
        for (idx, &is_true) in binary_mask.iter().enumerate() {
            if is_true {
                let diff = dt_in[idx] - max_in;
                gaus_dt[idx] = (-(diff * diff) / variance).exp();
            }
        }

        let mask_f32_vec: Vec<f32> = first_mask_slice
            .iter()
            .map(|&v| if v > 0.0 { 15.0 } else { -15.0 })
            .collect();

        let img_mask_f32 =
            ImageBuffer::<Luma<f32>, Vec<f32>>::from_raw(w as u32, h as u32, mask_f32_vec).unwrap();
        let img_gaus_f32 =
            ImageBuffer::<Luma<f32>, Vec<f32>>::from_raw(w as u32, h as u32, gaus_dt).unwrap();

        // SAM 2's low-res mask frame is the stretched square input, so the
        // photo-sized mask is stretched to 256 x 256 as well.
        let resized_mask = imageops::resize(&img_mask_f32, 256, 256, FilterType::Triangle);
        let resized_gaus = imageops::resize(&img_gaus_f32, 256, 256, FilterType::Triangle);

        let rm_raw = resized_mask.as_raw();
        let rg_raw = resized_gaus.as_raw();
        let mut mask_input_flat = vec![0.0f32; 256 * 256];

        for i in 0..(256 * 256) {
            let m_val = rm_raw[i];
            let mut g_val = rg_raw[i];
            if g_val <= 0.0 {
                g_val = 1.0;
            }
            mask_input_flat[i] = m_val * g_val;
        }

        mask_input = Array::from_shape_vec((1, 1, 256, 256), mask_input_flat)
            .unwrap()
            .into_dyn();
        has_mask_input = 1.0;
    }

    GrayImage::from_raw(final_w as u32, final_h as u32, final_mask_data)
        .ok_or_else(|| anyhow::anyhow!("Failed to create mask image from raw data"))
}

fn depth_anything_values(
    image: &DynamicImage,
    depth_session: &rawtonic_onnx::Model,
    linear: bool,
    max_code: f32,
) -> Result<(u32, u32, Vec<f32>)> {
    let resized_image = image.resize(DEPTH_INPUT_SIZE, DEPTH_INPUT_SIZE, FilterType::Triangle);
    let (resized_w, resized_h) = resized_image.dimensions();
    let resized_rgb = display_rgb8(resized_image, linear);
    let raw_pixels = resized_rgb.as_raw();

    let paste_x = ((DEPTH_INPUT_SIZE - resized_w) / 2) as usize;
    let paste_y = ((DEPTH_INPUT_SIZE - resized_h) / 2) as usize;

    let mut input_tensor: Array<f32, _> =
        Array::zeros((1, 3, DEPTH_INPUT_SIZE as usize, DEPTH_INPUT_SIZE as usize));

    let mean = [0.485, 0.456, 0.406];
    let std = [0.229, 0.224, 0.225];

    let rw = resized_w as usize;
    let rh = resized_h as usize;

    for y in 0..rh {
        for x in 0..rw {
            let idx = (y * rw + x) * 3;
            let dest_y = y + paste_y;
            let dest_x = x + paste_x;

            input_tensor[[0, 0, dest_y, dest_x]] =
                (raw_pixels[idx] as f32 / 255.0 - mean[0]) / std[0];
            input_tensor[[0, 1, dest_y, dest_x]] =
                (raw_pixels[idx + 1] as f32 / 255.0 - mean[1]) / std[1];
            input_tensor[[0, 2, dest_y, dest_x]] =
                (raw_pixels[idx + 2] as f32 / 255.0 - mean[2]) / std[2];
        }
    }

    let output_tensor = run_single(depth_session, &input_tensor.into_dyn(), None)?;
    let out_slice = output_tensor.as_slice().unwrap();

    let usize_size = DEPTH_INPUT_SIZE as usize;

    let mut min_val = f32::MAX;
    let mut max_val = f32::MIN;
    for y in 0..rh {
        let src_y = y + paste_y;
        for x in 0..rw {
            let src_x = x + paste_x;
            let val = out_slice[src_y * usize_size + src_x];
            min_val = min_val.min(val);
            max_val = max_val.max(val);
        }
    }

    let range = max_val - min_val;
    let scale = if range > 1e-6 { max_code / range } else { 0.0 };

    let mut cropped_depth_data = Vec::with_capacity(rw * rh);

    for y in 0..rh {
        let src_y = y + paste_y;
        for x in 0..rw {
            let src_x = x + paste_x;
            let val = out_slice[src_y * usize_size + src_x];
            let pixel = if range > 1e-6 {
                ((val - min_val) * scale).clamp(0.0, max_code)
            } else {
                0.0
            };
            cropped_depth_data.push(pixel);
        }
    }

    Ok((resized_w, resized_h, cropped_depth_data))
}

pub fn run_depth_anything_model(
    image: &DynamicImage,
    model: &rawtonic_onnx::Model,
    linear: bool,
) -> Result<GrayImage> {
    let (w, h, values) = depth_anything_values(image, model, linear, 255.)?;
    GrayImage::from_raw(w, h, values.iter().map(|v| *v as u8).collect())
        .ok_or_else(|| anyhow::anyhow!("Invalid depth dimensions"))
}

/// Legacy analysis precision gate; new Relight uses camera geometry.
#[cfg(test)]
pub fn run_depth_anything_model16(
    image: &DynamicImage,
    model: &rawtonic_onnx::Model,
    linear: bool,
) -> Result<image::ImageBuffer<image::Luma<u16>, Vec<u16>>> {
    let (w, h, values) = depth_anything_values(image, model, linear, 65535.)?;
    image::ImageBuffer::from_raw(w, h, values.iter().map(|v| v.round() as u16).collect())
        .ok_or_else(|| anyhow::anyhow!("Invalid depth dimensions"))
}

/// ONNX Runtime from `ORT_DYLIB_PATH` (bundled by the `RAWTONIC_BUNDLE_ONNX=1`
/// build), loaded once: an error starting with
/// `rawtonic_onnx::RUNTIME_UNAVAILABLE` when it is missing or cannot be
/// loaded (the frontend shows its own text for it), never `ort`'s panic.
pub(crate) fn ensure_local_runtime() -> anyhow::Result<()> {
    rawtonic_onnx::ensure_runtime().map_err(anyhow::Error::new)
}

#[cfg(test)]
mod tool_tests {
    #[test]
    fn background_mask_model_checks_report_why_a_model_is_unavailable() {
        use super::{MaskModelSkip, mask_model_skip};

        let runtime = mask_model_skip(false, || panic!("no verification without a runtime"))
            .unwrap()
            .unwrap();
        assert_eq!(runtime, MaskModelSkip::RuntimeUnavailable);
        assert_eq!(runtime.reason(), "ONNX Runtime is unavailable");

        let missing = mask_model_skip(true, || Ok(false)).unwrap().unwrap();
        assert_eq!(missing, MaskModelSkip::ModelFilesUnavailable);
        assert_eq!(
            missing.reason(),
            "model files are missing or failed verification"
        );

        assert_eq!(mask_model_skip(true, || Ok(true)).unwrap(), None);
        assert!(mask_model_skip(true, || Err(anyhow::anyhow!("I/O error"))).is_err());
    }

    /// Runs MI-GAN on a gradient with a square hole: the hole is filled close
    /// to its surroundings and everything else is kept. Needs the model in
    /// `RAWTONIC_INPAINT_MODEL` and ONNX Runtime in `ORT_DYLIB_PATH`.
    #[test]
    #[ignore]
    fn inpainting_fills_only_the_hole() {
        let Some(model) = std::env::var_os("RAWTONIC_INPAINT_MODEL") else {
            return;
        };
        let session = rawtonic_onnx::Model::load(
            std::path::Path::new(&model),
            rawtonic_onnx::ModelKind::Inpaint,
        )
        .unwrap();
        let image = image::RgbImage::from_fn(640, 480, |x, y| {
            image::Rgb([(x / 3) as u8, (y / 2) as u8, 128])
        });
        let mask = image::GrayImage::from_fn(640, 480, |x, y| {
            image::Luma([if (300..340).contains(&x) && (200..240).contains(&y) {
                255
            } else {
                0
            }])
        });
        let out = super::run_inpainting(
            &image::DynamicImage::ImageRgb8(image.clone()),
            &mask,
            &session,
        )
        .unwrap();
        // ONNX Runtime aborts during process exit, as in the app.
        crate::register_exit_handler();
        let mut worst = 0i32;
        for (x, y, p) in out.enumerate_pixels() {
            let q = image.get_pixel(x, y);
            if mask.get_pixel(x, y)[0] == 0 {
                assert_eq!(&p.0[..3], &q.0[..], "kept at ({x}, {y})");
            } else {
                for c in 0..3 {
                    worst = worst.max((p[c] as i32 - q[c] as i32).abs());
                }
            }
        }
        assert!(worst < 40, "hole differs from the gradient by {worst}");
    }

    /// The sky model on a RAW-like photo: the sky half of a landscape export
    /// comes out white and the ground black. Needs the model in
    /// `RAWTONIC_SKY_MODEL`, a photo in `RAWTONIC_SKY_PHOTO` (sky in the
    /// upper third, none in the lower third) and ONNX Runtime in
    /// `ORT_DYLIB_PATH`.
    #[test]
    #[ignore]
    fn sky_mask_marks_the_sky() {
        let (Some(model), Some(photo)) = (
            std::env::var_os("RAWTONIC_SKY_MODEL"),
            std::env::var_os("RAWTONIC_SKY_PHOTO"),
        ) else {
            return;
        };
        let session = super::SkyModel::onnx(std::path::Path::new(&model)).unwrap();
        let image = image::open(photo).unwrap();
        let mask =
            super::run_sky_seg_model(&image, &session, false, None, rawtonic_segment::SKY_VERSION)
                .unwrap();
        crate::register_exit_handler();
        if let Some(out) = std::env::var_os("RAWTONIC_SKY_OUT") {
            mask.save(out).unwrap();
        }
        assert_eq!(
            mask.dimensions(),
            image::GenericImageView::dimensions(&image)
        );
        let (w, h) = mask.dimensions();
        let mean = |y0: u32, y1: u32| {
            let mut sum = 0u64;
            for y in y0..y1 {
                for x in 0..w {
                    sum += mask.get_pixel(x, y)[0] as u64;
                }
            }
            sum as f64 / ((y1 - y0) as f64 * w as f64)
        };
        assert!(mean(0, h / 3) > 200.0, "sky {}", mean(0, h / 3));
        assert!(mean(2 * h / 3, h) < 30.0, "ground {}", mean(2 * h / 3, h));
    }

    /// Tool: Sky masks of photos as the app computes them (8-bit photos as
    /// they are, RAWs as their sRGB-encoded linear decode), written as
    /// `<stem>.png` at the photo's size, for comparing edge settings with
    /// reference masks. `SKY_FILES` (`;`-separated), `SKY_OUT`, `AI_MODELS`,
    /// `ORT_DYLIB_PATH`; `SKY_EDGE` overrides the edge settings, e.g.
    /// `color=1,div=100,eps=0.0001,lo=0.25,hi=0.75`.
    #[test]
    #[ignore = "tool: sky masks for evaluation"]
    fn print_sky_masks() {
        let var = |k: &str| std::env::var(k).unwrap();
        let models = std::path::PathBuf::from(var("AI_MODELS"));
        let out = std::path::PathBuf::from(var("SKY_OUT"));
        std::fs::create_dir_all(&out).unwrap();
        // SKY_COREML: a Core ML package instead of the ONNX model (macOS).
        let sky = match std::env::var_os("SKY_COREML") {
            #[cfg(target_os = "macos")]
            Some(package) => super::SkyModel::core_ml(
                rawtonic_denoise::coreml::CoreMlModel::load(
                    std::path::Path::new(&package),
                    super::CORE_ML_UNITS,
                )
                .unwrap(),
            ),
            _ => super::SkyModel::onnx(&models.join(super::SKYSEG_FILENAME)).unwrap(),
        };
        let mut edge = rawtonic_segment::SkyEdge::DEFAULT;
        for setting in std::env::var("SKY_EDGE").unwrap_or_default().split(',') {
            let Some((key, value)) = setting.split_once('=') else {
                continue;
            };
            match key {
                "div" => edge.radius_div = value.parse().unwrap(),
                "eps" => edge.eps = value.parse().unwrap(),
                "lo" => edge.lo = value.parse().unwrap(),
                "hi" => edge.hi = value.parse().unwrap(),
                "split" if value == "0" => edge.split = None,
                "split" | "sdiv" | "k" | "t0" | "t1" | "ssky" | "sground" | "gain" => {
                    let split = edge
                        .split
                        .get_or_insert(rawtonic_segment::SkyEdge::DEFAULT.split.unwrap());
                    match key {
                        "gain" => split.gain = value.parse().unwrap(),
                        "sdiv" => split.div = value.parse().unwrap(),
                        "k" => split.chroma = value.parse().unwrap(),
                        "t0" => split.t0 = value.parse().unwrap(),
                        "t1" => split.t1 = value.parse().unwrap(),
                        "ssky" => split.sure_sky = value.parse().unwrap(),
                        "sground" => split.sure_ground = value.parse().unwrap(),
                        _ => {}
                    }
                }
                _ => panic!("unknown edge setting {key}"),
            }
        }
        println!("{edge:?}");
        let settings = crate::app_settings::AppSettings::default();
        for path in var("SKY_FILES").split(';') {
            let bytes = std::fs::read(path).unwrap();
            let image = crate::image_loader::load_base_image_from_bytes(
                &bytes, path, false, &settings, None,
            )
            .unwrap();
            let extension = std::path::Path::new(path)
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let linear = !["jpg", "jpeg", "png", "tif", "tiff"].contains(&extension.as_str());
            let start = std::time::Instant::now();
            let (w, h) = image::GenericImageView::dimensions(&image);
            let coarse = rawtonic_segment::sky_probability(&image, &sky, linear, None).unwrap();
            let network = start.elapsed().as_millis();
            let refine = std::time::Instant::now();
            let refined = rawtonic_segment::refine_sky_mask_with(&image, linear, &coarse, &edge);
            let refine = refine.elapsed().as_millis();
            let mask = rawtonic_segment::resize_gray_triangle(&refined, w, h);
            let elapsed = format!(
                "input+network {network} ms, edges {refine} ms, total {}",
                start.elapsed().as_millis()
            );
            let stem = std::path::Path::new(path)
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .to_string();
            mask.save(out.join(format!("{stem}.png"))).unwrap();
            println!("{path}\t{:?} linear {linear}\t{elapsed} ms", image.color());
        }
        crate::register_exit_handler();
    }

    #[test]
    fn models_come_from_the_pack() {
        assert_eq!(
            super::model_url(super::ENCODER_FILENAME),
            format!("{}/sam2.1_tiny_encoder.onnx", super::MODEL_PACK_URL)
        );
        assert_eq!(
            super::model_url(super::SKYSEG_FILENAME),
            format!("{}/skyseg_upernet_convnext_t.onnx", super::MODEL_PACK_URL)
        );
    }

    #[test]
    fn a_download_with_the_wrong_hash_leaves_the_existing_model() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("model.onnx");
        std::fs::write(&model, b"old model").unwrap();
        let good = rawtonic_fs::sha256_hex(b"new model");
        assert!(super::persist_verified_asset(&model, b"corrupt", &good).is_err());
        assert_eq!(std::fs::read(&model).unwrap(), b"old model");
        super::persist_verified_asset(&model, b"new model", &good).unwrap();
        assert_eq!(std::fs::read(&model).unwrap(), b"new model");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// A model file is hashed once; later checks (also after a relaunch)
    /// trust it while it looks the same, and a changed file is hashed again.
    #[test]
    fn a_verified_model_file_is_hashed_again_only_after_it_changed() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("model.onnx");
        std::fs::write(&model, b"model bytes").unwrap();
        let good = rawtonic_fs::sha256_hex(b"model bytes");
        assert!(super::verify_sha256(&model, &good).unwrap());
        let list = dir.path().join(super::verified_files::FILE_NAME);
        let text = std::fs::read_to_string(&list).unwrap();
        assert!(text.starts_with(&good) && text.trim_end().ends_with("\tmodel.onnx"));

        // A relaunch reads the list: the recorded result stands without
        // hashing (shown by a list entry whose hash only the list knows).
        let other = rawtonic_fs::sha256_hex(b"something else");
        std::fs::write(&list, text.replacen(&good, &other, 1)).unwrap();
        super::verified_files::reset_memory();
        assert!(super::verify_sha256(&model, &other).unwrap());

        // Writing to the file changes it: it is hashed again.
        super::verified_files::reset_memory();
        std::fs::write(&list, &text).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&model, b"model bytez").unwrap();
        assert!(!super::verify_sha256(&model, &good).unwrap());
        assert!(
            !std::fs::read_to_string(&list)
                .unwrap()
                .contains("model.onnx"),
            "a file that no longer matches leaves the list"
        );
        assert!(!super::verify_sha256(&dir.path().join("missing.onnx"), &good).unwrap());
    }

    /// Linking a checked file into its Core ML package changes the file's
    /// status-change time; the check stays recorded, so the next launch does
    /// not hash the file again (it did, once: 0.27 s for Subject's weights).
    #[cfg(target_os = "macos")]
    #[test]
    fn linking_a_checked_file_into_its_package_keeps_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("x_coreml_weight.bin");
        std::fs::write(&model, b"weights").unwrap();
        let good = rawtonic_fs::sha256_hex(b"weights");
        assert!(super::verify_sha256(&model, &good).unwrap());
        let target = dir.path().join("x.mlpackage/Data/weights/weight.bin");
        assert!(super::link_into_package(&model, &target, &good).unwrap());
        super::verified_files::refresh(&model, &good);
        assert!(!super::link_into_package(&model, &target, &good).unwrap());

        // A relaunch trusts the list (an entry whose hash only the list knows).
        let list = dir.path().join(super::verified_files::FILE_NAME);
        let other = rawtonic_fs::sha256_hex(b"something else");
        let text = std::fs::read_to_string(&list).unwrap();
        std::fs::write(&list, text.replacen(&good, &other, 1)).unwrap();
        super::verified_files::reset_memory();
        assert!(super::verify_sha256(&model, &other).unwrap());
    }

    /// A package file of the right size but other content (a stale or
    /// damaged copy) is replaced by the checked file, and the compiled
    /// model goes with it. AI Denoise's packages compared sizes only.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_package_file_of_the_same_size_but_other_content_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("x_coreml_weight.bin");
        std::fs::write(&model, b"weights").unwrap();
        let good = rawtonic_fs::sha256_hex(b"weights");
        let target = dir.path().join("x.mlpackage/Data/weights/weight.bin");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, b"stale!!").unwrap();
        let compiled = dir.path().join("x.mlmodelc");
        std::fs::create_dir_all(&compiled).unwrap();
        assert!(super::link_into_package(&model, &target, &good).unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), b"weights");
        assert!(!compiled.exists(), "the compiled model is built again");
    }

    /// A package file that is a copy of the checked file (a copied models
    /// folder) becomes a link to it once, keeping the compiled model; later
    /// loads then find the same file and hash nothing.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_copied_package_file_becomes_a_link_and_keeps_the_compiled_model() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("x_coreml_weight.bin");
        std::fs::write(&model, b"weights").unwrap();
        let good = rawtonic_fs::sha256_hex(b"weights");
        let target = dir.path().join("x.mlpackage/Data/weights/weight.bin");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, b"weights").unwrap();
        let compiled = dir.path().join("x.mlmodelc");
        std::fs::create_dir_all(&compiled).unwrap();
        assert!(super::link_into_package(&model, &target, &good).unwrap());
        let inode = |p: &std::path::Path| std::fs::metadata(p).unwrap().ino();
        assert_eq!(inode(&model), inode(&target), "a link now");
        assert!(compiled.exists(), "same content: not compiled again");
        assert_eq!(std::fs::read(&target).unwrap(), b"weights");
        assert!(!super::link_into_package(&model, &target, &good).unwrap());
    }

    #[test]
    fn linear_raw_decodes_reach_the_networks_srgb_encoded() {
        let linear = image::Rgb32FImage::from_pixel(2, 1, image::Rgb([0.18, 0.0, 1.0]));
        let display = super::display_rgb8(image::DynamicImage::ImageRgb32F(linear.clone()), true);
        // Linear 18 % grey is 118 in sRGB (46 if passed through unencoded).
        assert_eq!(display.get_pixel(0, 0).0, [118, 0, 255]);
        let plain = super::display_rgb8(image::DynamicImage::ImageRgb32F(linear), false);
        assert_eq!(plain.get_pixel(0, 0).0, [46, 0, 255]);
    }

    #[test]
    fn the_mask_edge_guide_of_a_linear_decode_is_srgb_encoded() {
        let linear = image::Rgb32FImage::from_pixel(2, 1, image::Rgb([0.18, 0.18, 0.18]));
        let image = image::DynamicImage::ImageRgb32F(linear);
        // Linear 18 % grey is 118 in sRGB; the plain 8-bit conversion gives 46.
        assert_eq!(super::guide_luma8(&image, true).get_pixel(0, 0)[0], 118);
        assert_eq!(super::guide_luma8(&image, false).get_pixel(0, 0)[0], 46);
    }

    /// The parallel Triangle resize gives the image crate's values exactly:
    /// float RGB photos down and up (with values beyond 1, which both clamp)
    /// and masks up and down.
    #[test]
    fn the_parallel_resize_equals_the_image_crate() {
        let rgb = image::Rgb32FImage::from_fn(613, 409, |x, y| {
            let v = ((x * 31 + y * 17 + (x * y) % 13) % 97) as f32 / 80.0;
            image::Rgb([v, 1.0 - v * 0.5, (x as f32 / 613.0).powf(2.2)])
        });
        let photo = image::DynamicImage::ImageRgb32F(rgb);
        let photo8 = image::DynamicImage::ImageRgb8(photo.to_rgb8());
        for (w, h) in [(256, 256), (100, 333), (613, 200), (1024, 1024), (900, 700)] {
            assert_eq!(
                rawtonic_segment::resize_exact_triangle(&photo, w, h),
                photo.resize_exact(w, h, image::imageops::FilterType::Triangle),
                "{w}x{h}"
            );
            assert_eq!(
                rawtonic_segment::resize_exact_triangle(&photo8, w, h),
                photo8.resize_exact(w, h, image::imageops::FilterType::Triangle),
                "8-bit {w}x{h}"
            );
        }
        for (w, h) in [(512, 512), (2048, 2048), (613, 409), (100, 50)] {
            for p in [&photo, &photo8] {
                assert_eq!(
                    rawtonic_segment::resize_fit_triangle(p, w, h),
                    p.resize(w, h, image::imageops::FilterType::Triangle),
                    "fit {w}x{h}"
                );
            }
        }
        // A float plane (the guided filter's coefficients), values beyond
        // 0..1 clamped as the crate clamps float pixels.
        let plane = image::ImageBuffer::<image::Luma<f32>, Vec<f32>>::from_fn(97, 61, |x, y| {
            image::Luma([((x * 7 + y * 13) % 29) as f32 / 20.0 - 0.3])
        });
        for (w, h) in [(400, 250), (50, 30)] {
            assert_eq!(
                rawtonic_segment::resize_triangle::<1, f32>(
                    plane.as_raw(),
                    (97, 61),
                    (w, h),
                    (0.0, 1.0),
                    |v| v
                ),
                image::imageops::resize(&plane, w, h, image::imageops::FilterType::Triangle)
                    .into_raw(),
                "plane {w}x{h}"
            );
        }
        let mask = image::GrayImage::from_fn(128, 96, |x, y| {
            image::Luma([((x * 37 + y * 11 + (x ^ y)) % 256) as u8])
        });
        for (w, h) in [(1000, 751), (4096, 2731), (64, 64), (128, 300)] {
            assert_eq!(
                rawtonic_segment::resize_gray_triangle(&mask, w, h),
                image::imageops::resize(&mask, w, h, image::imageops::FilterType::Triangle),
                "{w}x{h}"
            );
        }
    }

    #[test]
    fn the_banded_blur_equals_the_plain_blur() {
        let image = image::GrayImage::from_fn(97, 301, |x, y| {
            image::Luma([((x * 31 + y * 17 + (x * y) % 13) % 256) as u8])
        });
        for sigma in [0.3, 1.0, 2.6, 7.8, 23.4] {
            let plain = image::imageops::blur(&image, sigma);
            for band in [16, 50, 128] {
                assert_eq!(
                    super::parallel_blur(&image, sigma, band),
                    plain,
                    "sigma {sigma} band {band}"
                );
            }
        }
    }

    /// The refinement on a coarser grid gives the full-size result within a
    /// few levels: a disc on a photo with the same disc, a mask at full
    /// size and one three times coarser.
    #[test]
    fn the_coarse_refinement_matches_the_full_size_one() {
        let (w, h) = (900u32, 600u32);
        let inside = |x: f32, y: f32| (x - 450.0).powi(2) + (y - 300.0).powi(2) < 200.0f32.powi(2);
        let guide = image::GrayImage::from_fn(w, h, |x, y| {
            image::Luma([if inside(x as f32, y as f32) { 200 } else { 40 }])
        });
        let full = image::GrayImage::from_fn(w, h, |x, y| {
            image::Luma([if inside(x as f32, y as f32) { 255 } else { 0 }])
        });
        let step = super::refine_step(w, 300);
        assert_eq!(step, 3);
        let coarse = image::GrayImage::from_fn(w / 3, h / 3, |x, y| {
            image::Luma([if inside(x as f32 * 3.0 + 1.0, y as f32 * 3.0 + 1.0) {
                255
            } else {
                0
            }])
        });
        let radius = super::sam_refine_radius(w);
        let a = super::refine_sam_mask(&full, &guide, radius, 1);
        let b = super::refine_sam_mask(&coarse, &guide, radius, step);
        assert_eq!(b.dimensions(), (w, h));
        // Same edge position (threshold 128) almost everywhere; the soft
        // transition differs by a few levels on average.
        let (mut flipped, mut total) = (0usize, 0i64);
        for (p, q) in a.pixels().zip(b.pixels()) {
            flipped += ((p[0] > 127) != (q[0] > 127)) as usize;
            total += (p[0] as i64 - q[0] as i64).abs();
        }
        let mean = total as f64 / (w * h) as f64;
        assert!(
            flipped * 1000 < (w * h) as usize,
            "{flipped} pixels flipped"
        );
        assert!(mean < 1.0, "mean difference {mean:.2}");
    }

    #[test]
    fn the_refinement_radius_follows_the_photo_size() {
        let r = |e| super::sam_refine_radius(e);
        assert!(r(400) < r(1600) && r(1600) < r(6000));
    }

    /// A failed run on the Core ML encoder is repeated once on the ONNX
    /// encoder the fallback gives; a failure on ONNX Runtime, or a run that
    /// worked, is returned as it is (models: `true` = on Core ML).
    #[test]
    fn a_failed_core_ml_encoding_repeats_on_onnx_runtime() {
        let run = |fails_on: bool| {
            move |on_core_ml: bool| async move {
                if on_core_ml == fails_on {
                    Err("failed".to_string())
                } else {
                    Ok(on_core_ml)
                }
            }
        };
        let on_core_ml = |m: &bool| *m;
        let fallbacks = std::cell::Cell::new(0);
        let fallback = |_: bool| {
            fallbacks.set(fallbacks.get() + 1);
            async { Ok(false) }
        };
        let retried = tauri::async_runtime::block_on(super::retry_on_onnx(
            true,
            on_core_ml,
            run(true),
            fallback,
        ));
        assert_eq!((retried, fallbacks.get()), (Ok(false), 1));
        let unused = |_: bool| async { panic!("no fallback") };
        assert_eq!(
            tauri::async_runtime::block_on(super::retry_on_onnx(
                true,
                on_core_ml,
                run(false),
                unused
            )),
            Ok(true)
        );
        let unused = |_: bool| async { panic!("no fallback") };
        assert_eq!(
            tauri::async_runtime::block_on(super::retry_on_onnx(
                false,
                on_core_ml,
                run(false),
                unused
            )),
            Err("failed".to_string())
        );
    }

    /// A failed Core ML encoder leaves the loaded models before its ONNX
    /// replacement loads, so a later request never finds it there; other
    /// models (a reload meanwhile) stay.
    #[test]
    fn a_failed_encoder_leaves_the_loaded_models() {
        let failed = std::sync::Arc::new(1);
        let mut slot = Some(failed.clone());
        super::take_if_same(&mut slot, &failed);
        assert!(slot.is_none());
        let other = std::sync::Arc::new(1);
        let mut slot = Some(other.clone());
        super::take_if_same(&mut slot, &failed);
        assert!(slot.is_some_and(|m| std::sync::Arc::ptr_eq(&m, &other)));
    }

    /// The Core ML encoder's object masks against the ONNX encoder's on
    /// ONNX Runtime's CPU, through the app's decoder and edge refinement:
    /// per photo of `AI_FILES` (`;`-separated RAW or image files, decoded as
    /// the app does) four clicks and two boxes; prints each mask's IoU (at
    /// 50 %) and the share of differing pixels, both encoders' times, and
    /// fails below IoU 0.99. Models from `$AI_MODELS` (the Core ML package
    /// assembled, `scripts/models/install_models.sh`), runtime from
    /// `ORT_DYLIB_PATH`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs AI_MODELS, ORT_DYLIB_PATH and AI_FILES"]
    fn print_sam_core_ml_against_onnx() {
        let var = |k: &str| std::env::var(k).unwrap();
        let models = std::path::PathBuf::from(var("AI_MODELS"));
        let onnx = super::SamEncoder::Onnx(
            rawtonic_onnx::Model::load_file(&models.join(super::ENCODER_FILENAME)).unwrap(),
        );
        let core_ml = super::SamEncoder::CoreMl(
            rawtonic_denoise::coreml::CoreMlModel::load(
                &models.join(super::SAM_ENCODER_CORE_ML_PACKAGE),
                super::CORE_ML_UNITS,
            )
            .unwrap(),
        );
        let decoder =
            rawtonic_onnx::Model::load_file(&models.join(super::DECODER_FILENAME)).unwrap();
        let settings = crate::app_settings::AppSettings::default();
        let mut lowest = 1.0f64;
        for path in var("AI_FILES").split(';').filter(|p| !p.is_empty()) {
            let bytes = std::fs::read(path).unwrap();
            let image = crate::image_loader::load_base_image_from_bytes(
                &bytes, path, false, &settings, None,
            )
            .unwrap();
            let linear = image.as_rgb32f().is_some();
            let (w, h) = (image.width() as f64, image.height() as f64);
            let timed = |encoder: &super::SamEncoder| {
                super::generate_image_embeddings(&image, encoder, linear, None).unwrap();
                let start = std::time::Instant::now();
                let embeddings =
                    super::generate_image_embeddings(&image, encoder, linear, None).unwrap();
                (embeddings, start.elapsed().as_secs_f64() * 1e3)
            };
            let (reference, onnx_ms) = timed(&onnx);
            let (fast, core_ml_ms) = timed(&core_ml);
            let at = |fx: f64, fy: f64| (fx * w, fy * h);
            let point = |fx, fy| super::SamPrompt::Point {
                at: at(fx, fy),
                exclude: false,
            };
            let rect = |x0, y0, x1, y1| super::SamPrompt::Box {
                min: at(x0, y0),
                max: at(x1, y1),
                exclude: false,
            };
            let prompts = [
                ("click centre", point(0.5, 0.5)),
                ("click left", point(0.33, 0.6)),
                ("click right", point(0.67, 0.45)),
                ("click top", point(0.5, 0.3)),
                ("box centre", rect(0.3, 0.3, 0.7, 0.7)),
                ("box wide", rect(0.1, 0.2, 0.9, 0.8)),
            ];
            let mut row = Vec::new();
            for (name, prompt) in prompts {
                let mask = |e: &super::ImageEmbeddings| {
                    super::run_sam_decoder_prompts(&decoder, e, &[prompt], Some(&image), linear)
                        .unwrap()
                };
                let (a, b) = (mask(&reference), mask(&fast));
                let (mut both, mut either, mut differ) = (0u64, 0u64, 0u64);
                for (&x, &y) in a.as_raw().iter().zip(b.as_raw()) {
                    let (x, y) = (x >= 128, y >= 128);
                    both += (x && y) as u64;
                    either += (x || y) as u64;
                    differ += (x != y) as u64;
                }
                let iou = if either == 0 {
                    1.0
                } else {
                    both as f64 / either as f64
                };
                lowest = lowest.min(iou);
                row.push(format!(
                    "{name} IoU {iou:.5} differ {:.4} %",
                    100.0 * differ as f64 / a.as_raw().len() as f64
                ));
            }
            println!(
                "SAMCMP\t{path}\tONNX {onnx_ms:.0} ms ({})\tCore ML {core_ml_ms:.0} ms\t{}",
                onnx.backend_name(),
                row.join("\t")
            );
        }
        println!("lowest IoU {lowest:.5}");
        assert!(lowest >= 0.99, "lowest IoU {lowest}");
    }

    /// Terminating the run options stops SAM's encoder at once (a cancelled
    /// encoding ahead), and the model stays usable; models from `$AI_MODELS`,
    /// runtime from `ORT_DYLIB_PATH`.
    #[test]
    #[ignore = "needs AI_MODELS and ORT_DYLIB_PATH"]
    fn a_terminated_encoding_stops_and_the_encoder_stays_usable() {
        let models = std::path::PathBuf::from(std::env::var("AI_MODELS").unwrap());
        let encoder = super::SamEncoder::Onnx(
            rawtonic_onnx::Model::load_file(&models.join(super::ENCODER_FILENAME)).unwrap(),
        );
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::new(1600, 1200));
        super::generate_image_embeddings(&image, &encoder, false, None).unwrap();
        let full = std::time::Instant::now();
        super::generate_image_embeddings(&image, &encoder, false, None).unwrap();
        let full = full.elapsed();
        let options = std::sync::Arc::new(ort::session::RunOptions::new().unwrap());
        let stopper = {
            let options = options.clone();
            std::thread::spawn(move || {
                std::thread::sleep(full / 10);
                options.terminate().unwrap();
            })
        };
        let stopped = std::time::Instant::now();
        assert!(super::generate_image_embeddings(&image, &encoder, false, Some(&options)).is_err());
        let stopped = stopped.elapsed();
        stopper.join().unwrap();
        println!(
            "full encoding {full:?}, terminated after {stopped:?} on {}",
            encoder.backend_name()
        );
        assert!(
            stopped < full,
            "terminated after {stopped:?}, full {full:?}"
        );
        super::generate_image_embeddings(&image, &encoder, false, None).unwrap();
    }

    /// An Object selection built prompt by prompt on one photo, timed per
    /// prompt with the encoder's embedding computed once (as the app keeps
    /// it): "decoder" is the decoder calls alone, "mask" adds the edge
    /// refinement the app runs. `AI_PROMPTS`: `;`-separated steps, each
    /// `p:x,y` (click) or `b:x0,y0,x1,y1` (box) in fractions of the photo,
    /// `-` in front excludes; `AI_OUT` gets an overlay per step as a new file
    /// (an existing one stops the test). Models from
    /// `$AI_MODELS`, runtime from `ORT_DYLIB_PATH`, photo `$AI_FILE`.
    #[test]
    #[ignore = "needs AI_MODELS, ORT_DYLIB_PATH, AI_FILE, AI_PROMPTS and AI_OUT"]
    fn print_object_prompt_sequence() {
        let var = |k: &str| std::env::var(k).unwrap();
        let models = std::path::PathBuf::from(var("AI_MODELS"));
        let out = std::path::PathBuf::from(var("AI_OUT"));
        let session = |name: &str| rawtonic_onnx::Model::load_file(&models.join(name)).unwrap();
        let encoder = super::SamEncoder::Onnx(session(super::ENCODER_FILENAME));
        let decoder = session(super::DECODER_FILENAME);
        let path = var("AI_FILE");
        let bytes = std::fs::read(&path).unwrap();
        let settings = crate::app_settings::AppSettings::default();
        let image =
            crate::image_loader::load_base_image_from_bytes(&bytes, &path, false, &settings, None)
                .unwrap();
        let linear = std::env::var("AI_LINEAR").is_ok();
        let (w, h) = (image.width(), image.height());
        let started = std::time::Instant::now();
        let embeddings = super::generate_image_embeddings(&image, &encoder, linear, None).unwrap();
        println!(
            "{path} {w}x{h}: encoder {} ms on {}",
            started.elapsed().as_millis(),
            encoder.backend_name()
        );
        let at = |fx: f64, fy: f64| (fx * w as f64, fy * h as f64);
        let mut prompts = Vec::new();
        for (step, spec) in var("AI_PROMPTS").split(';').enumerate() {
            let (exclude, spec) = match spec.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, spec),
            };
            let (kind, numbers) = spec.split_once(':').unwrap();
            let n: Vec<f64> = numbers.split(',').map(|v| v.parse().unwrap()).collect();
            prompts.push(match kind {
                "p" => super::SamPrompt::Point {
                    at: at(n[0], n[1]),
                    exclude,
                },
                _ => super::SamPrompt::Box {
                    min: at(n[0], n[1]),
                    max: at(n[2], n[3]),
                    exclude,
                },
            });
            // Warm the decoder once, as the app's earlier prompts have.
            if step == 0 {
                super::run_sam_decoder_prompts(&decoder, &embeddings, &prompts, None, linear)
                    .unwrap();
            }
            let refine = super::refine_step(w.max(h), super::SAM_REFINE_EDGE);
            let calls = super::sam_calls(&prompts);
            let started = std::time::Instant::now();
            super::sam_selection_mask(
                &decoder,
                &embeddings,
                &calls,
                (w.div_ceil(refine), h.div_ceil(refine)),
            )
            .unwrap();
            let decoder_ms = started.elapsed().as_secs_f64() * 1000.0;
            let started = std::time::Instant::now();
            let mask = super::run_sam_decoder_prompts(
                &decoder,
                &embeddings,
                &prompts,
                Some(&image),
                linear,
            )
            .unwrap();
            let mask_ms = started.elapsed().as_secs_f64() * 1000.0;
            let share = mask.pixels().filter(|p| p[0] > 127).count() as f64 / (w * h) as f64;
            println!(
                "step {} ({spec}{}): {} decoder calls, decoder {decoder_ms:.0} ms, mask {mask_ms:.0} ms, selected {:.1} %",
                step + 1,
                if exclude { ", excluded" } else { "" },
                calls.len(),
                share * 100.0
            );
            let small = |img: &image::RgbImage| {
                let s = 1200.0 / w.max(h) as f32;
                image::imageops::resize(
                    img,
                    (w as f32 * s).round() as u32,
                    (h as f32 * s).round() as u32,
                    image::imageops::FilterType::Triangle,
                )
            };
            let mut overlay = image.to_rgb8();
            for (pixel, m) in overlay.pixels_mut().zip(mask.pixels()) {
                let a = m[0] as f32 / 255.0 * 0.55;
                pixel[0] = (pixel[0] as f32 * (1.0 - a) + 255.0 * a) as u8;
                pixel[1] = (pixel[1] as f32 * (1.0 - a)) as u8;
                pixel[2] = (pixel[2] as f32 * (1.0 - a)) as u8;
            }
            // Written whole beside it, then published under a new name only
            // (never over an existing file, the photo itself included).
            let mut png = Vec::new();
            small(&overlay)
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            let mut temp = tempfile::NamedTempFile::new_in(&out).unwrap();
            std::io::Write::write_all(&mut temp, &png).unwrap();
            rawtonic_fs::sync_file(temp.as_file()).unwrap();
            let target = out.join(format!("step{}.png", step + 1));
            rawtonic_fs::no_clobber::persist(temp, &target)
                .unwrap_or_else(|e| panic!("{}: {e}", target.display()));
        }
    }

    /// The subject mask of a box around a bright patch covers the patch in
    /// every aspect ratio (a decoder that bakes in its export example's crop
    /// misplaces it); models from `$AI_MODELS`, runtime from `ORT_DYLIB_PATH`.
    #[test]
    #[ignore = "needs AI_MODELS and ORT_DYLIB_PATH"]
    fn subject_masks_follow_the_box_in_every_aspect_ratio() {
        let models = std::path::PathBuf::from(std::env::var("AI_MODELS").unwrap());
        let session = |name: &str| rawtonic_onnx::Model::load_file(&models.join(name)).unwrap();
        let encoder = super::SamEncoder::Onnx(session(super::ENCODER_FILENAME));
        let decoder = session(super::DECODER_FILENAME);
        for (w, h) in [(1800u32, 1200u32), (1600, 1200), (1200, 1800), (1400, 1400)] {
            let (x0, y0, x1, y1) = (w * 3 / 10, h * 4 / 10, w * 6 / 10, h * 8 / 10);
            let inside = |x: u32, y: u32| (x0..x1).contains(&x) && (y0..y1).contains(&y);
            let image = image::RgbImage::from_fn(w, h, |x, y| {
                if inside(x, y) {
                    image::Rgb([235, 225, 210])
                } else {
                    image::Rgb([40, 60, 90])
                }
            });
            let image = image::DynamicImage::ImageRgb8(image);
            let embeddings =
                super::generate_image_embeddings(&image, &encoder, false, None).unwrap();
            let margin = (w.min(h) / 50) as f64;
            let mask = super::run_sam_decoder(
                &decoder,
                &embeddings,
                (x0 as f64 - margin, y0 as f64 - margin),
                (x1 as f64 + margin, y1 as f64 + margin),
                None,
                false,
            )
            .unwrap();
            assert_eq!(mask.dimensions(), (w, h));
            let (mut both, mut either) = (0u64, 0u64);
            for (x, y, p) in mask.enumerate_pixels() {
                let (m, t) = (p[0] > 127, inside(x, y));
                both += (m && t) as u64;
                either += (m || t) as u64;
            }
            let iou = both as f64 / either as f64;
            assert!(iou > 0.9, "{w}x{h}: mask IoU with the patch {iou:.3}");
        }
    }

    /// Boundary F of two binary masks: the share of each one's boundary
    /// pixels within `tol` pixels of the other's, harmonic mean.
    fn boundary_f(pred: &[bool], truth: &[bool], w: usize, h: usize, tol: f32) -> f64 {
        let boundary = |m: &[bool]| -> Vec<bool> {
            (0..m.len())
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    m[i] && (x == 0
                        || y == 0
                        || x == w - 1
                        || y == h - 1
                        || !m[i - 1]
                        || !m[i + 1]
                        || !m[i - w]
                        || !m[i + w])
                })
                .collect()
        };
        let (bp, bt) = (boundary(pred), boundary(truth));
        let count = |b: &[bool]| b.iter().filter(|&&v| v).count();
        let (np, nt) = (count(&bp), count(&bt));
        if np == 0 || nt == 0 {
            return (np == nt) as u8 as f64;
        }
        let not = |b: &[bool]| b.iter().map(|&v| !v).collect::<Vec<_>>();
        let to_t = super::edt_2d(&not(&bt), w, h);
        let to_p = super::edt_2d(&not(&bp), w, h);
        let near = |b: &[bool], d: &[f32]| (0..b.len()).filter(|&i| b[i] && d[i] <= tol).count();
        let precision = near(&bp, &to_t) as f64 / np as f64;
        let recall = near(&bt, &to_p) as f64 / nt as f64;
        if precision + recall == 0.0 {
            0.0
        } else {
            2.0 * precision * recall / (precision + recall)
        }
    }

    /// Tool: quality of the app's click and box masks against ground-truth
    /// masks, per edge refinement: mean IoU and boundary F (3 px; both at
    /// threshold 128) and mean absolute error of the soft mask. `$SAM_EVAL`
    /// lists `image.jpg;mask.png` lines (a held-out dataset such as DUTS-TE;
    /// docs/MODELS.md); the click goes to the mask's innermost pixel, the box
    /// is the mask's bounding box. `$SAM_UPSCALE` (default 1) enlarges photo
    /// and mask first (a stand-in for larger photos; tolerance scaled too);
    /// `$SAM_LINEAR=1` feeds the photo as a linear decode, as the app does
    /// for RAWs. Models from `$AI_MODELS`, runtime from `ORT_DYLIB_PATH`.
    #[test]
    #[ignore = "tool: needs SAM_EVAL, AI_MODELS and ORT_DYLIB_PATH"]
    fn print_sam_mask_quality() {
        use image::GenericImageView;
        let models = std::path::PathBuf::from(std::env::var("AI_MODELS").unwrap());
        let session = |name: &str| rawtonic_onnx::Model::load_file(&models.join(name)).unwrap();
        let encoder = super::SamEncoder::Onnx(session(super::ENCODER_FILENAME));
        let decoder = session(super::DECODER_FILENAME);
        let list = std::fs::read_to_string(std::env::var("SAM_EVAL").unwrap()).unwrap();
        let upscale: u32 = std::env::var("SAM_UPSCALE").map_or(1, |v| v.parse().unwrap());
        let linear = std::env::var("SAM_LINEAR").is_ok_and(|v| v == "1");
        // Refinements: None = the decoder's hard mask, else the radius for
        // the long edge. "app" is `sam_refine_radius`, "8-24 px" the rule
        // before 2026-10-10, "k cells" k × (long edge / 256), SAM's low-res
        // mask cell.
        type Rule = (&'static str, fn(u32) -> Option<f32>);
        let rules: [Rule; 8] = [
            ("hard", |_| None),
            ("app, full size", |e| Some(super::sam_refine_radius(e))),
            ("8-24 px", |e| Some((e as f32 * 0.0075).clamp(8.0, 24.0))),
            ("0.5 cells", |e| Some((e as f32 / 256.0 * 0.5).max(1.0))),
            ("1 cell", |e| Some((e as f32 / 256.0).max(1.0))),
            ("1.5 cells", |e| Some((e as f32 / 256.0 * 1.5).max(1.0))),
            ("2 cells", |e| Some((e as f32 / 256.0 * 2.0).max(1.0))),
            ("3 cells", |e| Some((e as f32 / 256.0 * 3.0).max(1.0))),
        ];
        const COARSE_EDGES: [u32; 3] = [super::SAM_REFINE_EDGE, 1024, 512];
        // [rule][click, box][IoU, boundary F, MAE] sums; extra rows: the app
        // rule on coarser grids, then with the linear guide used before
        // 2026-10-10.
        let mut sums = vec![[[0.0f64; 3]; 2]; rules.len() + COARSE_EDGES.len() + 1];
        let mut count = 0usize;
        let (mut encode_s, mut decode_s, mut refine_s) = (0.0, 0.0, 0.0);
        for line in list.lines().filter(|l| !l.trim().is_empty()) {
            let (image_path, mask_path) = line.split_once(';').unwrap();
            let mut image = image::open(image_path).unwrap();
            let mut truth = image::open(mask_path).unwrap().to_luma8();
            if image.dimensions() != truth.dimensions() {
                continue;
            }
            if upscale > 1 {
                let (w, h) = image.dimensions();
                let (uw, uh) = (w * upscale, h * upscale);
                image = image.resize_exact(uw, uh, image::imageops::FilterType::Lanczos3);
                truth =
                    image::imageops::resize(&truth, uw, uh, image::imageops::FilterType::Triangle);
            }
            let (w, h) = truth.dimensions();
            let inside: Vec<bool> = truth.pixels().map(|p| p[0] > 127).collect();
            if !inside.contains(&true) {
                continue;
            }
            if linear {
                let mut f = image.to_rgb32f();
                for v in f.iter_mut() {
                    *v = if *v <= 0.04045 {
                        *v / 12.92
                    } else {
                        ((*v + 0.055) / 1.055).powf(2.4)
                    };
                }
                image = image::DynamicImage::ImageRgb32F(f);
            }
            let distance = super::edt_2d(&inside, w as usize, h as usize);
            let innermost = (0..distance.len()).fold(0, |best, i| {
                if distance[i] > distance[best] {
                    i
                } else {
                    best
                }
            });
            let click = (
                (innermost % w as usize) as f64,
                (innermost / w as usize) as f64,
            );
            let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
            for (x, y, p) in truth.enumerate_pixels() {
                if p[0] > 127 {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                }
            }
            let start = std::time::Instant::now();
            let embeddings =
                super::generate_image_embeddings(&image, &encoder, linear, None).unwrap();
            encode_s += start.elapsed().as_secs_f64();
            let tol = 3.0 * upscale as f32;
            let score = |mask: &image::GrayImage| -> [f64; 3] {
                let pred: Vec<bool> = mask.pixels().map(|p| p[0] > 127).collect();
                let (mut both, mut either) = (0u64, 0u64);
                for (&m, &t) in pred.iter().zip(&inside) {
                    both += (m && t) as u64;
                    either += (m || t) as u64;
                }
                let mae = mask
                    .pixels()
                    .zip(truth.pixels())
                    .map(|(p, t)| (p[0] as f64 - t[0] as f64).abs() / 255.0)
                    .sum::<f64>()
                    / pred.len() as f64;
                [
                    both as f64 / either.max(1) as f64,
                    boundary_f(&pred, &inside, w as usize, h as usize, tol),
                    mae,
                ]
            };
            let start = std::time::Instant::now();
            let box_prompt = ((x0 as f64, y0 as f64), (x1 as f64, y1 as f64));
            let hard_at = |size: (u32, u32)| {
                [
                    super::sam_hard_mask(&decoder, &embeddings, click, click, size).unwrap(),
                    super::sam_hard_mask(&decoder, &embeddings, box_prompt.0, box_prompt.1, size)
                        .unwrap(),
                ]
            };
            let hard = hard_at((w, h));
            decode_s += start.elapsed().as_secs_f64() / 2.0;
            let guide = super::guide_luma8(&image, linear);
            let start = std::time::Instant::now();
            let mut line_out = format!("{image_path}:");
            for (r, (name, rule)) in rules.iter().enumerate() {
                for (k, mask) in hard.iter().enumerate() {
                    let refined = match rule(w.max(h)) {
                        None => mask.clone(),
                        Some(radius) => super::refine_sam_mask(mask, &guide, radius, 1),
                    };
                    let s = score(&refined);
                    for m in 0..3 {
                        sums[r][k][m] += s[m];
                    }
                    if *name == "app, full size" {
                        line_out += &format!(" {} {:.3}", ["click", "box"][k], s[0]);
                    }
                }
            }
            refine_s += start.elapsed().as_secs_f64() / (2 * (rules.len() - 1)) as f64;
            // The app's rule on a coarser grid (the final mask and the
            // refinement's coefficients at long edge <= `edge`).
            let radius = super::sam_refine_radius(w.max(h));
            for (e, edge) in COARSE_EDGES.iter().enumerate() {
                let step = super::refine_step(w.max(h), *edge);
                let coarse = hard_at((w.div_ceil(step), h.div_ceil(step)));
                for (k, mask) in coarse.iter().enumerate() {
                    let s = score(&super::refine_sam_mask(mask, &guide, radius, step));
                    for m in 0..3 {
                        sums[rules.len() + e][k][m] += s[m];
                    }
                }
            }
            if linear {
                let old_guide = image.to_luma8();
                for (k, mask) in hard.iter().enumerate() {
                    let s = score(&super::refine_sam_mask(mask, &old_guide, radius, 1));
                    for m in 0..3 {
                        sums[rules.len() + COARSE_EDGES.len()][k][m] += s[m];
                    }
                }
            }
            println!("{line_out}");
            count += 1;
        }
        crate::register_exit_handler();
        let n = count.max(1) as f64;
        println!(
            "{count} images (upscale {upscale}, linear {linear}): encode {:.2} s, decode (two passes) {:.3} s, refinement {:.3} s per mask",
            encode_s / n,
            decode_s / n,
            refine_s / n
        );
        println!("refinement: click IoU / boundary F / MAE | box IoU / boundary F / MAE");
        let names = rules
            .iter()
            .map(|(name, _)| name.to_string())
            .chain(COARSE_EDGES.iter().map(|e| format!("app, grid edge {e}")))
            .chain(linear.then(|| "app, linear guide (old)".to_string()));
        for (r, name) in names.enumerate() {
            let [c, b] = sums[r];
            println!(
                "{name:24} {:.3} / {:.3} / {:.4} | {:.3} / {:.3} / {:.4}",
                c[0] / n,
                c[1] / n,
                c[2] / n,
                b[0] / n,
                b[1] / n,
                b[2] / n
            );
        }
    }

    /// Tool: Rawtonic's sky and subject masks of the RAWs in `$AI_FILES`
    /// (`;`-separated), written as PNGs (long edge 1200) to `$AI_OUT`;
    /// models from `$AI_MODELS`, runtime from `ORT_DYLIB_PATH`.
    #[test]
    #[ignore = "tool: needs AI_FILES, AI_OUT, AI_MODELS and ORT_DYLIB_PATH"]
    fn print_sky_and_subject_masks() {
        let var = |k: &str| std::env::var(k).unwrap();
        let models = std::path::PathBuf::from(var("AI_MODELS"));
        let out = std::path::PathBuf::from(var("AI_OUT"));
        let sky = super::SkyModel::onnx(&models.join(super::SKYSEG_FILENAME)).unwrap();
        let subject = super::SubjectModel::onnx(&models.join(super::SUBJECT_FILENAME)).unwrap();
        let settings = crate::app_settings::AppSettings::default();
        for path in var("AI_FILES").split(';') {
            let bytes = std::fs::read(path).unwrap();
            let image = crate::image_loader::load_base_image_from_bytes(
                &bytes, path, false, &settings, None,
            )
            .unwrap();
            let mean: f32 = {
                let f = image.to_rgb32f();
                f.as_raw().iter().sum::<f32>() / f.as_raw().len() as f32
            };
            println!("{path}\t{:?} mean {mean:.3}", image.color());
            // As the app does for RAWs; AI_LINEAR=1 feeds the linear decode.
            let linear = std::env::var("AI_LINEAR").is_err();
            let stem = std::path::Path::new(path)
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .to_string();
            for (label, mask) in [
                (
                    "sky",
                    super::run_sky_seg_model(
                        &image,
                        &sky,
                        linear,
                        None,
                        rawtonic_segment::SKY_VERSION,
                    )
                    .unwrap(),
                ),
                (
                    "subject",
                    rawtonic_segment::select_subject(&image, &subject, linear, None).unwrap(),
                ),
            ] {
                let (w, h) = mask.dimensions();
                let s = 1200.0 / w.max(h) as f32;
                let small = image::imageops::resize(
                    &mask,
                    (w as f32 * s).round() as u32,
                    (h as f32 * s).round() as u32,
                    image::imageops::FilterType::Triangle,
                );
                small.save(out.join(format!("{stem}_{label}.png"))).unwrap();
            }
            println!("{path}\tdone");
        }
    }

    /// Tool: time of the Subject mask's steps around the network on a 45 MP
    /// photo (input, full-size mask, PNG).
    #[test]
    #[ignore = "tool: timing"]
    fn print_subject_step_times() {
        use std::time::Instant;
        let (w, h) = (8192u32, 5464u32);
        let image = image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(w, h, |x, y| {
            image::Rgb([x as f32 / w as f32, y as f32 / h as f32, 0.3])
        }));
        let start = Instant::now();
        let input = rawtonic_segment::subject_input(&image, true);
        println!("input {:?} ({:?})", start.elapsed(), input.shape());
        let mask =
            image::GrayImage::from_fn(1024, 1024, |x, y| image::Luma([((x ^ y) & 255) as u8]));
        let start = Instant::now();
        let _ = image.resize_exact(1024, 1024, image::imageops::FilterType::Triangle);
        println!("input, image crate {:?}", start.elapsed());
        let start = Instant::now();
        let full = rawtonic_segment::resize_gray_triangle(&mask, w, h);
        println!("full-size mask {:?}", start.elapsed());
        let start = Instant::now();
        let _ = image::imageops::resize(&mask, w, h, image::imageops::FilterType::Triangle);
        println!("full-size mask, image crate {:?}", start.elapsed());
        let start = Instant::now();
        let mut buf = std::io::Cursor::new(Vec::new());
        full.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        println!("PNG {:?}, {} bytes", start.elapsed(), buf.get_ref().len());
    }

    /// Tool: BiRefNet on Core ML against the ONNX model on the photos in
    /// `$AI_FILES` (`;`-separated, as the app prepares them): load times
    /// (`$SUBJECT_COREML`, the .mlpackage; its .mlmodelc is made beside it
    /// on the first load), inference times and the masks' IoU at 128.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "tool: needs AI_FILES, AI_MODELS, SUBJECT_COREML and ORT_DYLIB_PATH"]
    fn print_subject_core_ml_agreement() {
        use rawtonic_denoise::coreml::{ComputeUnits, CoreMlModel};
        use std::time::Instant;
        let var = |k: &str| std::env::var(k).unwrap();
        let package = std::path::PathBuf::from(var("SUBJECT_COREML"));
        let units = match std::env::var("SUBJECT_UNITS").as_deref() {
            Ok("all") => ComputeUnits::All,
            Ok("ne") => ComputeUnits::CpuAndNeuralEngine,
            _ => super::CORE_ML_UNITS,
        };
        let mut loads = Vec::new();
        let mut core_ml = None;
        let low_precision = std::env::var("SUBJECT_LOWP").is_ok();
        for _ in 0..3 {
            let start = Instant::now();
            core_ml = Some(CoreMlModel::load_with(&package, units, low_precision).unwrap());
            loads.push(start.elapsed().as_secs_f32());
        }
        println!("{units:?}: loads {loads:?} s");
        let core_ml = super::SubjectModel::core_ml(core_ml.unwrap());
        let onnx = super::SubjectModel::onnx(
            &std::path::PathBuf::from(var("AI_MODELS")).join(super::SUBJECT_FILENAME),
        )
        .unwrap();
        let settings = crate::app_settings::AppSettings::default();
        let (mut ious, mut times) = (Vec::new(), Vec::new());
        for path in var("AI_FILES").split(';') {
            let bytes = std::fs::read(path).unwrap();
            let image = crate::image_loader::load_base_image_from_bytes(
                &bytes, path, false, &settings, None,
            )
            .unwrap();
            let raw = !path.to_lowercase().ends_with(".jpg");
            let start = Instant::now();
            let a = super::run_subject_model(&image, &core_ml, raw, None).unwrap();
            let t_core_ml = start.elapsed().as_secs_f32();
            let start = Instant::now();
            let b = super::run_subject_model(&image, &onnx, raw, None).unwrap();
            let t_onnx = start.elapsed().as_secs_f32();
            let (mut inter, mut union) = (0u64, 0u64);
            for (p, q) in a.pixels().zip(b.pixels()) {
                let (p, q) = (p[0] >= 128, q[0] >= 128);
                inter += (p && q) as u64;
                union += (p || q) as u64;
            }
            let iou = if union == 0 {
                1.0
            } else {
                inter as f64 / union as f64
            };
            println!("{path}\tIoU {iou:.5}\tCore ML {t_core_ml:.2} s\tONNX {t_onnx:.2} s");
            ious.push(iou);
            times.push(t_core_ml);
        }
        let n = ious.len() as f64;
        println!(
            "{} photos: IoU mean {:.5}, min {:.5}; Core ML mean {:.2} s",
            ious.len(),
            ious.iter().sum::<f64>() / n,
            ious.iter().cloned().fold(1.0, f64::min),
            times.iter().sum::<f32>() / times.len() as f32
        );
    }

    /// Tool: BiRefNet's low-peak graph (`SUBJECT_LOW_PEAK_FILENAME`, CPU,
    /// low-peak memory plan) against the usual graph on the CPU, on the
    /// photos in `$AI_FILES` (`;`-separated, decoded as the app does) with
    /// the models in `$AI_MODELS`: per photo the Subject selection's 8-bit
    /// codes that differ, its IoU at 128 and both run times (notes:
    /// benchmark-results/mem21-2026-11-26). Memory is measured outside.
    #[test]
    #[ignore = "tool: needs AI_FILES, AI_MODELS, ORT_DYLIB_PATH and RAWTONIC_AI_PROVIDER=cpu"]
    fn print_subject_low_peak_agreement() {
        use std::time::Instant;
        let var = |k: &str| std::env::var(k).unwrap();
        let models = std::path::PathBuf::from(var("AI_MODELS"));
        // RAWTONIC_AI_PROVIDER=cpu keeps the usual graph on the CPU too.
        let usual = super::SubjectModel::onnx(&models.join(super::SUBJECT_FILENAME)).unwrap();
        let low_peak = super::SubjectModel::onnx_low_peak(
            &models.join(rawtonic_segment::SUBJECT_LOW_PEAK_FILENAME),
        )
        .unwrap();
        let settings = crate::app_settings::AppSettings::default();
        for path in var("AI_FILES").split(';') {
            let bytes = std::fs::read(path).unwrap();
            let image = crate::image_loader::load_base_image_from_bytes(
                &bytes, path, false, &settings, None,
            )
            .unwrap();
            let raw = !path.to_lowercase().ends_with(".jpg");
            let select = |model: &super::SubjectModel| {
                let start = Instant::now();
                let mask = rawtonic_segment::subject_selection(
                    &image,
                    model,
                    raw,
                    None,
                    rawtonic_segment::SUBJECT_VERSION,
                )
                .unwrap();
                (mask, start.elapsed().as_secs_f32())
            };
            let (a, t_a) = select(&usual);
            let (b, t_b) = select(&low_peak);
            let (mut differ, mut largest, mut inter, mut union) = (0u64, 0u8, 0u64, 0u64);
            for (p, q) in a.pixels().zip(b.pixels()) {
                differ += (p[0] != q[0]) as u64;
                largest = largest.max(p[0].abs_diff(q[0]));
                let (p, q) = (p[0] >= 128, q[0] >= 128);
                inter += (p && q) as u64;
                union += (p || q) as u64;
            }
            let iou = if union == 0 {
                1.0
            } else {
                inter as f64 / union as f64
            };
            println!(
                "{path}\t{} px\tcodes differing {differ} (at most {largest})\tIoU {iou:.6}\tusual {t_a:.2} s\tlow peak {t_b:.2} s",
                a.width() as u64 * a.height() as u64
            );
        }
    }

    /// Tool: the reduced memory plan (`MemoryPlan::LowPeakNoArena`, the
    /// memory budget's fallback, G74/BRK1) against the shipped low-peak plan
    /// (`LowPeak`) of BiRefNet's low-peak graph on the CPU, on the photos in
    /// `$AI_FILES` (`;`-separated, decoded as the app does) with
    /// `$AI_MODELS/birefnet_subject_low_peak.onnx`: per photo the stored
    /// selection's 8-bit codes that differ (must be 0) and both run times.
    #[test]
    #[ignore = "tool: needs AI_FILES, AI_MODELS and ORT_DYLIB_PATH"]
    fn print_subject_reduced_plan_agreement() {
        use std::time::Instant;
        let var = |k: &str| std::env::var(k).unwrap();
        let file = std::path::PathBuf::from(var("AI_MODELS"))
            .join(rawtonic_segment::SUBJECT_LOW_PEAK_FILENAME);
        let full =
            super::SubjectModel::onnx_low_peak_planned(&file, rawtonic_onnx::MemoryPlan::LowPeak)
                .unwrap();
        let reduced = super::SubjectModel::onnx_low_peak_planned(
            &file,
            rawtonic_onnx::MemoryPlan::LowPeakNoArena,
        )
        .unwrap();
        let settings = crate::app_settings::AppSettings::default();
        let mut all_equal = true;
        for path in var("AI_FILES").split(';') {
            let bytes = std::fs::read(path).unwrap();
            let image = crate::image_loader::load_base_image_from_bytes(
                &bytes, path, false, &settings, None,
            )
            .unwrap();
            let raw = !path.to_lowercase().ends_with(".jpg");
            let select = |model: &super::SubjectModel| {
                let start = Instant::now();
                let options = model.run_options().unwrap();
                let mask = rawtonic_segment::subject_selection(
                    &image,
                    model,
                    raw,
                    options.as_ref(),
                    rawtonic_segment::SUBJECT_VERSION,
                )
                .unwrap();
                (mask, start.elapsed().as_secs_f32())
            };
            let (a, t_a) = select(&full);
            let (b, t_b) = select(&reduced);
            let differ = a
                .pixels()
                .zip(b.pixels())
                .filter(|(p, q)| p[0] != q[0])
                .count();
            all_equal &= differ == 0 && a.dimensions() == b.dimensions();
            println!(
                "{path}\t{}x{}\tcodes differing {differ}\tlow-peak {t_a:.2} s\treduced {t_b:.2} s",
                a.width(),
                a.height()
            );
        }
        assert!(all_equal, "the reduced plan changed a stored mask");
    }

    /// Tool: the app's Subject masks (`run_subject_model`, mask at the
    /// photo's size) of the photos in `$AI_FILES` (`;`-separated, decoded
    /// as the app does) from two Core ML packages, `$SUBJECT_COREML_A` and
    /// `$SUBJECT_COREML_B` (e.g. fp32 and fp16), written to `$AI_OUT` as
    /// `<stem>_a.png` and `<stem>_b.png`, with the network's sRGB view of
    /// the photo at full size (`<stem>_full.jpg`) and at 2048 px
    /// (`<stem>_2048.png`) for references and crops.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "tool: needs AI_FILES, AI_OUT, SUBJECT_COREML_A and SUBJECT_COREML_B"]
    fn print_subject_precision_masks() {
        use rawtonic_denoise::coreml::CoreMlModel;
        use std::time::Instant;
        let var = |k: &str| std::env::var(k).unwrap();
        let out = std::path::PathBuf::from(var("AI_OUT"));
        let load = |key: &str| {
            super::SubjectModel::core_ml(
                CoreMlModel::load(&std::path::PathBuf::from(var(key)), super::CORE_ML_UNITS)
                    .unwrap(),
            )
        };
        let (a, b) = (load("SUBJECT_COREML_A"), load("SUBJECT_COREML_B"));
        let settings = crate::app_settings::AppSettings::default();
        for path in var("AI_FILES").split(';') {
            let stem = std::path::Path::new(path)
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .to_string();
            let bytes = std::fs::read(path).unwrap();
            let image = match crate::image_loader::load_base_image_from_bytes(
                &bytes, path, false, &settings, None,
            ) {
                Ok(image) => image,
                Err(e) => {
                    println!("{path}\tnot decoded: {e}");
                    continue;
                }
            };
            let raw = !path.to_lowercase().ends_with(".jpg");
            let start = Instant::now();
            let mask_a = super::run_subject_model(&image, &a, raw, None).unwrap();
            let t_a = start.elapsed().as_secs_f32();
            let start = Instant::now();
            let mask_b = super::run_subject_model(&image, &b, raw, None).unwrap();
            let t_b = start.elapsed().as_secs_f32();
            mask_a.save(out.join(format!("{stem}_a.png"))).unwrap();
            mask_b.save(out.join(format!("{stem}_b.png"))).unwrap();
            let view = super::display_rgb8(image.clone(), raw);
            let (w, h) = view.dimensions();
            let mut jpeg = std::io::BufWriter::new(
                std::fs::File::create(out.join(format!("{stem}_full.jpg"))).unwrap(),
            );
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92)
                .encode_image(&view)
                .unwrap();
            let s = 2048.0 / w.max(h) as f32;
            image::imageops::resize(
                &view,
                (w as f32 * s).round() as u32,
                (h as f32 * s).round() as u32,
                image::imageops::FilterType::Triangle,
            )
            .save(out.join(format!("{stem}_2048.png")))
            .unwrap();
            println!("{path}\t{stem}\t{w}x{h}\tA {t_a:.2} s\tB {t_b:.2} s");
        }
    }

    /// Memory of Subject and Sky on Core ML, step by step (`ai_lifecycle`):
    /// the process footprint after each step and the highest value seen
    /// during it (sampled every 2 ms), over `MEMORY_CYCLES` (default 2)
    /// load → run → idle → unload cycles. `$SUBJECT_COREML` and
    /// `$SKY_COREML` are the .mlpackage folders (compiled beside them on
    /// the first load).
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "tool: needs SUBJECT_COREML and SKY_COREML"]
    fn print_mask_model_memory() {
        use rawtonic_denoise::coreml::CoreMlModel;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{Duration, Instant};
        let footprint = || {
            let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
            unsafe {
                libc::proc_pid_rusage(
                    std::process::id() as libc::c_int,
                    libc::RUSAGE_INFO_V4,
                    (&mut info as *mut libc::rusage_info_v4).cast(),
                )
            };
            info.ri_phys_footprint
        };
        let highest = std::sync::Arc::new(AtomicU64::new(0));
        let sampler = highest.clone();
        std::thread::spawn(move || {
            loop {
                sampler.fetch_max(footprint(), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        let step = |name: &str, f: &mut dyn FnMut()| {
            highest.store(footprint(), Ordering::Relaxed);
            let start = Instant::now();
            f();
            let ms = start.elapsed().as_millis();
            std::thread::sleep(Duration::from_millis(20));
            println!(
                "{name:<24} {ms:>6} ms   footprint {:>6.0} MB   highest during the step {:>6.0} MB",
                footprint() as f64 / 1e6,
                highest.load(Ordering::Relaxed) as f64 / 1e6
            );
        };
        let subject_package = std::path::PathBuf::from(std::env::var("SUBJECT_COREML").unwrap());
        let sky_package = std::path::PathBuf::from(std::env::var("SKY_COREML").unwrap());
        let cycles = std::env::var("MEMORY_CYCLES").map_or(2, |c| c.parse().unwrap());
        let subject_input = vec![0.25f32; 3 * 1024 * 1024];
        let sky_input = vec![0.25f32; 3 * 512 * 512];
        step("start", &mut || {});
        for cycle in 0..cycles {
            println!("cycle {cycle}");
            let (mut subject, mut sky) = (None, None);
            step("load Subject", &mut || {
                subject = Some(CoreMlModel::load(&subject_package, super::CORE_ML_UNITS).unwrap())
            });
            step("load Sky", &mut || {
                sky = Some(CoreMlModel::load(&sky_package, super::CORE_ML_UNITS).unwrap())
            });
            for run in 1..=2 {
                step(&format!("Subject run {run}"), &mut || {
                    let model = subject.as_ref().unwrap();
                    model
                        .predict(
                            "pixel_values",
                            &[1, 3, 1024, 1024],
                            &subject_input,
                            "subject",
                        )
                        .unwrap();
                });
            }
            step("Sky run", &mut || {
                let model = sky.as_ref().unwrap();
                model
                    .predict("pixel_values", &[1, 3, 512, 512], &sky_input, "sky")
                    .unwrap();
            });
            for seconds in [1, 2, 5] {
                std::thread::sleep(Duration::from_secs(seconds));
                step(&format!("idle {seconds} s more"), &mut || {});
            }
            step("unload both", &mut || {
                subject = None;
                sky = None;
            });
            std::thread::sleep(Duration::from_secs(3));
            step("3 s after unloading", &mut || {});
        }
    }

    /// Whether a warm-up on a constant input makes a photo's first run as
    /// fast as later ones: decodes `$AI_FILES` (one photo, as the app
    /// does), loads `$WARM_MODEL` (`subject` from `$SUBJECT_COREML`, or `sky`
    /// from `$SKY_COREML`), runs it once on zeros when `$WARM_UP` is `1`,
    /// then times three network runs on the photo, with the process
    /// footprint and its highest value per step. Run each way in fresh
    /// processes. (2026-10-11, M5 Pro, fp16: Subject's first photo run
    /// 0.41-0.46 s without, 0.17-0.31 s after a 0.41-0.48 s warm-up; Sky
    /// 0.10 s vs 0.06-0.07 s. In the app the same warm-up did not shorten
    /// the photo's first run; notes: reference/birefnet-fp16.md.)
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "tool: needs AI_FILES, WARM_MODEL, SUBJECT_COREML or SKY_COREML"]
    fn print_mask_warm_up() {
        use rawtonic_denoise::coreml::CoreMlModel;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{Duration, Instant};
        let footprint = || {
            let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
            unsafe {
                libc::proc_pid_rusage(
                    std::process::id() as libc::c_int,
                    libc::RUSAGE_INFO_V4,
                    (&mut info as *mut libc::rusage_info_v4).cast(),
                )
            };
            info.ri_phys_footprint
        };
        let highest = std::sync::Arc::new(AtomicU64::new(0));
        let sampler = highest.clone();
        std::thread::spawn(move || {
            loop {
                sampler.fetch_max(footprint(), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        let step = |name: &str, f: &mut dyn FnMut()| {
            highest.store(footprint(), Ordering::Relaxed);
            let start = Instant::now();
            f();
            let ms = start.elapsed().as_millis();
            std::thread::sleep(Duration::from_millis(20));
            println!(
                "{name:<20} {ms:>6} ms   footprint {:>6.0} MB   highest during the step {:>6.0} MB",
                footprint() as f64 / 1e6,
                highest.load(Ordering::Relaxed) as f64 / 1e6
            );
        };
        let var = |k: &str| std::env::var(k).unwrap();
        let path = var("AI_FILES");
        let settings = crate::app_settings::AppSettings::default();
        let bytes = std::fs::read(&path).unwrap();
        let image =
            crate::image_loader::load_base_image_from_bytes(&bytes, &path, false, &settings, None)
                .unwrap();
        let warm = std::env::var("WARM_UP").as_deref() == Ok("1");
        let load = |key: &str| {
            CoreMlModel::load(std::path::Path::new(&var(key)), super::CORE_ML_UNITS).unwrap()
        };
        let zeros = |size: u32| ndarray::Array4::<f32>::zeros((1, 3, size as usize, size as usize));
        match var("WARM_MODEL").as_str() {
            "subject" => {
                let mut model = None;
                step("load", &mut || {
                    model = Some(super::SubjectModel::core_ml(load("SUBJECT_COREML")))
                });
                let model = model.unwrap();
                if warm {
                    step("warm-up", &mut || {
                        model
                            .probability(zeros(rawtonic_segment::SUBJECT_INPUT_SIZE), None)
                            .unwrap();
                    });
                }
                for run in 1..=3 {
                    let input = rawtonic_segment::subject_input(&image, true);
                    step(&format!("photo run {run}"), &mut || {
                        model.probability(input.clone(), None).unwrap();
                    });
                }
            }
            "sky" => {
                let mut model = None;
                step("load", &mut || {
                    model = Some(super::SkyModel::core_ml(load("SKY_COREML")))
                });
                let model = model.unwrap();
                if warm {
                    step("warm-up", &mut || {
                        model
                            .probability(zeros(rawtonic_segment::SKYSEG_INPUT_SIZE), None)
                            .unwrap();
                    });
                }
                for run in 1..=3 {
                    step(&format!("photo run {run}"), &mut || {
                        rawtonic_segment::sky_probability(&image, &model, true, None).unwrap();
                    });
                }
            }
            other => panic!("WARM_MODEL {other}"),
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod first_run_tests {
    use rawtonic_denoise::coreml::FirstRunMarker;

    /// Only installed Core ML files with no first run here ask for a
    /// warm-up: an ONNX model alone is not loaded for it.
    #[test]
    fn a_warm_up_needs_the_core_ml_files_and_no_first_run() {
        let dir = tempfile::tempdir().unwrap();
        let files = super::SUBJECT_CORE_ML_FILES;
        let marker = FirstRunMarker::new(&dir.path().join("first-runs"), "subject").unwrap();
        std::fs::write(dir.path().join(super::SUBJECT_FILENAME), b"onnx").unwrap();
        assert!(!super::first_run_pending(dir.path(), &files, Some(&marker)));
        for (file, _, _) in files {
            std::fs::write(dir.path().join(file), b"x").unwrap();
        }
        assert!(super::first_run_pending(dir.path(), &files, Some(&marker)));
        assert!(!super::first_run_pending(dir.path(), &files, None));
        marker.set().unwrap();
        assert!(!super::first_run_pending(dir.path(), &files, Some(&marker)));
    }
}

#[cfg(test)]
mod sam_prompt_tests {
    use super::{SamCall, SamPrompt, sam_calls, sam_prompt_arrays};

    fn include(at: (f64, f64)) -> SamPrompt {
        SamPrompt::Point { at, exclude: false }
    }

    /// A recipe's one click or box gives the call the decoder always had: a
    /// point labelled 1, or the box's corners (any drag direction) 2 and 3.
    #[test]
    fn one_click_or_box_is_the_single_call_of_before() {
        assert_eq!(
            sam_calls(&[SamPrompt::legacy((10.0, 20.0), (10.0, 20.0))]),
            [SamCall {
                points: vec![(10.0, 20.0)],
                labels: vec![1.0],
                excluded: vec![],
                subtract: false,
            }]
        );
        assert_eq!(
            sam_calls(&[SamPrompt::legacy((300.0, 40.0), (100.0, 200.0))]),
            [SamCall {
                points: vec![(100.0, 40.0), (300.0, 200.0)],
                labels: vec![2.0, 3.0],
                excluded: vec![],
                subtract: false,
            }]
        );
    }

    /// Each included prompt is a call of its own with every exclude point
    /// (label 0) after its own; an excluded box is a call to subtract.
    #[test]
    fn several_prompts_give_one_call_per_object_with_the_exclude_points() {
        let calls = sam_calls(&[
            include((10.0, 10.0)),
            SamPrompt::Box {
                min: (50.0, 50.0),
                max: (90.0, 80.0),
                exclude: false,
            },
            SamPrompt::Point {
                at: (12.0, 30.0),
                exclude: true,
            },
            SamPrompt::Box {
                min: (60.0, 60.0),
                max: (70.0, 70.0),
                exclude: true,
            },
        ]);
        assert_eq!(
            calls,
            [
                SamCall {
                    points: vec![(10.0, 10.0), (12.0, 30.0)],
                    labels: vec![1.0, 0.0],
                    excluded: vec![(12.0, 30.0)],
                    subtract: false,
                },
                SamCall {
                    points: vec![(50.0, 50.0), (90.0, 80.0), (12.0, 30.0)],
                    labels: vec![2.0, 3.0, 0.0],
                    excluded: vec![(12.0, 30.0)],
                    subtract: false,
                },
                SamCall {
                    points: vec![(60.0, 60.0), (70.0, 70.0)],
                    labels: vec![2.0, 3.0],
                    excluded: vec![],
                    subtract: true,
                },
            ]
        );
    }

    #[test]
    fn exclude_points_alone_select_nothing() {
        assert!(
            sam_calls(&[SamPrompt::Point {
                at: (1.0, 2.0),
                exclude: true,
            }])
            .is_empty()
        );
    }

    /// The decoder's inputs: `point_coords` 1 × N × 2 and `point_labels`
    /// 1 × N, in the call's order.
    #[test]
    fn prompt_arrays_have_the_decoder_shapes() {
        let (coords, labels) =
            sam_prompt_arrays(&[(1.0, 2.0), (3.0, 4.0), (5.0, 6.0)], &[1.0, 1.0, 0.0]).unwrap();
        assert_eq!(coords.shape(), [1, 3, 2]);
        assert_eq!(
            coords.iter().copied().collect::<Vec<_>>(),
            [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]
        );
        assert_eq!(labels.shape(), [1, 3]);
        assert_eq!(labels.iter().copied().collect::<Vec<_>>(), [1.0, 1.0, 0.0]);
    }
}

#[cfg(test)]
mod relight_tests {
    #[test]
    #[ignore = "requires RELIGHT_PHOTO, RELIGHT_MODEL, RELIGHT_OUT and ONNX Runtime"]
    fn relight_depth_preserves_surface_precision() {
        let image = image::open(std::env::var("RELIGHT_PHOTO").expect("RELIGHT_PHOTO")).unwrap();
        let model = rawtonic_onnx::Model::load(
            std::path::Path::new(&std::env::var("RELIGHT_MODEL").expect("RELIGHT_MODEL")),
            rawtonic_onnx::ModelKind::Depth,
        )
        .unwrap();
        let start = std::time::Instant::now();
        let depth = super::run_depth_anything_model16(&image, &model, false).unwrap();
        println!(
            "Relight first inference + preprocessing: {:.1} ms, {}x{}",
            start.elapsed().as_secs_f64() * 1000.,
            depth.width(),
            depth.height()
        );
        let distinct = depth
            .as_raw()
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>()
            .len();
        assert!(
            distinct > 256,
            "depth lost its surface precision: {distinct} values"
        );
        assert!(depth.width().max(depth.height()) <= super::DEPTH_INPUT_SIZE);
        let dir = std::path::PathBuf::from(std::env::var("RELIGHT_OUT").expect("RELIGHT_OUT"));
        std::fs::create_dir_all(&dir).unwrap();
        // Test artifacts only; never write alongside or over the photograph.
        depth.save(dir.join("depth16.png")).unwrap();
        for i in 0..3 {
            let start = std::time::Instant::now();
            let next = super::run_depth_anything_model16(&image, &model, false).unwrap();
            assert_eq!(depth.dimensions(), next.dimensions());
            println!(
                "Relight warm inference {i}: {:.1} ms",
                start.elapsed().as_secs_f64() * 1000.
            );
        }
    }
}

#[cfg(test)]
mod download_tests {
    fn persist_downloaded_asset(dest: &std::path::Path, bytes: &[u8]) -> anyhow::Result<()> {
        super::persist_verified_asset(dest, bytes, &rawtonic_fs::sha256_hex(bytes))
    }

    /// A download replaces the installed file by a rename, without deleting
    /// it first, through a temporary file of its own: the fixed
    /// `.NAME.download` another load or the CLI may be writing is left alone.
    #[test]
    fn a_download_replaces_the_model_without_touching_other_writers_files() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("model.onnx");
        std::fs::write(&model, b"old model").unwrap();
        let other = dir.path().join(".model.onnx.download");
        std::fs::write(&other, b"another load").unwrap();
        persist_downloaded_asset(&model, b"new model").unwrap();
        assert_eq!(std::fs::read(&model).unwrap(), b"new model");
        assert_eq!(std::fs::read(&other).unwrap(), b"another load");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        assert!(persist_downloaded_asset(&model, b"").is_err());
        assert_eq!(std::fs::read(&model).unwrap(), b"new model");
    }
}

#[cfg(test)]
mod model_fetch_tests {
    use super::{LowPeakFetch, SubjectOnnxFile, low_peak_fetch_needed, subject_file_to_load};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const LOW_PEAK: SubjectOnnxFile = SubjectOnnxFile {
        name: rawtonic_segment::SUBJECT_LOW_PEAK_FILENAME,
        sha256: rawtonic_segment::SUBJECT_LOW_PEAK_SHA256,
        low_peak: true,
    };
    const USUAL: SubjectOnnxFile = SubjectOnnxFile::USUAL;

    /// G74/AILP1: on a machine that prefers the low-peak graph, a model
    /// install (nothing installed, a request that may download) downloads
    /// the low-peak file itself, so the background fetch has nothing to
    /// get; an install that has only the usual file keeps running it while
    /// the background fetch gets the low-peak one; with the low-peak file
    /// installed nothing is fetched.
    #[test]
    fn a_low_peak_machine_installs_the_low_peak_file_and_fetches_it_beside_the_usual_one() {
        // (low-peak installed, usual installed) → (file loaded, fetch).
        for (low_peak_installed, usual_installed, loaded, fetch) in [
            (false, false, LOW_PEAK, false),
            (false, true, USUAL, true),
            (true, false, LOW_PEAK, false),
            (true, true, LOW_PEAK, false),
        ] {
            let case = format!("low-peak {low_peak_installed}, usual {usual_installed}");
            assert_eq!(
                subject_file_to_load(LOW_PEAK, || low_peak_installed, || usual_installed),
                loaded,
                "{case}"
            );
            assert_eq!(
                low_peak_fetch_needed(LOW_PEAK, || low_peak_installed, || usual_installed),
                fetch,
                "{case}"
            );
        }
    }

    #[test]
    fn an_upgrade_starts_once_and_does_not_restart_after_installation() {
        let mut fetch = LowPeakFetch::Idle;
        assert!(fetch.try_start(|| low_peak_fetch_needed(LOW_PEAK, || false, || true)));
        assert!(!fetch.try_start(|| panic!("a fetch is already running")));
        fetch = LowPeakFetch::Idle;
        assert!(!fetch.try_start(|| low_peak_fetch_needed(LOW_PEAK, || true, || true)));
    }

    #[test]
    fn a_failed_upgrade_backs_off_and_the_installed_model_is_still_selected() {
        let mut fetch = LowPeakFetch::Failed(Instant::now());
        assert!(!fetch.try_start(|| panic!("the retry delay has not expired")));
        assert_eq!(subject_file_to_load(LOW_PEAK, || false, || true), USUAL);
        fetch = LowPeakFetch::Failed(Instant::now() - super::LOW_PEAK_FETCH_RETRY);
        assert!(fetch.try_start(|| low_peak_fetch_needed(LOW_PEAK, || false, || true)));
    }

    /// A machine that prefers the usual graph (more than 16 GB, or Subject
    /// on a GPU) never fetches the low-peak file, and its files are not
    /// even looked at for it.
    #[test]
    fn a_machine_preferring_the_usual_graph_never_fetches_the_low_peak_file() {
        assert!(!low_peak_fetch_needed(
            USUAL,
            || unreachable!("not looked at"),
            || unreachable!("not looked at"),
        ));
        assert_eq!(
            subject_file_to_load(
                USUAL,
                || unreachable!("not looked at"),
                || unreachable!("not looked at"),
            ),
            USUAL
        );
    }

    /// A stand-in for a loaded Subject model: the usual graph or the
    /// low-peak one.
    #[derive(Debug, PartialEq)]
    enum Loaded {
        Usual,
        LowPeak,
    }

    fn usual(model: &Loaded) -> bool {
        *model == Loaded::Usual
    }

    /// G74/FET1: the background fetch ends while the usual model is being
    /// loaded (the loader chose the usual file before the low-peak one was
    /// there and keeps it after the fetch ended). The usual model must not
    /// stay cached for good: the next request (no run holding it) loads
    /// the fetched file; while a run holds it, it serves (never a second
    /// session beside it). The steps run in this order on one thread, so
    /// the interleaving is the race's, without sleeps.
    #[test]
    fn a_fetch_ending_during_the_usual_load_leaves_no_stale_cached_model() {
        let superseded = super::Superseded::new();
        let pending = || superseded.pending().is_some();
        // The loader takes the init lock, finds no cached model and chooses
        // the usual file.
        let loading = Arc::new(Loaded::Usual);
        // Hook: the fetch ends now, mid-load.
        superseded.mark();
        // The loader keeps what it loaded and returns it to its run.
        let mut slot = Some(loading.clone());
        let run = loading;
        // A request (its admission or its load) while that run holds the
        // model: it serves (no second session) and stays cached.
        let served = super::cached_subject(&mut slot, pending(), usual, true);
        assert!(served.as_ref().is_some_and(|m| Arc::ptr_eq(m, &run)));
        assert!(slot.is_some());
        drop(served);
        drop(run);
        // The next request after the run: the cache is emptied before its
        // admission, so the budget counts the low-peak load and the load
        // takes the fetched file.
        assert!(super::cached_subject(&mut slot, pending(), usual, true).is_none());
        assert!(slot.is_none());
        slot = Some(Arc::new(Loaded::LowPeak));
        // The low-peak model serves from then on.
        assert!(super::cached_subject(&mut slot, pending(), usual, true).is_some());
        // Without the low-peak file installed (removed later), the usual
        // model serves; it is never loaded again and again.
        let mut usual_slot = Some(Arc::new(Loaded::Usual));
        assert!(super::cached_subject(&mut usual_slot, pending(), usual, false).is_some());
    }

    /// A check that found the low-peak file missing clears only the fetch
    /// ends it saw: one that ended meanwhile still supersedes the usual
    /// model (review r2).
    #[test]
    fn a_missing_file_check_overtaken_by_a_fetch_keeps_that_fetch() {
        let superseded = super::Superseded::new();
        assert_eq!(superseded.pending(), None);
        superseded.mark();
        let seen = superseded.pending().unwrap();
        // Hook: a newer fetch ends between the check and the clear.
        superseded.mark();
        superseded.clear(seen);
        assert!(superseded.pending().is_some());
        let seen = superseded.pending().unwrap();
        superseded.clear(seen);
        assert_eq!(superseded.pending(), None);
    }
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Tool (G74/FET1 measurement): downloads `FET1_URL` to `FET1_DEST`
    /// with SHA-256 `FET1_SHA`, `FET1_MODE` `stream` (the app's path) or
    /// `buffer` (the path before FET1: the whole file in memory, room for
    /// `FET1_BYTES` reserved up front as for the announced length, then
    /// written), and prints the process's peak resident memory before and
    /// after (`getrusage`). One mode per process.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    #[ignore]
    async fn measure_model_download_peak_memory() {
        fn peak_rss_mb() -> f64 {
            let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
            unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
            // Bytes on macOS, kilobytes on Linux.
            let bytes = if cfg!(target_os = "macos") {
                usage.ru_maxrss as f64
            } else {
                usage.ru_maxrss as f64 * 1024.0
            };
            bytes / 1e6
        }
        let var = |name: &str| std::env::var(name).unwrap();
        let (url, dest, sha) = (var("FET1_URL"), var("FET1_DEST"), var("FET1_SHA"));
        let dest = std::path::PathBuf::from(dest);
        let before = peak_rss_mb();
        let started = Instant::now();
        match var("FET1_MODE").as_str() {
            "stream" => super::download_verified_from(
                &url,
                &dest,
                &sha,
                super::MODEL_READ_TIMEOUT,
                &mut |_, _| {},
            )
            .await
            .unwrap(),
            "buffer" => {
                // As before FET1: room for the announced length up front.
                let length: usize = var("FET1_BYTES").parse().unwrap();
                let mut bytes = Vec::with_capacity(length);
                super::fetch_url(
                    &url,
                    super::MODEL_READ_TIMEOUT,
                    &mut |_, _| {},
                    &mut |piece| {
                        bytes.extend_from_slice(piece);
                        Ok(())
                    },
                )
                .await
                .unwrap();
                assert_eq!(rawtonic_fs::sha256_hex(&bytes), sha);
                rawtonic_fs::atomic_write(&dest, &bytes).unwrap();
            }
            other => panic!("FET1_MODE {other}"),
        }
        println!(
            "FET1 mode={} bytes={} peak_rss_before_mb={before:.1} peak_rss_after_mb={:.1} seconds={:.2}",
            var("FET1_MODE"),
            std::fs::metadata(&dest).unwrap().len(),
            peak_rss_mb(),
            started.elapsed().as_secs_f64()
        );
    }

    /// Serves `bodies` one per connection: (bytes sent, Content-Length);
    /// the connection closes after the bytes sent.
    async fn serve(bodies: Vec<(&'static [u8], usize)>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for (body, length) in bodies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0u8; 1024];
                let _ = socket.read(&mut request).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                socket.write_all(head.as_bytes()).await.unwrap();
                socket.write_all(body).await.unwrap();
                socket.shutdown().await.unwrap();
            }
        });
        format!("http://{address}/model.onnx")
    }

    /// G74/FET1: a download streams to a temporary file of its own; a cut
    /// connection or a wrong SHA-256 publishes nothing and leaves no
    /// partial file in the models folder, the installed file as it was; a
    /// whole one with the pinned SHA-256 replaces it.
    #[tokio::test]
    async fn a_cut_or_corrupt_download_leaves_no_file_and_a_whole_one_is_published() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("model.onnx");
        let sha = rawtonic_fs::sha256_hex(b"new model");
        let url = serve(vec![(b"new m", 9), (b"bad model", 9), (b"new model", 9)]).await;
        let timeout = Duration::from_secs(5);
        let names = || -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let cut = super::download_verified_from(&url, &model, &sha, timeout, &mut |_, _| {}).await;
        assert!(cut.is_err(), "a cut transfer must fail");
        assert!(names().is_empty(), "left {:?}", names());
        std::fs::write(&model, b"old model").unwrap();
        let corrupt =
            super::download_verified_from(&url, &model, &sha, timeout, &mut |_, _| {}).await;
        assert!(corrupt.is_err(), "a wrong SHA-256 must fail");
        assert_eq!(names(), ["model.onnx"]);
        assert_eq!(std::fs::read(&model).unwrap(), b"old model");
        super::download_verified_from(&url, &model, &sha, timeout, &mut |_, _| {})
            .await
            .unwrap();
        assert_eq!(names(), ["model.onnx"]);
        assert_eq!(std::fs::read(&model).unwrap(), b"new model");
    }

    /// MODELDL1: the Activity entry's Cancel stops a running model download
    /// (one that stalls here, as a slow 1.5 GB one would) at its next poll,
    /// as a stop, not a failure, and leaves no temporary file; a failed
    /// download stays a `DownloadFailed`.
    #[tokio::test]
    async fn a_cancelled_model_download_stops_and_leaves_no_file() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let _ = socket.read(&mut request).await;
            let head = b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\nConnection: close\r\n\r\n";
            socket.write_all(head).await.unwrap();
            socket.write_all(&[7u8; 4096]).await.unwrap();
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("model.onnx");
        let url = format!("http://{address}/model.onnx");
        let sha = rawtonic_fs::sha256_hex(b"never");
        let active = crate::model_cancel::Active::begin("MODELDL1 test model");
        let flag = active.cancelled_flag();
        let names = || std::fs::read_dir(dir.path()).unwrap().count();
        let (received_tx, mut received_rx) = tokio::sync::mpsc::unbounded_channel();
        let canceller = async {
            // Cancel once bytes are on disk in the temporary file.
            received_rx.recv().await.unwrap();
            assert_eq!(names(), 1, "the download writes its temporary file");
            assert!(crate::model_cancel::cancel("MODELDL1 test model"));
        };
        let mut progress = move |received: u64, _total: u64| {
            if received > 0 {
                let _ = received_tx.send(());
            }
        };
        let started = Instant::now();
        let (result, ()) = tokio::join!(
            super::cancellable_download(
                super::download_verified_from(
                    &url,
                    &model,
                    &sha,
                    Duration::from_secs(20),
                    &mut progress
                ),
                flag,
                || false,
                Duration::from_millis(10),
            ),
            canceller
        );
        let error = result.unwrap_err();
        assert!(error.is::<rawtonic_runtime::Cancelled>(), "{error:#}");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(names(), 0, "a cancelled download leaves no file");
        drop(active);

        let failed = super::cancellable_download(
            async { Err(anyhow::anyhow!("offline")) },
            || false,
            || false,
            Duration::from_millis(10),
        )
        .await
        .unwrap_err();
        assert!(failed.is::<super::DownloadFailed>(), "{failed:#}");
    }

    /// MODELDL1: the sweep removes the temporary download files of ours no
    /// download has written to for a minute (a download a quit cut off),
    /// keeps one still being written (a live download, maybe of another
    /// process) and never touches other files.
    #[test]
    fn the_sweep_removes_only_our_abandoned_download_files() {
        let dir = tempfile::tempdir().unwrap();
        let leftover = dir
            .path()
            .join(".rawtonic-tmp-siglip2_text_ext.onnx.data-AbC123");
        std::fs::write(&leftover, b"partial").unwrap();
        let live = dir.path().join(".rawtonic-tmp-sky.onnx-XyZ789");
        std::fs::write(&live, b"live").unwrap();
        // A download of another process, idle for long (a sleep aged it):
        // its lock keeps it.
        let locked = dir.path().join(".rawtonic-tmp-depth.onnx-LoCk12");
        std::fs::write(&locked, b"locked").unwrap();
        let holder = std::fs::File::open(&locked).unwrap();
        holder.lock().unwrap();
        for other in ["model.onnx", ".tmpAbC123", "verified-files.tsv"] {
            std::fs::write(dir.path().join(other), b"keep").unwrap();
        }
        std::fs::create_dir(dir.path().join(".rawtonic-tmp-folder-x")).unwrap();
        let now = std::time::SystemTime::now();
        let old = now - super::DOWNLOAD_ABANDONED_AGE - Duration::from_secs(1);
        for name in [
            ".rawtonic-tmp-siglip2_text_ext.onnx.data-AbC123",
            ".rawtonic-tmp-depth.onnx-LoCk12",
            ".tmpAbC123",
            "model.onnx",
        ] {
            std::fs::File::options()
                .write(true)
                .open(dir.path().join(name))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let removed = super::remove_download_leftovers(dir.path(), now);
        assert_eq!(removed.files, 1);
        assert_eq!(removed.bytes, 7);
        assert!(!leftover.exists());
        assert!(live.exists(), "a download still writing keeps its file");
        assert!(locked.exists(), "a locked download keeps its file");
        std::fs::remove_file(&live).unwrap();
        drop(holder);
        std::fs::remove_file(&locked).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                ".rawtonic-tmp-folder-x",
                ".tmpAbC123",
                "model.onnx",
                "verified-files.tsv"
            ]
        );
    }

    /// A transfer that stalls ends with an error after the read timeout
    /// instead of waiting for good (so the low-peak Subject model's fetch can
    /// try again); one that completes is returned whole.
    #[tokio::test]
    async fn a_stalled_model_download_ends_and_a_whole_one_is_returned() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for stall in [true, false] {
                let (mut socket, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut request = [0u8; 1024];
                    let _ = socket.read(&mut request).await;
                    let head = b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\n";
                    socket.write_all(head).await.unwrap();
                    if stall {
                        socket.write_all(b"abc").await.unwrap();
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    } else {
                        socket.write_all(b"abcdef").await.unwrap();
                    }
                });
            }
        });
        let url = format!("http://{address}/model.onnx");
        let timeout = Duration::from_millis(300);
        let started = Instant::now();
        let mut bytes = Vec::new();
        let stalled = super::fetch_url(&url, timeout, &mut |_, _| {}, &mut |piece| {
            bytes.extend_from_slice(piece);
            Ok(())
        })
        .await;
        assert!(stalled.is_err(), "a stalled transfer must fail");
        assert!(started.elapsed() < Duration::from_secs(10));
        let mut whole = Vec::new();
        super::fetch_url(&url, timeout, &mut |_, _| {}, &mut |piece| {
            whole.extend_from_slice(piece);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(whole, b"abcdef");
    }
}
