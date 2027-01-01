//! Render submissions to the GPU queue go through [`submit`]: it logs a
//! submission that was not done [`SLOW_SUBMISSION`] after it was queued,
//! with its pass and size, so a run names the passes that may come near
//! the watchdog.
//!
//! Why (DVL1/DVL2, G74/G62): Windows takes a GPU away when one submission
//! runs longer than its watchdog (`TdrDelay`, 2 s): on a Radeon 680M one
//! submission of 1.67–1.86 s was kept and one of 2.15–2.41 s lost the
//! device, however its work was split into workgroups or dispatches inside
//! it. Integrated GPUs render in short submissions
//! (`rawtonic_gpu::gpu_processing::set_short_submissions`); this log points
//! at what may still run long.
//!
//! What it measures: on a device that can time its work
//! ([`time_on_gpu`]: timestamp queries, which the app's processing device
//! asks for where the adapter has them), the submission's own GPU time,
//! from a timestamp written before its first command buffer to one after
//! its last (WDVL1: the queuing time below named a display draw at 2.6 s,
//! a single full-window quad, queued behind other work or seen late).
//! Elsewhere the time from queuing it until wgpu reports it done (a
//! completion callback, seen when the device is next polled): that
//! includes the work queued before it and the wait for the poll, never
//! shorter than its own GPU time and often much longer.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use crate::gpu_poll::poll;

/// Submissions that take longer than this are logged: a quarter of
/// Windows' 2 s watchdog.
pub const SLOW_SUBMISSION: Duration = Duration::from_millis(500);

/// The newest submission's GPU time measured with timestamps, in ns (tests).
static LAST_GPU_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The newest timed submission's own GPU time (tests and tools).
#[doc(hidden)]
pub fn last_gpu_time() -> Duration {
    Duration::from_nanos(LAST_GPU_NS.load(std::sync::atomic::Ordering::Acquire))
}

/// The features a device needs for [`time_on_gpu`].
pub const TIMING_FEATURES: wgpu::Features =
    wgpu::Features::TIMESTAMP_QUERY.union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);

/// Whether submissions are timed on the GPU ([`time_on_gpu`]).
static TIMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Times submissions on the GPU from now on, on devices with
/// [`TIMING_FEATURES`] (others log the queuing time instead).
pub fn time_on_gpu(device: &wgpu::Device) {
    let on = device.features().contains(TIMING_FEATURES);
    log::info!("GPU submissions timed on the GPU: {on}");
    TIMED.store(on, std::sync::atomic::Ordering::Release);
}

/// QA builds (`performance-profiling`) with `RAWTONIC_QA_GPU_LOG` set: every
/// timed submission's GPU time is logged (`[gpu-time] submission ...`), and
/// the device times its submissions also where it would not
/// (`rawtonic_gpu::device_start`). Measurement only; other builds never.
#[cfg(feature = "performance-profiling")]
pub fn qa_log_requested() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAWTONIC_QA_GPU_LOG").is_some())
}

/// Never outside QA builds (see the profiling build's version).
#[cfg(not(feature = "performance-profiling"))]
pub fn qa_log_requested() -> bool {
    false
}

/// Times no submission on the GPU (a device started without short
/// submissions).
pub fn stop_timing() {
    TIMED.store(false, std::sync::atomic::Ordering::Release);
}

/// Submissions one thread keeps queued while the photograph on screen moves
/// ([`display_moved`]). The queue runs them in order, so a draw of the moving
/// photograph waits for all of them: a 100 % region's passes queued at once
/// (about 95 ms on an M5 Pro with Highlights, Clarity and Dehaze) froze the
/// end of the zoom that asked for them (ZOOMEND1). Eight still overlap on the
/// GPU as before (the region was as soon there); with two or four it idled
/// between them and the region came 10 to 35 ms later.
const QUEUED_WHILE_MOVING: usize = 8;

/// The same for a perspective drag's exact frames while the display moves the
/// last one to the slider's newest value ([`display_followed`]). With eight
/// the display's draws waited up to 0.1 s behind them; with two the screen
/// changes 57 instead of 30 times a second, for a tenth of the exact frames.
const QUEUED_WHILE_FOLLOWING: usize = 2;

/// The photograph counts as moving this long after it was last placed: over
/// two frames of a 60 Hz screen.
const MOVING_FOR: Duration = Duration::from_millis(40);

static LAST_MOVED: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_FOLLOWED: Mutex<Option<Instant>> = Mutex::new(None);

/// The display has just placed the photograph elsewhere (a zoom, a pan).
pub fn display_moved() {
    *LAST_MOVED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

/// The display has just moved the last frame along with a perspective drag.
/// Only that drag's own frames ([`develops_perspective_drag`]) give way to it.
pub fn display_followed() {
    *LAST_FOLLOWED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

/// Whether this thread develops a frame of a perspective drag from now on.
pub fn develops_perspective_drag(dragging: bool) {
    PERSPECTIVE_DRAG.set(dragging);
}

/// How many submissions this thread may keep queued now (None: any number).
fn queue_limit() -> Option<usize> {
    let lately = |last: &Mutex<Option<Instant>>| {
        last.lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|at| at.elapsed() < MOVING_FOR)
    };
    if PERSPECTIVE_DRAG.get() && lately(&LAST_FOLLOWED) {
        Some(QUEUED_WHILE_FOLLOWING)
    } else {
        lately(&LAST_MOVED).then_some(QUEUED_WHILE_MOVING)
    }
}

thread_local! {
    static PERSPECTIVE_DRAG: Cell<bool> = const { Cell::new(false) };
    /// This thread's submissions made while the photograph moved, oldest
    /// first; each receives once it is done.
    static QUEUED: RefCell<VecDeque<Receiver<()>>> = const { RefCell::new(VecDeque::new()) };
}

/// Hands the oldest of `queued` to `wait` until one more submission makes at
/// most `limit`.
fn make_room<T>(queued: &mut VecDeque<T>, limit: usize, mut wait: impl FnMut(T)) {
    while queued.len() >= limit {
        let Some(oldest) = queued.pop_front() else {
            return;
        };
        wait(oldest);
    }
}

/// The longest GPU work is waited for.
pub const WAIT_LIMIT: Duration = Duration::from_secs(60);

/// A wait asks the driver for the device this often ([`ask_driver`]).
const ASK_EVERY: Duration = Duration::from_secs(3);

/// Hands the driver an empty submission. NVIDIA's Linux driver tells of a
/// lost device only then: polling and waiting said nothing for 40 s after
/// the kernel had reported it (DEVLOSS1). The driver alone decides: a slow
/// card queues the submission behind its work like any other, and only a
/// refusal with "device lost" reaches the device-lost callback.
fn ask_driver(queue: &wgpu::Queue) {
    queue.submit(std::iter::empty());
}

/// Polls the device until `done` receives, sleeping between polls, at most
/// [`WAIT_LIMIT`]. A blocking poll holds wgpu's fence lock while it waits
/// and so stalls every other thread's submissions meanwhile (other export
/// workers' passes, display frames). A lost device ends the wait with
/// `gpu_memory::GPU_DEVICE_LOST` ([`crate::gpu_poll`]).
pub fn wait_without_blocking<T>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    done: &Receiver<T>,
) -> Result<T, String> {
    wait(
        done,
        (WAIT_LIMIT, ASK_EVERY),
        || Ok(poll(device, wgpu::PollType::Poll).map(|_| ())?),
        || ask_driver(queue),
    )
}

/// Waits until the GPU has done everything submitted so far, as
/// [`wait_without_blocking`] does.
pub fn wait_until_done(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<(), String> {
    let (sender, done) = std::sync::mpsc::channel();
    queue.on_submitted_work_done(move || {
        let _ = sender.send(());
    });
    wait_without_blocking(device, queue, &done)
}

/// [`wait_without_blocking`] with its times and its two calls to the GPU.
fn wait<T>(
    done: &Receiver<T>,
    (limit, ask_every): (Duration, Duration),
    mut poll: impl FnMut() -> Result<(), String>,
    mut ask: impl FnMut(),
) -> Result<T, String> {
    let started = Instant::now();
    let mut ask_at = ask_every;
    loop {
        poll()?;
        match done.try_recv() {
            Ok(value) => return Ok(value),
            Err(std::sync::mpsc::TryRecvError::Empty) if started.elapsed() < limit => {
                if started.elapsed() >= ask_at {
                    ask_at = started.elapsed() + ask_every;
                    ask();
                }
                std::thread::sleep(Duration::from_micros(200));
            }
            Err(error) => return Err(format!("GPU work did not finish: {error}")),
        }
    }
}

/// Submits `buffers` to `queue` (of `device`) like `wgpu::Queue::submit`,
/// and logs the submission as "`label`, `pixels` px" when it took longer
/// than [`SLOW_SUBMISSION`] (see the module docs). While the photograph on
/// screen moves it first waits until few of this thread's submissions are
/// queued (`queue_limit`), so that the display's draws come
/// through between them. Work the display is locked for goes through
/// [`submit_at_once`].
pub fn submit<I>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &'static str,
    pixels: u64,
    buffers: I,
) -> wgpu::SubmissionIndex
where
    I: IntoIterator<Item = wgpu::CommandBuffer>,
{
    let Some(limit) = queue_limit() else {
        return submit_at_once(device, queue, label, pixels, buffers);
    };
    QUEUED.with_borrow_mut(|queued| {
        make_room(queued, limit, |oldest| {
            // A lost device never finishes; its errors surface elsewhere.
            let _ = wait_without_blocking(device, queue, &oldest);
        });
    });
    let index = submit_at_once(device, queue, label, pixels, buffers);
    let (sender, done) = std::sync::mpsc::channel();
    queue.on_submitted_work_done(move || {
        let _ = sender.send(());
    });
    QUEUED.with_borrow_mut(|queued| queued.push_back(done));
    index
}

/// [`submit`] without waiting for earlier work: the display's own draws, and
/// work submitted while the display is locked.
pub fn submit_at_once<I>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &'static str,
    pixels: u64,
    buffers: I,
) -> wgpu::SubmissionIndex
where
    I: IntoIterator<Item = wgpu::CommandBuffer>,
{
    if TIMED.load(std::sync::atomic::Ordering::Acquire)
        && device.features().contains(TIMING_FEATURES)
    {
        let period = queue.get_timestamp_period();
        return submit_timed(device, queue, period, label, pixels, buffers);
    }
    let submitted = Instant::now();
    let failed_before = failed_command_buffers();
    let index = queue.submit(buffers);
    queue.on_submitted_work_done(move || {
        log_failed(label, pixels, failed_before);
        if let Some(took) = slow(submitted.elapsed()) {
            log::warn!(
                "Slow GPU submission: {label}, {pixels} px, done {:.0} ms after queuing (incl. earlier queued work; budget {} ms)",
                took.as_secs_f64() * 1000.0,
                SLOW_SUBMISSION.as_millis()
            );
        }
    });
    index
}

/// `submit` with a timestamp before the first and after the last of
/// `buffers`, read back once the work is done.
fn submit_timed<I>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    period: f32,
    label: &'static str,
    pixels: u64,
    buffers: I,
) -> wgpu::SubmissionIndex
where
    I: IntoIterator<Item = wgpu::CommandBuffer>,
{
    let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
        label: Some("Submission timestamps"),
        ty: wgpu::QueryType::Timestamp,
        count: 2,
    });
    let buffer = |label, usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: 16,
            usage,
            mapped_at_creation: false,
        })
    };
    let resolved = buffer(
        "Submission timestamps resolved",
        wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
    );
    let read = buffer(
        "Submission timestamps read",
        wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
    );
    let mut first = device.create_command_encoder(&Default::default());
    first.write_timestamp(&queries, 0);
    let mut last = device.create_command_encoder(&Default::default());
    last.write_timestamp(&queries, 1);
    last.resolve_query_set(&queries, 0..2, &resolved, 0);
    last.copy_buffer_to_buffer(&resolved, 0, &read, 0, 16);
    let failed_before = failed_command_buffers();
    let index = queue.submit(
        std::iter::once(first.finish())
            .chain(buffers)
            .chain(std::iter::once(last.finish())),
    );
    let mapped = read.clone();
    read.slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            log_failed(label, pixels, failed_before);
            if result.is_err() {
                return;
            }
            let ticks = mapped.slice(..).get_mapped_range().ok().map(|view| {
                let word =
                    |at: usize| u64::from_le_bytes(view[at..at + 8].try_into().unwrap_or_default());
                [word(0), word(8)]
            });
            mapped.unmap();
            let Some(ticks) = ticks else { return };
            let took = Duration::from_nanos(
                (ticks[1].saturating_sub(ticks[0]) as f64 * f64::from(period)) as u64,
            );
            LAST_GPU_NS.store(took.as_nanos() as u64, std::sync::atomic::Ordering::Release);
            if qa_log_requested() {
                log::info!(
                    "[gpu-time] submission {label} {pixels} px {:.3} ms",
                    took.as_secs_f64() * 1000.0
                );
            }
            if let Some(took) = slow(took) {
                log::warn!(
                    "Slow GPU submission: {label}, {pixels} px, {:.0} ms on the GPU (budget {} ms)",
                    took.as_secs_f64() * 1000.0,
                    SLOW_SUBMISSION.as_millis()
                );
            }
        });
    drop(queries);
    index
}

/// Metal command buffers of this process that the driver ended with an
/// error so far: the patched wgpu-hal counts and logs them, as wgpu reports
/// them nowhere (vendor/wgpu-hal/RAWTONIC_PATCH.md, BUG46). Always 0 on
/// other backends.
pub fn failed_command_buffers() -> u64 {
    #[cfg(target_os = "macos")]
    {
        wgpu::hal::metal::command_buffer_errors()
    }
    #[cfg(not(target_os = "macos"))]
    {
        0
    }
}

/// Names the submission `label` if command buffers failed between its
/// queuing (`failed_before`: the count just before) and the delivery of its
/// completion callback, which wgpu runs on a later poll. That is a
/// correlation, not proof: the failed buffer may be this submission's or one
/// queued before, beside or after it (the Metal log line names the buffer). The
/// first [`FAILURES_NAMED`] failures only, so a device failing every frame
/// does not fill the log.
fn log_failed(label: &str, pixels: u64, failed_before: u64) {
    let now = failed_command_buffers();
    if let Some(message) = failure_message(label, pixels, failed_before, now) {
        log::error!("{message}");
    }
}

/// Failures named by [`log_failed`].
const FAILURES_NAMED: u64 = 50;

fn failure_message(label: &str, pixels: u64, before: u64, now: u64) -> Option<String> {
    let failed = now.saturating_sub(before);
    (failed > 0 && before < FAILURES_NAMED).then(|| {
        format!(
            "GPU work may be incomplete: {label}, {pixels} px: {failed} command buffer(s) \
             ended with an error between its queuing and its completion callback (its own or \
             other work)"
        )
    })
}

/// `took` when it is over [`SLOW_SUBMISSION`].
fn slow(took: Duration) -> Option<Duration> {
    (took > SLOW_SUBMISSION).then_some(took)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moving_photograph_keeps_the_queue_short() {
        let mut queued = VecDeque::new();
        let mut waited = Vec::new();
        for submission in 0..6 {
            make_room(&mut queued, 4, |oldest| waited.push(oldest));
            queued.push_back(submission);
            assert!(queued.len() <= 4);
        }
        // Only the oldest are waited for, in their order.
        assert_eq!(waited, [0, 1]);
    }

    /// One test: the times are the process's.
    #[test]
    fn only_a_perspective_drags_frames_keep_the_shortest_queue() {
        develops_perspective_drag(true);
        assert_eq!(queue_limit(), None);
        display_followed();
        assert_eq!(queue_limit(), Some(2));
        // Exports and thumbnails meanwhile, on threads of their own.
        assert_eq!(std::thread::spawn(queue_limit).join().unwrap(), None);
        // The settled frame after the release.
        develops_perspective_drag(false);
        assert_eq!(queue_limit(), None);
        // The hand rests before the release.
        develops_perspective_drag(true);
        std::thread::sleep(MOVING_FOR);
        assert_eq!(queue_limit(), None);
        // A zoom or a pan, then the photograph at rest.
        develops_perspective_drag(false);
        display_moved();
        assert_eq!(queue_limit(), Some(8));
        std::thread::sleep(MOVING_FOR);
        assert_eq!(queue_limit(), None);
    }

    /// A card that is slow is asked again and again and never called lost;
    /// the wait ends with its work.
    #[test]
    fn a_slow_card_is_asked_and_waited_for() {
        let (sender, done) = std::sync::mpsc::channel();
        let asked = Cell::new(0);
        let times = (Duration::from_secs(60), Duration::from_millis(1));
        let waited = wait(
            &done,
            times,
            || {
                if asked.get() == 3 {
                    let _ = sender.send(7);
                }
                Ok(())
            },
            || asked.set(asked.get() + 1),
        );
        assert_eq!(waited, Ok(7));
        assert_eq!(asked.get(), 3);
    }

    /// The driver tells of the loss only when it is asked; the wait ends
    /// then, not at its limit.
    #[test]
    fn a_loss_told_when_asked_ends_the_wait() {
        let (_sender, done) = std::sync::mpsc::channel::<()>();
        let lost = Cell::new(false);
        let times = (Duration::from_secs(60), Duration::from_millis(1));
        let waited = wait(
            &done,
            times,
            || {
                if lost.get() {
                    Err("lost".into())
                } else {
                    Ok(())
                }
            },
            || lost.set(true),
        );
        assert_eq!(waited, Err("lost".into()));
    }

    #[test]
    fn a_wait_ends_at_its_limit_and_when_nobody_answers() {
        let (sender, done) = std::sync::mpsc::channel::<()>();
        let times = (Duration::from_millis(5), Duration::from_secs(60));
        assert!(wait(&done, times, || Ok(()), || panic!("too early")).is_err());
        drop(sender);
        let times = (Duration::from_secs(60), Duration::from_secs(60));
        assert!(wait(&done, times, || Ok(()), || ()).is_err());
    }

    #[test]
    fn a_submission_names_only_failures_while_it_ran() {
        assert_eq!(failure_message("tile passes", 4, 3, 3), None);
        let message = failure_message("tile passes", 4, 3, 5).expect("two failed");
        assert!(
            message
                .starts_with("GPU work may be incomplete: tile passes, 4 px: 2 command buffer(s)")
        );
        assert_eq!(
            failure_message("tile passes", 4, FAILURES_NAMED, FAILURES_NAMED + 1),
            None
        );
    }

    #[test]
    fn only_submissions_over_the_budget_are_logged() {
        assert_eq!(slow(Duration::from_millis(500)), None);
        assert_eq!(
            slow(Duration::from_millis(501)),
            Some(Duration::from_millis(501))
        );
    }
}
