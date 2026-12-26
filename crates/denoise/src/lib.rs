// SPDX-License-Identifier: AGPL-3.0-or-later
//! AI denoising of Bayer mosaics with Nonlocal MatchFilter (Sánchez-Beeckman
//! and Buades, MIT; github.com/MIA-UIB/nonlocal-matchfilter).
//!
//! The network sees the mosaic packed into R, G, B, G planes (half size) and
//! the noise standard deviation of each sample, `sqrt(shot * x + read)`, as
//! it was trained; shot and read are estimated from the photo itself
//! (`noise::estimate`). It runs on 320 px tiles with a 40 px halo, on
//! Core ML on macOS and ONNX Runtime elsewhere. Results are rounded to f16,
//! cached or not, so a cached and a fresh result are the same bytes.
//! AI Denoise's Fast quality runs Rawtonic's own smaller network distilled
//! from MatchFilter (`FAST_ONNX_MODEL`) through the same tiles and cache.
//! X-Trans mosaics go to Rawtonic's own X-Trans network (`XTransNet`,
//! `XTRANS_ONNX_MODEL`), trained on RawNIND's X-T1 pairs, with its own
//! tiles (xtrans.rs), noise estimate and cache entries.
//! docs/MODELS.md has the measurements.

pub mod noise;
mod tiles;
pub mod xtrans;

#[cfg(target_os = "macos")]
pub mod coreml;
mod onnx;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod publish;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use rawtonic_rawdecode::mosaic_denoise::MosaicDenoiser;

pub use tiles::{HALO, TILE};

/// The model package's folder name in the app's model folder.
pub const CORE_ML_PACKAGE: &str = "nlmf.mlpackage";
/// The mixed-precision package of the same network with 640 px tiles (AI
/// Denoise version 3): convolutions in float16, the feature matching in
/// float32; 2.6× faster than `CORE_ML_PACKAGE` per tile and 1.4× fewer
/// samples through the halo (scripts/models/convert_nlmf_coreml.py).
pub const CORE_ML_MIXED_PACKAGE: &str = "nlmf_mixed640.mlpackage";
/// The ONNX model's file name there.
pub const ONNX_MODEL: &str = "nlmf.onnx";
/// AI Denoise's Fast quality: Rawtonic's U-Net (9.6 M parameters) distilled
/// from MatchFilter on RawNIND frames, the same `[8, T, T] → [4, T, T]`
/// contract on 512 px tiles with a 32 px halo: 17× less CPU time projected
/// from per-tile timings, 13–15× measured in 24 MP exports on a loaded
/// 6-core desktop (notes: benchmark-results/dst1-2026-11-25,
/// dst2-2026-11-25). ONNX on every platform.
pub const FAST_ONNX_MODEL: &str = "fast_denoise_v1.onnx";
/// The Fast network's tile edge and halo in packed pixels, as it was
/// exported and measured.
const FAST_TILE: usize = 512;
const FAST_HALO: usize = 32;

/// AI Denoise for X-Trans mosaics (from `aiDenoiseVersion` 6): Rawtonic's
/// U-Net on the X-Trans mosaic (9.6 M parameters), trained on RawNIND's
/// X-T1 pairs; `[2, T, T]` (the samples, their noise standard deviations)
/// → `[1, T, T]` on 1008 px tiles with a 48 px halo, the canonical X-Trans
/// phase at each tile's origin (xtrans.rs). About 0.035× MatchFilter's CPU
/// time per photo (notes: benchmark-results/xts1-2026-11-25,
/// xtsh1-2026-11-25). ONNX on every platform.
pub const XTRANS_ONNX_MODEL: &str = "xtrans_denoise_v1.onnx";
/// The X-Trans network's tile edge and halo in samples, as it was exported
/// and scored (multiples of 6, so each tile starts at the canonical phase).
const XTRANS_TILE: usize = 1008;
const XTRANS_HALO: usize = 48;

/// Identifies the network and the input it gets; part of the cache key.
const MODEL_ID: &str = "nonlocal-matchfilter-rawnoise_25_15_9nbr-v1";
/// The same for the Fast network.
const FAST_MODEL_ID: &str = "rawtonic-fast-denoise-l48-v1";
/// The same for the X-Trans network.
pub const XTRANS_MODEL_ID: &str = "rawtonic-xtrans-denoise-l48-v1";

/// One inference: `[8, TILE, TILE]` in (packed planes, then their noise
/// standard deviations), `[4, TILE, TILE]` out; the X-Trans network takes
/// `[2, TILE, TILE]` (samples, their noise) and returns `[1, TILE, TILE]`.
pub trait Backend: Send + Sync {
    fn run(&self, input: &[f32]) -> Result<Vec<f32>>;

    fn run_observed(&self, input: &[f32], _before_cpu: &dyn Fn()) -> Result<Vec<f32>> {
        self.run(input)
    }

    fn uses_cuda(&self) -> bool {
        false
    }

    /// Part of the cache key for backends whose results differ from the
    /// CPU's in the last bits (a GPU), so a cached result is the one this
    /// backend computes; empty for the CPU and Core ML (keys unchanged).
    fn cache_tag(&self) -> String {
        String::new()
    }

    /// Tile edge the network takes, in packed pixels.
    fn tile(&self) -> usize {
        TILE
    }

    /// Margin around each tile's kept core, in packed pixels.
    fn halo(&self) -> usize {
        HALO
    }

    /// The network and the input it gets, for the cache key.
    fn model_id(&self) -> &'static str {
        MODEL_ID
    }
}

/// The cache owner returns a lease that pins one result until it is dropped.
pub type CacheAccess = fn(&Path) -> Box<dyn Send>;

/// Results by content in a folder shared by the app and the CLI.
struct ResultCache {
    dir: Option<PathBuf>,
    used: Option<fn(&Path)>,
    access: Option<CacheAccess>,
}

impl ResultCache {
    fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            used: None,
            access: None,
        }
    }

    fn path(&self, key: u64) -> Option<PathBuf> {
        self.dir
            .as_ref()
            .map(|dir| dir.join(format!("{key:016x}.f16")))
    }

    /// The result cached under `key` (`len` samples), else `compute`'s,
    /// which is cached unless `backend`'s tag moved from `backend_tag`
    /// during it. The owner's
    /// lease pins the entry while it is read, computed and written.
    fn get_or_compute(
        &self,
        key: u64,
        len: usize,
        backend: &dyn Backend,
        backend_tag: &str,
        compute: impl FnOnce() -> Result<Vec<f32>>,
    ) -> Result<Vec<f32>> {
        let _cache_lease = self
            .path(key)
            .and_then(|path| self.access.map(|access| access(&path)));
        if let Some(path) = self.path(key)
            && let Some(cached) = read_cache(&path, len)
        {
            if let Some(used) = self.used {
                used(&path);
            }
            return Ok(cached);
        }
        let out = compute()?;
        // A backend that moved to the CPU during the run (a GPU fault) made
        // a mixed result, which is neither the GPU's nor the CPU's.
        let same_backend = backend.cache_tag() == backend_tag;
        if let Some(path) = self.path(key).filter(|_| same_backend) {
            // A cache that cannot be written only costs the next run time.
            let _ = write_cache(&path, &out);
        }
        Ok(out)
    }
}

/// Values in 0 … 1 rounded to f16, as the cache stores them, so a cached
/// and a fresh result are the same bytes.
fn round_to_cache(values: &mut [f32]) {
    for v in values {
        *v = half::f16::from_f32(v.clamp(0.0, 1.0)).to_f32();
    }
}

/// The MatchFilter mosaic denoiser.
pub struct MatchFilter {
    backend: Box<dyn Backend>,
    cache: ResultCache,
}

impl MatchFilter {
    pub fn new(backend: Box<dyn Backend>, cache_dir: Option<PathBuf>) -> Self {
        Self {
            backend,
            cache: ResultCache::new(cache_dir),
        }
    }

    /// Notifies the cache owner of a hit for its least-recently-used policy.
    pub fn with_cache_use_observer(mut self, used: fn(&Path)) -> Self {
        self.cache.used = Some(used);
        self
    }

    /// Pins this result while it is read or computed/published. The owner
    /// releases its pin when the returned lease is dropped.
    pub fn with_cache_access(mut self, access: CacheAccess) -> Self {
        self.cache.access = Some(access);
        self
    }

    /// Core ML with the model package at `package` (macOS).
    #[cfg(target_os = "macos")]
    pub fn core_ml(package: &Path, cache_dir: Option<PathBuf>) -> Result<Self> {
        Ok(Self::new(
            Box::new(coreml::CoreMl::load(package)?),
            cache_dir,
        ))
    }

    /// Core ML with the mixed-precision package at `package` (AI Denoise
    /// version 3): GPU only, where it is fastest (the Neural Engine runs it
    /// 4× slower); its results are cached apart from the first package's.
    #[cfg(target_os = "macos")]
    pub fn core_ml_mixed(package: &Path, cache_dir: Option<PathBuf>) -> Result<Self> {
        Ok(Self::new(
            Box::new(coreml::CoreMl::load_tagged(
                package,
                coreml::ComputeUnits::CpuAndGpu,
                "coreml-mixed",
            )?),
            cache_dir,
        ))
    }

    /// ONNX Runtime with the model at `model` (the runtime must be loaded).
    pub fn onnx(model: &Path, cache_dir: Option<PathBuf>) -> Result<Self> {
        Self::onnx_reserved(model, cache_dir, None)
    }

    /// Loads the Full network with the caller's GPU check reservation.
    pub fn onnx_reserved(
        model: &Path,
        cache_dir: Option<PathBuf>,
        reservation: Option<rawtonic_onnx::CheckReservation>,
    ) -> Result<Self> {
        Ok(Self::new(
            Box::new(onnx::Onnx::load(model, reservation)?),
            cache_dir,
        ))
    }

    /// AI Denoise's Fast network (`FAST_ONNX_MODEL`) on ONNX Runtime, on
    /// every platform; its results are cached apart from MatchFilter's.
    pub fn fast_onnx(model: &Path, cache_dir: Option<PathBuf>) -> Result<Self> {
        Ok(Self::new(
            Box::new(onnx::Onnx::load_fast(model)?),
            cache_dir,
        ))
    }
}

impl MosaicDenoiser for MatchFilter {
    /// The network and backend, as in the result cache's key.
    fn result_identity(&self) -> String {
        format!("{} {}", self.backend.model_id(), self.backend.cache_tag())
    }

    fn denoise(
        &self,
        mosaic: &[f32],
        width: usize,
        height: usize,
        pattern: [u8; 4],
    ) -> Result<Vec<f32>> {
        self.denoise_scaled(mosaic, width, height, pattern, 1.0)
    }

    fn denoise_scaled(
        &self,
        mosaic: &[f32],
        width: usize,
        height: usize,
        pattern: [u8; 4],
        noise_scale: f32,
    ) -> Result<Vec<f32>> {
        self.denoise_reporting(mosaic, width, height, pattern, noise_scale, &|_, _| {})
    }

    fn denoise_reporting(
        &self,
        mosaic: &[f32],
        width: usize,
        height: usize,
        pattern: [u8; 4],
        noise_scale: f32,
        progress: &(dyn Fn(usize, usize) + Sync),
    ) -> Result<Vec<f32>> {
        self.denoise_observed(
            mosaic,
            width,
            height,
            pattern,
            noise_scale,
            progress,
            &|| {},
        )
    }

    fn uses_cuda(&self) -> bool {
        self.backend.uses_cuda()
    }

    fn denoise_observed(
        &self,
        mosaic: &[f32],
        width: usize,
        height: usize,
        pattern: [u8; 4],
        noise_scale: f32,
        progress: &(dyn Fn(usize, usize) + Sync),
        before_cpu: &dyn Fn(),
    ) -> Result<Vec<f32>> {
        ensure!(
            noise_scale.is_finite() && noise_scale > 0.0,
            "noise scale {noise_scale}"
        );
        let backend_tag = self.backend.cache_tag();
        let key = cache_key(
            self.backend.model_id(),
            &cache_tag(&backend_tag, noise_scale),
            mosaic,
            width,
            height,
            pattern,
        );
        self.cache.get_or_compute(
            key,
            mosaic.len(),
            self.backend.as_ref(),
            &backend_tag,
            || {
                let started = std::time::Instant::now();
                let planes = tiles::pack(mosaic, width, height, pattern);
                let profile = noise::estimate(&planes)?;
                let denoised = tiles::run(
                    &planes,
                    &profile,
                    self.backend.as_ref(),
                    noise_scale,
                    progress,
                    before_cpu,
                )?;
                let mut out = tiles::unpack(&denoised, width, height, pattern);
                round_to_cache(&mut out);
                // "MatchFilter:" as before (QA scripts read the noise profile there).
                let label = match self.backend.model_id() {
                    MODEL_ID => "MatchFilter",
                    _ => "Fast AI Denoise",
                };
                eprintln!(
                    "{label}: {width}x{height} in {:.1} s, noise (shot, read) {:?} ×{noise_scale}",
                    started.elapsed().as_secs_f32(),
                    profile.channels
                );
                Ok(out)
            },
        )
    }
}

/// AI Denoise's X-Trans network (`XTRANS_ONNX_MODEL`): denoises X-Trans
/// mosaics only (`MosaicDenoiser::denoise_xtrans`), with the blind
/// estimate of `noise::estimate_xtrans` and MatchFilter's noise-scale
/// contract (`sqrt(shot · x + read) × scale`), so the slider's mapping
/// carries over. Results are rounded to f16 and cached as MatchFilter's,
/// under their own model id.
pub struct XTransNet {
    backend: Box<dyn Backend>,
    cache: ResultCache,
}

impl XTransNet {
    pub fn new(backend: Box<dyn Backend>, cache_dir: Option<PathBuf>) -> Self {
        Self {
            backend,
            cache: ResultCache::new(cache_dir),
        }
    }

    /// ONNX Runtime with the model at `model` (the runtime must be loaded).
    pub fn onnx(model: &Path, cache_dir: Option<PathBuf>) -> Result<Self> {
        Ok(Self::new(
            Box::new(onnx::Onnx::load_xtrans(model)?),
            cache_dir,
        ))
    }

    /// `MatchFilter::with_cache_use_observer`.
    pub fn with_cache_use_observer(mut self, used: fn(&Path)) -> Self {
        self.cache.used = Some(used);
        self
    }

    /// `MatchFilter::with_cache_access`.
    pub fn with_cache_access(mut self, access: CacheAccess) -> Self {
        self.cache.access = Some(access);
        self
    }
}

impl MosaicDenoiser for XTransNet {
    /// The network and backend, as in the result cache's key.
    fn result_identity(&self) -> String {
        format!("{} {}", self.backend.model_id(), self.backend.cache_tag())
    }

    fn denoise(&self, _: &[f32], _: usize, _: usize, _: [u8; 4]) -> Result<Vec<f32>> {
        anyhow::bail!("the X-Trans AI Denoise network denoises X-Trans mosaics only")
    }

    fn denoise_xtrans(
        &self,
        mosaic: &[f32],
        width: usize,
        height: usize,
        pattern: &[[u8; 6]; 6],
        noise_scale: f32,
        progress: &(dyn Fn(usize, usize) + Sync),
    ) -> Option<Result<Vec<f32>>> {
        Some(self.denoise_xtrans_inner(mosaic, width, height, pattern, noise_scale, progress))
    }
}

impl XTransNet {
    fn denoise_xtrans_inner(
        &self,
        mosaic: &[f32],
        width: usize,
        height: usize,
        pattern: &[[u8; 6]; 6],
        noise_scale: f32,
        progress: &(dyn Fn(usize, usize) + Sync),
    ) -> Result<Vec<f32>> {
        ensure!(
            noise_scale.is_finite() && noise_scale > 0.0,
            "noise scale {noise_scale}"
        );
        let origin = xtrans::phase(pattern).context("not an X-Trans layout")?;
        let rows = pattern.map(|row| {
            row.iter()
                .enumerate()
                .fold(0u64, |word, (i, &c)| word | (c as u64) << (8 * i))
        });
        let backend_tag = self.backend.cache_tag();
        let key = cache_key_of(
            self.backend.model_id(),
            &cache_tag(&backend_tag, noise_scale),
            mosaic,
            width,
            height,
            &rows,
        );
        self.cache
            .get_or_compute(key, mosaic.len(), self.backend.as_ref(), &backend_tag, || {
                let started = std::time::Instant::now();
                let profile = noise::estimate_xtrans(mosaic, width, height, origin);
                let mut out = xtrans::run(
                    mosaic,
                    width,
                    height,
                    pattern,
                    &profile,
                    self.backend.as_ref(),
                    noise_scale,
                    progress,
                )?;
                round_to_cache(&mut out);
                eprintln!(
                    "X-Trans AI Denoise: {width}x{height} in {:.1} s, noise (shot, read) {:?} ×{noise_scale}",
                    started.elapsed().as_secs_f32(),
                    profile.channels[0]
                );
                Ok(out)
            })
    }
}

/// The backend's cache tag (`Backend::cache_tag`) and, beside scale 1 (the keys results were
/// cached under before scales), the noise scale.
fn cache_tag(backend_tag: &str, noise_scale: f32) -> String {
    let mut tag = backend_tag.to_string();
    if noise_scale != 1.0 {
        tag.push_str(&format!("|noise×{noise_scale}"));
    }
    tag
}

/// FNV-1a over the samples' bits and the layout (stable across builds).
fn cache_key(
    model_id: &str,
    tag: &str,
    mosaic: &[f32],
    width: usize,
    height: usize,
    pattern: [u8; 4],
) -> u64 {
    cache_key_of(
        model_id,
        tag,
        mosaic,
        width,
        height,
        &[u32::from_le_bytes(pattern) as u64],
    )
}

/// `cache_key` with the layout as words (Bayer: one, X-Trans: one per row).
fn cache_key_of(
    model_id: &str,
    tag: &str,
    mosaic: &[f32],
    width: usize,
    height: usize,
    layout: &[u64],
) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |word: u64| {
        hash ^= word;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    for b in model_id.bytes().chain(tag.bytes()) {
        eat(b as u64);
    }
    eat(width as u64);
    eat(height as u64);
    for &word in layout {
        eat(word);
    }
    for pair in mosaic.chunks(2) {
        let lo = pair[0].to_bits() as u64;
        let hi = pair.get(1).map_or(0, |v| v.to_bits() as u64);
        eat(lo | (hi << 32));
    }
    hash
}

/// A cached result, `None` when missing or unusable: of another length, or
/// with non-finite values (written before NaN tiles were refused).
fn read_cache(path: &Path, len: usize) -> Option<Vec<f32>> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() != len * 2 {
        return None;
    }
    let values: Vec<f32> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| half::f16::from_le_bytes(b).to_f32())
        .collect();
    values.iter().all(|v| v.is_finite()).then_some(values)
}

/// A temporary file of its own beside the target (the app and the CLI share
/// the cache), then a rename.
fn write_cache(path: &Path, values: &[f32]) -> Result<()> {
    let dir = path.parent().context("cache path without a folder")?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::Builder::new()
        .prefix(".denoise-")
        .suffix(".partial")
        .tempfile_in(dir)?;
    let mut bytes = Vec::with_capacity(values.len() * 2);
    for &v in values {
        bytes.extend_from_slice(&half::f16::from_f32(v).to_le_bytes());
    }
    file.write_all(&bytes)?;
    rawtonic_fs::sync_file(file.as_file())?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns each tile's first four planes unchanged.
    struct Identity;

    impl Backend for Identity {
        fn run(&self, input: &[f32]) -> Result<Vec<f32>> {
            Ok(input[..4 * TILE * TILE].to_vec())
        }
    }

    fn noisy_mosaic(width: usize, height: usize) -> Vec<f32> {
        let mut seed = 12345u64;
        (0..width * height)
            .map(|i| {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let noise = ((seed >> 33) as f32 / (1u64 << 31) as f32 - 0.5) * 0.02;
                0.1 + 0.3 * ((i % width) as f32 / width as f32) + noise
            })
            .collect()
    }

    /// Bayer results stay cached under the keys earlier builds wrote.
    #[test]
    fn bayer_cache_keys_are_unchanged() {
        let mosaic = noisy_mosaic(30, 20);
        let key = cache_key(MODEL_ID, "", &mosaic, 30, 20, [0, 1, 1, 2]);
        let scaled = cache_key(FAST_MODEL_ID, "|noise×0.955", &mosaic, 30, 20, [1, 0, 2, 1]);
        assert_eq!(
            (key, scaled),
            (0x8ccf_e906_e3d4_bd50, 0x9c5f_99c4_d716_fe55)
        );
    }

    #[test]
    fn cache_owner_lease_covers_inference_hits_and_is_released() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ACTIVE: AtomicUsize = AtomicUsize::new(0);
        static HITS: AtomicUsize = AtomicUsize::new(0);
        struct Lease;
        impl Drop for Lease {
            fn drop(&mut self) {
                ACTIVE.fetch_sub(1, Ordering::SeqCst);
            }
        }
        fn access(_: &Path) -> Box<dyn Send> {
            ACTIVE.fetch_add(1, Ordering::SeqCst);
            Box::new(Lease)
        }
        fn used(_: &Path) {
            assert_eq!(ACTIVE.load(Ordering::SeqCst), 1);
            HITS.fetch_add(1, Ordering::SeqCst);
        }
        struct CheckedIdentity;
        impl Backend for CheckedIdentity {
            fn run(&self, input: &[f32]) -> Result<Vec<f32>> {
                assert_eq!(ACTIVE.load(Ordering::SeqCst), 1);
                Ok(input[..4 * TILE * TILE].to_vec())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let filter = MatchFilter::new(Box::new(CheckedIdentity), Some(dir.path().to_path_buf()))
            .with_cache_access(access)
            .with_cache_use_observer(used);
        let input = noisy_mosaic(300, 200);
        let first = filter.denoise(&input, 300, 200, [0, 1, 1, 2]).unwrap();
        assert_eq!(ACTIVE.load(Ordering::SeqCst), 0);
        let cached = filter.denoise(&input, 300, 200, [0, 1, 1, 2]).unwrap();
        assert_eq!(first, cached);
        assert_eq!(ACTIVE.load(Ordering::SeqCst), 0);
        assert_eq!(HITS.load(Ordering::SeqCst), 1);
    }

    /// Returns NaN, as a faulting GPU can without an error.
    struct Faulty;

    impl Backend for Faulty {
        fn run(&self, _: &[f32]) -> Result<Vec<f32>> {
            Ok(vec![f32::NAN; 4 * TILE * TILE])
        }
    }

    #[test]
    fn non_finite_network_output_is_an_error_and_not_cached() {
        let (w, h) = (300, 200);
        let dir = tempfile::tempdir().unwrap();
        let filter = MatchFilter::new(Box::new(Faulty), Some(dir.path().to_path_buf()));
        let error = filter
            .denoise(&noisy_mosaic(w, h), w, h, [0, 1, 1, 2])
            .unwrap_err();
        assert!(format!("{error:#}").contains("non-finite"), "{error:#}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// Identity on a "GPU" that moves to the CPU after its first tile, as
    /// rawtonic-onnx does after a failed run.
    struct FallsBack(std::sync::atomic::AtomicUsize);

    impl Backend for FallsBack {
        fn run(&self, input: &[f32]) -> Result<Vec<f32>> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(input[..4 * TILE * TILE].to_vec())
        }

        fn cache_tag(&self) -> String {
            match self.0.load(std::sync::atomic::Ordering::SeqCst) {
                0 => "webgpu".to_string(),
                _ => String::new(),
            }
        }
    }

    #[test]
    fn a_result_from_a_backend_that_changed_during_the_run_is_not_cached() {
        let (w, h) = (300, 200);
        let mosaic = noisy_mosaic(w, h);
        let dir = tempfile::tempdir().unwrap();
        let filter = MatchFilter::new(
            Box::new(FallsBack(Default::default())),
            Some(dir.path().to_path_buf()),
        );
        filter.denoise(&mosaic, w, h, [0, 1, 1, 2]).unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        // Now on the CPU from the start: cached.
        filter.denoise(&mosaic, w, h, [0, 1, 1, 2]).unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_cached_result_with_nan_is_computed_again() {
        let (w, h) = (300, 200);
        let mosaic = noisy_mosaic(w, h);
        let dir = tempfile::tempdir().unwrap();
        let filter = MatchFilter::new(Box::new(Identity), Some(dir.path().to_path_buf()));
        let first = filter.denoise(&mosaic, w, h, [0, 1, 1, 2]).unwrap();
        let cached = fs::read_dir(dir.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        // As an earlier build cached a faulty GPU's tile.
        let mut bytes = fs::read(&cached).unwrap();
        bytes[..2].copy_from_slice(&half::f16::NAN.to_le_bytes());
        fs::write(&cached, &bytes).unwrap();
        let again = filter.denoise(&mosaic, w, h, [0, 1, 1, 2]).unwrap();
        assert_eq!(again, first);
        assert_eq!(read_cache(&cached, mosaic.len()).unwrap(), first);
    }

    #[test]
    fn cache_writes_leave_other_writers_staging_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("00000000000000ab.f16");
        // The name every writer used before: another process mid-write.
        let other = path.with_extension("f16.partial");
        fs::write(&other, b"other writer").unwrap();
        write_cache(&path, &[0.25, 0.5]).unwrap();
        assert_eq!(read_cache(&path, 2).unwrap(), [0.25, 0.5]);
        assert_eq!(fs::read(&other).unwrap(), b"other writer");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn an_identity_network_returns_the_mosaic_and_the_cache_matches() {
        let (w, h) = (700, 530); // tiles do not divide the planes evenly
        let mosaic = noisy_mosaic(w, h);
        let dir = tempfile::tempdir().unwrap();
        let filter = MatchFilter::new(Box::new(Identity), Some(dir.path().to_path_buf()));
        for pattern in [[0, 1, 1, 2], [1, 0, 2, 1], [2, 1, 1, 0], [1, 2, 0, 1]] {
            let out = filter.denoise(&mosaic, w, h, pattern).unwrap();
            for (a, b) in out.iter().zip(&mosaic) {
                assert!((a - b).abs() < 1e-3, "{a} vs {b} for {pattern:?}");
            }
            let again = filter.denoise(&mosaic, w, h, pattern).unwrap();
            assert_eq!(out, again, "the cached result equals the fresh one");
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 4);
    }

    #[test]
    fn progress_is_reported_once_per_tile_and_changes_nothing() {
        let (w, h) = (700, 530);
        let mosaic = noisy_mosaic(w, h);
        let filter = MatchFilter::new(Box::new(Identity), None);
        let heard = std::sync::Mutex::new(Vec::new());
        let reported = filter
            .denoise_reporting(&mosaic, w, h, [0, 1, 1, 2], 1.0, &|done, total| {
                heard.lock().unwrap().push((done, total))
            })
            .unwrap();
        assert_eq!(
            reported,
            filter.denoise(&mosaic, w, h, [0, 1, 1, 2]).unwrap()
        );
        let heard = heard.into_inner().unwrap();
        // 350 × 265 planes in 240 px tile cores: 2 × 2 tiles.
        let core = TILE - 2 * HALO;
        let tiles = 265usize.div_ceil(core) * 350usize.div_ceil(core);
        assert_eq!(heard, (1..=tiles).map(|i| (i, tiles)).collect::<Vec<_>>());
    }

    /// `Identity` on 400 px tiles.
    struct WideIdentity;

    impl Backend for WideIdentity {
        fn run(&self, input: &[f32]) -> Result<Vec<f32>> {
            Ok(input[..4 * 400 * 400].to_vec())
        }

        fn tile(&self) -> usize {
            400
        }
    }

    #[test]
    fn the_tile_is_the_backends_and_noise_scales_cache_apart() {
        let (w, h) = (900, 620);
        let mosaic = noisy_mosaic(w, h);
        let dir = tempfile::tempdir().unwrap();
        let filter = MatchFilter::new(Box::new(WideIdentity), Some(dir.path().to_path_buf()));
        let plain = filter.denoise(&mosaic, w, h, [0, 1, 1, 2]).unwrap();
        for (a, b) in plain.iter().zip(&mosaic) {
            assert!((a - b).abs() < 1e-3, "{a} vs {b}");
        }
        let scaled = filter
            .denoise_scaled(&mosaic, w, h, [0, 1, 1, 2], 0.8)
            .unwrap();
        assert_eq!(
            plain, scaled,
            "an identity network ignores the noise planes"
        );
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            2,
            "one cache file per scale"
        );
        assert!(
            filter
                .denoise_scaled(&mosaic, w, h, [0, 1, 1, 2], 0.0)
                .is_err()
        );
    }
    /// `Identity` on the Fast network's tiles, under another model id.
    struct FastIdentity;

    impl Backend for FastIdentity {
        fn run(&self, input: &[f32]) -> Result<Vec<f32>> {
            Ok(input[..4 * FAST_TILE * FAST_TILE].to_vec())
        }

        fn tile(&self) -> usize {
            FAST_TILE
        }

        fn halo(&self) -> usize {
            FAST_HALO
        }

        fn model_id(&self) -> &'static str {
            FAST_MODEL_ID
        }
    }

    #[test]
    fn another_model_uses_its_own_halo_and_caches_apart() {
        let (w, h) = (1300, 950);
        let mosaic = noisy_mosaic(w, h);
        let dir = tempfile::tempdir().unwrap();
        let cache = Some(dir.path().to_path_buf());
        let full = MatchFilter::new(Box::new(Identity), cache.clone());
        let fast = MatchFilter::new(Box::new(FastIdentity), cache);
        let heard = std::sync::Mutex::new(Vec::new());
        let out = fast
            .denoise_reporting(&mosaic, w, h, [0, 1, 1, 2], 1.0, &|done, total| {
                heard.lock().unwrap().push((done, total))
            })
            .unwrap();
        for (a, b) in out.iter().zip(&mosaic) {
            assert!((a - b).abs() < 1e-3, "{a} vs {b}");
        }
        // 650 × 475 planes in 448 px cores: 2 × 2 tiles (MatchFilter's
        // 240 px cores would take 3 × 2).
        assert_eq!(heard.into_inner().unwrap().last(), Some(&(4, 4)));
        full.denoise(&mosaic, w, h, [0, 1, 1, 2]).unwrap();
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            2,
            "one cache file per model"
        );
    }
}

#[cfg(test)]
mod xtrans_tests {
    use super::*;

    /// Returns each tile's samples unchanged, on small tiles.
    struct XIdentity;

    impl Backend for XIdentity {
        fn run(&self, input: &[f32]) -> Result<Vec<f32>> {
            Ok(input[..96 * 96].to_vec())
        }

        fn tile(&self) -> usize {
            96
        }

        fn halo(&self) -> usize {
            12
        }

        fn model_id(&self) -> &'static str {
            XTRANS_MODEL_ID
        }
    }

    fn shifted(dy: usize, dx: usize) -> [[u8; 6]; 6] {
        std::array::from_fn(|y| {
            std::array::from_fn(|x| xtrans::CANONICAL[(y + 6 - dy) % 6][(x + 6 - dx) % 6])
        })
    }

    #[test]
    fn the_x_trans_network_round_trips_caches_by_phase_and_refuses_bayer() {
        let (w, h) = (250, 170);
        let mut seed = 5u64;
        let mosaic: Vec<f32> = (0..w * h)
            .map(|i| {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                0.05 + 0.4 * ((i % w) as f32 / w as f32)
                    + ((seed >> 40) as f32 / (1u64 << 24) as f32) * 0.01
            })
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let net = XTransNet::new(Box::new(XIdentity), Some(dir.path().to_path_buf()));
        let quiet = |_: usize, _: usize| {};
        let pattern = shifted(2, 3);
        let out = net
            .denoise_xtrans(&mosaic, w, h, &pattern, 0.955, &quiet)
            .unwrap()
            .unwrap();
        for (a, b) in out.iter().zip(&mosaic) {
            assert!((a - b).abs() < 1e-3, "{a} vs {b}");
            assert_eq!(*a, half::f16::from_f32(*a).to_f32(), "f16 as cached");
        }
        let cached = net
            .denoise_xtrans(&mosaic, w, h, &pattern, 0.955, &quiet)
            .unwrap()
            .unwrap();
        assert_eq!(out, cached, "the cached result equals the fresh one");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        // Another phase of the same samples is another result.
        net.denoise_xtrans(&mosaic, w, h, &shifted(0, 1), 0.955, &quiet)
            .unwrap()
            .unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        assert!(net.denoise(&mosaic, w, h, [0, 1, 1, 2]).is_err());
        assert!(
            net.denoise_xtrans(&mosaic, w, h, &[[1; 6]; 6], 1.0, &quiet)
                .unwrap()
                .is_err(),
            "not an X-Trans layout"
        );
        // MatchFilter has no X-Trans path: the decoder skips it.
        let bayer = MatchFilter::new(Box::new(XIdentity), None);
        assert!(
            bayer
                .denoise_xtrans(&mosaic, w, h, &pattern, 1.0, &quiet)
                .is_none()
        );
    }
}

#[cfg(all(test, target_os = "macos"))]
mod core_ml_tests {
    use super::*;

    fn read_f32(path: &Path) -> Vec<f32> {
        fs::read(path)
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&b| f32::from_le_bytes(b))
            .collect()
    }

    /// The Core ML backend gives the reference output (coremltools in
    /// Python) for a reference tile: `$NLMF_PACKAGE` (the .mlpackage) and
    /// `$NLMF_TILE_DIR` with `input.f32` / `output.f32`.
    #[test]
    #[ignore = "needs NLMF_PACKAGE and NLMF_TILE_DIR"]
    fn core_ml_matches_the_reference_tile() {
        let package = PathBuf::from(std::env::var("NLMF_PACKAGE").unwrap());
        let dir = PathBuf::from(std::env::var("NLMF_TILE_DIR").unwrap());
        let backend = coreml::CoreMl::load(&package).unwrap();
        let input = read_f32(&dir.join("input.f32"));
        let expected = read_f32(&dir.join("output.f32"));
        let started = std::time::Instant::now();
        let got = backend.run(&input).unwrap();
        let t = started.elapsed();
        let worst = got
            .iter()
            .zip(&expected)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        eprintln!("max |difference| {worst:.2e}, {t:?}");
        assert!(worst < 2e-3, "max difference {worst}");
    }
}
