#!/bin/bash
# The macOS check of main on a maintainer's Mac: builds one commit of
# origin/main from scratch, runs the workspace and selected Metal tests and posts the result to
# GitHub as the commit status `rawtonic/macos-ci`. scripts/main_ci.py reads it;
# without a success nothing is merged or released. GitHub's own macOS runners
# are not always there, and a self-hosted runner has no place on a public
# repository: anyone's pull request could run code on it.
#
#   scripts/macos_ci.sh [--dry-run] [--if-needed] [--release-check VERSION] [SHA]
#
#   SHA          a commit of origin/main (default: its newest)
#   --dry-run    run everything, post nothing
#   --if-needed  do nothing when the commit has a success of the last two days
#                (an older one is renewed before main_ci.py stops accepting it)
#   --release-check VERSION
#                the tip of the branch release-check/VERSION instead of main, for
#                a release commit that is not on main (a hotfix; release.sh pushes
#                the branch). SHA, if given, must be that tip. Such a status
#                counts for that release only, never for main.
#
# Exit 0: everything passed (and is posted) or nothing to do. 1: the build or a
# test failed, `failure` is posted. 2: no result and nothing posted (a tool is
# missing, the machine is busy, the setup failed, interrupted, GitHub gone).
#
# Environment:
#   RAWTONIC_BUILD_LOCK        command prefix that serialises builds on this Mac
#   RAWTONIC_MACOS_CI_GUARD    shell command asked right before the work starts,
#                              under the lock; not 0 = busy (a measurement runs)
#   RAWTONIC_MACOS_CI_FREE_GB  free disk space needed (default 30)
#   RAWTONIC_MACOS_CI_DIR      existing folder for the checkout and the build, e.g.
#                              on an external disk (default TMPDIR). The tests keep
#                              TMPDIR: some need it on the startup disk.
#   CARGO_BUILD_JOBS, RUST_TEST_THREADS   limits for the build and the tests
#   RAWTONIC_REPO              default rawtonic-app/rawtonic
set -uo pipefail

REPO=${RAWTONIC_REPO:-rawtonic-app/rawtonic}
CONTEXT=rawtonic/macos-ci
HERE=$(cd "$(dirname "$0")" && pwd -P)
SELF=$HERE/$(basename "$0")
WORK='' CHILD='' DRY=0 NEEDED=0 SHA='' VERSION=''

none() { echo "macos_ci: NO RESULT, nothing posted: $*" >&2; exit 2; }
# shellcheck disable=SC2329  # called by the traps
interrupted() {
  trap '' INT TERM HUP
  if [ -n "$CHILD" ]; then
    # The step runs in its own process group: end all of it.
    kill -TERM -- "-$CHILD" 2>/dev/null
    for _ in $(seq 60); do kill -0 -- "-$CHILD" 2>/dev/null || break; sleep 0.25; done
    kill -KILL -- "-$CHILD" 2>/dev/null
  fi
  none "interrupted"
}
trap interrupted INT TERM HUP
trap '[ -z "$WORK" ] || rm -rf "$WORK"' EXIT

ARGS=()
while [ $# -gt 0 ]; do
  case $1 in
    --dry-run) DRY=1; ARGS+=("$1") ;;
    --if-needed) NEEDED=1; ARGS+=("$1") ;;
    --release-check)
      VERSION=${2:-}
      [[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || none "'$VERSION' is not a version"
      ARGS+=("$1" "$VERSION"); shift ;;
    -*) none "unknown option $1" ;;
    *) [ -z "$SHA" ] || none "more than one commit given"; SHA=$1 ;;
  esac
  shift
done

# --- the commit, resolved once ------------------------------------------------
cd "$HERE/.." || none "no repository"
SOURCE=$(git rev-parse --show-toplevel) || none "not in a git repository"
# A branch of the repository itself, never one of a fork.
case "$(git remote get-url origin)" in
  *[/:]"$REPO" | *[/:]"$REPO.git") ;;
  *) none "origin is not $REPO" ;;
esac
BRANCH=main
[ -z "$VERSION" ] || BRANCH=release-check/$VERSION
REF=refs/remotes/origin/$BRANCH
git fetch -q origin "+refs/heads/$BRANCH:$REF" || none "could not fetch origin/$BRANCH"
TIP=$(git rev-parse -q --verify "$REF^{commit}") || none "no origin/$BRANCH"
SHA=$(git rev-parse -q --verify "${SHA:-$TIP}^{commit}") || none "no such commit"
if [ -n "$VERSION" ]; then
  [ "$SHA" = "$TIP" ] || none "$SHA is not the tip of origin/$BRANCH"
else
  git merge-base --is-ancestor "$SHA" "$TIP" || none "$SHA is not on origin/main"
fi

if [ "$NEEDED" = 1 ]; then
  line=$(python3 "$HERE/main_ci.py" --macos "$SHA"); rc=$?
  case $rc in
    0) echo "macos_ci: nothing to do: $line"; exit 0 ;;
    1) echo "macos_ci: $line" ;;
    *) none "$line" ;;
  esac
fi

# --- tools --------------------------------------------------------------------
[ "$(uname -s) $(uname -m)" = "Darwin arm64" ] || none "needs macOS on Apple Silicon"
for tool in cargo rustc cargo-nextest node npm nasm cmake cc python3; do
  command -v "$tool" >/dev/null || none "$tool not found"
done
[ "$DRY" = 1 ] || gh auth status >/dev/null 2>&1 || none "gh is missing or not logged in"
PIN=$(git show "$SHA:rust-toolchain.toml" | sed -n 's/^channel = "\(.*\)"$/\1/p')
[ -n "$PIN" ] || none "no Rust version in rust-toolchain.toml"
case "$(RUSTUP_AUTO_INSTALL=0 RUSTUP_TOOLCHAIN=$PIN rustc --version 2>/dev/null)" in
  "rustc $PIN "*) ;;
  *) none "Rust $PIN is not installed" ;;
esac
[ "$(node -p 'process.versions.node.split(".")[0]')" -ge 24 ] 2>/dev/null || none "needs Node 24 or newer"

# --- the machine --------------------------------------------------------------
if [ -n "${RAWTONIC_BUILD_LOCK:-}" ] && [ -z "${RAWTONIC_MACOS_CI_LOCKED:-}" ]; then
  read -ra LOCK <<<"$RAWTONIC_BUILD_LOCK"
  echo "macos_ci: waiting for the build lock"
  RAWTONIC_MACOS_CI_LOCKED=1 exec "${LOCK[@]}" "$SELF" ${ARGS[@]+"${ARGS[@]}"} "$SHA"
fi
if [ -n "${RAWTONIC_MACOS_CI_GUARD:-}" ]; then
  bash -c "$RAWTONIC_MACOS_CI_GUARD" || none "the machine is busy"
fi
FREE_GB=${RAWTONIC_MACOS_CI_FREE_GB:-30}
BASE=${RAWTONIC_MACOS_CI_DIR:-${TMPDIR:-/tmp}}
[ -d "$BASE" ] || none "no folder $BASE"
has_free() { [ "$(df -Pk "$1" | awk 'NR == 2 { print int($4 / 1048576) }')" -ge "$2" ]; }
has_free "$BASE" "$FREE_GB" || none "less than $FREE_GB GB of disk space free"
# With the build elsewhere, room for the tests' own files.
TESTS_GB=$((FREE_GB < 5 ? FREE_GB : 5))
has_free "${TMPDIR:-/tmp}" "$TESTS_GB" || none "less than $TESTS_GB GB of disk space free for the tests' files"

# --- the work -----------------------------------------------------------------
WORK=$(mktemp -d "$BASE/rawtonic-macos-ci.XXXXXX") || none "no temporary directory"
WORK=$(cd "$WORK" && pwd -P)
# A clone of its own, since tests read git metadata; it borrows the objects.
git clone -q --shared --no-checkout "$SOURCE" "$WORK/src" || none "could not clone"
git -C "$WORK/src" checkout -q --detach "$SHA" || none "could not check out $SHA"
cd "$WORK/src" || none "no checkout"
[ "$(git rev-parse HEAD)" = "$SHA" ] || none "the checkout is not $SHA"

# Nothing of the caller's environment but this: no compiler cache (the empty
# wrapper overrides one from ~/.cargo/config.toml), no signing, no tokens, no
# private photographs. The profile settings are ci.yml's.
CLEAN=(env -i "PATH=$PATH" "HOME=$HOME" "CARGO_TARGET_DIR=$WORK/target" RUSTC_WRAPPER= CARGO_INCREMENTAL=0
  CARGO_PROFILE_DEV_DEBUG=0 CARGO_TERM_COLOR=never NO_COLOR=1)
for name in TMPDIR USER LOGNAME SHELL LANG LC_ALL SDKROOT DEVELOPER_DIR CARGO_HOME RUSTUP_HOME CARGO_BUILD_JOBS; do
  [ -z "${!name:-}" ] || CLEAN+=("$name=${!name}")
done

# step COMMAND...: runs it in the clean environment, output also in $WORK/log.
# In the background, so that a signal ends it at once.
step() {
  echo "== $*"
  set -m
  { "${CLEAN[@]}" "$@" 2>&1 | tee "$WORK/log"; } &
  CHILD=$!
  set +m
  wait "$CHILD"; local rc=$?
  CHILD=''
  # Ended by a signal (out of memory, killed): says nothing about the commit.
  [ "$rc" -lt 128 ] || none "$1 was killed (exit $rc)"
  return "$rc"
}
post() { # STATE DESCRIPTION
  echo "macos_ci: $SHA $1: $2"
  [ "$DRY" = 0 ] || { echo "macos_ci: dry run, nothing posted"; return; }
  local try
  for try in 1 2 3; do
    gh api -X POST "repos/$REPO/statuses/$SHA" -f "state=$1" -f "context=$CONTEXT" \
      -f "description=$2" --silent && return
    [ "$try" = 3 ] || sleep "${RAWTONIC_MACOS_CI_RETRY_SECONDS:-20}"
  done
  none "GitHub did not take the status"
}

echo "macos_ci: checking $SHA"
# Downloads: a network failure is no finding about the commit (a broken lockfile
# is one, and CI on Linux reports it).
step npm ci || none "npm ci failed"
step cargo fetch --locked || none "cargo fetch failed"

START=$SECONDS
if ! step npm run build; then
  post failure "npm run build failed"
  exit 1
fi
TESTS=(cargo nextest run --workspace --locked --no-fail-fast)
[ -z "${RUST_TEST_THREADS:-}" ] || TESTS+=(--test-threads "$RUST_TEST_THREADS")
step "${TESTS[@]}"; rc=$?
SUMMARY=$(sed -n 's/^ *Summary \[[^]]*\] *//p' "$WORK/log" | tail -n 1 | tr -cd 'a-z0-9:,() ' | cut -c1-90)
if [ "$rc" != 0 ]; then
  post failure "${SUMMARY:-the tests did not build}"
  exit 1
fi
# These ignored tests need a real GPU. Keep the set small and check
# its size so a renamed test cannot silently disappear from the night.
METAL=(
  a_newer_frame_replaces_one_that_waits_for_a_helper
  bright_coloured_light_keeps_its_colour
  cached_detail_matches_inline_detail
  camera_raw_shadow_gains_stay_smooth_down_to_black
  effect_passes_render_the_one_pass_frames
  folded_export_variants_render_their_exports_within_rounding
  other_exports_under_a_compile_limit_render_with_the_display_variant
  path_to_white_bends_bright_warm_colours_towards_yellow
  recoloured_bright_light_runs_to_white_without_an_edge
  renders_over_the_texture_limit_match_whole_renders
)
if ! step env RAWTONIC_GPU_TEST_THREADS=1 scripts/gpu_tests.sh "${METAL[@]}"; then
  post failure "Metal regression tests failed"
  exit 1
fi
if ! grep -Eq "Summary .*] ${#METAL[@]} tests run: ${#METAL[@]} passed" "$WORK/log"; then
  post failure "Incomplete Metal regression tests"
  exit 1
fi
MINUTES=$(((SECONDS - START + 59) / 60))
post success "Workspace and ${#METAL[@]} Metal tests passed in $MINUTES min"
