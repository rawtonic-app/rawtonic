# Fast Super Resolution FP16 on Linux

The optional local Fast graph was compared against Fast FP32 on the same provider.
The graph and comparison do not change the recipe's Fast or Full choice.

## Enlargement time and quality

Ryzen 5 3600X, RTX 3080, Linux driver 620.73.04, ONNX Runtime 1.30.0,
CUDA provider 0.2.0 and WebGPU provider 0.4.0. SRF2 and SRF3 rendered RAW
working copies as full-size sRGB TIFF16 and fed them to the existing tiled
Super Resolution benchmark, with Fast FP32 and Fast FP16 sessions separately
approved on each GPU provider. Three warm runs per cell, alternating graph
order. The measured interval is the enlargement step including RGB8 conversion.

| Input | Output | CUDA FP32 → FP16 | WebGPU FP32 → FP16 |
|---|---:|---:|---:|
| SRF2 Sony A7 III, fine backlit branches | 96 MP | 4.43 → 3.56 s | 6.78 → 5.81 s |
| SRF3 Canon R10, ISO 1600, label and fine lettering | 96 MP | 4.364 → 3.451 s | 6.655 → 5.686 s |
| SRF3 Sony A7C, ISO 12800, fern edges and grain | 96 MP | 4.435 → 3.522 s | 6.729 → 5.714 s |
| SRF3 Fujifilm X-T1, ISO 6400, fibres and shadows | 63.92 MP | 3.250 → 2.607 s | 5.028 → 4.200 s |

Over the four complete images CUDA differed by at most one RGB8 code.
WebGPU differed by at most one on the R10 and A7C, two on the X-T1
(54 of 191,766,528 channels) and three on the A7 III (four of 288,000,000 channels).
Six additional SRF3 TIFF16 crops gave 74.57–84.64 dB PSNR on CUDA and
70.31–73.74 dB on WebGPU. Inspection at 1:1 used the greatest-difference
windows and tile joins. No added seam, halo or visible detail or grain change
was seen in the inspected windows.

## Integrated export

On the same machine, the previous pack and the same pack with the locally
installed addition were tested through standalone CLI and desktop headless
exports of the SRF2 Sony A7 III. These were 12000 × 8000 RGB TIFF16 files. The
same-provider App and CLI Fast files were byte-identical for both packs.
Explicit Full and a legacy recipe without a quality field produced identical
files with both packs on each provider.

| Actual Fast export | PSNR | Max TIFF16 difference (R/G/B) | RGB8 changes of 1 / 2 / 3 codes |
|---|---:|---:|---:|
| CUDA FP16 vs CUDA FP32 | 75.36 dB | 86 / 92 / 88 | 9,624,110 / 0 / 0 |
| WebGPU FP16 vs WebGPU FP32 | 67.06 dB | 635 / 685 / 679 | 23,182,731 / 2,331 / 4 |

The four 3-code changes were three output pixels in two tile interiors
at fine backlit branches. Coordinates below are zero-based (x, y).

| Position | Channel | TIFF16 FP32 → FP16 | RGB8 FP32 → FP16 | Nearest internal join |
|---|---|---|---|---:|
| (2579, 215) | G | 38940 → 38303 | 152 → 149 | 205 px |
| (2579, 215) | B | 39846 → 39167 | 155 → 152 | 205 px |
| (2494, 323) | R | 47671 → 48191 | 185 → 188 | 290 px |
| (6011, 347) | G | 33868 → 33183 | 132 → 129 | 443 px |

The peak of 685 occurred once in 288,000,000 channels. Rounding the TIFF16
samples to RGB8 exactly reproduced the SRF2 benchmark output on both providers.
These comparisons describe GPU rounding, which the recipe does not pin. The
16-bit WebGPU peak exceeds both earlier crop maxima (551 in SRF2 and 490 in SRF3).

In a same-window desktop QA run, the second dialog prepared the locally installed
models while a Fast batch was still active on warm WebGPU verdicts. The first
batch kept Fast FP16 and the second queued Full FP16. Both decoded RGB16 outputs
matched their respective headless references. A separate cold-profile probe
showed that submitting Full through the ordinary UI prepares Fast before the
first export hold, so that UI path did not test a new verdict under a hold.
Native tests with real GPU models injected session-load and tile failures:
the failed tile caused the whole photo to restart on Fast FP32 CPU, and the
RGB16 result matched an uninterrupted CPU pass.

Windows GPU, Core ML and direct Lightroom RAW-detail comparisons are outside
this evidence. The measurements are for a locally staged model. The optional
Fast FP16 asset is not downloaded from the currently published pack.
