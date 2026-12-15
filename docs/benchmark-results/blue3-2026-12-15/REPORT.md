# BLUE3 · Deep blue, round two

**Park.** No setting passes the two unchanged synthetic gates. Do not merge, raise limits, repin or bless.

Apple M5 Pro, Metal, release builds, base `314708016`. The control used main's shader in the merged tree. The two targeted GPU tests passed on the control. The previous Clarity deviations have already been addressed by `01f0fc57b`. No changes to the slider pins, artefact limits or photo baselines.

## Synthetic tests first

For each setting run both `artefact_gate::artefact_gate` and `slider_response_matches_the_pinned_measurement` from the ignored GPU preview suite. A known failure that now passes also fails the test, so count those separately. The slope and deficit sweeps use the same ±25% relative perturbation. No selection of a threshold on the photo or wall.

The first experiment replaces BLUE2's blend between two mapped pixels with a single CAM16 direction. In linear output primaries, when B > 0 and |G| < −sR, scale R and G by smoothstep(0, −sR, |G|) for the direction only. At s = 1 the red deficit equals the green distance to zero at the edge of the transition. Use source chroma as before. This removed most of the slider deviations but still changed the 270° patch drastically. The sharpening blotch on dark blue was worse than BLUE2. A smooth weight alone does not ensure monotone output.

| Direction slope | Worse or new | Now pass | Slider changes | Closer to Camera Raw | Farther |
| --- | ---: | ---: | ---: | ---: | ---: |
| 0.75 | 25 | 4 | 3 | 0 | 3 |
| 1 | 13 | 6 | 15 | 12 | 3 |
| 1.25 | 12 | 6 | 28 | 21 | 7 |

At slope 1 the largest exposure +2 rim is 1.782 against 1.443 recorded. The dark blue sharpening blotch scores 1.070 against 0.517. At slopes 0.75 and 1.25 the blotch scores 1.047 and 1.076. All three settings worsen the same three blue saturation +100 responses on the C* 55, 270° input. With slope 1 the ΔC* response changes from 27.449 to 78.456 while Camera Raw measures 35.923.

### Constant luminance

The second experiment starts with main's mapped pixel. Only when R and G are both negative and B positive in the destination does it move some of the mapped red and green light back to blue. Express the source channels in units of linear luminance using the destination's conversion to linear sRGB. Define q = 2√(YᵣYᵍ)/Yᵦ, and weight = q⁴/(q⁴ + d⁴). At d = 0.25, two equal deficits of one eighth of the blue luminance give half strength. The weight increases monotonically with either deficit and fades smoothly to zero at either face. It never compares two gamut searches. To keep the result in range, multiply the weight by H/√(H² + A²), where H is the available blue headroom in luminance units and A the mapped red and green luminance. Transfer that fraction of A. The same rule covers the soft knee and the final hue restoration.

| d | New outlines | New blotches | Worse or new hue | Worse rims | Slider changes | Closer | Farther |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0.1875 | 73 | 5 | 1 | 0 | 2 | 1 | 1 |
| 0.25 | 83 | 6 | 1 | 0 | 2 | 1 | 1 |
| 0.3125 | 95 | 5 | 1 | 0 | 2 | 1 | 1 |

The central setting `9c026dc47` has no new rim or dark-blue sharpening violation. The exposure +2 wall instead reaches 3.618 against an outline limit of 2. The colour NR blotch on the wall is 1.184 against 0.5. There are 90 regressions altogether, including a hue score of 2.001 against 2 for vibrance −100. Protecting lightness does not protect local hue. A separate double-precision check on 100,000 random in-gamut sRGB triples (seed 42) found a maximum luminance difference below 1e-16. This tests the arithmetic only.

## Independent slider comparison

Camera Raw 18.7 via Photoshop's scripting interface. Recreate `hue_chart()` from `crates/gpu/src/slider_response_tests.rs` as a 512 × 256 linear 16-bit RGB DNG, D65 XYZ to linear sRGB matrix, unity as-shot neutral, black 0 and white 65535. Round each channel to the nearest code. Write NewSubfileType 0 explicitly. Embed settings in the DNG (ProcessVersion 15.4, as shot, sharpness and colour NR zero), one slider per copy. Check the slider value in the output metadata. Convert to 16-bit sRGB, measure mean CIELAB D65 over the same inner 26 × 64 pixels of each patch, then take changes from each renderer's own neutral. The chart labels identify input patches before negative RGB is clipped. The camera and look pipelines differ, so only changes are compared. This is a diagnostic for direction and magnitude, with no fitted coefficients.

For each out-of-tolerance response compare absolute error to the measured change, using the shorter angular distance for hue. The GPU test itself weights angular differences by patch chroma. The main column uses its pinned values. Only changes outside tolerance enter the comparison.

[All out-of-tolerance cells for each setting](slider-cases.tsv). C denotes ΔC*, L denotes ΔL*, H denotes change in hue angle in degrees. For all three constant-luminance settings there are two such cells, both on C* 55, 270° with blue saturation +100.

| Response | Main pin | d = 0.1875 | d = 0.25 | d = 0.3125 | Camera Raw |
| --- | ---: | ---: | ---: | ---: | ---: |
| ΔC* | 27.449 | 31.419 | 28.799 | 28.014 | 35.923 |
| Hue change (°) | 28.522 | 29.551 | 28.882 | 28.675 | 15.195 |

The chroma response comes closer but the hue moves farther away in every case. There is no basis for changing either pin on this blocked candidate.

## Verification

The ignored release GPU preview suite passed 294 of 297 tests, excluding the manual relight timing probe that needs a matching depth image. Besides the two targeted failures (again 90 artefact cells and two slider measurements), the BLUE2 gamut mapping regression failed for sRGB at (8, 0). The estimated source was (−0.01616, 0.00292, 0.15157) and mapped blue was 0.06374, only 42% against a 75% minimum. Slightly positive green lies outside this correction. The double-negative deep blue ramp, smooth gradient and repeatability checks passed.

No full val, chk, fresh or fresh-check run was eligible. The next attempt would need new evidence on hue stability in noisy blue gradients across the green zero crossing. Increasing the correction of neighbouring samples without measuring colour edges would miss the new failure mode.

### Isolated diagnostic on the already studied photo

After both synthetic tests, run only `--split fresh --photos f15 --against . --against-cli <main> --cli <candidate>` for the preselected d = 0.25. Both release CLIs use the same merged checkout and recipe data, with main's shader for the control. CLI SHA-256 prefixes are `74f3a85ce7be` and `2fc1ecab0f17`. The log labels both as the candidate checkout. Only documentation was pending. The 17 edits use the frozen Camera Raw references.

The default median ΔE00 improved from 12.56 to 0.86 (BLUE2 measured 1.11). The worst default window went from 12.51 to 12.26. This single-photo run failed with 2 failures and 32 warnings. Exposure +2 produced a 101-pixel spot up to 9.3 ΔE00 farther from Camera Raw's change, with 8.48 extra Lab units of local contrast. The shadows and blacks combination (`shbl`) reduced the effect ratio from 0.727 to 0.667. This ratio is computed on one image here. The registration check flagged a 0.89 pixel difference and used separate registration. These numbers cannot establish generalisation.

### Full project check

`scripts/check.sh --brief` failed. The GPU artefact test reproduced the same 90 cells. The standard nextest run passed 4,620 tests with 562 skipped. A separate check failure came from Python 3.9 missing `TestCase.enterContext`. Running the affected script tests with Python 3.12 passed all 74 decision tests and 39 geometry tests. The remaining 17 dependency report tests and ShellCheck passed separately. The branch is for evidence only.
