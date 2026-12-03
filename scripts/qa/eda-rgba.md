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

## EDA8 run on 2026-12-03

The native QA binary was built from `a33f59395` on Linux with Vulkan,
RTX 3080 (NVIDIA 620.73.04) and WebKitGTK 2.54.3. The runner updates after
that SHA affect setup and analysis only. The first cold launch needed the
zoom command again once the primary was ready. The runner now waits for
that readiness before zooming. A private D-Bus session configuration
without `<standard_session_servicedirs/>` kept desktop portal startup
out of the timing runs.

Verify mode matched every RGBA byte across four secondary frames at
1608 × 1072, two each at +0.3 and −0.3 EV. Both transports used the
same rendered and display-converted source for that comparison.

The timing runs used one block of 44 edits for each load, transport and
pace, with the first two omitted as warmups. Fast pacing waited 0.75 s
between edits, idle pacing 3.5 s. The ordinary-load proxy used two
normal-scheduled CPU workers, each occupying about one logical CPU,
with no intentional GPU or disk load. The quiet runs had no added CPU
workers. P-state groups use the last observed NVIDIA sample within
150 ms before the edit mark.

There were 336 accepted timings after warmup, with no missing secondary
frames or frame callbacks. The 1-minute load during accepted trials
ranged from 2.90 to 6.89 without added jobs and from 4.81 to 8.60 with
the two CPU jobs (normal policy, nice 16). Host-wide I/O pressure was
nonzero in both conditions, and there were no competing builds. These
conditions compare an otherwise idle editor host with this specific
background load.

Values below are p50/p95 in ms. The all-state rows also include P0 and
P5. The pooled rows combine both paces.

| Load     | Pace   | State | PNG n | PNG ready | PNG double RAF | RGBA n | RGBA ready | RGBA double RAF |
| -------- | ------ | ----- | ----: | --------: | -------------: | -----: | ---------: | --------------: |
| quiet    | fast   | P3    |    19 |   104/121 |        130/141 |     14 |     86/104 |         107/124 |
| quiet    | fast   | all   |    42 |   114/128 |        139/153 |     42 |    101/114 |         120/138 |
| quiet    | idle   | P3    |    12 | 138.5/156 |        167/185 |     11 |    117/127 |         136/152 |
| quiet    | idle   | P8    |    19 |   197/202 |        216/234 |     21 |    178/181 |         198/203 |
| quiet    | idle   | all   |    42 | 151.5/198 |        182/218 |     42 |  150.5/180 |       174.5/202 |
| quiet    | pooled | P3    |    31 |   111/149 |        139/170 |     25 |     89/124 |         115/152 |
| quiet    | pooled | P8    |    19 |   197/202 |        216/234 |     21 |    178/181 |         198/203 |
| quiet    | pooled | all   |    84 |   130/198 |        152/217 |     84 |  114.5/180 |       135.5/199 |
| ordinary | fast   | P3    |    17 |   106/113 |        135/150 |     14 |     90/105 |         113/124 |
| ordinary | fast   | all   |    42 |   117/135 |      143.5/164 |     42 |     99/112 |         122/135 |
| ordinary | idle   | P3    |     8 | 138.5/151 |        170/183 |     12 |  122.5/129 |       149.5/156 |
| ordinary | idle   | P8    |    20 | 197.5/200 |        221/233 |     21 |    178/188 |         198/213 |
| ordinary | idle   | all   |    42 |   154/200 |      186.5/232 |     42 |  156.5/186 |         172/209 |
| ordinary | pooled | P3    |    25 |   109/149 |        138/183 |     26 |  103.5/129 |         123/152 |
| ordinary | pooled | P8    |    20 | 197.5/200 |        221/233 |     21 |    178/188 |         198/213 |
| ordinary | pooled | all   |    84 |   135/199 |        162/231 |     84 |    114/181 |       136.5/204 |

The RGBA experiment met 200 ms p95 at the ready endpoint in all four
P3/P8 groups. The P8 double-RAF p95 still missed the target at 203 ms
without added load and 213 ms with the CPU jobs. This experiment stays
on its QA branch.
