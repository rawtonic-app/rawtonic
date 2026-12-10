//! Idle compiles in a helper process (G76/WCC11).
//!
//! A driver compile is one call that cannot be stopped midway. On AMD's
//! Windows Vulkan driver (the only one with a compile limit) a display
//! variant takes 25–60 s, so an edit that needed another variant than the
//! idle compile running waited for it to end before its own could start:
//! 17–39 s in the first 90 s after opening a photo on a Radeon 680M
//! (G76/WSMOKE14). Here the idle compile runs in a helper process (the app
//! started again in a headless mode, `set_idle_compile_helper`) that
//! compiles the one pipeline into a pipeline cache of its own and exits.
//! The moment a compile waits for the compile slot (`slot_wanted`), or an
//! export for the compiles to end while no frame or export waits for the
//! helper's job (`IdleCompiles::helper_stops`), the helper is killed, which
//! frees its memory at once, and
//! the job goes back to the front of its queue for the next idle time.
//! When it finishes, the app compiles the same pipeline through the cache
//! the helper left (`pipeline_cache::foreign`), which the driver answers
//! without compiling (a variant another processor compiled: 140 ms on the
//! 680M, probe round 15). The helper starts from the app's own cache data
//! (`pipeline_cache::seed`), so its cache holds the app's pipelines and the
//! new one, and the app keeps it as its own cache file
//! (`pipeline_cache::adopt`): the next launch finds the variant there when
//! the driver's cache was cleared (G76/HCF; our file alone answered across
//! processes in 80 ms on the 680M, probe round 19). Small pipelines compile
//! in the app beside a helper (`CompileWeight`: a photo opened meanwhile);
//! a helper's cache seeded before one lacks it, so the app then runs the
//! helper once more from its cache of now, which the driver's own cache
//! answers, and keeps that one (`IdleCompiles::keep`).
//!
//! A frame whose features the running job covers still waits for it
//! (`IdleCompiles::covering`): its own compile would be that variant
//! (`export_display_features`), so the wait is its own first compile, part
//! of it already done.
//!
//! Without a helper (tests, the CLI, a cache that cannot be opened, a
//! helper that failed once) idle compiles run in this process as before.

use super::idle_compiles::{IdleJob, IdleTarget};
use super::*;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Starts the helper process for job `job` (`IdleJob::arg`) writing its
/// pipeline cache into the folder given.
pub type IdleCompileHelper =
    Box<dyn Fn(&str, &Path) -> std::io::Result<std::process::Child> + Send + Sync>;

static HELPER: std::sync::OnceLock<IdleCompileHelper> = std::sync::OnceLock::new();
/// Set after a helper failed: idle compiles run in this process from then on.
static UNAVAILABLE: AtomicBool = AtomicBool::new(false);

/// What a helper that failed writes into its folder: why.
pub const HELPER_ERROR_FILE: &str = "error.txt";
/// What a helper that compiled writes into its folder: how long the driver
/// compile took, in seconds (the rest of its time is its start).
pub(super) const HELPER_COMPILE_FILE: &str = "compile-seconds.txt";
/// How often the helper is looked at.
const POLL: Duration = Duration::from_millis(50);
/// A helper still compiling after this is stopped (the longest planned
/// variant took ~60 s on the 680M; a driver hang must not hold the slot).
const LIMIT: Duration = Duration::from_secs(600);

/// A helper still running after this compiles cold: one the driver's or
/// our pipeline cache answers ends in 0.5–1.0 s on a Radeon 680M
/// (G76/WHCF, WCOLD2 run C), a cold one takes 25–60 s and commits about
/// 4.4 GB on the way.
const COLD: Duration = Duration::from_secs(2);
/// How often the app gives memory back again while a helper compiles cold:
/// a photo opened during the compile fills the caches again (the app held
/// about 2.4 GB beside the start helper when a photo was opened at once,
/// 6.8 GB together on a Radeon 680M; G76/WCOLD2B run 3).
const COLD_AGAIN: Duration = Duration::from_secs(10);

/// What the app gives back when a helper turns out to compile cold
/// (`set_on_cold_helper_compile`).
static ON_COLD: std::sync::OnceLock<Box<dyn Fn(u32) + Send + Sync>> = std::sync::OnceLock::new();

/// Sets what the app does once a helper turns out to compile cold (`COLD`)
/// and every `COLD_AGAIN` while it still runs:
/// give back memory that is only worth its reload beside a compile of
/// 4.4 GB, not beside one the cache answers in half a second (the AI
/// models: with them loaded and the masking tools in use, the app held
/// 3.8 GB beside a helper on a Radeon 680M, 8.25 GB together;
/// G76/WSMOKE20). It gets the helper's process id (what the helper holds
/// already counts towards its peak). Once per process.
pub fn set_on_cold_helper_compile(release: Box<dyn Fn(u32) + Send + Sync>) {
    if ON_COLD.set(release).is_err() {
        log::warn!("GPU idle compiles: the cold-compile release was already set");
    }
}

/// Helpers stopped and helpers that compiled their job (tests).
#[cfg(test)]
pub(super) static STOPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
pub(super) static DONE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Helper caches the app kept as its own (tests).
#[cfg(test)]
pub(super) static ADOPTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

thread_local! {
    /// The cache a finished helper left, while this thread compiles the
    /// same pipeline through it (`create_compute_pipeline`).
    pub(super) static HELPER_CACHE: std::cell::RefCell<Option<wgpu::PipelineCache>> =
        const { std::cell::RefCell::new(None) };
}

/// Pipelines the app compiled into its own cache beside idle helpers (the
/// small ones, `CompileWeight`): a helper's cache seeded before one lacks
/// it, so the app must not take that cache for its own (`kept`).
static CACHE_ADDITIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Notes a pipeline compiled into the app's own cache (`CACHE_ADDITIONS`).
pub(super) fn cache_added() {
    CACHE_ADDITIONS.fetch_add(1, Ordering::SeqCst);
}

/// `CACHE_ADDITIONS` now.
pub(super) fn cache_additions() -> u64 {
    CACHE_ADDITIONS.load(Ordering::SeqCst)
}

/// Whether idle compiles run in helper processes now (a helper is set and
/// none failed): an export or a compile that needs the slot then stops one
/// at once, so nothing has to keep them from starting ahead of an export.
pub fn idle_compiles_in_helpers() -> bool {
    HELPER.get().is_some() && !UNAVAILABLE.load(Ordering::Relaxed)
}

/// Sets how idle compiles start their helper process; once per process.
/// Used only under a compile limit (idle compiles run nowhere else).
pub fn set_idle_compile_helper(helper: IdleCompileHelper) {
    if HELPER.set(helper).is_err() {
        log::warn!("GPU idle compiles: the helper was already set");
    }
}

/// How an idle compile through a helper ended.
pub(super) enum Helped {
    /// The helper compiled it; compile it here through this cache. `seeded`:
    /// the helper started from the app's cache data, so this cache holds
    /// the app's pipelines of then too (`pipeline_cache::adopt`); `mark`:
    /// `cache_additions` then.
    Compiled {
        cache: wgpu::PipelineCache,
        seeded: bool,
        mark: u64,
    },
    /// Stopped for a compile or export that waits for the slot, or because
    /// the idle compiles end.
    Stopped,
    /// No helper (or it failed): compile it in this process.
    Unavailable,
}

impl IdleJob {
    /// The job as the helper's argument (`IdleJob::parse`).
    pub(super) fn arg(self) -> String {
        match self {
            IdleJob::Display(features) => format!("display:{features}"),
            IdleJob::LayerSums(features) => format!("layer-sums:{features}"),
        }
    }

    fn parse(arg: &str) -> Option<Self> {
        let (kind, features) = arg.split_once(':')?;
        let features: usize = features.parse().ok()?;
        if features >= PREVIEW_PIPELINE_COUNT {
            return None;
        }
        match kind {
            "display" => Some(IdleJob::Display(features)),
            "layer-sums" => Some(IdleJob::LayerSums(features)),
            _ => None,
        }
    }
}

/// Runs `job` in a helper process. `stop`: the idle compiles end.
pub(super) fn compile_in_helper(
    target: &IdleTarget,
    job: IdleJob,
    stop: impl Fn() -> bool,
) -> Helped {
    if UNAVAILABLE.load(Ordering::Relaxed) {
        return Helped::Unavailable;
    }
    let Some(helper) = HELPER.get() else {
        return Helped::Unavailable;
    };
    // The helper writes a cache file of the same name (adapter, driver and
    // build); another adapter or build would write another name.
    let Some(name) = crate::pipeline_cache::file_name_of(&target.device) else {
        return Helped::Unavailable;
    };
    // A folder of its own, made with a random name that no other process
    // can have made first (private to this user on Unix); removed when it
    // drops.
    let folder = match tempfile::Builder::new()
        .prefix("rawtonic-idle-compile-")
        .tempdir()
    {
        Ok(folder) => folder,
        Err(error) => {
            log::warn!(
                "GPU idle compiles run in the app from now on: no folder for the helper ({error})"
            );
            UNAVAILABLE.store(true, Ordering::Relaxed);
            return Helped::Unavailable;
        }
    };
    let give_up = |why: String| {
        log::warn!("GPU idle compiles run in the app from now on: {why}");
        UNAVAILABLE.store(true, Ordering::Relaxed);
        Helped::Unavailable
    };
    let mark = cache_additions();
    let seeded = crate::pipeline_cache::seed(&target.device, folder.path());
    let arg = job.arg();
    let started = Instant::now();
    let mut child = match helper(&arg, folder.path()) {
        Ok(child) => child,
        Err(error) => return give_up(format!("the helper did not start ({error})")),
    };
    log::info!(
        "GPU idle compile of {arg}: in a helper process (pid {}, +{:.2} s since start)",
        child.id(),
        since_start()
    );
    let mut released: Option<Instant> = None;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return give_up(format!("the helper could not be watched ({error})"));
            }
        }
        let wanted = slot_wanted();
        if wanted || stop() || started.elapsed() >= LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            log::info!(
                "GPU idle compile of {arg}: helper stopped after {:.2} s ({})",
                started.elapsed().as_secs_f64(),
                if wanted {
                    "a compile waits for the slot; it runs again in idle time"
                } else if stop() {
                    "idle compiles end, an export's or a frame's variant or an AI run asked for goes first, or an export waits for the compiles to end"
                } else {
                    "time limit"
                }
            );
            if !wanted && !stop() {
                UNAVAILABLE.store(true, Ordering::Relaxed);
            }
            #[cfg(test)]
            STOPS.fetch_add(1, Ordering::SeqCst);
            return Helped::Stopped;
        }
        if started.elapsed() >= COLD && released.is_none_or(|at| at.elapsed() >= COLD_AGAIN) {
            released = Some(Instant::now());
            if let Some(release) = ON_COLD.get() {
                release(child.id());
            }
        }
        std::thread::sleep(POLL);
    };
    if !status.success() {
        let why =
            std::fs::read_to_string(folder.path().join(HELPER_ERROR_FILE)).unwrap_or_default();
        return give_up(format!(
            "the helper for {arg} ended with {status}{}{}",
            if why.is_empty() { "" } else { ": " },
            why.trim()
        ));
    }
    let cache = crate::pipeline_cache::foreign(&target.device, folder.path(), &name);
    let compile = std::fs::read_to_string(folder.path().join(HELPER_COMPILE_FILE))
        .ok()
        .and_then(|seconds| seconds.trim().parse::<f64>().ok());
    // What the helper left instead, for the log.
    let found = std::fs::read_dir(folder.path())
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    drop(folder);
    match cache {
        Some(cache) => {
            #[cfg(test)]
            DONE.fetch_add(1, Ordering::SeqCst);
            log::info!(
                "GPU idle compile of {arg}: helper done after {:.2} s (its compile {}; started from the app's cache: {})",
                started.elapsed().as_secs_f64(),
                compile.map_or_else(|| "unknown".to_owned(), |s| format!("{s:.2} s")),
                if seeded { "yes" } else { "no" }
            );
            Helped::Compiled {
                cache,
                seeded,
                mark,
            }
        }
        None => give_up(format!(
            "the helper for {arg} left no pipeline cache {} (found: {})",
            name.to_string_lossy(),
            if found.is_empty() { "nothing" } else { &found }
        )),
    }
}

/// The helper process's work (the app's headless mode): starts the device
/// as the app does, compiles idle job `job` (`IdleJob::arg`) the way the
/// app's idle compiles do, into a pipeline cache in `folder` named for
/// program version `build` (the one the app opens its own cache with: the
/// app looks for that name), and writes it. `Err` says why not.
pub fn compile_in_helper_process(job: &str, folder: &Path, build: &str) -> Result<(), String> {
    let job = IdleJob::parse(job).ok_or_else(|| format!("unknown job '{job}'"))?;
    let context = GpuContext::headless_with_pipeline_cache_of(Some(folder), build)?;
    let device = Arc::clone(&context.device);
    if crate::pipeline_cache::file_name_of(&device).is_none() {
        return Err("no pipeline cache on this device".into());
    }
    let processor = GpuProcessor::for_exports(context, 64, 64)?;
    let started = Instant::now();
    let created = idle_compiles::BACKGROUND_COMPILE.with(|background| {
        background.set(true);
        let created = match job {
            IdleJob::Display(features) | IdleJob::LayerSums(features) => create_preview_pipeline(
                &device,
                &processor.preview_shader,
                Some(&processor.display_shader),
                &processor.preview_layout,
                features,
                true,
                true,
                matches!(job, IdleJob::LayerSums(_)),
                false,
            )
            .map(|_| ()),
        };
        background.set(false);
        created
    });
    created?;
    let _ = rawtonic_fs::atomic_write(
        &folder.join(HELPER_COMPILE_FILE),
        format!("{:.3}", started.elapsed().as_secs_f64()),
    );
    crate::pipeline_cache::save_now(&device)
        .map(|_| ())
        .ok_or_else(|| "the pipeline cache has no data".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_pass_to_the_helper_and_back() {
        for job in [IdleJob::Display(5238847), IdleJob::LayerSums(7327807)] {
            assert_eq!(IdleJob::parse(&job.arg()), Some(job));
        }
        // No variant has the number of variants itself.
        let beyond = format!("display:{PREVIEW_PIPELINE_COUNT}");
        for bad in ["display", "display:x", "other:1", beyond.as_str()] {
            assert_eq!(IdleJob::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn retired_deferred_job_is_rejected_before_device_start() {
        assert_eq!(
            compile_in_helper_process("deferred:17", Path::new("."), "test"),
            Err("unknown job 'deferred:17'".into())
        );
    }
}
