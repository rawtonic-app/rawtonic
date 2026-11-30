// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tool: does dropping AI Denoise's Full (Core ML mixed) denoiser give its
//! working memory back, and what does reloading it cost (macOS; G74)?
//!
//! `cargo run --release -p rawtonic-denoise --example unload_footprint -- PACKAGE [MP] [ROUNDS]`
//!
//! Loads `PACKAGE` (`nlmf_mixed640.mlpackage`, its `.mlmodelc` beside it)
//! as the app does, denoises a synthetic noisy mosaic of `MP` megapixels
//! (default 24; no cache, every run computes), drops the denoiser and
//! prints the process's physical footprint after each step, for `ROUNDS`
//! rounds (default 2), so the second round shows the reload's cost, and a
//! hash of each round's result (equal: a reload gives the same pixels).

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    use rawtonic_rawdecode::mosaic_denoise::MosaicDenoiser;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn footprint() -> (f64, f64) {
        // SAFETY: plain data, filled by the kernel for this process.
        let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        let result = unsafe {
            libc::proc_pid_rusage(
                std::process::id() as libc::c_int,
                libc::RUSAGE_INFO_V4,
                (&mut info as *mut libc::rusage_info_v4).cast(),
            )
        };
        assert_eq!(result, 0);
        (
            info.ri_phys_footprint as f64 / 1e6,
            info.ri_lifetime_max_phys_footprint as f64 / 1e6,
        )
    }
    fn report(step: &str, seconds: f64) {
        let (now, peak) = footprint();
        println!("{step:<28} {seconds:>7.2} s  footprint {now:>8.0} MB  peak {peak:>8.0} MB");
    }

    // FNV-1a over the result's bits: equal across rounds when a reloaded
    // network gives the same result.
    fn hash(values: &[f32]) -> u64 {
        values.iter().fold(0xcbf2_9ce4_8422_2325, |h, v| {
            (h ^ u64::from(v.to_bits())).wrapping_mul(0x100_0000_01b3)
        })
    }

    let mut args = std::env::args().skip(1);
    let package = PathBuf::from(args.next().expect("PACKAGE"));
    let mp: f64 = args.next().map_or(24.0, |a| a.parse().expect("MP"));
    let rounds: usize = args.next().map_or(2, |a| a.parse().expect("ROUNDS"));
    let width = ((mp * 1e6 * 1.5).sqrt() as usize) & !1;
    let height = ((mp * 1e6 / width as f64) as usize) & !1;
    // A deterministic noisy mosaic (xorshift), levels 0.05–0.45.
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mosaic: Vec<f32> = (0..width * height)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let noise = (state >> 40) as f32 / (1u64 << 24) as f32;
            0.05 + 0.3 * ((i % width) as f32 / width as f32) + 0.1 * noise
        })
        .collect();
    report(&format!("mosaic {width}x{height}"), 0.0);
    for round in 1..=rounds {
        let start = Instant::now();
        let filter = rawtonic_denoise::MatchFilter::core_ml_mixed(&package, None)?;
        report(
            &format!("round {round}: load"),
            start.elapsed().as_secs_f64(),
        );
        let start = Instant::now();
        let out = filter.denoise(&mosaic, width, height, [0, 1, 1, 2])?;
        report(
            &format!("round {round}: denoise"),
            start.elapsed().as_secs_f64(),
        );
        println!("round {round}: result hash {:016x}", hash(&out));
        drop(out);
        let start = Instant::now();
        let out = filter.denoise(&mosaic, width, height, [0, 1, 1, 2])?;
        report(
            &format!("round {round}: denoise again"),
            start.elapsed().as_secs_f64(),
        );
        drop(out);
        std::thread::sleep(Duration::from_secs(2));
        report(&format!("round {round}: idle 2 s"), 0.0);
        let start = Instant::now();
        drop(filter);
        report(
            &format!("round {round}: drop"),
            start.elapsed().as_secs_f64(),
        );
        for wait in [1u64, 5, 15] {
            std::thread::sleep(Duration::from_secs(wait));
            report(&format!("round {round}: +{wait} s after drop"), 0.0);
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("macOS only");
}
