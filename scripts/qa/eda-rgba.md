# Linux 100% Edit-all RGBA experiment

This branch is a QA experiment. Use a Linux build with individual copies of the two
EDA fixtures (Canon CR3 as the primary and Nikon NEF as the secondary). The runner
copies only the RAWs again into each run so the settings and sidecars start fresh.

## Build and run

Build the frontend with Node 24 and `VITE_RAWTONIC_QA=1 VITE_RAWTONIC_PERF=1
VITE_RAWTONIC_EDA_RGBA=1`. Set Tauri's `identifier` to `cc.rawtonic.qa.eda8`
and `build.frontendDist` to the resulting frontend. Use the same debug build for
both transports. Build `rawtonic-app` with the features
`tauri/custom-protocol,qa-control,performance-profiling`, `--locked`, and
`CARGO_INCREMENTAL=0`. Run Cargo at normal scheduling under the host's build
lock. Keep the build, run folders and copies on the scratch volume with free
space for the target and copies.

Set `EDA_BINARY`, `EDA_FIXTURES`, and `EDA_RUN_DIR` in the runner's environment.
Run each case inside a private namespace and D-Bus session. For example:

```bash
ulimit -n 65536
unshare --user --map-current-user --keep-caps --net sh -c '
  ip link set lo up &&
  exec dbus-run-session -- chrt --other 0 python3 scripts/qa/eda-rgba-run.py "$@"
' eda verify-1 verify idle
python3 scripts/qa/eda-rgba-summary.py "$EDA_RUN_DIR/verify-1" rgba --verify
```

The harness uses an isolated virtual Wayland compositor and the bundled QA
loopback API. It does not send keyboard or mouse input to the desktop.
The verification run should report equality across all RGBA bytes, against the
regular PNG from the same color-converted frame decoded in WebKit, for both
Exposure values. Verify mode intentionally includes the reference PNG encode,
transfer and pixel comparison.

For timing, replace `verify` with `png` and `timing` in separate runs, passing
`image` and `rgba` respectively to the summary script. The workload is 2-up at
100% with the zoom lock and Edit all selected, typed ±0.3 EV. Check the log
for the expected 1608 × 1072 crop and a kept source. Run brackets with both
`fast` and `idle` pacing. Group by _observed_ P-state immediately before the
edit. Pacing alone does not identify a P-state. The 100 ms clock sampler does
not resolve boosts or transients inside the render. Compare repeated blocks
at similar host load with no other heavy build or GPU work. Record ordinary
host load alongside the quiet comparison. A small or missing P-state group is
insufficient to qualify the p95. Keep failed trials visible.

## Endpoints

The origin is the webview's Edit-all live patch send mark. The historical
secondary-cell endpoint is PNG image onLoad, or a completed canvas putImageData
for RGBA. The summary also reports the same double requestAnimationFrame
boundary for both, to include an opportunity for a webview paint. These are
app/webview measurements and do not identify compositor presentation or
pointer-to-photon latency. Evaluate the 200 ms p95 with both endpoints visible.

The QA URI is available only in opt-in Linux QA builds. It carries a single-use
random token, expires after two seconds and retains at most eight frames of
at most 8 MiB each. The background and primary still use the existing path.
Fetch results are discarded when a new cell request or generation supersedes them.
