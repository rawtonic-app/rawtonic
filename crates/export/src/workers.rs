//! How many photos a batch export renders at once, for the app's export
//! queue and the CLI alike, and the thread pools they run in.

// Only the standalone CLI opts in, before loading or preparing any photos.
static LIMITED_EXPORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Bound the command's preparation work (including negative and face
/// detection inputs). During rendering each lane uses its own private pool.
/// Call once, before the first Rayon use in the export command.
pub fn limit_cli_threads(limit: u16) -> Result<(), rayon::ThreadPoolBuildError> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(usize::from(limit).clamp(1, available_cores()))
        .stack_size(rawtonic_runtime::RENDER_STACK_SIZE)
        .build_global()?;
    LIMITED_EXPORT.store(true, std::sync::atomic::Ordering::Release);
    Ok(())
}

pub(crate) fn limited_export() -> bool {
    LIMITED_EXPORT.load(std::sync::atomic::Ordering::Acquire)
}

/// Export workers at most. The GPU renders one photo at a time and is the
/// slowest stage; four keep it busy while they load, upload and encode the
/// other photos. Measured on 20 RAWs with two recipes (M5 Pro): 4 workers
/// 23.5 s, 6 23.7 s, 8 26.1 s; with one render for both recipes 4 workers
/// 16.4 s, 6 18.6 s, 8 19.1 s (notes: parity-gaps/G43, F10).
pub const MAX_EXPORT_WORKERS: usize = 4;
/// Memory an export worker takes, measured: four workers on 24–45 MP RAWs
/// with two recipes peaked 7.8 GB above the app's footprint before the
/// export.
pub const EXPORT_WORKER_BYTES: u64 = 2 << 30;

/// Free memory a batch export leaves: the app's queue starts no further
/// photo below it, and the workers are counted on the memory above it. The
/// editor and other apps go on using memory while an export runs: counted
/// on all the free memory, a Radeon 680M laptop (shared graphics memory,
/// 7.9 GB free) ran 3 workers, the app grew 1.15 -> 5.9 GB exporting 16-bit
/// TIFFs alone and to 7.2 GB (7.8 with its webview) when Develop opened a
/// photo meanwhile; 2 workers there take 1.25-1.5 GB less for 0-8 % more
/// export time (notes: parity-gaps/G76, MEM8).
pub const EXPORT_MEMORY_RESERVE: u64 = 2 << 30;

/// The workers for `photos` photos on `cores` cores with `available` bytes
/// of free memory: one for a single photo, else as many as the cores and
/// the memory above `EXPORT_MEMORY_RESERVE` allow, at least one and at most
/// `MAX_EXPORT_WORKERS`.
pub fn export_workers(photos: usize, cores: usize, available: u64) -> usize {
    if photos <= 1 {
        return 1;
    }
    let by_memory =
        usize::try_from(available.saturating_sub(EXPORT_MEMORY_RESERVE) / EXPORT_WORKER_BYTES)
            .unwrap_or(usize::MAX);
    cores.min(by_memory).clamp(1, MAX_EXPORT_WORKERS)
}

/// The available cores, 1 when unknown.
pub fn available_cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// One thread pool per worker, never one shared: a pool thread holding the
/// GPU processor that waits for its parallel work may meanwhile run other
/// jobs of its pool, which would be another photo waiting for that
/// processor. With a pool of its own no job a photo waits for waits for it.
/// Threads have the render stack (`RENDER_STACK_SIZE`) and are marked as a
/// private pool's (`mark_private_pool_thread`), so their renders keep their
/// parallel work in it. `start` runs on each new thread after that (the app
/// lowers their priority there).
pub fn lane_pools(
    workers: usize,
    threads: usize,
    name: &'static str,
    start: impl Fn() + Send + Sync + Clone + 'static,
) -> Vec<rayon::ThreadPool> {
    (0..workers)
        .map(|lane| {
            let start = start.clone();
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .stack_size(rawtonic_runtime::RENDER_STACK_SIZE)
                .thread_name(move |i| format!("{name}-{lane}-{i}"))
                .start_handler(move |_| {
                    rawtonic_gpu::gpu_processing::mark_private_pool_thread();
                    start();
                })
                .build()
                .expect("export thread pool")
        })
        .collect()
}

/// `run(i)` for every `i` in `0..jobs`, `workers` at a time, each in a
/// lane pool of its own (`lane_pools`); the results in job order.
pub fn run_in_lanes<R: Send>(
    pools: &[rayon::ThreadPool],
    jobs: usize,
    run: impl Fn(usize) -> R + Sync,
) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<std::sync::Mutex<Option<R>>> =
        (0..jobs).map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for pool in pools {
            let (next, results, run) = (&next, &results, &run);
            std::thread::Builder::new()
                .stack_size(rawtonic_runtime::RENDER_STACK_SIZE)
                .spawn_scoped(scope, move || {
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= jobs {
                            break;
                        }
                        let result = pool.install(|| run(i));
                        *results[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                    }
                })
                .expect("start an export worker");
        }
    });
    results
        .into_iter()
        .map(|r| {
            r.into_inner()
                .unwrap_or_else(|e| e.into_inner())
                .expect("every job ran")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workers_follow_photos_cores_and_memory() {
        let gb = 1u64 << 30;
        assert_eq!(export_workers(1, 12, 64 * gb), 1);
        assert_eq!(export_workers(20, 12, 64 * gb), 4);
        assert_eq!(export_workers(20, 2, 64 * gb), 2);
        assert_eq!(export_workers(20, 12, 7 * gb), 2);
        assert_eq!(export_workers(20, 12, 5 * gb), 1);
        assert_eq!(export_workers(20, 12, gb), 1);
        // The memory the queue keeps free is no worker's (G76/MEM8: 7.9 GB
        // free gave 3 workers beside the editor on a 680M laptop).
        assert_eq!(export_workers(20, 12, 79 * gb / 10), 2);
        assert_eq!(export_workers(20, 12, 10 * gb), 4);
    }

    #[test]
    fn memory_work_made_ahead_has_taken_counts_as_free() {
        use rawtonic_runtime::memory_budget::{Class, Held, MB, spent_by_speculative};
        // G74/AILPB3M e1 (Lenovo, 14 GB): the export of 8 photos started
        // with 4.7 GB free while the Subject load made ahead (granted 2017 MB
        // with the app at 2233 MB, the app ~4650 MB then) ran; it ended 15 s
        // later. Counted on what is free alone the whole batch ran on one
        // worker (71 s); the cold runs after the load had 6.5-6.8 GB free
        // and 2 workers (58-59 s).
        let free = 47 * (1u64 << 30) / 10;
        let ahead = Held {
            id: 1,
            class: Class::Speculative,
            estimate: 2017 * MB,
            app_at_start: Some(2233 * MB),
            exclusive: true,
            cancellable: false,
            cancelled_for: None,
            answered: false,
        };
        assert_eq!(export_workers(8, 12, free), 1);
        let coming_back = spent_by_speculative(&[ahead], Some(4650 * MB));
        assert_eq!(coming_back, 2017 * MB);
        assert_eq!(export_workers(8, 12, free + coming_back), 2);
        // A run the photographer asked for does not end on its own: the
        // same memory held by it leaves the batch at one worker.
        let asked = Held {
            class: Class::Asked,
            ..ahead
        };
        let held_by_asked = spent_by_speculative(&[asked], Some(4650 * MB));
        assert_eq!(export_workers(8, 12, free + held_by_asked), 1);
    }

    #[test]
    fn every_job_runs_once_and_results_keep_their_order() {
        let pools = lane_pools(3, 2, "test-lane", || {});
        let ran = std::sync::atomic::AtomicUsize::new(0);
        let results = run_in_lanes(&pools, 50, |i| {
            ran.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // Parallel work inside a job stays in its lane's pool.
            use rayon::prelude::*;
            (0..100).into_par_iter().map(|k| k * i).sum::<usize>()
        });
        assert_eq!(ran.into_inner(), 50);
        assert_eq!(results, (0..50).map(|i| 4950 * i).collect::<Vec<_>>());
        assert!(run_in_lanes(&pools, 0, |i| i).is_empty());
    }
}
