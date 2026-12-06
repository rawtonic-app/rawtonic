//! While the user edits in Develop or an AI run they asked for computes, a
//! batch export runs on a few CPUs.
//!
//! Export threads run below the editor's priority (`export_processing`), yet
//! during a 200-photo export on a 6-core laptop (Radeon 680M, RADV) drags
//! drew 27 previews against 59 idle, and 23 with the export threads on
//! SCHED_IDLE: the editor lacked not CPU time but what busy cores share
//! (memory bandwidth, caches, package power). Its webview took 50–75 ms per
//! preview instead of 10. With the export on 2 of the 12 CPUs, drags drew 49
//! (4 CPUs: 45; notes: parity-gaps/G44). So while the Develop view renders,
//! and for [`EDITING_HOLD`] after its last frame, export threads run on
//! [`few_cpus`] only; then on all again (Linux).
//!
//! The same holds for an AI run the photographer asked for (an object
//! click, Subject, Sky; `Broker::asked_computing`) until its answer, on
//! Linux and Windows (with one processor group), unless it waits for an
//! export's photo to end (`memory_turns`): on a 12-thread PC a CPU object click's model load and
//! first encode took 2.6 s alone, 4.1 s beside a 2-worker export on idle
//! time (the lowest priority, as Windows' export threads have since OBJW6),
//! and 2.9 s with the export on the last sixth of the CPUs while it
//! computed; the export of 8 photos took 13.3 s and 14.7 s with the click,
//! 11.1 s without. One CPU gave 2.7 s at the same export time; 3, 4 and 6
//! CPUs 3.1, 3.3 and 4.0 s, the export 14.4, 13.9 and 13.3 s (notes:
//! benchmark-results/objw7-2026-12-06). The sixth, as for editing.
//!
//! macOS has no thread affinity, and its exports did not starve the editor
//! (G44, Mac mini).

use std::sync::Arc;
#[cfg(any(target_os = "linux", windows))]
use std::sync::{Mutex, Weak};
#[cfg(any(target_os = "linux", windows))]
use std::time::Duration;

/// How long after the Develop view's last frame the export keeps to few
/// CPUs: longer than the pauses within one edit.
#[cfg(target_os = "linux")]
const EDITING_HOLD: Duration = Duration::from_secs(1);

/// How often the export checks whether the Develop view renders or an asked
/// AI run computes.
#[cfg(any(target_os = "linux", windows))]
const POLL: Duration = Duration::from_millis(20);

/// The CPUs an export runs on while the user edits or an asked AI run
/// computes: the last sixth of the CPUs it may use, at least one.
#[cfg(any(target_os = "linux", windows, test))]
fn few_cpus(all: &[usize]) -> &[usize] {
    &all[all.len() - (all.len() / 6).max(1).min(all.len())..]
}

/// Whether the export keeps to few CPUs now.
#[cfg(any(target_os = "linux", windows))]
fn wanted() -> bool {
    // The editing rule is measured on Linux only (G44).
    #[cfg(target_os = "linux")]
    let editing = crate::gpu_processing::foreground_rendered_within(EDITING_HOLD);
    #[cfg(not(target_os = "linux"))]
    let editing = false;
    editing || asked_computes()
}

/// An asked AI run computes: granted and not answered, and not waiting for
/// its turn behind the export's photo in flight (where AI runs and exports
/// take turns, `memory_turns`), which it would only slow down.
#[cfg(any(target_os = "linux", windows))]
fn asked_computes() -> bool {
    crate::memory_broker::BROKER.asked_computing()
        && !rawtonic_gpu::memory_turns::photographer_run_waits()
}

/// The threads of one export run.
pub(crate) struct ExportCpus {
    #[cfg(any(target_os = "linux", windows))]
    threads: Mutex<Threads>,
}

#[cfg(any(target_os = "linux", windows))]
#[derive(Default)]
struct Threads {
    list: Vec<Thread>,
    confined: bool,
}

#[cfg(any(target_os = "linux", windows))]
impl ExportCpus {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            threads: Mutex::default(),
        })
    }

    /// Adds the calling thread, from an export pool's start handler.
    pub(crate) fn add_current_thread(&self) {
        let Some(thread) = Thread::current() else {
            return;
        };
        let mut threads = self.threads.lock().unwrap_or_else(|e| e.into_inner());
        if threads.confined {
            thread.keep_to_few(true);
        }
        threads.list.push(thread);
    }

    fn confine(&self, few: bool) {
        let mut threads = self.threads.lock().unwrap_or_else(|e| e.into_inner());
        if threads.confined == few {
            return;
        }
        threads.confined = few;
        for thread in &threads.list {
            thread.keep_to_few(few);
        }
    }

    /// Confines the threads while `few` holds, for as long as the run keeps
    /// `self`.
    fn follow(self: &Arc<Self>, few: impl Fn() -> bool + Send + 'static) {
        let run = Arc::downgrade(self);
        let follow = move || {
            let run: Weak<Self> = run;
            loop {
                std::thread::sleep(POLL);
                let Some(cpus) = run.upgrade() else { break };
                cpus.confine(few());
            }
        };
        if let Err(error) = std::thread::Builder::new()
            .name("export-cpus".into())
            .spawn(follow)
        {
            log::warn!("Export keeps all CPUs while editing or an asked AI run computes: {error}");
        }
    }

    /// Follows the Develop view's renders and the asked AI runs.
    pub(crate) fn follow_editor(self: &Arc<Self>) {
        self.follow(wanted);
    }
}

/// An export thread and the CPUs it may use.
#[cfg(target_os = "linux")]
struct Thread {
    id: libc::pid_t,
    all: Vec<usize>,
}

#[cfg(target_os = "linux")]
impl Thread {
    fn current() -> Option<Self> {
        // SAFETY: no arguments; returns the calling thread's id.
        let id = unsafe { libc::gettid() };
        let all = cpus_of(0);
        (!all.is_empty()).then_some(Self { id, all })
    }

    /// A thread that has ended fails the call, which changes nothing.
    fn keep_to_few(&self, few: bool) {
        let cpus = if few { few_cpus(&self.all) } else { &self.all };
        // SAFETY: as in `cpus_of`; CPU numbers come from sched_getaffinity,
        // so below CPU_SETSIZE.
        unsafe {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            for &cpu in cpus {
                libc::CPU_SET(cpu, &mut set);
            }
            libc::sched_setaffinity(self.id, std::mem::size_of::<libc::cpu_set_t>(), &set);
        }
    }
}

/// The CPUs thread `id` (0: the calling one) may use.
#[cfg(target_os = "linux")]
fn cpus_of(id: libc::pid_t) -> Vec<usize> {
    // SAFETY: a zeroed cpu_set_t is the empty set; the kernel fills it for
    // the thread and the CPU_ISSET reads stay within it.
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        if libc::sched_getaffinity(id, std::mem::size_of::<libc::cpu_set_t>(), &mut set) != 0 {
            return Vec::new();
        }
        (0..libc::CPU_SETSIZE as usize)
            .filter(|&cpu| libc::CPU_ISSET(cpu, &set))
            .collect()
    }
}

/// An export thread: a handle to it and the processor group and CPUs it
/// may use (a thread runs in one group; machines with more than 64 CPUs
/// have several).
#[cfg(windows)]
struct Thread {
    handle: windows::Win32::Foundation::HANDLE,
    all: windows::Win32::System::SystemInformation::GROUP_AFFINITY,
}

#[cfg(windows)]
impl Thread {
    fn current() -> Option<Self> {
        use windows::Win32::System::SystemInformation::GROUP_AFFINITY;
        use windows::Win32::System::Threading::GetActiveProcessorGroupCount;
        use windows::Win32::System::Threading::{
            GetCurrentThread, GetCurrentThreadId, GetThreadGroupAffinity, OpenThread,
            THREAD_QUERY_INFORMATION, THREAD_SET_INFORMATION,
        };
        // With several processor groups (more than 64 CPUs) a thread may be
        // scheduled across them, which setting its group affinity back
        // would end: such a machine keeps all CPUs (review r1).
        // SAFETY: no arguments.
        if unsafe { GetActiveProcessorGroupCount() } != 1 {
            return None;
        }
        let mut all = GROUP_AFFINITY::default();
        // SAFETY: the pseudo-handle is the calling thread's; `all` outlives
        // the call.
        if !unsafe { GetThreadGroupAffinity(GetCurrentThread(), &mut all) }.as_bool() {
            return None;
        }
        // A real handle, which other threads can use (the pseudo-handle
        // means the thread that uses it).
        // SAFETY: opens this process's own running thread; closed in Drop.
        match unsafe {
            OpenThread(
                THREAD_SET_INFORMATION | THREAD_QUERY_INFORMATION,
                false,
                GetCurrentThreadId(),
            )
        } {
            Ok(handle) => Some(Self { handle, all }),
            Err(error) => {
                log::warn!("An export thread keeps all CPUs: {error}");
                None
            }
        }
    }

    /// A thread that has ended fails the call, which changes nothing.
    fn keep_to_few(&self, few: bool) {
        use windows::Win32::System::SystemInformation::GROUP_AFFINITY;
        use windows::Win32::System::Threading::SetThreadGroupAffinity;
        let affinity = GROUP_AFFINITY {
            Mask: if few {
                few_of_mask(self.all.Mask)
            } else {
                self.all.Mask
            },
            ..self.all
        };
        // SAFETY: `handle` stays open while `self` lives; `affinity`
        // outlives the call. Its result is not needed (see above).
        let _ = unsafe { SetThreadGroupAffinity(self.handle, &affinity, None) };
    }
}

#[cfg(windows)]
impl Drop for Thread {
    fn drop(&mut self) {
        // SAFETY: the handle `current` opened, closed once.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.handle) };
    }
}

/// [`few_cpus`] of an affinity mask's CPUs, as a mask.
#[cfg(any(windows, test))]
fn few_of_mask(mask: usize) -> usize {
    let all: Vec<usize> = (0..usize::BITS as usize)
        .filter(|&cpu| (mask >> cpu) & 1 == 1)
        .collect();
    few_cpus(&all).iter().fold(0, |few, &cpu| few | (1 << cpu))
}

#[cfg(not(any(target_os = "linux", windows)))]
impl ExportCpus {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {})
    }

    pub(crate) fn add_current_thread(&self) {}

    pub(crate) fn follow_editor(self: &Arc<Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn few_is_the_last_sixth_of_the_cpus() {
        let cpus: Vec<usize> = (0..12).collect();
        assert_eq!(few_cpus(&cpus), &[10, 11]);
        assert_eq!(few_cpus(&cpus[..4]), &[3]);
        assert_eq!(few_cpus(&[5]), &[5]);
        assert_eq!(few_cpus(&[]), &[] as &[usize]);
        let many: Vec<usize> = (0..32).collect();
        assert_eq!(few_cpus(&many), &[27, 28, 29, 30, 31]);
    }

    /// Windows' affinity masks: the same CPUs, also with gaps in the mask.
    #[test]
    fn few_of_a_mask_is_the_last_sixth_of_its_cpus() {
        assert_eq!(few_of_mask(0xfff), 0xc00);
        assert_eq!(few_of_mask(0b1011), 0b1000);
        assert_eq!(few_of_mask(0), 0);
        assert_eq!(few_of_mask(usize::MAX), usize::MAX << (usize::BITS - 10));
    }

    /// Export threads, also those that start meanwhile, keep to few CPUs
    /// while `few` holds (the user edits or an asked AI run computes), and
    /// get all back afterwards.
    #[cfg(target_os = "linux")]
    #[test]
    fn export_threads_keep_to_few_cpus_while_editing_or_asked() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc::channel;

        let all = cpus_of(0);
        if all.len() < 2 {
            return; // nothing to confine on one CPU
        }
        let few_set = few_cpus(&all).to_vec();
        let run = ExportCpus::new();
        let thread = |run: &Arc<ExportCpus>| {
            let (started, id) = channel();
            let (stop, stopped) = channel::<()>();
            let run = Arc::clone(run);
            let handle = std::thread::spawn(move || {
                run.add_current_thread();
                // SAFETY: as in `Thread::current`.
                started.send(unsafe { libc::gettid() }).unwrap();
                let _ = stopped.recv();
            });
            (id.recv().unwrap(), stop, handle)
        };
        let until = |id, cpus: &[usize]| {
            let start = std::time::Instant::now();
            while cpus_of(id) != cpus {
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "{:?} instead of {cpus:?}",
                    cpus_of(id)
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        };

        let (first, stop_first, first_handle) = thread(&run);
        assert_eq!(cpus_of(first), all);
        let few = Arc::new(AtomicBool::new(false));
        run.follow({
            let few = Arc::clone(&few);
            move || few.load(Ordering::SeqCst)
        });
        std::thread::sleep(POLL * 3);
        assert_eq!(cpus_of(first), all, "not while nobody edits or asks");

        few.store(true, Ordering::SeqCst);
        until(first, &few_set);
        let (second, stop_second, second_handle) = thread(&run);
        assert_eq!(cpus_of(second), few_set, "started meanwhile");

        few.store(false, Ordering::SeqCst);
        until(first, &all);
        until(second, &all);
        for (stop, handle) in [(stop_first, first_handle), (stop_second, second_handle)] {
            stop.send(()).unwrap();
            handle.join().unwrap();
        }
    }

    /// The app's rule: an asked AI run until its answer keeps the export to
    /// few CPUs (G74/OBJW7), with the shared broker.
    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn an_asked_run_until_its_answer_keeps_the_export_to_few_cpus() {
        use rawtonic_runtime::memory_budget::{Class, GB, MB, Reading, Request};
        let broker = &crate::memory_broker::BROKER;
        let read = || Reading {
            total: 16 * GB,
            available: 12 * GB,
            app: Some(GB),
        };
        let click = broker
            .try_reserve(
                Request::new(Class::Asked, "AI object selection", MB),
                &read,
                false,
                Duration::ZERO,
                None,
            )
            .expect("fits");
        assert!(asked_computes(), "computing");
        assert!(wanted());
        drop(click);
    }
}
