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
  # Some set the compile limit themselves and need none around them: a run of
  # their own, with the first part.
  if [ -n "${RAWTONIC_GPU_COMPILE_CONCURRENCY:-}" ]; then
    own=$(python3 scripts/changed_scope.py --own-limit-gpu-tests)
    rest=$(python3 scripts/changed_scope.py --all-gpu-tests | grep -vxF "$own")
    failed=0
    case "$part" in
      '' | 1/*)
        # shellcheck disable=SC2086  # one name per word
        env -u RAWTONIC_GPU_COMPILE_CONCURRENCY scripts/gpu_tests.sh $own || failed=1 ;;
    esac
    # shellcheck disable=SC2086
    GPU_TESTS_PART=$part scripts/gpu_tests.sh $rest || failed=1
    exit "$failed"
  fi
  # shellcheck disable=SC2046  # one name per word
  set -- $(python3 scripts/changed_scope.py --all-gpu-tests)
fi
part=${GPU_TESTS_PART:-$part}
[ $# -gt 0 ] || { echo "usage: scripts/gpu_tests.sh NAME...|--limit|--all [I/N]" >&2; exit 2; }
names=$(printf '%s|' "$@")
exec cargo nextest run --workspace --locked --no-fail-fast --run-ignored only \
  --test-threads "${RAWTONIC_GPU_TEST_THREADS:-2}" --status-level fail --final-status-level slow \
  ${part:+--partition "count:$part"} \
  -E "test(/(^|::)(${names%|})\$/)"
