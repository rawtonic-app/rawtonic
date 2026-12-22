//! TONEROOT1 study only, never merged: what the guard of tone version 30
//! sees and costs, driven by environment variables of the CLI.
//!
//! - `TONEROOT_LOG`: file every guard search appends one JSON line to,
//!   `TONEROOT_TAG`: its photo and edit;
//! - `TONEROOT_EDGES`: `edge:repeat,…`, extra proxies to measure;
//! - `TONEROOT_ONLY`: ends the process after them;
//! - `TONEROOT_STEP`: the step the picture renders with;
//! - `TONEROOT_DUMP`: folder for the probes' readbacks.

use rawtonic_engine::highlights_shadows_guard::{GuardProxy, guard_search};
use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Times {
    gpu: f64,
    input: Option<(u32, f64)>,
}

static TIMES: Mutex<Times> = Mutex::new(Times {
    gpu: 0.0,
    input: None,
});

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn log(line: &str) {
    if let Some(path) = var("TONEROOT_LOG") {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("study log");
        f.write_all(format!("{line}\n").as_bytes())
            .expect("study log");
    }
}

pub fn note_gpu(d: Duration) {
    TIMES.lock().unwrap().gpu = ms(d);
}

pub fn note_input(edge: u32, d: Duration) {
    TIMES.lock().unwrap().input = Some((edge, ms(d)));
}

pub fn note_total(d: Duration) {
    let tag = var("TONEROOT_TAG").unwrap_or_default();
    log(&format!(
        "{{\"tag\":\"{tag}\",\"kind\":\"total\",\"ms\":{:.3}}}",
        ms(d)
    ));
}

pub fn edges() -> Vec<(u32, usize)> {
    var("TONEROOT_EDGES")
        .map(|v| {
            v.split(',')
                .map(|e| {
                    let (edge, repeat) = e.split_once(':').unwrap_or((e, "1"));
                    (edge.parse().expect("edge"), repeat.parse().expect("repeat"))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn done() {
    if var("TONEROOT_ONLY").is_some() {
        std::process::exit(0);
    }
}

pub fn dump(pass0: &[u16], pass1: &[u16], width: u32, height: u32) {
    let Some(dir) = var("TONEROOT_DUMP") else {
        return;
    };
    let tag = var("TONEROOT_TAG").unwrap_or_default().replace('/', "_");
    let path = format!("{dir}/{tag}_{width}x{height}.u16");
    if std::path::Path::new(&path).exists() {
        return;
    }
    // r g b z q per pixel.
    let mut out = Vec::with_capacity(width as usize * height as usize * 10);
    for (a, b) in pass0.as_chunks::<4>().0.iter().zip(pass1.as_chunks::<4>().0) {
        for v in [a[0], a[1], a[2], a[3], b[0]] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    std::fs::write(path, out).expect("study dump");
}

pub fn guard_step(proxy: &GuardProxy) -> f32 {
    let long = proxy.width.max(proxy.height);
    // The study's pixel measures belong to the 1200 px proxy; a smaller one
    // scales them (a photo smaller than 1200 px keeps them).
    let extra = TIMES.lock().unwrap().input;
    let k = match extra {
        Some((edge, _)) if edge < 1200 && long == edge as usize => edge as f32 / 1200.0,
        _ => 1.0,
    };
    let start = Instant::now();
    let seen = guard_search(proxy, k);
    let cpu = ms(start.elapsed());
    let gpu = TIMES.lock().unwrap().gpu;
    let tag = var("TONEROOT_TAG").unwrap_or_default();
    log(&format!(
        "{{\"tag\":\"{tag}\",\"kind\":\"guard\",\"w\":{},\"h\":{},\"k\":{k},\"step\":{},\"spot\":{},\"halo\":{},\"margins\":{},\"gpu_ms\":{gpu:.3},\"cpu_ms\":{cpu:.3},\"down_ms\":{:.3}}}",
        proxy.width,
        proxy.height,
        seen.step,
        seen.full_spot,
        seen.full_halo,
        seen.margins,
        extra.map_or(0.0, |e| e.1),
    ));
    var("TONEROOT_STEP").map_or(seen.step, |v| v.parse().expect("step"))
}
