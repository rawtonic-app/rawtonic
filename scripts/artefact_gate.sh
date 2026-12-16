#!/bin/sh
# Run the full grid, whatever a diagnostic run left in the shell.
set -eu
cd "$(dirname "$0")/.."
# Exercise the library without cfg(test) texture usages before the pixel grid.
WGPU_VALIDATION=1 cargo test --workspace --locked --test fit_readback -- --ignored
exec env -u ARTEFACT_GATE_ROWS -u ARTEFACT_GATE_OUT -u ARTEFACT_GATE_DUMP \
  cargo test --workspace --locked --lib -- --ignored --exact \
  gpu_processing::preview_tests::slider_response::artefact_gate::artefact_gate \
  gpu_processing::preview_tests::slider_response::artefact_gate::lifted_high_iso_blacks_stay_neutral \
  gpu_processing::preview_tests::slider_response::band_leakage::band_leakage_stays_within_camera_raw_bounds
