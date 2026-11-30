#!/bin/sh
# Every quality gate, run locally before a merge into main (the same checks
# as Linux CI after the merge). Stops at the first failure.
# Usage: scripts/check.sh [--quick] [--brief] [--changed] [--bench]
#   --quick    skip the Rust test suite
#   --brief    one line per step; a failing step prints only its last 40 lines
#              (full log path given) — keeps agent context small
#   --changed  only the gates and Rust packages (plus their dependents) the
#              change against origin/main (or $CHECK_BASE) touches
#              (scripts/changed_scope.py);
#              for use while working — run the full check before merging
#   --bench    also the hot-path benchmarks A/B against origin/main (or
#              $CHECK_BASE), failing on a slowdown beyond the noise band
#              (scripts/bench/ab.sh; ~25 min with its builds, so opt-in: run it before
#              shipping a performance-sensitive change)
# Rust tests use cargo-nextest when installed (faster), else cargo test.
set -eu
cd "$(dirname "$0")/.."
QUICK=0; BRIEF=0; CHANGED=0; BENCH=0
for arg in "$@"; do
  case "$arg" in
    --quick) QUICK=1 ;;
    --brief) BRIEF=1 ;;
    --changed) CHANGED=1 ;;
    --bench) BENCH=1 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done

FRONTEND=1; RUST=1; RUST_PKGS=''; DEPS=1; RELAY=1
# The pass stamp written at the end names the commit the gates ran on, so the
# run must start and end on that commit with a clean tree.
START_HEAD=$(git rev-parse HEAD)
START_CLEAN=0; [ -n "$(git status --porcelain)" ] || START_CLEAN=1
if ! python3 scripts/windows_lock_warning.py; then
  echo "warning: could not inspect Cargo.lock for Windows dependency changes" >&2
fi
if [ "$CHANGED" = 1 ]; then
  eval "$(python3 scripts/changed_scope.py)"
  printf 'changed scope: frontend=%s rust=%s deps=%s relay=%s packages=%s\n' \
    "$FRONTEND" "$RUST" "$DEPS" "$RELAY" "${RUST_PKGS:-all}"
fi

LOGDIR=$(mktemp -d "${TMPDIR:-/tmp}/rawtonic-check.XXXXXX")
trap 'rmdir "$LOGDIR" 2>/dev/null || true' EXIT  # keeps a failed --brief log
run() { # name command...
  name=$1; shift
  start=$(date +%s)
  if [ "$BRIEF" = 1 ]; then
    log="$LOGDIR/$(printf '%s' "$name" | tr -c 'A-Za-z0-9' '_').log"
    if "$@" >"$log" 2>&1; then
      printf 'ok   %-45s %4ss\n' "$name" "$(($(date +%s) - start))"
    else
      printf 'FAIL %-45s %4ss\n' "$name" "$(($(date +%s) - start))"
      tail -n 40 "$log"
      printf '(full log: %s)\n' "$log"
      exit 1
    fi
  else
    printf '\n== %s\n' "$name"
    "$@"
    printf '   (%ss)\n' "$(($(date +%s) - start))"
  fi
}

# Helpers chain with && because `set -e` does not apply inside a function
# called from `if` (the --brief path).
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

# The artefact gate (ARTG1, crates/gpu/src/artefact_gate_tests.rs) renders
# generated charts on the GPU: halos, rims, outlines, blotches, banding and
# hue shifts of every local operator. It needs a native GPU (macOS: Metal;
# elsewhere set RAWTONIC_GPU_TESTS=1), so CI skips it.
artefact_gate_wanted() {
  [ -z "${CI:-}" ] || return 1
  [ "$(uname -s)" = Darwin ] || [ "${RAWTONIC_GPU_TESTS:-}" = 1 ] || return 1
  [ "$CHANGED" = 1 ] && [ -n "$RUST_PKGS" ] || return 0
  # shellcheck disable=SC2086  # one package per word
  printf '%s\n' $RUST_PKGS | grep -qx -e rawtonic-gpu -e rawtonic-engine -e rawtonic-rawdecode
}
artefact_gate() {
  # The full grid, whatever a diagnostic run left in the shell.
  env -u ARTEFACT_GATE_ROWS -u ARTEFACT_GATE_OUT -u ARTEFACT_GATE_DUMP \
    cargo test --workspace --locked --lib -- --ignored --exact \
    gpu_processing::preview_tests::slider_response::artefact_gate::artefact_gate \
    gpu_processing::preview_tests::slider_response::artefact_gate::lifted_high_iso_blacks_stay_neutral
}

run "legal: notices shipped with the app" legal
# A user-facing change needs a CHANGELOG.md entry, or a commit message line
# `Changelog: none` (scripts/changelog_gate.py); empty on main, so CI passes.
run "changelog: entry for user-facing changes" python3 scripts/changelog_gate.py
if [ "$FRONTEND" = 1 ]; then
  run "frontend: formatting" npm run -s format:check
  run "frontend: typecheck" npm run -s typecheck
  run "frontend: lint (errors only)" npm run -s lint -- --quiet
  run "frontend: tests" npm test --silent
  run "frontend: i18n" npm run -s i18n:check
  run "frontend: UI shots" ui_shots
  run "frontend: production build" frontend_build
fi
if [ "$RUST" = 1 ]; then
  run "rust: format" cargo fmt --all --check
  run "rust: clippy" cargo clippy --workspace --all-targets --locked -- -D warnings
  run "rust: layering" scripts/check_layering.sh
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
  if [ "$QUICK" = 0 ]; then run "rust: tests" rust_tests; fi
  if [ "$QUICK" = 0 ]; then
    if ! artefact_gate_wanted; then
      printf 'skip %-45s (no native GPU here, or the change touches neither engine nor GPU crate)\n' "rust: artefact gate (GPU)"
    else
      run "rust: artefact gate (GPU)" artefact_gate
    fi
  fi
fi
# The frontend's recipe type is generated from the recipe crate's key
# registry (crates/recipe/src/ts.rs); fails when src/generated/recipeKeys.ts
# is stale.
if [ "$FRONTEND" = 1 ] || [ "$RUST" = 1 ]; then
  run "recipe: generated TS recipe type is current" \
    cargo run --quiet --locked -p rawtonic-recipe --example ts_type -- --check
fi
if [ "$RELAY" = 1 ]; then
  run "relay: install" relay_install
  run "relay: typecheck" npm --prefix services/relay run -s typecheck
  run "relay: tests" npm --prefix services/relay test --silent
fi
run "scripts: changelog gate test" python3 scripts/changelog_gate_test.py
run "scripts: ship.sh test" sh scripts/ship_test.sh
run "scripts: silent revert guard" python3 scripts/tests/test_ship_reverts.py
run "scripts: macOS packaging test" python3 scripts/package_macos_test.py
run "scripts: macOS file types test" python3 scripts/macos_file_types_test.py
run "scripts: verified review input" python3 scripts/review/test_verified_diff.py
run "scripts: earlier review round" python3 scripts/review/test_earlier_round.py
run "scripts: release helpers" python3 scripts/release/test_release.py
run "scripts: docs screenshot list" python3 scripts/docs-shots/test_shots.py
run "scripts: photo gate decisions and set" python3 scripts/photo-gate/test_logic.py
run "scripts: photo gate geometry check (skipped without numpy and OpenCV)" python3 scripts/photo-gate/test_measure.py
run "scripts: dependency report" node --test scripts/dependency_report.test.mjs
if command -v shellcheck >/dev/null 2>&1; then
  run "scripts: shellcheck" shellcheck scripts/*.sh scripts/release/*.sh scripts/git-hooks/pre-push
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
if [ "$CHANGED" = 1 ]; then
  printf '\nChanged-scope checks passed (run the full check before merging).\n'
else
  printf '\nAll checks passed.\n'
fi
