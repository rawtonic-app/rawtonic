# Native preview analytics on Metal

On an M4 Pro Mac mini the histogram and clipping reduction saved 1.040 ms per pair. The CPU maps 4,100 bytes (four 256-bin histograms and one clipping word). Each visible scope plane adds 262,144 bytes and the vectorscope rim adds 288 bytes. A GPU texture copy preserves the rendered frame for later sample points, reference pinning and layer counts. These requests can still read back the whole frame. Layer masks and a 2× vectorscope use CPU counting. The CPU image preview and the separate zoom proxies still use their own readbacks.

## Reproduction and limits

Run the release test with a production headless device on the GPU under test.

```sh
cargo test -p rawtonic-gpu --release --lib --locked scope_reduction_matches_cpu -- --ignored
RAWTONIC_SCOPE_BENCH=1 cargo test -p rawtonic-gpu --release --lib --locked scope_reduction_matches_cpu -- --ignored --nocapture
```

The first run compares all four output spaces, interactive and settled row sampling, every bin including the rim, clipping flags and the retained RGBA pixels at 517 × 259. The second compares a full texture readback plus the existing CPU reducers with GPU counting, snapshot copy and reduced readback in the same binary at bd48a6194. Both start with the same synthetic 2588 × 1725 RGBA8 texture on the GPU. The timing run uses interactive row sampling for all cases, including the combined planes. The application normally requests all planes on release. The probe uses the standard readback helper and Rayon pool, outside the app's two-thread interactive pool. It excludes rendering, display, PNG encoding and UI work.

One discarded warm-up pair, then 15 interleaved A/B pairs per row. The table gives median durations in milliseconds and inclusive quartiles of A minus B. The median of 125 device utilization samples from ioreg during the run, with 50 ms pauses between pairs, was 0%. No other test was running.

| Counts | CPU path | GPU path | Paired saving | Paired IQR |
|---|---:|---:|---:|---:|
| Histogram and clipping | 3.667 | 2.614 | 1.040 | 0.829 to 1.256 |
| Plus luma | 5.149 | 2.946 | 2.264 | 1.852 to 2.464 |
| Plus parade | 5.418 | 3.775 | 1.854 | 1.438 to 2.103 |
| Plus RGB | 5.733 | 3.764 | 2.053 | 1.849 to 2.380 |
| Plus vectorscope | 7.829 | 6.595 | 1.291 | 0.996 to 1.546 |
| All planes | 11.192 | 10.020 | 1.185 | 0.755 to 1.968 |

The completion probe submits the same histogram workload on each side. It compares a blocking device wait with handing off a queue completion callback to the ordered polling worker. It drains each callback before the next pair. This measures the preview worker's availability on an empty completion queue. A full queue applies back pressure. There is no demonstrated improvement in notification latency or time to screen.

| Completion boundary | Blocking | Queued | Paired saving | Paired IQR |
|---|---:|---:|---:|---:|
| Worker free | 2.426 | 0.003 | 2.423 | 2.393 to 2.452 |
| Completion observed | 2.426 | 2.507 | −0.072 | −0.110 to 0.006 |

## Unchanged paths and checks

* The PNG experiment used a 256 × 256 white RGBA plane with a diagonal alpha ramp. Encoding, copying and decoding took 0.429 ms with Fast and 0.105 ms with NoCompression (15 pairs after warm-up, saving 0.324 ms, IQR 0.310 to 0.326 ms). The latter grew from 3,749 to 262,488 bytes. It was discarded because of cache and webview transfer costs that the CPU probe omits. Only visible scopes encode PNGs.
* The zoomed region omits the rest of the photo. The test `a_zoomed_drags_clipping_marks_are_the_release_frames` verifies that using only the averaged proxy loses isolated clipped pixels. The separate average and alternating extremes remain. Combining those inputs must preserve their distinct neighbourhoods, detail scales, coordinates and mask samples. Eliminating these two or three renders per analytics request remains open.
* Ten edited full-resolution RGB16 TIFFs (two RAF, four ARW, three CR2 and one NEF) matched byte for byte against 63297cacf. The photo gate passed without blessing, 1,528 photo/edit combinations plus 13 detail checks, zero warnings. The regular check passed. The ignored preview suite passed 295 of 296. At Clarity −100 the pinned texture values 1.827 and 1.821 measured 2.034 and 2.028 on both 63297cacf and the candidate. No references changed.
