#!/usr/bin/env python3
"""probe.py WORKTREE: measuring points for one build of the speed gate, never committed to the product.

Patches the vendored wgpu-hal of a scratch worktree so that a build started with RAWTONIC_SPEED_PROBE logs, per
Metal command buffer, when the GPU began and ended it ("[gpu-span] START|END", epoch ms). Reference and candidate
get the same patch, so a release that has no such log line is measured with the same points as main. The files it
touches have not changed since v0.1.0-beta.4; if one does, the patch stops here instead of measuring less."""
import sys
from pathlib import Path

DIAGNOSTICS = "vendor/wgpu-hal/src/metal/rawtonic_diagnostics.rs"
ANCHOR = "pub(super) fn watch(raw: &ProtocolObject<dyn MTLCommandBuffer>) {\n"
PROBE = r'''
// ---- speed gate only (scripts/speed-gate/probe.py) ----
extern crate std;
#[repr(C)]
struct SpeedTimebase {
    numer: u32,
    denom: u32,
}
unsafe extern "C" {
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut SpeedTimebase) -> i32;
}
/// Epoch ms of a Metal host time in seconds.
fn speed_epoch(host_s: f64) -> f64 {
    static OFFSET: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    let offset = *OFFSET.get_or_init(|| {
        let mut base = SpeedTimebase { numer: 1, denom: 1 };
        let ticks = unsafe {
            mach_timebase_info(&mut base);
            mach_absolute_time()
        };
        let host_ms = ticks as f64 * f64::from(base.numer) / f64::from(base.denom) / 1e6;
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        epoch * 1e3 - host_ms
    });
    host_s * 1e3 + offset
}
fn speed_watch(raw: &ProtocolObject<dyn MTLCommandBuffer>) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("RAWTONIC_SPEED_PROBE").is_some()) {
        return;
    }
    let block = block2::RcBlock::new(|cb: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
        let cb = unsafe { cb.as_ref() };
        let (start, end): (f64, f64) =
            unsafe { (objc2::msg_send![cb, GPUStartTime], objc2::msg_send![cb, GPUEndTime]) };
        log::info!("[gpu-span] {:.3}|{:.3}", speed_epoch(start), speed_epoch(end));
    });
    unsafe { raw.addCompletedHandler(block2::RcBlock::as_ptr(&block)) };
}
'''


def patched(source):
    if source.count(ANCHOR) != 1:
        raise ValueError(f"{DIAGNOSTICS} has changed: adapt scripts/speed-gate/probe.py")
    if "speed_watch" in source:
        raise ValueError("already patched")
    return source.replace(ANCHOR, ANCHOR + "    speed_watch(raw);\n") + PROBE


if __name__ == "__main__":
    path = Path(sys.argv[1]) / DIAGNOSTICS
    try:
        path.write_text(patched(path.read_text()))
    except ValueError as error:
        sys.exit(f"speed-gate: {error}")
