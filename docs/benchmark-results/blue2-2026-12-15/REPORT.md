# Deep blues at the output gamut boundary

**Blocked by the GPU artefact gate.** The photo comparisons improve deep blue, but the synthetic LED wall shows stronger rims. Do not bless this candidate or raise the recorded limits.

## Method

Apple M5 Pro, Metal, 16-bit release CLI, base `d11b89240` (SHA-256 prefix `84c80bbd9548`) and candidate `0345a7fbb` (`22e0210a9218`). The shader is shared by the output variants. Both directions use the same source chroma and soft knee for gamut mapping 2. Gamut mapping 1 keeps its own edge search. The positive direction keeps values above white. The blend uses the ratio of the two peak channels in the destination primaries for any hue with a negative channel. This replaces the previous behaviour for saved edits under the pre-1.0 policy in AGENTS.md.

The transition was fixed before this comparison at a quarter of the peak lost, with a margin of ten percentage points on either side. It came from the prior study. No parameter was estimated from the error on f15 in this run. The study had seen f15, so that image is an example of the intended effect and cannot establish generalisation. To test sensitivity, shift both endpoints together by ten percentage points in either direction with no other change. Run the complete val and chk lists for all three settings. Use fresh and fresh-check only for the selected setting, with fresh-check last and once.

## Results

The gate marks direct comparisons with `--against . --against-cli <base-binary>` as PARTIAL. Both CLIs used the same recipe and lens data from the candidate checkout, so the log names the candidate checkout for both. The base binary contains the original shader. Each val run covered 90 photos and 1,528 edits, each chk run 36 and 610. The default median ΔE00 remained 1.53 on val and 1.93 on chk throughout.

| Peak ratio | CLI hash prefix | val errors / warnings | chk errors / warnings | Synthetic artefact failures |
| --- | --- | --- | --- | --- |
| 0.55 to 0.75 | `4908e260adbb` | 0 / 303 | 0 / 28 | 20 |
| 0.65 to 0.85 | `22e0210a9218` | 0 / 355 | 0 / 61 | 21 |
| 0.75 to 0.95 | `04cca768e912` | 0 / 371 | 0 / 81 | 33 |

Fresh against the base CLI covered 16 photos and 272 edits with 0 failures and 56 warnings. Default median ΔE00 moved from 1.31 to 1.30 and the individual default on f15 from 12.56 to 1.11. All 17 f17 PNGs were byte-identical. On f16 six were identical, nine differed by at most one 16-bit code (including the default and cldh), and wbc and vib changed by up to 4,723 and 1,534 codes respectively. The other suites used their recorded baselines. Detail had 0 regressions in 13 comparisons, series 0 regressions in 300 comparisons with 130 absolute limits exceeded, and fresh-check 0 failures and 0 warnings in 136 edits. No baseline was blessed.

## Why the change is blocked

All ten ignored gamut tests passed. The new synthetic ramp checks the blue peak, green leakage, double clipping and repeatability. For the older hue test the two blue ramps can develop negative red and lose most of their blue under strict hue restoration. Those samples now check retained blue and bound the shift by the clip's hue error plus rounding. The one-degree hue bound remains for other out-of-gamut samples and exact equality remains for interior samples.

The release preview suite passed 294 of 296 tests, excluding the manual relight probe which requires a depth fixture. Restoring the base shader and rerunning the two failures isolated the regressions.

* The base passed the artefact gate. The candidate exceeded ten recorded rim scores with exposure +2 and ten with vibrance +100 on the defocused blue LED wall. The worst exposure rim scored 1.811 against 1.491 recorded. The sharpening blotch score on dark LED blue grew from 0.517 recorded to 0.730. The full project check reproduced all 21 failures. Neither shifted interval fixed the rims.
* The slider response test reported 136 values outside tolerance. The base showed only the two known clarity −100 deviations. The largest candidate change was blue saturation +100 on the 270° patch, where the chroma response moved from 27.449 pinned to 78.655. No expectations were rewritten.

For future output changes, run the synthetic artefact gate before spending time on full photo comparisons. Its local L* turns and flat-patch noise catch regressions that pass every photo budget.
