#!/bin/sh
# Every quality gate, run locally before a merge into main (the same checks
# as Linux CI after the merge). Independent gate groups run concurrently.
# Usage: scripts/check.sh [--quick] [--brief] [--changed | --selected] [--bench]
#   --quick    skip the Rust test suite
#   --brief    one line per step; a failing step prints only its last 40 lines
#              (full log path given) — keeps agent context small
#   --changed  only the gates and Rust packages (plus their dependents) the
#              change against origin/main (or $CHECK_BASE) touches
#              (scripts/changed_scope.py);
#              for use while working — run the full check before merging
#   --selected everything the change against origin/main needs before a merge,
#              and nothing it cannot affect: --changed plus, where it can reach
#              pixels, the GPU tests of the touched modules, a render under the
#              compile limit and a byte comparison of exports. A step this host
#              cannot run is a failure, not a skip. Being tried out: the full
#              check stays the merge gate (docs/DEVELOPMENT.md "Selected checks")
#   --bench    also the hot-path benchmarks A/B against origin/main (or
#              $CHECK_BASE), failing on a slowdown beyond the noise band
#              (scripts/bench/ab.sh; ~25 min with its builds, so opt-in: run it before
#              shipping a performance-sensitive change)
# Rust tests use cargo-nextest when installed (faster), else cargo test.
set -eu
cd "$(dirname "$0")/.."
# Compiler cache on hosts that opt in (RAWTONIC_SCCACHE=1); no-op elsewhere.
. scripts/sccache_env.sh
QUICK=0; BRIEF=0; CHANGED=0; BENCH=0; SELECTED=0
for arg in "$@"; do
  case "$arg" in
    --quick) QUICK=1 ;;
    --brief) BRIEF=1 ;;
    --changed) CHANGED=1 ;;
    --selected) CHANGED=1; SELECTED=1 ;;
    --bench) BENCH=1 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done

if [ "$SELECTED" = 1 ]; then
  [ "$QUICK" = 0 ] || { echo "--selected runs its tests; it takes no --quick" >&2; exit 2; }
  # What will merge into main is judged, whatever a stacked branch exported.
  export CHECK_BASE=origin/main
fi

FRONTEND=1; RUST=1; RUST_PKGS=''; DEPS=1; RELAY=1; PIXELS=1; GPU_TESTS=''
# The pass stamp written at the end names the commit the gates ran on, so the
# run must start and end on that commit with a clean tree.
START_HEAD=$(git rev-parse HEAD)
START_CLEAN=0; [ -n "$(git status --porcelain)" ] || START_CLEAN=1
if ! python3 scripts/windows_lock_warning.py; then
  echo "warning: could not inspect Cargo.lock for Windows dependency changes" >&2
fi
if [ "$CHANGED" = 1 ]; then
  SCOPE=$(python3 scripts/changed_scope.py) || { echo "changed_scope.py failed" >&2; exit 1; }
  eval "$SCOPE"
  # shellcheck disable=SC2086  # one name per word
  printf 'changed scope: frontend=%s rust=%s deps=%s relay=%s pixels=%s gpu_tests=%s packages=%s\n' \
    "$FRONTEND" "$RUST" "$DEPS" "$RELAY" "$PIXELS" "$(set -- $GPU_TESTS; echo $#)" \
    "$([ "$RUST" = 1 ] && echo "${RUST_PKGS:-all}" || echo none)"
fi

UI_SHOTS_VERDICT=$(python3 scripts/ui_scope.py) || UI_SHOTS_VERDICT='run: ui_scope.py failed'

LOGDIR=$(mktemp -d "${TMPDIR:-/tmp}/rawtonic-check.XXXXXX")
trap 'rmdir "$LOGDIR" 2>/dev/null || true' EXIT  # keeps a failed --brief log
run() { # name command...
  name=$1; shift
  start=$(date +%s)
  step_status=0
  if [ "$BRIEF" = 1 ]; then
    log="$LOGDIR/$(printf '%s' "$name" | tr -c 'A-Za-z0-9' '_').log"
    "$@" >"$log" 2>&1 || step_status=$?
  else
    printf '\n== %s\n' "$name"
    "$@" || step_status=$?
  fi
  seconds=$(($(date +%s) - start))
  if [ "$step_status" = 0 ]; then
    if [ "$BRIEF" = 1 ]; then
      printf 'ok   %-45s %4ss\n' "$name" "$seconds"
    else
      printf '   (%ss)\n' "$seconds"
    fi
  else
    if [ "$BRIEF" = 1 ]; then
      printf 'FAIL %-45s %4ss\n%s\n(full log: %s)\n' \
        "$name" "$seconds" "$(tail -n 40 "$log")" "$log"
      step_status=1
    else
      printf 'FAIL %-45s %4ss\n' "$name" "$seconds"
    fi
    if [ "$collect_failures" = 1 ]; then
      failed=1
    else
      exit "$step_status"
    fi
  fi
}

# Join every lane even after a failure. Quick lanes collect every failed step.
run_parallel() {
  failed=0
  pids=''
  for lane do
    ( "$lane"; exit "$failed" ) &
    pids="$pids $!"
  done
  for pid in $pids; do
    wait "$pid" || failed=1
  done
  [ "$failed" = 0 ] || exit 1
}

# Helpers chain with && because `set -e` does not apply inside a function
# on the left of `||` in run().
legal() {
  cmp THIRD_PARTY_NOTICES.md src-tauri/resources/licenses/THIRD_PARTY_NOTICES.md &&
    cmp licenses/Adobe-DNG-Specification-Patent-License.txt src-tauri/resources/licenses/Adobe-DNG-Specification-Patent-License.txt &&
    cmp licenses/DirectXShaderCompiler-NCSA.txt src-tauri/resources/licenses/DirectXShaderCompiler-NCSA.txt &&
    cmp licenses/DirectXShaderCompiler-dxil-Microsoft.txt src-tauri/resources/licenses/DirectXShaderCompiler-dxil-Microsoft.txt &&
    python3 scripts/third_party_licenses.py --check
}
frontend_build() { npm run -s build >/dev/null; }
# Every dialog and panel state rendered in Chromium and checked (docs/DEVELOPMENT.md "UI
# shots"). Needs the browser: `npx playwright-core install chromium-headless-shell` (a missing
# browser is a failure, never a silent pass).
ui_shots() {
  node scripts/ui-shots/run.mjs --selftest &&
    node scripts/ui-shots/run.mjs --size 1013x607 --lang en,de
}
# The contribution relay (ADR 0017) is its own npm package; install it only
# when its lockfile changed since the last install.
relay_install() {
  if [ -f services/relay/node_modules/.package-lock.json ] &&
    [ ! services/relay/package-lock.json -nt services/relay/node_modules/.package-lock.json ]; then
    return 0
  fi
  npm ci --prefix services/relay --no-audit --no-fund
}
# Rust always builds the whole workspace: selecting packages with -p resolves
# other features and rebuilds dependencies (measured slower than a warm full
# run). --changed only narrows which tests nextest runs.
rust_tests() {
  if [ -z "$RUST_PKGS" ] || ! cargo nextest --version >/dev/null 2>&1; then
    if ! cargo nextest --version >/dev/null 2>&1; then
      cargo test --workspace --locked
      return
    fi
    # fixture_render (harness = false) is excluded in .config/nextest.toml and
    # run by cargo test; nextest does not run doc tests.
    cargo nextest run --workspace --locked --no-fail-fast &&
      cargo test --workspace --locked --doc &&
      cargo test --workspace --locked --test fixture_render
    return
  fi
  # Changed scope: those packages' tests; doc tests are left to the full check.
  # shellcheck disable=SC2086  # one package per word
  filter=$(printf '%s\n' $RUST_PKGS | sed 's/.*/package(&)/' | paste -sd '|' -)
  cargo nextest run --workspace --locked --no-fail-fast --no-tests=pass -E "$filter"
}

# Only when the change touches the UI (scripts/ui_scope.py, always against origin/main;
# RAWTONIC_UI_SHOTS=1 forces it, also with --changed; CI always runs it). The skip is
# printed, never silent.
ui_shots_enabled() {
  [ "${UI_SHOTS_VERDICT%%:*}" = run ] && { [ "$FRONTEND" = 1 ] || [ "${RAWTONIC_UI_SHOTS:-}" = 1 ]; }
}

ui_shots_step() {
  if ui_shots_enabled; then
    run "frontend: UI shots" ui_shots
  elif [ "${UI_SHOTS_VERDICT%%:*}" = skip ]; then
    printf 'SKIP frontend: UI shots — %s\n' "${UI_SHOTS_VERDICT#skip: }"
  fi
}

frontend_quick_gates() {
  if [ "$FRONTEND" = 1 ]; then
    run "frontend: formatting" npm run -s format:check
    run "frontend: lint (errors only)" npm run -s lint -- --quiet
    run "frontend: i18n" npm run -s i18n:check
  fi
}

# Type checking runs in its own lane so it can overlap the other frontend checks.
frontend_typecheck() {
  [ "$FRONTEND" != 1 ] || run "frontend: typecheck" npm run -s typecheck
}

frontend_gates() {
  [ "$FRONTEND" != 1 ] || run "frontend: tests" npm test --silent
  frontend_after_tests
}

linux_frontend_tests() {
  [ "$FRONTEND" != 1 ] || run "frontend: tests" npm test --silent -- --maxWorkers=50%
}

frontend_after_tests() {
  ui_shots_step
  [ "$FRONTEND" != 1 ] || run "frontend: production build" frontend_build
}

rust_gates() {
  if [ "$RUST" = 1 ]; then
    run "rust: clippy" cargo clippy --workspace --all-targets --locked -- -D warnings
    # The tether helper with camera support links libgphoto2, which only some
    # machines have; CI installs it, so there the step is required.
    if pkg-config --exists libgphoto2 2>/dev/null || [ -n "${GPHOTO2_LIB_DIR:-}" ]; then
      run "rust: tether helper with libgphoto2" \
        cargo clippy -p rawtonic-tether --all-targets --locked --features gphoto2 -- -D warnings
    elif [ -n "${CI:-}" ]; then
      echo "FAIL rust: tether helper with libgphoto2 — libgphoto2 not found in CI" >&2
      exit 1
    else
      printf 'skip %-45s (no libgphoto2; brew install libgphoto2 / apt install libgphoto2-dev)\n' "rust: tether helper with libgphoto2"
    fi
    # Windows-only code: catches cfg(windows) slips that Linux/macOS never compile.
    if rustup target list --installed 2>/dev/null | grep -qx x86_64-pc-windows-gnu; then
      run "rust: windows clippy (fs, tether, display-profile)" \
        cargo clippy -p rawtonic-fs -p rawtonic-tether -p rawtonic-display-profile \
        --features rawtonic-display-profile/system-lookup \
        --all-targets --locked --target x86_64-pc-windows-gnu -- -D warnings
      # The crates with C dependencies (bundled SQLite, aws-lc; metadata reaches
      # libmimalloc-sys through raw-format -> rawler -> runtime) need a MinGW C
      # compiler for the Windows target. Local hosts only: CI runs no Windows
      # GNU clippy, so this needs the x86_64-pc-windows-gnu target and MinGW.
      if command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
        run "rust: windows clippy (metadata, fileops, catalog, ingest, contribute)" \
          cargo clippy -p rawtonic-metadata -p rawtonic-fileops -p rawtonic-catalog -p rawtonic-ingest -p rawtonic-contribute \
          --all-targets --locked --target x86_64-pc-windows-gnu -- -D warnings
      else
        printf 'skip %-45s (brew install mingw-w64 / apt install gcc-mingw-w64-x86-64)\n' "rust: windows clippy (C crates)"
      fi
    else
      printf 'skip %-45s (rustup target add x86_64-pc-windows-gnu)\n' "rust: windows clippy"
    fi
    if [ "$QUICK" = 0 ]; then
      if cargo nextest --version >/dev/null 2>&1; then
        runner="nextest $(cargo nextest --version | awk 'NR==1{print $2}')"
      else
        runner="cargo test; no nextest, see docs/DEVELOPMENT.md"
      fi
      run "rust: tests ($runner)" rust_tests
    fi
  fi
  if [ "$QUICK" = 0 ]; then
    reason=''
    if [ -z "${CI:-}" ]; then
      if [ "$CHANGED" = 1 ]; then
        reason=$(python3 scripts/changed_scope.py --artefact-skip-reason) || reason=''
      else
        reason=$(CHECK_BASE=origin/main python3 scripts/changed_scope.py --artefact-skip-reason) || reason=''
      fi
    fi
    if [ -n "${CI:-}" ]; then
      run "rust: artefact gate (GPU)" scripts/artefact_gate.sh
    elif [ -n "$reason" ]; then
      printf 'SKIP %-45s (%s)\n' "rust: artefact gate (GPU)" "$reason"
    elif [ "$(uname -s)" = Darwin ] || [ "${RAWTONIC_GPU_TESTS:-}" = 1 ]; then
      run "rust: artefact gate (GPU)" scripts/artefact_gate.sh
    else
      printf 'SKIP %-45s (no native GPU configured, set RAWTONIC_GPU_TESTS=1)\n' "rust: artefact gate (GPU)"
    fi
  fi
  if [ "$SELECTED" = 1 ] && { [ "$PIXELS" = 1 ] || [ -n "$GPU_TESTS" ]; }; then
    if [ "$(uname -s)" != Darwin ] && [ "${RAWTONIC_GPU_TESTS:-}" != 1 ]; then
      echo "FAIL GPU tests — the change needs a host with a GPU (RAWTONIC_GPU_TESTS=1) or the full check" >&2
      exit 1
    fi
    if [ "$PIXELS" = 1 ]; then
      run "gpu: renders under the compile limit" scripts/gpu_tests.sh --limit
      run "exports: byte comparison with main" python3 scripts/export_bytes.py --base "$CHECK_BASE"
    fi
    # shellcheck disable=SC2086  # one name per word
    [ -z "$GPU_TESTS" ] || run "gpu: tests of the touched modules" scripts/gpu_tests.sh $GPU_TESTS
  fi
  # The frontend's recipe type is generated from the recipe crate's key
  # registry (crates/recipe/src/ts.rs); fails when src/generated/recipeKeys.ts
  # is stale.
  if [ "$FRONTEND" = 1 ] || [ "$RUST" = 1 ]; then
    run "recipe: generated TS recipe type is current" \
      cargo run --quiet --locked -p rawtonic-recipe --example ts_type -- --check
  fi
}

rust_quick_gates() {
  if [ "$RUST" = 1 ]; then
    run "rust: format" cargo fmt --all --check
    run "rust: layering" scripts/check_layering.sh
  fi
  if [ "$DEPS" = 1 ]; then
    if command -v cargo-deny >/dev/null 2>&1; then
      run "dependencies: licenses, bans, sources" cargo deny check licenses bans sources
      # Vulnerabilities and unsound crates fail; unmaintained crates only warn here
      # (they often need an upstream release first) and block releases instead
      # (ADR 0005: the release workflows run the full check).
      run "dependencies: advisories (unmaintained warns)" cargo deny check -W unmaintained advisories
      # Unused dependencies (reads the sources, under a second; CI installs it).
      if command -v cargo-shear >/dev/null 2>&1; then
        run "dependencies: unused (cargo-shear)" cargo shear
      elif [ -n "${CI:-}" ]; then
        echo "FAIL dependencies: unused — cargo-shear not installed in CI" >&2
        exit 1
      else
        printf 'skip %-45s (cargo install --locked cargo-shear)\n' "dependencies: unused (cargo-shear)"
      fi
    elif [ "$CHANGED" = 1 ]; then
      printf '\n== dependencies: skipped (cargo-deny not installed)\n'
    else
      echo "dependencies: cargo-deny not installed; the full check needs it (cargo install --locked cargo-deny)" >&2
      exit 1
    fi
  fi
}

other_gates() {
  if [ "$RELAY" = 1 ]; then
    run "relay: install" relay_install
    run "relay: typecheck" npm --prefix services/relay run -s typecheck
    run "relay: tests" npm --prefix services/relay test --silent
  fi
  run "scripts: ship.sh test" sh scripts/ship_test.sh
  run "scripts: dependency report" node --test scripts/dependency_report.test.mjs
}

repository_quick_gates() {
  run "legal: notices shipped with the app" legal
  run "changelog: entry for user-facing changes" python3 scripts/changelog_gate.py
  run "scripts: changelog gate test" python3 scripts/changelog_gate_test.py
  run "scripts: main CI verdict" python3 scripts/main_ci_test.py
  run "scripts: macOS check of main" bash scripts/macos_ci_test.sh
  run "scripts: silent revert guard" python3 scripts/tests/test_ship_reverts.py
  run "scripts: verified review input" python3 scripts/review/test_verified_diff.py
  run "scripts: earlier review round" python3 scripts/review/test_earlier_round.py
  run "scripts: Git hooks test" sh scripts/git-hooks_test.sh
  if command -v shellcheck >/dev/null 2>&1; then
    run "scripts: shellcheck" shellcheck scripts/*.sh scripts/release/*.sh scripts/speed-gate/*.sh scripts/git-hooks/pre-push scripts/git-hooks/commit-msg
  fi
}

check_selection() {
  python3 scripts/changed_scope_test.py && python3 scripts/check_order_test.py
}

script_quick_gates() {
  run "scripts: export comparison" python3 scripts/export_bytes_test.py
  run "scripts: selection of checks" check_selection
  run "scripts: compiler cache helper" sh scripts/sccache_env_test.sh
  run "scripts: UI shots path filter" python3 scripts/tests/test_ui_scope.py
  run "scripts: macOS packaging test" python3 scripts/package_macos_test.py
  run "scripts: macOS file types test" python3 scripts/macos_file_types_test.py
  run "scripts: release helpers" python3 scripts/release/test_release.py
  run "scripts: docs screenshot list" python3 scripts/docs-shots/test_shots.py
  run "scripts: photo gate decisions and set" python3 scripts/photo-gate/test_logic.py
  run "scripts: speed gate decisions" python3 scripts/speed-gate/test_logic.py
  run "scripts: photo gate render set cleanup" python3 scripts/photo-gate/test_retention.py
  run "scripts: photo gate geometry check (skipped without numpy and OpenCV)" python3 scripts/photo-gate/test_measure.py
}

# Keep hook installation opt-in for fresh clones and CI. Checking the path
# as well as the copies catches a worktree that is still using its own hooks.
hooks_dir="$(git rev-parse --path-format=absolute --git-common-dir)/rawtonic-hooks"
if [ "$(git config --path --get core.hooksPath)" != "$hooks_dir" ] ||
  [ ! -x "$hooks_dir/pre-push" ] || [ ! -x "$hooks_dir/commit-msg" ] ||
  ! cmp -s scripts/git-hooks/pre-push "$hooks_dir/pre-push" ||
  ! cmp -s scripts/git-hooks/commit-msg "$hooks_dir/commit-msg"; then
  echo "WARNING: shared Git hooks are missing, inactive or outdated. See docs/DEVELOPMENT.md (Git hooks)." >&2
fi

# Finish the install before either frontend checks or the licence check
# reads node_modules. An install failure stops all lanes.
collect_failures=0
if [ "$FRONTEND" = 1 ] || ui_shots_enabled; then
  # npm writes this marker when it installs the lockfile.
  if [ ! -f node_modules/.package-lock.json ] || [ package-lock.json -nt node_modules/.package-lock.json ]; then
    run "frontend: install" env -u NODE_ENV npm ci --no-audit --no-fund
  fi
fi

collect_failures=1
run_parallel frontend_quick_gates frontend_typecheck rust_quick_gates repository_quick_gates script_quick_gates

collect_failures=0
if [ "$BRIEF" = 1 ] && [ "$RUST" = 1 ] && [ "$QUICK" = 0 ] &&
    [ -z "${CI:-}" ] && [ "$(uname -s)" = Linux ] &&
    { [ "$FRONTEND" = 1 ] || [ "$RELAY" = 1 ]; }; then
  # Leave half the CPUs for the relay and the script tests. Even at six
  # frontend workers on twelve CPUs, adding nextest timed out a relay test.
  # The long UI screenshot pass can still run alongside Rust.
  run_parallel linux_frontend_tests other_gates
  # Nextest ignores libtest's thread budget by default. Respect the
  # caller's allocation while the browser runs alongside the Rust tests.
  if [ -n "${RUST_TEST_THREADS:-}" ] && [ -z "${NEXTEST_TEST_THREADS:-}" ]; then
    export NEXTEST_TEST_THREADS="$RUST_TEST_THREADS"
  fi
  run_parallel frontend_after_tests rust_gates
elif [ "$BRIEF" = 1 ]; then
  # One Cargo lane, inheriting CARGO_BUILD_JOBS and the caller's host build lock.
  run_parallel frontend_gates rust_gates other_gates
else
  frontend_gates
  rust_gates
  other_gates
fi

if [ "$BENCH" = 1 ]; then
  run "benchmarks: A/B against ${CHECK_BASE:-origin/main}" \
    scripts/bench/ab.sh --base "${CHECK_BASE:-origin/main}" --fail-on-slower
fi
rm -rf "$LOGDIR"
# A full pass on a clean tree lets scripts/ship.sh skip re-running the check.
if [ "$CHANGED" = 0 ] && [ "$QUICK" = 0 ] && [ "$START_CLEAN" = 1 ] &&
  [ "$(git rev-parse HEAD)" = "$START_HEAD" ] && [ -z "$(git status --porcelain)" ]; then
  git rev-parse HEAD >"$(git rev-parse --git-dir)/rawtonic-check-passed"
fi
if [ "$SELECTED" = 1 ] && [ "$START_CLEAN" = 1 ] &&
  [ "$(git rev-parse HEAD)" = "$START_HEAD" ] && [ -z "$(git status --porcelain)" ]; then
  git rev-parse HEAD >"$(git rev-parse --git-dir)/rawtonic-check-selected"
fi
if [ "$SELECTED" = 1 ]; then
  printf '\nSelected checks passed.\n'
elif [ "$CHANGED" = 1 ]; then
  printf '\nChanged-scope checks passed (run the full check before merging).\n'
else
  printf '\nAll checks passed.\n'
fi
