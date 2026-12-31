// SPDX-License-Identifier: AGPL-3.0-or-later
//! The two places that create a wgpu instance, the start of the graphics
//! (`rawtonic_gpu::device_start`) and the look for an integrated GPU before
//! a large AI model loads (`rawtonic_onnx::candidates`), at the same time.
#![cfg(target_os = "linux")]

use std::sync::{Arc, Barrier};
use std::time::Duration;

use rawtonic_onnx::{ModelKind, Provider, Settings};

/// The start of the graphics, as the app and the CLI do it.
fn start_graphics() {
    use rawtonic_gpu::device_start::{start_device, usable_backends};
    let none_left_out = usable_backends() - usable_backends();
    let _ = start_device(|_| None, none_left_out, |_| {});
}

/// The first use of a large AI model, up to the choice of its provider.
fn choose_ai_provider(plugins: &tempfile::TempDir) {
    let settings = Settings {
        plugin_dirs: vec![plugins.path().to_path_buf()],
        ..Settings::default()
    };
    rawtonic_onnx::candidates(ModelKind::Subject, &settings, None);
}

/// A folder with the WebGPU plugin. It only has to exist: nothing loads it.
fn plugin_folder() -> tempfile::TempDir {
    let plugins = tempfile::tempdir().unwrap();
    let file = Provider::WebGpu.library_file().unwrap();
    std::fs::write(plugins.path().join(file), b"").unwrap();
    plugins
}

/// One try at the crash of NVIDIA's Vulkan loader; it needs a fresh process
/// each time, so run the test binary in a loop and count its exit codes.
/// `RAWTONIC_GPU_FAIL_BACKENDS=vulkan,gl` leaves the device itself out. The
/// AI path starts 0 to 1.9 ms after the other, by the process id.
#[test]
#[ignore = "requires a native GPU; one try per process, run it in a loop"]
fn both_paths_at_once() {
    let plugins = plugin_folder();
    let later = Duration::from_micros(u64::from(std::process::id() % 20) * 100);
    let together = Arc::new(Barrier::new(2));
    let graphics = {
        let together = Arc::clone(&together);
        std::thread::spawn(move || {
            together.wait();
            start_graphics();
        })
    };
    together.wait();
    if !later.is_zero() {
        std::thread::sleep(later);
    }
    choose_ai_provider(&plugins);
    graphics.join().unwrap();
}

/// Neither path creates an instance while another one is being created: with
/// the turn taken here both wait, and both go on once it is given back.
#[test]
fn both_paths_wait_for_their_turn() {
    let plugins = plugin_folder();
    let (done, finished) = std::sync::mpsc::channel();
    let turn = rawtonic_runtime::gpu_instance::creating();
    let graphics_done = done.clone();
    let graphics = std::thread::spawn(move || {
        start_graphics();
        let _ = graphics_done.send("graphics");
    });
    let ai = std::thread::spawn(move || {
        choose_ai_provider(&plugins);
        let _ = done.send("AI");
    });
    let early = finished.recv_timeout(Duration::from_secs(3));
    assert!(early.is_err(), "{early:?} did not wait");
    drop(turn);
    graphics.join().unwrap();
    ai.join().unwrap();
}
