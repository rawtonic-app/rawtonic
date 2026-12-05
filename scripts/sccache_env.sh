# shellcheck shell=sh
# Opt-in compiler cache for build hosts with many worktrees (SCC1).
# Source it (POSIX sh): `. scripts/sccache_env.sh`. scripts/check.sh does.
#
# Does nothing unless the host sets RAWTONIC_SCCACHE=1 and has sccache
# $RAWTONIC_SCCACHE_VERSION on PATH; otherwise the build stays plain cargo,
# so hosts and CI without sccache are unaffected. When on, it exports
#   RUSTC_WRAPPER=sccache, CARGO_INCREMENTAL=0 (sccache cannot cache
#     incremental crates; also the worker rule for disk use),
#   SCCACHE_BASEDIRS = every worktree of this clone, so workspace crates hit
#     across worktrees (sccache strips the checkout from the cwd, CARGO_* and
#     env! values before hashing),
#   SCCACHE_CACHE_SIZE (default 15G) and SCCACHE_IDLE_TIMEOUT (default 120 s)
#     unless the host set them.
# A local sccache cache supports one server at a time, and basedirs are fixed
# when that server starts. So all checkouts share one server (sccache's default
# port); a checkout made after the running server started misses on its own
# workspace crates (dependencies still hit) until the server idles out and the
# next build starts it with the current worktree list. A server is never
# stopped here: another build may be using it.
# Switching the wrapper on or off does not invalidate a target dir; switching
# CARGO_INCREMENTAL does (keep it 0 for all builds of a worker checkout).
# Measured numbers and pitfalls: docs/DEVELOPMENT.md "Compiler cache".

RAWTONIC_SCCACHE_VERSION=${RAWTONIC_SCCACHE_VERSION:-0.20.1}

# Undo what an earlier sourcing in this shell exported (nothing else).
rawtonic_sccache_off() {
  [ "${RAWTONIC_SCCACHE_ACTIVE:-0}" = 1 ] || return 0
  [ "${RUSTC_WRAPPER:-}" = sccache ] && unset RUSTC_WRAPPER
  unset SCCACHE_BASEDIRS RAWTONIC_SCCACHE_ACTIVE
  # One flag per default: zsh does not split an unquoted variable into words.
  [ "${RAWTONIC_SCCACHE_DEFAULT_SIZE:-0}" = 1 ] && unset SCCACHE_CACHE_SIZE
  [ "${RAWTONIC_SCCACHE_DEFAULT_IDLE:-0}" = 1 ] && unset SCCACHE_IDLE_TIMEOUT
  unset RAWTONIC_SCCACHE_DEFAULT_SIZE RAWTONIC_SCCACHE_DEFAULT_IDLE
  if [ -n "${RAWTONIC_SCCACHE_PREV_INCREMENTAL+x}" ]; then
    if [ "$RAWTONIC_SCCACHE_PREV_INCREMENTAL" = unset ]; then
      unset CARGO_INCREMENTAL
    else
      export CARGO_INCREMENTAL="$RAWTONIC_SCCACHE_PREV_INCREMENTAL"
    fi
    unset RAWTONIC_SCCACHE_PREV_INCREMENTAL
  fi
}

rawtonic_sccache_setup() {
  rawtonic_sccache_off
  [ "${RAWTONIC_SCCACHE:-0}" = 1 ] || return 0
  if [ -n "${RUSTC_WRAPPER:-}" ] && [ "$RUSTC_WRAPPER" != sccache ]; then
    echo "sccache: RUSTC_WRAPPER=$RUSTC_WRAPPER already set; not using sccache" >&2
    return 0
  fi
  rs_version=$(sccache --version 2>/dev/null | awk '{print $2}')
  if [ "$rs_version" != "$RAWTONIC_SCCACHE_VERSION" ]; then
    echo "sccache: want $RAWTONIC_SCCACHE_VERSION, found '${rs_version:-none}'; building without the cache" >&2
    return 0
  fi
  rs_root=$(git rev-parse --show-toplevel 2>/dev/null) || return 0
  rs_dirs=$(git worktree list --porcelain 2>/dev/null |
    sed -n 's/^worktree //p' | grep -v ':' | tr '\n' ':')
  case ":$rs_dirs" in *":$rs_root:"*) ;; *) rs_dirs="$rs_dirs$rs_root:" ;; esac
  rs_dirs=${rs_dirs%:}
  # Start the shared server now (a running one is kept), so a failure falls
  # back to a plain build instead of failing every rustc call.
  SCCACHE_BASEDIRS=$rs_dirs SCCACHE_CACHE_SIZE=${SCCACHE_CACHE_SIZE:-15G} \
    SCCACHE_IDLE_TIMEOUT=${SCCACHE_IDLE_TIMEOUT:-120} sccache --start-server >/dev/null 2>&1 ||
    true # fails when a server already runs; callers may have `set -e`
  if ! rs_stats=$(sccache --show-stats 2>/dev/null); then
    echo "sccache: no server; building without the cache" >&2
    return 0
  fi
  case $(printf '%s\n' "$rs_stats" | sed -n 's/^Base directories *//p') in
    *"$rs_root/"*) ;;
    *) echo "sccache: the running server predates this checkout; its workspace crates miss until the server idles out" >&2 ;;
  esac
  if [ -n "${CARGO_INCREMENTAL+x}" ]; then
    RAWTONIC_SCCACHE_PREV_INCREMENTAL=$CARGO_INCREMENTAL
  else
    RAWTONIC_SCCACHE_PREV_INCREMENTAL='unset'
  fi
  RAWTONIC_SCCACHE_DEFAULT_SIZE=0 RAWTONIC_SCCACHE_DEFAULT_IDLE=0
  [ -n "${SCCACHE_CACHE_SIZE:-}" ] || RAWTONIC_SCCACHE_DEFAULT_SIZE=1
  [ -n "${SCCACHE_IDLE_TIMEOUT:-}" ] || RAWTONIC_SCCACHE_DEFAULT_IDLE=1
  export RAWTONIC_SCCACHE_PREV_INCREMENTAL RAWTONIC_SCCACHE_DEFAULT_SIZE RAWTONIC_SCCACHE_DEFAULT_IDLE
  export RAWTONIC_SCCACHE_ACTIVE=1
  # The client env starts the server again after it idled out mid-build.
  export RUSTC_WRAPPER=sccache CARGO_INCREMENTAL=0 SCCACHE_BASEDIRS="$rs_dirs"
  export SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-15G}" SCCACHE_IDLE_TIMEOUT="${SCCACHE_IDLE_TIMEOUT:-120}"
}
rawtonic_sccache_setup
unset rs_version rs_root rs_dirs rs_stats
