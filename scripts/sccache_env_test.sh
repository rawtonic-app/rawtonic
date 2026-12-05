#!/bin/sh
# Tests scripts/sccache_env.sh against a stub sccache, so it runs on hosts and
# CI without sccache. Run from the repository root: sh scripts/sccache_env_test.sh
# shellcheck disable=SC2016  # the check scripts expand $H in the inner shell
set -eu
ROOT=$(git rev-parse --show-toplevel)
HELPER="$ROOT/scripts/sccache_env.sh"
T=$(mktemp -d "${TMPDIR:-/tmp}/sccache-env-test.XXXXXX")
trap 'rm -rf "$T"' EXIT
mkdir "$T/bin" "$T/state"
cat >"$T/bin/sccache" <<'EOF'
#!/bin/sh
# Stub: one server per state dir; --start-server fails while one runs, like sccache.
case "$1" in
  --version) echo "sccache ${STUB_VERSION:-0.20.1}" ;;
  --start-server)
    [ ! -f "$STUB_STATE/running" ] && [ -z "${STUB_FAIL_START:-}" ] || exit 2
    printf '%s\n' "${SCCACHE_BASEDIRS:-}" >"$STUB_STATE/basedirs"
    : >"$STUB_STATE/running" ;;
  --show-stats)
    [ -f "$STUB_STATE/running" ] || exit 2
    printf 'Base directories                %s/\n' "$(sed 's#:#/, #g' "$STUB_STATE/basedirs")" ;;
  *) exit 2 ;;
esac
EOF
chmod +x "$T/bin/sccache"
# The state line a case prints: wrapper|CARGO_INCREMENTAL|cache size|root in basedirs.
cat >"$T/report.sh" <<'EOF'
case ":${SCCACHE_BASEDIRS:-}:" in *":$ROOT:"*) rs_in=root ;; *) rs_in=- ;; esac
printf '%s|%s|%s|%s' "${RUSTC_WRAPPER:-}" "${CARGO_INCREMENTAL-unset}" "${SCCACHE_CACHE_SIZE:-}" "$rs_in"
EOF
export PATH="$T/bin:$PATH" STUB_STATE="$T/state" ROOT
# check.sh itself may have sourced the helper: start from a plain environment.
unset RUSTC_WRAPPER CARGO_INCREMENTAL SCCACHE_BASEDIRS SCCACHE_CACHE_SIZE SCCACHE_IDLE_TIMEOUT \
  RAWTONIC_SCCACHE RAWTONIC_SCCACHE_ACTIVE RAWTONIC_SCCACHE_PREV_INCREMENTAL \
  RAWTONIC_SCCACHE_DEFAULT_SIZE RAWTONIC_SCCACHE_DEFAULT_IDLE RAWTONIC_SCCACHE_VERSION
FAILS=0
# check NAME SCRIPT EXPECTED: SCRIPT runs under `set -eu` in $ROOT and prints a state line.
check() {
  rm -f "$T/state/running"
  got=$(cd "$ROOT" && H="$HELPER" R="$T/report.sh" sh -c "set -eu; $2; . \"\$R\"" 2>"$T/err") ||
    got="aborted rc=$? $(cat "$T/err")"
  if [ "$got" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: got '$got', want '$3'"; FAILS=$((FAILS + 1)); fi
}
check "not opted in: nothing set" \
  'unset RAWTONIC_SCCACHE; . "$H"' '|unset||-'
check "opted in: wrapper, incremental off, this checkout in basedirs" \
  'RAWTONIC_SCCACHE=1; . "$H"' 'sccache|0|15G|root'
check "sourced again while the server runs: a set -e caller goes on" \
  'RAWTONIC_SCCACHE=1; . "$H"; . "$H"' 'sccache|0|15G|root'
check "fallback after an active sourcing undoes it and restores CARGO_INCREMENTAL" \
  'export CARGO_INCREMENTAL=1; RAWTONIC_SCCACHE=1; . "$H"; RAWTONIC_SCCACHE_VERSION=9.9.9; . "$H"' '|1||-'
check "fallback keeps a cache size the host set" \
  'export SCCACHE_CACHE_SIZE=20G; RAWTONIC_SCCACHE=1; . "$H"; RAWTONIC_SCCACHE=0; . "$H"' '|unset|20G|-'
check "another RUSTC_WRAPPER is left alone" \
  'export RUSTC_WRAPPER=/usr/bin/true; RAWTONIC_SCCACHE=1; . "$H"' '/usr/bin/true|unset||-'
check "other sccache version: plain cargo" \
  'RAWTONIC_SCCACHE=1; RAWTONIC_SCCACHE_VERSION=0.1.0; . "$H"' '|unset||-'
check "no reachable server: plain cargo" \
  'export STUB_FAIL_START=1; RAWTONIC_SCCACHE=1; . "$H"' '|unset||-'
# A server started for other checkouts is used as it is, never stopped.
printf '/elsewhere\n' >"$T/state/basedirs"
got=$(cd "$ROOT" && : >"$T/state/running" && RAWTONIC_SCCACHE=1 sh -c 'set -eu; . "$1"; echo "$RUSTC_WRAPPER"' sh "$HELPER" 2>&1)
case "$got" in
  *"predates this checkout"*sccache) echo "ok   older server is used and named" ;;
  *) echo "FAIL older server: got '$got'"; FAILS=$((FAILS + 1)) ;;
esac
# zsh (the macOS login shell) sources it too: on, then off, under `set -e`.
if command -v zsh >/dev/null 2>&1; then
  rm -f "$T/state/running"
  got=$(cd "$ROOT" && H="$HELPER" R="$T/report.sh" zsh -c 'set -eu; RAWTONIC_SCCACHE=1; . "$H"; RAWTONIC_SCCACHE=0; . "$H"; . "$R"' 2>&1) ||
    got="aborted rc=$? $got"
  if [ "$got" = '|unset||-' ]; then echo "ok   zsh: fallback clears the defaults"; else
    echo "FAIL zsh fallback: got '$got'"; FAILS=$((FAILS + 1)); fi
else
  echo "skip zsh: fallback clears the defaults (no zsh)"
fi
[ "$FAILS" = 0 ]
