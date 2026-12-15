// Rawtonic patch (RAWTONIC_PATCH.md, part 2): Metal command buffers that the
// driver aborts are logged and counted. wgpu-hal treats
// `MTLCommandBufferStatus::Error` like a completed buffer and reports
// nothing, so a buffer aborted out of memory, on a page fault or for taking
// the GPU too long ("impacting interactivity") left half-written textures
// without any trace in a log (BUG46).

use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use objc2::runtime::ProtocolObject;
use objc2_metal::{MTLCommandBuffer, MTLCommandBufferStatus, MTLDevice, MTLGPUFamily};

/// Command buffers of this process that ended with an error.
static COMMAND_BUFFER_ERRORS: AtomicU64 = AtomicU64::new(0);

/// Failed buffers logged in full; after them one line per
/// [`LOG_EVERY`] more, so a device failing every frame does not flood the log.
const LOGGED_IN_FULL: u64 = 20;
const LOG_EVERY: u64 = 100;

/// How many Metal command buffers of this process ended with an error so far.
pub fn command_buffer_errors() -> u64 {
    COMMAND_BUFFER_ERRORS.load(Ordering::Acquire)
}

/// Counts a failed buffer; whether to log it ([`LOGGED_IN_FULL`], [`LOG_EVERY`]).
fn count_failure() -> (u64, bool) {
    let n = COMMAND_BUFFER_ERRORS.fetch_add(1, Ordering::AcqRel) + 1;
    (n, n <= LOGGED_IN_FULL || n % LOG_EVERY == 0)
}

/// Logs and counts `raw` once it ends, if it ends with an error. Call before
/// `commit`.
pub(super) fn watch(raw: &ProtocolObject<dyn MTLCommandBuffer>) {
    let block = block2::RcBlock::new(|cmd_buf: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
        // SAFETY: Metal passes the buffer that completed, alive for the call.
        let cmd_buf = unsafe { cmd_buf.as_ref() };
        if cmd_buf.status() != MTLCommandBufferStatus::Error {
            return;
        }
        let (n, log_it) = count_failure();
        if !log_it {
            return;
        }
        let label = cmd_buf
            .label()
            .map_or_else(|| "(no label)".to_string(), |label| label.to_string());
        let (code, description) = cmd_buf.error().map_or_else(
            || (0, "no error object".to_string()),
            |error| (error.code(), error.localizedDescription().to_string()),
        );
        log::error!(
            "Metal command buffer '{label}' failed on the GPU (error {code}: {description}); \
                 its output textures are incomplete ({n} failed so far)"
        );
    });
    // SAFETY: the handler only reads the buffer it is given.
    unsafe { raw.addCompletedHandler(block2::RcBlock::as_ptr(&block)) };
}

/// The highest GPU families `device` supports, e.g. "apple7 mac2 metal3"
/// (an M1).
fn families(device: &ProtocolObject<dyn MTLDevice>) -> String {
    let apple = [
        (MTLGPUFamily::Apple10, "apple10"),
        (MTLGPUFamily::Apple9, "apple9"),
        (MTLGPUFamily::Apple8, "apple8"),
        (MTLGPUFamily::Apple7, "apple7"),
        (MTLGPUFamily::Apple6, "apple6"),
        (MTLGPUFamily::Apple5, "apple5"),
        (MTLGPUFamily::Apple4, "apple4"),
        (MTLGPUFamily::Apple3, "apple3"),
        (MTLGPUFamily::Apple2, "apple2"),
        (MTLGPUFamily::Apple1, "apple1"),
    ];
    let metal = [
        (MTLGPUFamily::Metal4, "metal4"),
        (MTLGPUFamily::Metal3, "metal3"),
    ];
    let mut found: Vec<&str> = Vec::new();
    for list in [&apple[..], &[(MTLGPUFamily::Mac2, "mac2")], &metal[..]] {
        if let Some((_, name)) = list
            .iter()
            .find(|(family, _)| device.supportsFamily(*family))
        {
            found.push(name);
        }
    }
    if found.is_empty() {
        "none reported".to_string()
    } else {
        found.join(" ")
    }
}

/// Logs the GPU families of `device` once per process.
pub(super) fn log_families_once(device: &ProtocolObject<dyn MTLDevice>) {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if LOGGED.swap(true, Ordering::AcqRel) {
        return;
    }
    log::info!(
        "Metal GPU '{}': families {}",
        device.name(),
        families(device)
    );
}
