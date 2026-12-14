# TONE1N Study Harness

Counter-study to TONE1A measuring:

1. **Part 1 (Shoulder forms, placement, and channel handling)**:
   - Within each placement group, compares the brightness-matched shoulder variants (`rat`, `weib_m`, `lc_m`) at identical knee, white target, and single-point brightness match at `t = 1` (`x = white`, normalized value `1 / sqrt(2)`):
     - TONE1A rational shoulder (`t / sqrt(1 + t^2)`)
     - Own Weibull survival shoulder (idea from vkdt `filmcurv`, BSD-2, own parameterization and constants)
     - Stop-domain `rolloff_past` shoulder (idea from LightCraft `storytold/craft-libs` `crates/develop/src/tone.rs`, MIT OR Apache-2.0, own matched constants)
   - Two additional C2-at-knee Weibull controls (`post_weib_c2_88` and `pre_weib_c2_55`, `lam = 0.5`, normalized value `0.7769` at `t = 1`) are included separately to measure C2 smoothness without brightness matching.
   - Evaluates two operating placements in their respective colour spaces and tonal domains: pre-curve ProPhoto at `knee=0.55, white=0.985` (matching `camera_raw_tonemap`'s existing `CR_ROLLOFF_KNEE`) vs. post-look sRGB at `knee=0.88, white=0.985` and `knee=0.93, white=0.9905`, plus peak-scaling vs. per-channel application.
2. **Part 2 (Dense edge-preserving local base before the base tone curve)**: evaluates a dense GPU histogram bilateral base and a dense Local-Laplacian base (reusing `SHADOWS_LEVEL_SHAPE` in `clarity_base`) with no per-photo percentile statistics, ceiling-first on `val`, plus targeted ablations (`controls.py`) and series/portrait checks.

Product code in the repository is untouched; `build.sh` patches a scratch export of `HEAD` inside a private temporary build directory and removes only that temporary directory after moving the CLI binary into place.

## Usage

Set `STUDY` (scratch directory) and `RAWTONIC_PHOTO_GATE_REFS` (private reference tree) in the environment:

```sh
scripts/studies/tone1n/build.sh "$STUDY"
python3 scripts/studies/tone1n/ramps.py "$STUDY/ramps.json"
STUDY="$STUDY" RAWTONIC_PHOTO_GATE_REFS="$RAWTONIC_PHOTO_GATE_REFS" python3 scripts/studies/tone1n/study.py shoulders
STUDY="$STUDY" RAWTONIC_PHOTO_GATE_REFS="$RAWTONIC_PHOTO_GATE_REFS" python3 scripts/studies/tone1n/study.py sweep <tag> <spec> [exp_shoulder_tag]
STUDY="$STUDY" RAWTONIC_PHOTO_GATE_REFS="$RAWTONIC_PHOTO_GATE_REFS" python3 scripts/studies/tone1n/controls.py
python3 -m unittest discover -s scripts/studies/tone1n -p 'test_*.py'
```
