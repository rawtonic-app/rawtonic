# AI Denoise CUDA memory

2026-12-08, Linux, Ryzen 5 3600X and RTX 3080, QA debug build under Xvfb.
The same 24 MP Bayer RAW was opened in Develop in a fresh profile per
build, with ONNX Runtime 1.30.0 and CUDA plugin 0.2.0. The edit used
Denoise 62 and later 80 to force a new network run. Values are decimal MB
of app process RSS growth sampled by the broker over each reservation.
The baseline commit was `2af2a8e9e`, the comparison build `b026aee80`.

| Operation | Baseline reservation / growth | Comparison reservation / growth |
| --- | ---: | ---: |
| Initial GPU qualification and load | 4000 / 2854 | 4000 / 2885 |
| First Full decode on CUDA | 3960 / 699 | 1160 / 789 |
| Later Full decode on CUDA | 3960 / 565 | 1160 / 675 |

WINMEM1C previously measured 960–980 MB of app growth during Full CUDA
decodes at 24.3 MP on the same GPU. The Develop plan uses 40 bytes per
source pixel (960 MB at 24 MP) and adds 200 MB for spread. Export keeps
its existing separate decode and render allowances and uses the CUDA
network allowance only when the loaded provider is known. CPU fallback
takes a separate hold before starting the CPU session or running it.

The comparison is one run per build with simulated available memory.
Native Windows, low-memory runs, concurrent CUDA exports, and the
qualification peaks of other model families still need measurement.
