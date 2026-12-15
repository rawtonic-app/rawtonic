# Fit preview with colour noise reduction

On Apple M4 Pro, reducing the filtered 6000 × 4000 input to 2588 × 1725 on the GPU saved 60 ms per pair in Fit input preparation. The complete preview job, slider response and full-resolution export had paired interquartile ranges that included zero.

The comparison used release builds of the same product sources as main at 1479c9f45 and the candidate at 181de3172. The native probe `tpx8_fit_view_memory` used a retained upload, lens distortion set to 5 and colour noise reduction at 25, 50 and 100. Each run contributes the median of its six preparations. The exposure drag used a 33-cube LUT, colour noise reduction at 40 and 60 synthetic inputs at 60 Hz. Its response time ends at the preview response. The export includes process startup, RAW decoding, rendering and the RGB16 TIFF write.

Mac mini M4 Pro, Metal. Each measurement alternates the main build and candidate after one discarded warm-up pair. Times are milliseconds. A positive paired difference means the candidate was faster. GPU utilization was sampled between runs.

| Measurement | Pairs | Main | Candidate | Median paired saving | Paired IQR | Background GPU |
|---|---:|---:|---:|---:|---|---:|
| 24 MP RGB16 TIFF, full CLI run | 15 | 1155.68 | 1173.74 | +2.86 | -21.71 to +15.97 | 85% |
| Filtered Fit input preparation | 15 | 181.00 | 121.00 | +60.00 | +59.50 to +62.50 | 73.5% |
| Exposure drag, input to preview response | 15 | 8.00 | 8.00 | +0.00 | -1.00 to +0.00 | 70% |
| Settled Fit render job after drag | 15 | 27.62 | 15.69 | +3.31 | -0.15 to +11.82 | 70% |

The middle 50 percent of paired savings uses inclusive quartiles of main time minus candidate time. The GPU percentage is the median device utilization sampled between runs. Ten full-resolution TIFFs with edits matched byte for byte, including eight Bayer and two X-Trans files.
