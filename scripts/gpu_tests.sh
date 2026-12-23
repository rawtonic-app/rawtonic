#!/bin/sh
# Runs ignored GPU tests by name, on a host with a GPU (check.sh --selected).
# Usage: scripts/gpu_tests.sh NAME...     those tests
#        scripts/gpu_tests.sh --limit     the tests that render under the compile
#                                         limit some drivers need (AMD, Vulkan)
#        scripts/gpu_tests.sh --all [I/N] every selectable one (the I-th of N parts)
# Each test runs in its own process: several set process-wide state.
set -eu
cd "$(dirname "$0")/.."
command -v cargo-nextest >/dev/null 2>&1 || { echo "gpu-tests: needs cargo-nextest (docs/DEVELOPMENT.md)" >&2; exit 1; }
if [ "${1:-}" = --limit ]; then
  export RAWTONIC_GPU_COMPILE_CONCURRENCY=1
  set -- tone_sliders_render_under_a_compile_limit exports_under_a_compile_limit_render_with_the_display_variant \
    other_exports_under_a_compile_limit_render_with_the_display_variant \
    several_outputs_under_a_compile_limit_match_their_own_exports \
    luminance_curve_exports_under_a_compile_limit_keep_their_bytes
fi
part=''
if [ "${1:-}" = --all ]; then
  part=${2:-}
  # shellcheck disable=SC2046  # one name per word
  set -- $(python3 scripts/changed_scope.py --all-gpu-tests)
fi
[ $# -gt 0 ] || { echo "usage: scripts/gpu_tests.sh NAME...|--limit|--all [I/N]" >&2; exit 2; }
names=$(printf '%s|' "$@")
exec cargo nextest run --workspace --locked --no-fail-fast --run-ignored only \
  --test-threads "${RAWTONIC_GPU_TEST_THREADS:-2}" --status-level fail --final-status-level slow \
  ${part:+--partition "count:$part"} \
  -E "test(/(^|::)(${names%|})\$/)"
