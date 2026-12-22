#!/bin/sh
# Run the full grid, whatever a diagnostic run left in the shell.
# Usage: scripts/artefact_gate.sh [I/N]
# Without an argument: everything. With I/N (CI's parallel jobs): the grid on
# the I-th of N shards of its charts; the other tests run in shard 1. The N
# shards together are the run without an argument.
set -eu
cd "$(dirname "$0")/.."
part=${1:-}
# Only the plain form: "01/6" would be shard 1 to the grid but not below.
case "$part" in
  '' | [1-9]*/[1-9]*) ;;
  *) echo "usage: scripts/artefact_gate.sh [I/N]" >&2; exit 2 ;;
esac
# Exercise the library without cfg(test) texture usages before the pixel grid.
case "$part" in
  '' | 1/*) WGPU_VALIDATION=1 cargo test --workspace --locked --test fit_readback -- --ignored ;;
esac
grid=gpu_processing::preview_tests::slider_response::artefact_gate::artefact_gate
set -- "$grid"
case "$part" in
  '' | 1/*)
    set -- "$@" \
      gpu_processing::preview_tests::slider_response::artefact_gate::lifted_high_iso_blacks_stay_neutral \
      gpu_processing::preview_tests::slider_response::band_leakage::band_leakage_stays_within_camera_raw_bounds
    ;;
esac
# A shard's charts and cell count belong in its log.
[ -z "$part" ] || set -- --nocapture "$@"
exec env -u ARTEFACT_GATE_ROWS -u ARTEFACT_GATE_OUT -u ARTEFACT_GATE_DUMP -u ARTEFACT_GATE_SHARD \
  ${part:+ARTEFACT_GATE_SHARD="$part"} \
  cargo test --workspace --locked --lib -- --ignored --exact "$@"
