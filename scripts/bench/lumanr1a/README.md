# LUMANR1A study

Measurement only on a **clean disposable checkout** of 6c6a2d80d with this folder.
No product shader or app changes to ship. The probes rewrite source during
the build and are only safe in this order. Never distribute either binary.
Only pass trusted local files. This requires the maintainer measurement
helpers in Notes at 241895cf, not included here.

Use Python 3.12 with NumPy, SciPy, OpenCV and pandas. Set XTDOT1N to an
empty private scratch folder, RAWTONIC_NOTES to the Notes checkout and XTROOT
to the root of the code checkout. Run from XTROOT. The photo set, split,
sources and guard interpretation are in the private report. Use working
copies only. Neither the inputs nor the outputs belong in Git.

1. Place DET100 nind_frames.json and NR100A blind_frames.json in scratch,
   and fetch the matching RawNIND pairs into raws/ using the DET100
   fetch_nind.sh helper. Check every hash. Put the gate c269.raf in
   raws/gate/ and generate stars and the zone plate with the XTDOT1N
   synth_dng.make_starfield and make_moire_chart helpers in raws/synth/.
2. Build the measurement CLI and copy the rawtonic executable to
   XTDOT1N/cli. Then instrument the GPU library test and save the test
   executable path as CLOCK_BIN. Use the host build lock where applicable.

```sh
D=scripts/bench/lumanr1a
python "$D/prepare.py"
cargo build --locked --release -p rawtonic-cli
cp "${CARGO_TARGET_DIR:-target}/release/rawtonic" "$XTDOT1N/cli"
python "$D/clock.py"
cargo test --locked -p rawtonic-gpu --lib --no-run
# Restore only these temporary edits in the disposable checkout.
git restore -- crates/gpu/src/gpu_processing.rs crates/gpu/src/gpu_processing_tests.rs
```

3. Run the probes below in order. Each family name encodes strength in
   local noise units, fraction of input grain retained and maximum colour
   return. DCT and patch estimates replace the default luma path on RAW
   with standard controls only. Reuse cached files only for resuming an
   identical experiment. No parameter selection on the blind split.

```sh
grid="d_3_0.2_0 d_5_0.2_0.8 d_7_0.1_0.8 p_1.5_0.2_0 p_2.5_0.2_0.8"
python "$D/run.py" nind def base $grid
python "$D/run.py" guard def $grid
python "$D/run.py" blind def base d_5_0.2_0.8 p_2.5_0.2_0.8
python "$D/summary.py"
python "$D/gpu_time.py" "$CLOCK_BIN" base $grid
```

The clock requires wgpu timestamp queries. Run it alone on a quiet GPU.
Only the named test can run in this instrumented executable. It sums
timestamp pairs for compute passes in gpu_processing.rs on a synthetic
RGBA16F preview texture. This excludes CPU work, copies, display and any
passes in other modules. Fit uses a separate synthetic 2400 by 1600 texture
and detail scale 0.4. These numbers describe GPU compute time for the
test workload, not user latency or a full RAW export.
