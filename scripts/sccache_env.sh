# shellcheck shell=sh
# Opt-in compiler cache for build hosts with many worktrees (SCC1).
# Source it (POSIX sh): `. scripts/sccache_env.sh`. scripts/check.sh does.
#
# Does nothing unless the host sets RAWTONIC_SCCACHE=1 and has sccache
# $RAWTONIC_SCCACHE_VERSION on PATH; otherwise the build stays plain cargo,
# so hosts and CI without sccache are unaffected. When on, it exports
#   RUSTC_WRAPPER=sccache, CARGO_INCREMENTAL=0 (sccache cannot cache
#     incremental crates; also the worker rule for disk use),
#   SCCACHE_BASEDIRS=<this checkout> so workspace crates hit across worktrees
#     (sccache strips it from the cwd, CARGO_* and env! values before hashing),
#   SCCACHE_SERVER_PORT derived from the checkout path: basedirs are fixed when
#     an sccache server starts, so each checkout talks to its own server; all
#     share one local disk cache (SCCACHE_DIR, default
#     ~/Library/Caches/Mozilla.sccache or ~/.cache/sccache),
#   SCCACHE_CACHE_SIZE (default 15G) unless the host set one.
# Switching the wrapper on or off does not invalidate a target dir; switching
# CARGO_INCREMENTAL does (keep it 0 for all builds of a worker checkout).
# Measured numbers and pitfalls: docs/DEVELOPMENT.md "Compiler cache".

RAWTONIC_SCCACHE_VERSION=${RAWTONIC_SCCACHE_VERSION:-0.20.1}

rawtonic_sccache_setup() {
  [ "${RAWTONIC_SCCACHE:-0}" = 1 ] || return 0
  case "${RUSTC_WRAPPER:-}" in
    '' | sccache | */sccache) ;;
    *) echo "sccache: RUSTC_WRAPPER=$RUSTC_WRAPPER already set; not using sccache" >&2; return 0 ;;
  esac
  rs_version=$(sccache --version 2>/dev/null | awk '{print $2}')
  if [ "$rs_version" != "$RAWTONIC_SCCACHE_VERSION" ]; then
    echo "sccache: want $RAWTONIC_SCCACHE_VERSION, found '${rs_version:-none}'; building without the cache" >&2
    return 0
  fi
  rs_root=$(git rev-parse --show-toplevel 2>/dev/null) || return 0
  rs_port=$((4300 + $(printf '%s' "$rs_root" | cksum | awk '{print $1}') % 600))
  # Start (or reach) this checkout's server now, so a failure falls back to a
  # plain build instead of failing every rustc call.
  if ! SCCACHE_BASEDIRS=$rs_root SCCACHE_SERVER_PORT=$rs_port \
    SCCACHE_CACHE_SIZE=${SCCACHE_CACHE_SIZE:-15G} sccache --start-server >/dev/null 2>&1 &&
    ! SCCACHE_SERVER_PORT=$rs_port sccache --show-stats >/dev/null 2>&1; then
    echo "sccache: server on port $rs_port did not start; building without the cache" >&2
    return 0
  fi
  export RUSTC_WRAPPER=sccache CARGO_INCREMENTAL=0
  export SCCACHE_BASEDIRS="$rs_root" SCCACHE_SERVER_PORT="$rs_port"
  export SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-15G}"
}
rawtonic_sccache_setup
unset rs_version rs_root rs_port
