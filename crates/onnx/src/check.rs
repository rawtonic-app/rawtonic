// SPDX-License-Identifier: AGPL-3.0-or-later
//! A model is used on a GPU only after its output there matched the CPU's.
//!
//! An error or a non-finite value is easy to see, but a GPU can also return
//! wrong numbers without either (the SAM 2.1 encoder on WebGPU over Mesa's
//! software Vulkan: cosine -0.04 to the CPU's embedding). So the first time
//! a model loads on a device, it runs once on the GPU and once on the CPU
//! with the same deterministic input (`bench::Picture::synthetic`, prepared
//! as the app prepares a photo) and the outputs are compared
//! (`bench::disagreement`).
//!
//! A GPU that is right but not clearly faster than the CPU is not used
//! either: both runs are timed, and when the GPU's first run (which may
//! include its shader compiles) was not clearly faster it runs once more;
//! only a GPU whose warm run takes at most 0.85× the CPU's time and whose
//! first run at most 1.2× keeps the model (`speed_verdict`). An integrated
//! Radeon 680M under Windows ran BiRefNet in 14–19 s on WebGPU against
//! 8.5 s on the CPU, and AI Denoise stalled there (gap G76).
//!
//! The verdict is kept per model file, provider, device and plugin library,
//! in memory and in `Settings::checks_file`, so the check costs one CPU run
//! and one or two GPU runs per model and device, once; a known "differs" or
//! "slower" skips the GPU session altogether (`plan`).
//!
//! The app does not make the first use wait for the check (49 s of a 110 s
//! first AI Subject click on the 680M): the model loads on the CPU and the
//! check is queued until the app is idle (`queue`, `background`); a faster
//! GPU's session then goes to that model (`adopt`). The CLI and a forced
//! provider check before first use (`check`).
//!
//! A check holds at most one CPU session of its model: an idle check runs
//! its CPU part on the session of the model waiting on the CPU, a check
//! before use on a session of its own that is dropped before the GPU
//! session is made (`CpuSession`, G76/AIM1).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use ort::session::{RunOptions, Session};

use crate::background::{Ran, Scheduler, Stop};
use crate::bench::{
    Input, Output, Picture, compare, disagreement, input_specs, inputs_from, run_once_with,
};
use crate::watch::{Held, Slot};
use crate::{Device, ModelKind, Provider};

/// A device's verdict for a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Matches the CPU and is faster: used.
    Faster,
    /// Output differs from the CPU's.
    Differs,
    /// Matches, but a warm run was not faster than the CPU's.
    Slower,
}

impl Verdict {
    fn tag(self) -> &'static str {
        match self {
            Verdict::Faster => "faster",
            Verdict::Differs => "differs",
            Verdict::Slower => "slower",
        }
    }

    /// `ok` was written before the speed was compared: such a device stays
    /// in use as it was, so a model keeps the provider (and the output) it
    /// had; only new checks compare speed.
    fn parse(tag: &str) -> Option<Self> {
        if tag == "ok" {
            return Some(Verdict::Faster);
        }
        [Verdict::Faster, Verdict::Differs, Verdict::Slower]
            .into_iter()
            .find(|v| v.tag() == tag)
    }
}

/// A warm GPU run must take at most this share of the CPU's time: a few
/// percent is within run-to-run noise, never a reason to move. The Radeon
/// 680M's BiRefNet, warm 13.4 s against 14.0 s on the CPU (4 %), stays on
/// the CPU (coordinator decision 2026-11-12, gap G76 WAIFC).
const WARM_AT_MOST: f64 = 0.85;
/// The first GPU run of a load (shader compiles included, which the
/// photographer waits for after every start) may take at most this share
/// of the CPU's time.
const FIRST_AT_MOST: f64 = 1.2;

/// The speed verdict from the timed runs: the GPU only if it is clearly
/// faster warm (`WARM_AT_MOST`) and its first run is not much slower than
/// the CPU (`FIRST_AT_MOST`). Without a warm run, the first run counts as
/// warm too.
pub(crate) fn speed_verdict(cpu: Duration, first: Duration, warm: Option<Duration>) -> Verdict {
    let share = |gpu: Duration| gpu.as_secs_f64() / cpu.as_secs_f64().max(f64::MIN_POSITIVE);
    let warm = warm.unwrap_or(first).min(first);
    if share(warm) <= WARM_AT_MOST && share(first) <= FIRST_AT_MOST {
        Verdict::Faster
    } else {
        Verdict::Slower
    }
}

/// The GPU's times as shares of the CPU's, with the rule, for the log.
fn margins(cpu: Duration, first: Duration, warm: Option<Duration>) -> String {
    let share = |gpu: Duration| gpu.as_secs_f64() / cpu.as_secs_f64().max(f64::MIN_POSITIVE);
    format!(
        "warm {:.2}x, first {:.2}x the CPU; the GPU needs warm <= {WARM_AT_MOST}x and first <= {FIRST_AT_MOST}x",
        share(warm.unwrap_or(first).min(first)),
        share(first)
    )
}

static VERDICTS: Mutex<Option<HashMap<String, Verdict>>> = Mutex::new(None);

/// What a verdict is about: the model file (name, size and modification
/// time, so a replaced file is checked again), the ONNX Runtime build, the
/// provider, the device with what the runtime reports about it (the
/// plugin's version; a driver version only where the runtime reports one,
/// not on Linux), the plugin library (size) and the provider's options for
/// the model.
fn key(path: &Path, kind: ModelKind, device: &Device) -> String {
    let options: String = kind
        .provider_options(device.provider)
        .iter()
        .map(|(k, v)| format!(" | {k}={v}"))
        .collect();
    let device_part = format!(
        "{} | {} [{}] | {}:{}",
        device.provider,
        device.label,
        device.identity,
        device
            .library
            .file_name()
            .unwrap_or_default()
            .to_string_lossy(),
        file_size(&device.library)
    );
    key_of(path, runtime_build(ort::info()), &device_part, &options)
}

fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// The version part of ONNX Runtime's build info (branch and commit, not
/// the compiler flags).
fn runtime_build(info: &str) -> &str {
    let info = info.strip_prefix("ORT Build Info: ").unwrap_or(info);
    info.split(", cmake").next().unwrap_or(info)
}

fn key_of(path: &Path, runtime: &str, device: &str, options: &str) -> String {
    let meta = std::fs::metadata(path).ok();
    let modified = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    format!(
        "{}:{}:{modified} | {runtime} | {device}{options}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        meta.map_or(0, |m| m.len()),
    )
}

fn load_file(file: &Path) -> HashMap<String, Verdict> {
    std::fs::read_to_string(file)
        .ok()
        .map(|text| {
            text.lines()
                .filter_map(|line| {
                    let (verdict, key) = line.split_once('\t')?;
                    Some((key.to_string(), Verdict::parse(verdict)?))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Writes all verdicts, a temporary file renamed over the old one.
fn save_file(file: &Path, verdicts: &HashMap<String, Verdict>) -> std::io::Result<()> {
    let mut lines: Vec<String> = verdicts
        .iter()
        .map(|(key, verdict)| format!("{}\t{key}", verdict.tag()))
        .collect();
    lines.sort();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // The app and the CLI may save at once: a temporary name per process.
    let partial = file.with_extension(format!("partial-{}", std::process::id()));
    std::fs::write(&partial, lines.join("\n") + "\n")?;
    std::fs::rename(&partial, file)
}

fn verdict(key: &str, file: Option<&PathBuf>) -> Option<Verdict> {
    let mut verdicts = VERDICTS.lock().unwrap();
    let verdicts = verdicts.get_or_insert_with(|| file.map(|f| load_file(f)).unwrap_or_default());
    verdicts.get(key).copied()
}

fn record(key: String, verdict: Verdict, file: Option<&PathBuf>) {
    let mut verdicts = VERDICTS.lock().unwrap();
    let verdicts = verdicts.get_or_insert_with(|| file.map(|f| load_file(f)).unwrap_or_default());
    verdicts.insert(key, verdict);
    if let Some(file) = file
        && let Err(e) = save_file(file, verdicts)
    {
        log::warn!("AI: GPU check results not saved ({}): {e}", file.display());
    }
}

/// `Ok` for a GPU to use, else why not.
pub(crate) fn outcome(verdict: Verdict, key: &str) -> Result<()> {
    match verdict {
        Verdict::Faster => Ok(()),
        Verdict::Differs => Err(anyhow!(
            "its output on this device differed from the CPU's before ({key})"
        )),
        Verdict::Slower => Err(anyhow!(
            "it ran slower on this device than on the CPU before ({key})"
        )),
    }
}

/// How long the check's GPU runs may take together: a device that stalls
/// (AI Denoise on a Radeon 680M under Windows stopped for over 13 minutes
/// after one tile, gap G76) is left behind and refused.
const CHECK_LIMIT: Duration = Duration::from_secs(300);

/// How long the app must be idle before a queued check runs
/// (`background`): longer than the pause between two clicks or two slider
/// moves, short enough that the check runs while the photographer looks.
const IDLE_AFTER: Duration = Duration::from_secs(10);

/// How often a waiting check looks whether it was stopped.
const LOOK: Duration = Duration::from_millis(250);

/// The GPU's output and run times: the first run and, when that was not
/// faster than `cpu`, a warm second one.
type GpuRuns<O> = (O, Duration, Option<Duration>);

/// How the check's GPU part ended.
enum GpuEnd<S, O> {
    Ran(S, GpuRuns<O>),
    Failed(anyhow::Error),
    /// Stopped (`background::Stop`); the thread ended or was left behind.
    Stopped,
    /// Did not finish within the limit; the thread is left behind.
    TimedOut,
}

/// Makes the GPU session (`create`; its creation may compile shaders) and
/// runs the check's GPU runs (`run`) on a thread of its own, and waits at
/// most `limit`. When `stop` stops it, it still waits for the thread up to
/// the limit. If the thread is left behind, it keeps its share of the
/// reservation until it exits.
fn gpu_runs<S, O>(
    create: impl FnOnce() -> Result<S> + Send + 'static,
    run: impl Fn(&mut S) -> Result<O> + Send + 'static,
    cpu: Duration,
    limit: Duration,
    stop: &Arc<Stop>,
    held: CheckHeld,
) -> Result<GpuEnd<S, O>>
where
    S: Send + 'static,
    O: Send + 'static,
{
    let epoch = Instant::now();
    gpu_runs_on(create, run, cpu, limit, stop, held, move || epoch.elapsed())
}

/// [`gpu_runs`] with the clock that times the runs (time since a fixed
/// start), so a test can move it by hand instead of sleeping.
fn gpu_runs_on<S, O>(
    create: impl FnOnce() -> Result<S> + Send + 'static,
    run: impl Fn(&mut S) -> Result<O> + Send + 'static,
    cpu: Duration,
    limit: Duration,
    stop: &Arc<Stop>,
    held: CheckHeld,
    now: impl Fn() -> Duration + Send + 'static,
) -> Result<GpuEnd<S, O>>
where
    S: Send + 'static,
    O: Send + 'static,
{
    let (done, result) = std::sync::mpsc::channel();
    let stopped = stop.clone();
    std::thread::Builder::new()
        .name("ai-gpu-check".to_string())
        .spawn(move || {
            // A timed-out worker can still allocate until its GPU calls return.
            let _held = held;
            let run_on_gpu = run;
            let runs = (|| {
                let mut gpu = create()?;
                let t = now();
                let outputs = run_on_gpu(&mut gpu)?;
                let first = now().saturating_sub(t);
                // The first GPU run may include its shader compiles: time a
                // warm one, unless the first was too slow to be accepted.
                let warm = if speed_verdict(cpu, first, None) == Verdict::Slower
                    && first.as_secs_f64() <= FIRST_AT_MOST * cpu.as_secs_f64()
                    && !stopped.stopped()
                {
                    let t = now();
                    run_on_gpu(&mut gpu)?;
                    Some(now().saturating_sub(t))
                } else {
                    None
                };
                Ok::<_, anyhow::Error>((gpu, (outputs, first, warm)))
            })();
            let _ = done.send(runs);
        })
        .map_err(|e| anyhow!("starting the GPU check: {e}"))?;
    let started = Instant::now();
    loop {
        let left = limit.saturating_sub(started.elapsed());
        match result.recv_timeout(left.min(LOOK)) {
            Ok(_) if stop.stopped() => return Ok(GpuEnd::Stopped),
            Ok(Ok((gpu, runs))) => return Ok(GpuEnd::Ran(gpu, runs)),
            Ok(Err(e)) => return Ok(GpuEnd::Failed(e)),
            Err(RecvTimeoutError::Disconnected) => {
                return Ok(GpuEnd::Failed(anyhow!(
                    "the GPU check ended without a result"
                )));
            }
            Err(RecvTimeoutError::Timeout) if left.is_zero() || started.elapsed() >= limit => {
                return Ok(if stop.stopped() {
                    GpuEnd::Stopped
                } else {
                    GpuEnd::TimedOut
                });
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

/// The CPU's part of a check: its inputs, output and time.
pub(crate) struct CpuRun {
    inputs: Arc<Vec<(String, Input)>>,
    reference: Vec<Output>,
    time: Duration,
}

/// The check's CPU session: `Borrowed`, the session of the model the app
/// loaded on the CPU while this check waits, or `Own`, made for the check
/// and dropped with it (`cpu_run` drops it before the GPU session is made).
/// So while that model is loaded a check makes no second CPU session
/// beside it (the app's idle checks did: about 1 GB more for BiRefNet, and
/// its build time), and the GPU session never lives beside a CPU session
/// of the check's own (G76/AIM1). A model unloaded before its check runs
/// (the Library) leaves the check to make its own session, which a load of
/// the model meanwhile cannot stop.
enum CpuSession<S> {
    Borrowed(Arc<Held<S>>),
    Own(S),
}

impl<S> CpuSession<S> {
    fn new(borrowed: Option<Arc<Held<S>>>, create: impl FnOnce() -> Result<S>) -> Result<Self> {
        Ok(match borrowed {
            Some(held) => CpuSession::Borrowed(held),
            None => CpuSession::Own(create()?),
        })
    }

    /// Runs `f` on the session; a borrowed one is held only for `f`.
    fn with<T>(&mut self, f: impl FnOnce(&mut S) -> T) -> T {
        match self {
            CpuSession::Borrowed(held) => held.with(f),
            CpuSession::Own(session) => f(session),
        }
    }
}

/// Runs `path` once on the CPU with the check's input, on `borrowed` when
/// given (`CpuSession`); `None` when `stop` stopped it (a stopped run's
/// time is not the CPU's).
///
/// A borrowed session is held only to read the declared inputs and for
/// the run; the inputs are made without it. A click that wants the model
/// stops the check first (`Model::run` notes itself busy), which
/// terminates the run (its options are registered before the run starts):
/// the click then waits for the operator that runs and the run's own input
/// and output copies, not for the run (BiRefNet on an M5 Pro's CPU, six
/// clicks 0.3-2.8 s into its 3 s run: the session back in 7-16 ms, once
/// 156 ms; `idle_check_cpu_part_memory_probe` with `AIM1_MODE=handoff`).
fn cpu_run(
    path: &Path,
    kind: ModelKind,
    borrowed: Option<Arc<Held<Session>>>,
    stop: &Arc<Stop>,
) -> Result<Option<CpuRun>> {
    let options = stoppable(stop)?;
    let mut cpu = CpuSession::new(borrowed, || crate::session(path, kind, None))?;
    let specs = cpu.with(|session| input_specs(session))?;
    let inputs = inputs_from(&specs, kind, &Picture::synthetic(1536, 1024))?;
    if stop.stopped() {
        return Ok(None);
    }
    let ran = cpu.with(|session| {
        // A click may have stopped the check while it waited for the lock.
        if stop.stopped() {
            return None;
        }
        let t = Instant::now();
        let reference = run_once_with(session, &inputs, Some(&options));
        Some((reference, t.elapsed()))
    });
    let Some((reference, time)) = ran.filter(|_| !stop.stopped()) else {
        return Ok(None);
    };
    Ok(Some(CpuRun {
        inputs: Arc::new(inputs),
        reference: reference?,
        time,
    }))
}

/// Run options that `stop` terminates.
fn stoppable(stop: &Arc<Stop>) -> Result<Arc<RunOptions>> {
    let options = Arc::new(RunOptions::new().map_err(|e| anyhow!("run options: {e}"))?);
    let terminate = options.clone();
    stop.on_stop(move || {
        let _ = terminate.terminate();
    });
    Ok(options)
}

/// What a check found.
enum Measured {
    /// Matches the CPU and a warm run is faster: the GPU session.
    Faster(Session),
    /// Not to be used, and why.
    Refused(Verdict, anyhow::Error),
    /// Stopped before it knew (`background`).
    Stopped,
}

/// Times `path` on the CPU (or takes `cpu_done`, an earlier stopped
/// attempt's CPU run) and on `device`, and compares the outputs. The CPU
/// run uses the session `borrowed` gives (`CpuSession`).
fn measure(
    path: &Path,
    kind: ModelKind,
    device: &Arc<Device>,
    (cpu_done, borrowed): (
        &Mutex<Option<Arc<CpuRun>>>,
        impl FnOnce() -> Option<Arc<Held<Session>>>,
    ),
    (stop, held): (&Arc<Stop>, CheckHeld),
    times: &mut String,
) -> Result<Measured> {
    let known = cpu_done.lock().unwrap().clone();
    let cpu = match known {
        Some(cpu) => cpu,
        None => match cpu_run(path, kind, borrowed(), stop)? {
            Some(cpu) => {
                let cpu = Arc::new(cpu);
                *cpu_done.lock().unwrap() = Some(cpu.clone());
                cpu
            }
            None => return Ok(Measured::Stopped),
        },
    };
    let options = stoppable(stop)?;
    let inputs = cpu.inputs.clone();
    let run = move |gpu: &mut Session| run_once_with(gpu, &inputs, Some(&options));
    let (gpu_path, gpu_device) = (path.to_path_buf(), device.clone());
    let create = move || crate::session(&gpu_path, kind, Some(&gpu_device));
    *times = format!("CPU {} ms", cpu.time.as_millis());
    let (gpu, (outputs, first, warm)) =
        match gpu_runs(create, run, cpu.time, CHECK_LIMIT, stop, held)? {
            GpuEnd::Ran(gpu, runs) => (gpu, runs),
            GpuEnd::Failed(e) => return Err(e),
            GpuEnd::Stopped => return Ok(Measured::Stopped),
            GpuEnd::TimedOut => {
                return Ok(Measured::Refused(
                    Verdict::Slower,
                    anyhow!(
                        "its runs on this device did not finish in {} s and were left behind",
                        CHECK_LIMIT.as_secs()
                    ),
                ));
            }
        };
    times.push_str(&format!(", GPU {} ms", first.as_millis()));
    if let Some(warm) = warm {
        times.push_str(&format!(", warm GPU {} ms", warm.as_millis()));
    }
    times.push_str(&format!("; {}", margins(cpu.time, first, warm)));
    if let Some(why) = disagreement(kind, &compare(kind, &cpu.reference, &outputs)) {
        return Ok(Measured::Refused(
            Verdict::Differs,
            anyhow!("its output differs from the CPU's: {why}"),
        ));
    }
    Ok(match speed_verdict(cpu.time, first, warm) {
        Verdict::Faster => Measured::Faster(gpu),
        _ => Measured::Refused(
            Verdict::Slower,
            anyhow!("it is not clearly faster on this device than on the CPU"),
        ),
    })
}

/// Logs a check's result and records its verdict through `stop`, which
/// refuses after a stop, and in the same step gives a faster GPU's session
/// to `adopt` (which returns it if nobody took it). `None` when the check
/// was stopped; else `Ok` with the GPU session `adopt` left, or why the GPU
/// is not used.
#[allow(clippy::too_many_arguments)]
fn conclude(
    key: String,
    kind: ModelKind,
    (provider, label): (Provider, &str),
    file: Option<&PathBuf>,
    (started, times): (Instant, &str),
    result: Result<Measured>,
    stop: &Stop,
    adopt: impl FnOnce(&str, Session) -> Option<Session>,
) -> Option<Result<Option<Session>>> {
    let (verdict, outcome) = match result {
        Ok(Measured::Stopped) => {
            log::info!(
                "AI {}: {} check on {} stopped after {} ms; it runs again when the app is idle",
                kind.name(),
                provider,
                label,
                started.elapsed().as_millis()
            );
            return None;
        }
        Ok(Measured::Faster(gpu)) => (Verdict::Faster, Ok(gpu)),
        Ok(Measured::Refused(verdict, e)) => (verdict, Err(e)),
        // A run that failed outright: as before, the device is not used.
        Err(e) => (Verdict::Differs, Err(e)),
    };
    let found = match &outcome {
        Ok(_) => "matches the CPU and is clearly faster".to_string(),
        Err(e) => format!("{e:#}"),
    };
    let mut kept = None;
    let recorded = stop.commit(|| {
        record(key.clone(), verdict, file);
        kept = Some(outcome.map(|gpu| adopt(&key, gpu)));
    });
    log::info!(
        "AI {}: {} check on {} in {} ms ({times}): {found}{}",
        kind.name(),
        provider,
        label,
        started.elapsed().as_millis(),
        if recorded { "" } else { " (stopped, not kept)" }
    );
    kept
}

/// Checks `path` on `device` now and returns its GPU session when it may be
/// used: its output matches the CPU's and a warm run is faster. For the
/// CLI and a forced provider; the app queues its checks (`queue`).
fn check(
    path: &Path,
    kind: ModelKind,
    device: &Arc<Device>,
    file: Option<&PathBuf>,
    held: CheckHeld,
) -> Result<Session> {
    let key = key(path, kind, device);
    let started = Instant::now();
    let mut times = String::new();
    let never = Stop::new();
    // The CLI or a forced provider: no model is loaded yet, so the check's
    // own CPU session, dropped before the GPU session is made.
    let result = measure(
        path,
        kind,
        device,
        (&Mutex::new(None), || None),
        (&never, held.clone()),
        &mut times,
    );
    match conclude(
        key,
        kind,
        (device.provider, &device.label),
        file,
        (started, &times),
        result,
        &never,
        |_, gpu| Some(gpu),
    ) {
        Some(Ok(Some(gpu))) => Ok(gpu),
        Some(Err(e)) => Err(e),
        Some(Ok(None)) | None => Err(anyhow!("the GPU check was stopped")),
    }
}

/// `check`, but once per model and device however many loads ask at the
/// same time (Develop's decode and an export both loading AI Denoise's Full
/// network before its first verdict): the later ones wait for the first
/// check, then use its verdict instead of measuring again (GPUCHK1).
pub(crate) fn check_once(
    path: &Path,
    kind: ModelKind,
    device: &Arc<Device>,
    file: Option<&PathBuf>,
    held: CheckHeld,
) -> Result<Session> {
    let (_, key) = known(path, kind, device, file);
    run_once(
        &key,
        || verdict(&key, file),
        || {
            let held = match (held, crate::INLINE_CHECK_HOLD.get()) {
                (None, Some(hold)) => Some(
                    hold(&crate::IdleCheck {
                        path,
                        kind,
                        provider: device.provider,
                    })
                    .ok_or_else(|| anyhow!("not enough room for the GPU check now"))?,
                ),
                (held, _) => held,
            };
            check(path, kind, device, file, held)
        },
        || crate::session(path, kind, Some(device)),
    )
}

/// The checks in flight, one gate per model and device.
static GATES: LazyLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Runs `measure` unless a check of `key` that was running meanwhile left a
/// verdict: `Faster` → `adopt` (its GPU session), else its outcome.
fn run_once<T>(
    key: &str,
    lookup: impl Fn() -> Option<Verdict>,
    measure: impl FnOnce() -> Result<T>,
    adopt: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let gate = GATES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(key.to_string())
        .or_default()
        .clone();
    let _running = gate.lock().unwrap_or_else(|e| e.into_inner());
    match lookup() {
        Some(Verdict::Faster) => adopt(),
        Some(other) => Err(outcome(other, key).unwrap_err()),
        None => measure(),
    }
}

/// A check queued to run when the app is idle.
pub(crate) struct Job {
    path: PathBuf,
    kind: ModelKind,
    device: Arc<Device>,
    file: Option<PathBuf>,
    /// The CPU run of an attempt that was stopped later, kept so a new
    /// attempt only repeats the GPU's part.
    cpu: Mutex<Option<Arc<CpuRun>>>,
}

/// What an idle check holds while it runs (`IdleCheckHold`; `None`:
/// nothing).
type CheckHeld = Option<crate::CheckReservation>;

/// `Ok` with what the check holds to go on; else `Ran::Later`: not now, or
/// stopped while its hold waited. Either way it goes behind the other
/// checks: a check that did not start keeps no place at the front, so one
/// whose memory never fits between the photographer's edits does not hold
/// up the others (WINMEM1C review r2).
fn hold_for(
    check: &crate::IdleCheck<'_>,
    hold: Option<crate::IdleCheckHold>,
    stop: &Arc<Stop>,
) -> Result<CheckHeld, Ran> {
    let Some(hold) = hold else {
        return Ok(None);
    };
    let stopper = stop.clone();
    let start = hold(check, &|| stop.stopped(), Arc::new(move || stopper.stop()));
    match start {
        crate::IdleCheckStart::Now(held) if !stop.stopped() => Ok(held),
        _ => Err(Ran::Later),
    }
}

fn run_job(job: &Job, stop: &Arc<Stop>) -> Ran {
    // The models stay on the CPU (`keep_models_on_cpu`): no verdict, so a
    // later process checks as before.
    if crate::models_kept_on_cpu() {
        return Ran::Done;
    }
    let check = crate::IdleCheck {
        path: &job.path,
        kind: job.kind,
        provider: job.device.provider,
    };
    let held = match hold_for(&check, crate::IDLE_CHECK_HOLD.get().copied(), stop) {
        Ok(held) => held,
        Err(ran) => return ran,
    };
    let key = key(&job.path, job.kind, &job.device);
    log::info!(
        "AI {}: {} check on {} starts (the app is idle)",
        job.kind.name(),
        job.device.provider,
        job.device.label
    );
    let started = Instant::now();
    let mut times = String::new();
    // The CPU run borrows the session of the model waiting on the CPU for
    // this verdict instead of making a second one beside it.
    let result = measure(
        &job.path,
        job.kind,
        &job.device,
        (&job.cpu, || waiting_cpu_session(&key)),
        (stop, held.clone()),
        &mut times,
    );
    let stopped = matches!(result, Ok(Measured::Stopped));
    // A faster GPU's session, warm from the check, goes to the model loaded
    // on the CPU meanwhile; later loads use the verdict.
    let provider = job.device.provider;
    let concluded = conclude(
        key,
        job.kind,
        (provider, &job.device.label),
        job.file.as_ref(),
        (started, &times),
        result,
        stop,
        |key, gpu| adopt(key, gpu, provider),
    );
    if stopped || concluded.is_none() {
        Ran::Stopped
    } else {
        Ran::Done
    }
}

/// Models loaded on the CPU while their check waits, by verdict key.
type Waiting = Vec<(String, Weak<Slot<Session>>)>;
static WAITING: Mutex<Waiting> = Mutex::new(Vec::new());

/// `slot` (a model loaded on the CPU) takes the GPU session of the check
/// of `key` if it finds the GPU faster (`adopt`).
pub(crate) fn wait_for(key: String, slot: &Arc<Slot<Session>>) {
    let mut waiting = WAITING.lock().unwrap();
    waiting.retain(|(_, slot)| slot.strong_count() > 0);
    waiting.push((key, Arc::downgrade(slot)));
}

/// The session of a model loaded on the CPU that waits for `key`'s check
/// (the same model file: the key names it), for the check's CPU run.
fn waiting_cpu_session(key: &str) -> Option<Arc<Held<Session>>> {
    let slots: Vec<_> = WAITING
        .lock()
        .unwrap()
        .iter()
        .filter(|(k, _)| k == key)
        .filter_map(|(_, slot)| slot.upgrade())
        .collect();
    cpu_session_of(slots)
}

fn cpu_session_of<S: Send + 'static>(
    slots: impl IntoIterator<Item = Arc<Slot<S>>>,
) -> Option<Arc<Held<S>>> {
    slots
        .into_iter()
        .find(|slot| slot.provider() == Provider::Cpu)
        .map(|slot| slot.session())
}

/// Gives `gpu` to the first model still loaded on the CPU that waits for
/// `key`'s check; `gpu` back if none takes it. Called inside the verdict's
/// commit, so never while an export holds the checks.
fn adopt(key: &str, gpu: Session, provider: Provider) -> Option<Session> {
    let waiting: Vec<_> = {
        let mut all = WAITING.lock().unwrap();
        let (mine, rest) = std::mem::take(&mut *all)
            .into_iter()
            .partition(|(k, _)| k == key);
        *all = rest;
        mine
    };
    adopt_into(
        waiting.into_iter().filter_map(|(_, slot)| slot.upgrade()),
        gpu,
        provider,
    )
}

fn adopt_into<S: Send + 'static>(
    slots: impl IntoIterator<Item = Arc<Slot<S>>>,
    mut gpu: S,
    provider: Provider,
) -> Option<S> {
    for slot in slots {
        match slot.adopt(gpu, provider) {
            Ok(()) => return None,
            Err(back) => gpu = back,
        }
    }
    Some(gpu)
}

pub(crate) static CHECKS: LazyLock<Arc<Scheduler<Job>>> =
    LazyLock::new(|| Arc::new(Scheduler::new(IDLE_AFTER, run_job)));

/// Queues the check of `path` on `device` (once per verdict key); the model
/// meanwhile runs on the CPU.
pub(crate) fn queue(path: &Path, kind: ModelKind, device: &Arc<Device>, file: Option<&PathBuf>) {
    let key = key(path, kind, device);
    let job = Job {
        path: path.to_path_buf(),
        kind,
        device: device.clone(),
        file: file.cloned(),
        cpu: Mutex::new(None),
    };
    if CHECKS.enqueue(key, job) {
        log::info!(
            "AI {}: on the CPU until its {} check on {} has run (queued for when the app is idle)",
            kind.name(),
            device.provider,
            device.label
        );
    }
}

/// What a load does with a GPU provider (`Model::load_checked`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Make a GPU session and use it.
    Use,
    /// Not this provider (a known "differs" or "slower").
    Skip,
    /// Check now and use the GPU if it passes (CLI, forced provider).
    CheckNow,
    /// Use the next provider (the CPU) now; check when the app is idle.
    Queue,
}

/// How checks run for a load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Checks {
    /// No check (benchmarks report the GPU's output as it is).
    Off,
    /// Before the model is used.
    Now,
    /// In the background (`queue`), the model on the CPU meanwhile.
    Idle,
}

/// `cpu_after`: the load may fall back to the CPU. A GPU-only load (Moebius)
/// has nothing to run on meanwhile, so it checks before use.
pub(crate) fn plan(known: Option<Verdict>, checks: Checks, cpu_after: bool) -> Plan {
    match (checks, known) {
        (Checks::Off, _) | (_, Some(Verdict::Faster)) => Plan::Use,
        (_, Some(Verdict::Differs | Verdict::Slower)) => Plan::Skip,
        (Checks::Idle, None) if cpu_after => Plan::Queue,
        (Checks::Now | Checks::Idle, None) => Plan::CheckNow,
    }
}

/// The verdict known for `path` on `device`, and its key.
pub(crate) fn known(
    path: &Path,
    kind: ModelKind,
    device: &Device,
    file: Option<&PathBuf>,
) -> (Option<Verdict>, String) {
    let key = key(path, kind, device);
    (verdict(&key, file), key)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WINMEM1C: an idle check runs while the app's hold lives; one stopped
    /// while its hold waited does not run, and neither does one whose
    /// memory is not free: both go behind the other checks (review r2).
    #[test]
    fn an_idle_check_runs_only_with_its_hold() {
        use crate::IdleCheckStart;
        let path = Path::new("fast_denoise_v1.onnx");
        let check = crate::IdleCheck {
            path,
            kind: ModelKind::Denoise,
            provider: Provider::Cuda,
        };
        let stop = Stop::new();
        assert!(matches!(hold_for(&check, None, &stop), Ok(None)));

        fn granted(
            check: &crate::IdleCheck<'_>,
            stopped: &dyn Fn() -> bool,
            _: Arc<dyn Fn() + Send + Sync>,
        ) -> IdleCheckStart {
            assert_eq!(check.path, Path::new("fast_denoise_v1.onnx"));
            assert_eq!(
                (check.kind, check.provider),
                (ModelKind::Denoise, Provider::Cuda)
            );
            assert!(!stopped());
            IdleCheckStart::Now(Some(Arc::new(7u32)))
        }
        let held = hold_for(&check, Some(granted), &stop).expect("goes on");
        assert_eq!(held.unwrap().downcast_ref::<u32>(), Some(&7));

        fn not_free(
            _: &crate::IdleCheck<'_>,
            _: &dyn Fn() -> bool,
            _: Arc<dyn Fn() + Send + Sync>,
        ) -> IdleCheckStart {
            IdleCheckStart::Later
        }
        assert!(matches!(
            hold_for(&check, Some(not_free), &stop),
            Err(Ran::Later)
        ));

        // The photographer's work stopped the check while its hold waited.
        fn stopped_while_waiting(
            _: &crate::IdleCheck<'_>,
            stopped: &dyn Fn() -> bool,
            stop: Arc<dyn Fn() + Send + Sync>,
        ) -> IdleCheckStart {
            stop();
            assert!(stopped(), "the hold sees the stop and gives up");
            IdleCheckStart::Later
        }
        let stop = Stop::new();
        assert!(matches!(
            hold_for(&check, Some(stopped_while_waiting), &stop),
            Err(Ran::Later)
        ));
        assert!(stop.stopped());

        // Granted just as the work stopped it: it does not run either.
        fn granted_as_stopped(
            _: &crate::IdleCheck<'_>,
            _: &dyn Fn() -> bool,
            stop: Arc<dyn Fn() + Send + Sync>,
        ) -> IdleCheckStart {
            stop();
            IdleCheckStart::Now(Some(Arc::new(7u32)))
        }
        assert!(matches!(
            hold_for(&check, Some(granted_as_stopped), &Stop::new()),
            Err(Ran::Later)
        ));
    }

    /// A replaced model file, another ONNX Runtime build or another plugin
    /// version as the runtime reports it gets a check of its own.
    #[test]
    fn verdicts_are_per_model_file_runtime_and_plugin_version() {
        let dir = tempfile_dir("key");
        let model = dir.join("model.onnx");
        std::fs::write(&model, b"weights").unwrap();
        let device = "WebGpu |  GPU 10de:2216 [Discrete=1 pci_bus_id=0000:26:00.0 version=0.4.0] | plugin.so:7";
        let first = key_of(
            &model,
            "git-branch=rel-1.30.0, git-commit-id=abc",
            device,
            "",
        );
        assert_eq!(
            key_of(
                &model,
                "git-branch=rel-1.30.0, git-commit-id=abc",
                device,
                ""
            ),
            first
        );
        let other_runtime = key_of(
            &model,
            "git-branch=rel-1.31.0, git-commit-id=def",
            device,
            "",
        );
        assert_ne!(other_runtime, first);
        let other_plugin = device.replace("version=0.4.0", "version=0.5.0");
        assert_ne!(
            key_of(
                &model,
                "git-branch=rel-1.30.0, git-commit-id=abc",
                &other_plugin,
                ""
            ),
            first
        );
        // The same size, written again (a new download or install).
        let file = std::fs::File::options().write(true).open(&model).unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
            .unwrap();
        assert_ne!(
            key_of(
                &model,
                "git-branch=rel-1.30.0, git-commit-id=abc",
                device,
                ""
            ),
            first
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_runtime_build_is_its_version_without_compiler_flags() {
        assert_eq!(
            runtime_build(
                "ORT Build Info: git-branch=rel-1.19.0, git-commit-id=26250ae, build type=Release, cmake cxx flags: /DWIN32"
            ),
            "git-branch=rel-1.19.0, git-commit-id=26250ae, build type=Release"
        );
    }

    fn tempfile_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rawtonic-onnx-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn verdicts_survive_a_save_and_load() {
        let dir = std::env::temp_dir().join(format!("rawtonic-onnx-checks-{}", std::process::id()));
        let file = dir.join("gpu-checks.tsv");
        let mut verdicts = HashMap::new();
        verdicts.insert(
            "a.onnx:1 | WebGPU | GPU 10de:2684 | p.so:2".to_string(),
            Verdict::Faster,
        );
        verdicts.insert(
            "b.onnx:3 | WebGPU | GPU 10de:2684 | p.so:2".to_string(),
            Verdict::Differs,
        );
        verdicts.insert(
            "c.onnx:3 | WebGPU | GPU 1002:1681 | p.dll:2".to_string(),
            Verdict::Slower,
        );
        save_file(&file, &verdicts).unwrap();
        assert_eq!(load_file(&file), verdicts);
        assert!(!file.with_extension("partial").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A device accepted before the speed comparison keeps its models.
    #[test]
    fn an_old_ok_without_a_speed_comparison_stays_accepted() {
        let dir = tempfile_dir("old-ok");
        let file = dir.join("gpu-checks.tsv");
        std::fs::write(&file, "ok\ta | WebGPU\ndiffers\tb | WebGPU\n").unwrap();
        let verdicts = load_file(&file);
        assert_eq!(verdicts.get("a | WebGPU"), Some(&Verdict::Faster));
        assert_eq!(verdicts.get("b | WebGPU"), Some(&Verdict::Differs));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_stalled_gpu_check_is_left_behind() {
        struct Hold(std::sync::mpsc::Sender<()>);
        impl Drop for Hold {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let (released, release) = std::sync::mpsc::channel();
        let (resume, hang) = std::sync::mpsc::channel::<()>();
        let hang = Mutex::new(hang);
        let started = Instant::now();
        let end = gpu_runs(
            || Ok(()),
            move |_: &mut ()| {
                let _ = hang.lock().unwrap().recv();
                Ok(())
            },
            Duration::from_millis(10),
            Duration::from_millis(200),
            &Stop::new(),
            Some(Arc::new(Hold(released))),
        )
        .unwrap();
        assert!(matches!(end, GpuEnd::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(matches!(
            release.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        resume.send(()).unwrap();
        release.recv_timeout(Duration::from_secs(2)).unwrap();
    }

    /// A session whose creation hangs (shader compiles) is bounded too.
    #[test]
    fn a_gpu_session_that_never_gets_made_is_left_behind() {
        let (_never, hang) = std::sync::mpsc::channel::<()>();
        let end = gpu_runs(
            move || {
                let _ = hang.recv();
                Ok(())
            },
            |_: &mut ()| Ok(()),
            Duration::from_millis(10),
            Duration::from_millis(200),
            &Stop::new(),
            None,
        )
        .unwrap();
        assert!(matches!(end, GpuEnd::TimedOut));
    }

    /// A stopped check waits for its GPU thread (here it ends at the stop,
    /// as a terminated ONNX run does), skips the warm run and keeps nothing.
    #[test]
    fn a_stopped_gpu_check_ends_its_runs_and_has_no_result() {
        let stop = Stop::new();
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = stopped.clone();
        stop.on_stop(move || seen.store(true, std::sync::atomic::Ordering::SeqCst));
        let calls = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = calls.clone();
        let stopper = stop.clone();
        let flag = stopped.clone();
        let end: GpuEnd<(), ()> = gpu_runs(
            || Ok(()),
            move |_: &mut ()| {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                stopper.stop();
                while !flag.load(std::sync::atomic::Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                // Slower than the CPU's 1 ms: a warm run would follow.
                std::thread::sleep(Duration::from_millis(5));
                Err(anyhow!("Exiting due to terminate flag being set to true."))
            },
            Duration::from_millis(1),
            Duration::from_secs(5),
            &stop,
            None,
        )
        .unwrap();
        assert!(matches!(end, GpuEnd::Stopped));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// The runs are timed on a clock the test moves itself, so no scheduler
    /// delay can push the first run over the refusal threshold.
    #[test]
    fn a_slow_first_gpu_run_is_timed_again_warm() {
        let clock = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (ticks, reads) = (clock.clone(), clock.clone());
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = calls.clone();
        let GpuEnd::Ran(_, (_, first, warm)) = gpu_runs_on(
            || Ok(()),
            move |_: &mut ()| {
                // The first run compiles: 1.1x the CPU's 300 ms, a warm one
                // takes the CPU's time less a quarter.
                let took = if counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    330
                } else {
                    225
                };
                ticks.fetch_add(took, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
            Duration::from_millis(300),
            Duration::from_secs(5),
            &Stop::new(),
            None,
            move || Duration::from_millis(reads.load(std::sync::atomic::Ordering::SeqCst)),
        )
        .unwrap() else {
            panic!("the runs did not finish");
        };
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(first, Duration::from_millis(330));
        assert_eq!(warm, Some(Duration::from_millis(225)));
    }

    /// A first run beyond 1.2x the CPU is refused without a warm run.
    #[test]
    fn a_much_slower_first_gpu_run_needs_no_warm_run() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = calls.clone();
        let GpuEnd::Ran(_, (_, first, warm)) = gpu_runs(
            || Ok(()),
            move |_: &mut ()| {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(60));
                Ok(())
            },
            Duration::from_millis(20),
            Duration::from_secs(5),
            &Stop::new(),
            None,
        )
        .unwrap() else {
            panic!("the runs did not finish");
        };
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(warm, None);
        assert_eq!(
            speed_verdict(Duration::from_millis(20), first, warm),
            Verdict::Slower
        );
    }

    /// GPUCHK1: loads that ask for the same first check at once measure it
    /// once; the others wait and use its verdict.
    #[test]
    fn concurrent_first_loads_measure_their_check_once() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let verdict_now = Mutex::new(None);
        let measured = AtomicU32::new(0);
        let adopted = AtomicU32::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let result = run_once(
                        "gpuchk1-test-key",
                        || *verdict_now.lock().unwrap(),
                        || {
                            measured.fetch_add(1, Ordering::SeqCst);
                            std::thread::sleep(Duration::from_millis(50));
                            *verdict_now.lock().unwrap() = Some(Verdict::Faster);
                            Ok(())
                        },
                        || {
                            adopted.fetch_add(1, Ordering::SeqCst);
                            Ok(())
                        },
                    );
                    assert!(result.is_ok());
                });
            }
        });
        assert_eq!(measured.load(Ordering::SeqCst), 1);
        assert_eq!(adopted.load(Ordering::SeqCst), 3);
        // A verdict that rejected the GPU is an error for the waiting loads.
        *verdict_now.lock().unwrap() = Some(Verdict::Slower);
        let waiting = run_once(
            "gpuchk1-test-key",
            || *verdict_now.lock().unwrap(),
            || Ok(()),
            || Ok(()),
        );
        assert!(waiting.is_err());
    }

    /// The app's first load of a model without a verdict uses the CPU and
    /// queues the check; the CLI and a forced provider check at once; a
    /// known verdict decides without a check.
    #[test]
    fn a_load_without_a_verdict_goes_to_the_cpu_and_queues_the_check() {
        assert_eq!(plan(None, Checks::Idle, true), Plan::Queue);
        // Without a CPU to fall back to (Moebius), the check runs first.
        assert_eq!(plan(None, Checks::Idle, false), Plan::CheckNow);
        assert_eq!(plan(None, Checks::Now, true), Plan::CheckNow);
        assert_eq!(plan(None, Checks::Off, true), Plan::Use);
        for checks in [Checks::Idle, Checks::Now] {
            assert_eq!(plan(Some(Verdict::Faster), checks, true), Plan::Use);
            // A GPU whose output differed stays off, also from the queue.
            assert_eq!(plan(Some(Verdict::Differs), checks, true), Plan::Skip);
            assert_eq!(plan(Some(Verdict::Slower), checks, true), Plan::Skip);
        }
    }

    /// A verdict a background check commits is in the file and in memory,
    /// so the next load (and the CLI, and the next session) uses it; a
    /// stopped check's verdict is not.
    #[test]
    fn a_committed_verdict_decides_the_next_load_and_a_stopped_one_does_not() {
        let dir = tempfile_dir("committed");
        let file = dir.join("ai-gpu-checks.tsv");
        let key = format!("committed-{}.onnx | WebGPU", std::process::id());
        let stopped_key = format!("stopped-{}.onnx | WebGPU", std::process::id());
        assert_eq!(
            plan(verdict(&key, Some(&file)), Checks::Idle, true),
            Plan::Queue
        );
        let started = Instant::now();
        let stop = Stop::new();
        let gpu = conclude(
            key.clone(),
            ModelKind::Subject,
            (Provider::WebGpu, "test GPU"),
            Some(&file),
            (started, ""),
            Ok(Measured::Refused(Verdict::Slower, anyhow!("slower"))),
            &stop,
            |_, gpu| Some(gpu),
        );
        assert!(gpu.is_some_and(|r| r.is_err()));
        assert_eq!(
            plan(verdict(&key, Some(&file)), Checks::Idle, true),
            Plan::Skip
        );
        assert_eq!(load_file(&file).get(&key), Some(&Verdict::Slower));
        let stop = Stop::new();
        stop.stop();
        assert!(
            conclude(
                stopped_key.clone(),
                ModelKind::Subject,
                (Provider::WebGpu, "test GPU"),
                Some(&file),
                (started, ""),
                Ok(Measured::Refused(Verdict::Differs, anyhow!("differs"))),
                &stop,
                |_, gpu| Some(gpu),
            )
            .is_none()
        );
        assert_eq!(verdict(&stopped_key, Some(&file)), None);
        assert!(!load_file(&file).contains_key(&stopped_key));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_a_clearly_faster_gpu_is_used() {
        let ms = Duration::from_millis;
        // The 680M's BiRefNet (gap G76): 8.5 s on the CPU, 14-19 s warm.
        assert_eq!(
            speed_verdict(ms(8_500), ms(19_000), Some(ms(14_000))),
            Verdict::Slower
        );
        // WAIFC on the 680M: CPU 14.0 s, first 16.1 s, warm 13.4 s (4 %).
        assert_eq!(
            speed_verdict(ms(13_997), ms(16_095), Some(ms(13_402))),
            Verdict::Slower
        );
        // RTX 3080 (WebGPU, Vulkan): 9.5 s on the CPU, 0.73 s.
        assert_eq!(speed_verdict(ms(9_500), ms(730), None), Verdict::Faster);
        // Clearly faster warm, but a first run the photographer waits for
        // that is much slower than the CPU.
        assert_eq!(
            speed_verdict(ms(10_000), ms(13_000), Some(ms(5_000))),
            Verdict::Slower
        );
        assert_eq!(
            speed_verdict(ms(10_000), ms(12_000), Some(ms(8_500))),
            Verdict::Faster
        );
        assert_eq!(
            speed_verdict(ms(10_000), ms(11_000), Some(ms(8_600))),
            Verdict::Slower
        );
    }

    /// A faster GPU's session goes to the first model still on the CPU; a
    /// model that is on a GPU already (or none) leaves it to be dropped.
    #[test]
    fn a_faster_verdict_moves_the_waiting_cpu_model_to_the_gpu() {
        let on_gpu = Arc::new(Slot::new("subject", "gpu", Provider::WebGpu));
        let on_cpu = Arc::new(Slot::new("subject", "cpu", Provider::Cpu));
        assert_eq!(
            adopt_into(
                [on_gpu.clone(), on_cpu.clone()],
                "checked",
                Provider::WebGpu
            ),
            None
        );
        assert_eq!(on_cpu.provider(), Provider::WebGpu);
        assert_eq!(on_cpu.session().with(|s| *s), "checked");
        assert_eq!(on_gpu.session().with(|s| *s), "gpu");
        assert_eq!(
            adopt_into([on_cpu], "again", Provider::WebGpu),
            Some("again")
        );
        assert_eq!(
            adopt_into(Vec::<Arc<Slot<&str>>>::new(), "x", Provider::WebGpu),
            Some("x")
        );
    }

    /// A fake session that counts the sessions alive and their peak.
    struct Counted {
        alive: Arc<std::sync::atomic::AtomicUsize>,
        on: &'static str,
    }

    impl Counted {
        fn new(
            on: &'static str,
            alive: &Arc<std::sync::atomic::AtomicUsize>,
            peak: &Arc<std::sync::atomic::AtomicUsize>,
        ) -> Self {
            use std::sync::atomic::Ordering::SeqCst;
            let now = alive.fetch_add(1, SeqCst) + 1;
            peak.fetch_max(now, SeqCst);
            Self {
                alive: alive.clone(),
                on,
            }
        }
    }

    impl Drop for Counted {
        fn drop(&mut self) {
            self.alive.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn counters() -> (
        Arc<std::sync::atomic::AtomicUsize>,
        Arc<std::sync::atomic::AtomicUsize>,
    ) {
        Default::default()
    }

    /// The CLI and a forced provider (WMSK1's path): the check's own CPU
    /// session is gone before the GPU session is made, so one session of
    /// the model is alive at a time.
    #[test]
    fn a_check_before_use_drops_its_cpu_session_before_the_gpu_one() {
        use std::sync::atomic::Ordering::SeqCst;
        let (alive, peak) = counters();
        // As `cpu_run`: its own session, dropped when it returns.
        let mut cpu = CpuSession::new(None, || Ok(Counted::new("cpu", &alive, &peak))).unwrap();
        assert_eq!(cpu.with(|s| s.on), "cpu");
        drop(cpu);
        assert_eq!(alive.load(SeqCst), 0);
        let (a, p) = (alive.clone(), peak.clone());
        let end = gpu_runs(
            move || Ok(Counted::new("gpu", &a, &p)),
            |gpu: &mut Counted| Ok(gpu.on),
            Duration::from_millis(10),
            Duration::from_secs(10),
            &Stop::new(),
            None,
        )
        .unwrap();
        assert!(matches!(end, GpuEnd::Ran(_, ("gpu", _, _))));
        drop(end);
        assert_eq!(peak.load(SeqCst), 1);
        assert_eq!(alive.load(SeqCst), 0);
    }

    /// The app's idle check: the CPU run borrows the session of the model
    /// that waits on the CPU (no second CPU session), the GPU session is
    /// the only one the check makes, and the CPU session goes once the GPU
    /// one is adopted.
    #[test]
    fn an_idle_check_borrows_the_waiting_models_cpu_session() {
        use std::sync::atomic::Ordering::SeqCst;
        let (alive, peak) = counters();
        let on_gpu = Arc::new(Slot::new(
            "subject",
            Counted::new("other gpu", &alive, &peak),
            Provider::WebGpu,
        ));
        let waiting = Arc::new(Slot::new(
            "subject",
            Counted::new("loaded cpu", &alive, &peak),
            Provider::Cpu,
        ));
        let borrowed = cpu_session_of([on_gpu.clone(), waiting.clone()]);
        let mut cpu = CpuSession::new(borrowed, || -> Result<Counted> {
            panic!("a second CPU session")
        })
        .unwrap();
        assert_eq!(cpu.with(|s| s.on), "loaded cpu");
        drop(cpu);
        assert_eq!(peak.load(SeqCst), 2);
        let gpu = Counted::new("checked gpu", &alive, &peak);
        // The loaded CPU model, the other model's GPU session and the
        // check's GPU session; never a check's CPU session.
        assert_eq!(peak.load(SeqCst), 3);
        assert!(adopt_into([waiting.clone()], gpu, Provider::WebGpu).is_none());
        assert_eq!(alive.load(SeqCst), 2);
        assert_eq!(waiting.session().with(|s| s.on), "checked gpu");
        drop((on_gpu, waiting));
        assert_eq!(alive.load(SeqCst), 0);
    }

    /// A check queued in the scheduler that runs on a borrowed session
    /// until it is stopped (as a terminated ONNX run ends).
    struct BorrowingJob {
        held: Arc<Held<Counted>>,
        running: Mutex<std::sync::mpsc::Sender<()>>,
    }

    fn run_borrowing(job: &BorrowingJob, stop: &Arc<Stop>) -> Ran {
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stopped.clone();
        stop.on_stop(move || flag.store(true, std::sync::atomic::Ordering::SeqCst));
        let mut cpu = CpuSession::new(Some(job.held.clone()), || -> Result<Counted> {
            panic!("a second CPU session")
        })
        .unwrap();
        cpu.with(|_| {
            job.running.lock().unwrap().send(()).unwrap();
            let t = Instant::now();
            while !stopped.load(std::sync::atomic::Ordering::SeqCst) {
                assert!(t.elapsed() < Duration::from_secs(10), "never stopped");
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        Ran::Stopped
    }

    /// A click during an idle check's run on the borrowed session: the
    /// model's run notes itself busy (`Model::run`), which stops the
    /// running check, and the click gets the session at once.
    #[test]
    fn a_click_gets_the_borrowed_session_back_when_it_stops_the_check() {
        let (alive, peak) = counters();
        let waiting = Arc::new(Slot::new(
            "subject",
            Counted::new("loaded cpu", &alive, &peak),
            Provider::Cpu,
        ));
        let (running, started) = std::sync::mpsc::channel();
        let scheduler = Arc::new(Scheduler::new(Duration::ZERO, run_borrowing));
        assert!(scheduler.enqueue(
            "borrowing".to_string(),
            BorrowingJob {
                held: cpu_session_of([waiting.clone()]).unwrap(),
                running: Mutex::new(running),
            },
        ));
        started.recv_timeout(Duration::from_secs(10)).unwrap();
        let clicked = Instant::now();
        let busy = scheduler.busy();
        assert_eq!(waiting.session().with(|s| s.on), "loaded cpu");
        assert!(clicked.elapsed() < Duration::from_millis(500));
        scheduler.shut();
        drop(busy);
    }

    /// Without a model waiting on the CPU (it was unloaded, or moved to a
    /// GPU), the check makes its own CPU session.
    #[test]
    fn a_check_without_a_waiting_cpu_model_makes_its_own_session() {
        let (alive, peak) = counters();
        let on_gpu = Arc::new(Slot::new(
            "subject",
            Counted::new("gpu", &alive, &peak),
            Provider::WebGpu,
        ));
        assert!(cpu_session_of([on_gpu]).is_none());
        assert!(cpu_session_of(Vec::<Arc<Slot<Counted>>>::new()).is_none());
    }

    /// The memory an idle check's CPU part costs beside the model the app
    /// loaded on the CPU: `AIM1_MODE=borrow` runs it on that model's
    /// session (as now), `own` on a second session (as before). Measure
    /// each mode in a process of its own (`/usr/bin/time -l`); `loaded`
    /// only loads the model; `handoff` times a click's wait for the
    /// borrowed session.
    #[test]
    #[ignore = "needs ORT_DYLIB_PATH, AIM1_MODEL (BiRefNet) and AIM1_MODE"]
    fn idle_check_cpu_part_memory_probe() {
        let path = PathBuf::from(std::env::var("AIM1_MODEL").expect("AIM1_MODEL"));
        let mode = std::env::var("AIM1_MODE").expect("AIM1_MODE");
        let started = Instant::now();
        let model = crate::Model::load_checked(
            &path,
            ModelKind::Subject,
            &[Provider::Cpu],
            &[],
            Checks::Off,
        )
        .unwrap();
        println!("loaded in {} ms", started.elapsed().as_millis());
        if mode == "handoff" {
            // A click `AIM1_CLICK_MS` into the check's run on the borrowed
            // session: the time from the stop until it has the session.
            let after: u64 = std::env::var("AIM1_CLICK_MS").map_or(1500, |v| v.parse().unwrap());
            let stop = Stop::new();
            let (check_stop, borrowed) = (stop.clone(), Some(model.state.session()));
            let check = std::thread::spawn(move || {
                cpu_run(&path, ModelKind::Subject, borrowed, &check_stop).unwrap()
            });
            std::thread::sleep(Duration::from_millis(after));
            let clicked = Instant::now();
            stop.stop();
            model.state.session().with(|_| ());
            println!(
                "handoff after {after} ms: session back in {:.1} ms",
                clicked.elapsed().as_secs_f64() * 1000.0
            );
            assert!(check.join().unwrap().is_none());
            return;
        }
        let borrowed = match mode.as_str() {
            "loaded" => return,
            "borrow" => Some(model.state.session()),
            "own" => None,
            other => panic!("AIM1_MODE {other}"),
        };
        let started = Instant::now();
        let cpu = cpu_run(&path, ModelKind::Subject, borrowed, &Stop::new())
            .unwrap()
            .unwrap();
        println!(
            "{mode}: CPU part in {} ms (run {} ms)",
            started.elapsed().as_millis(),
            cpu.time.as_millis()
        );
    }

    #[test]
    fn a_missing_file_has_no_verdicts() {
        assert!(load_file(Path::new("/nonexistent/rawtonic/gpu-checks.tsv")).is_empty());
    }
}
