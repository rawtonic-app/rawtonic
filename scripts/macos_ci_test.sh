#!/bin/bash
# Tests scripts/macos_ci.sh against a throwaway repository with stubbed tools
# (on Linux too: uname is a stub). Nothing is built, nothing reaches GitHub.
# Run by scripts/check.sh; usage: bash scripts/macos_ci_test.sh
# shellcheck disable=SC2016  # the stubs expand their own variables
set -eu
HERE=$(cd "$(dirname "$0")" && pwd -P)
T=$(mktemp -d "${TMPDIR:-/tmp}/rawtonic-macos-ci-test.XXXXXX")
T=$(cd "$T" && pwd -P)
trap 'rm -rf "$T"' EXIT
# Isolated from the user's git configuration and from a real run's settings.
export GIT_CONFIG_GLOBAL="$T/gitconfig" GIT_CONFIG_NOSYSTEM=1 TMPDIR="$T/tmp" RAWTONIC_MACOS_CI_FREE_GB=0
export RAWTONIC_MACOS_CI_RETRY_SECONDS=0
unset RAWTONIC_MACOS_CI_DIR RAWTONIC_BUILD_LOCK RAWTONIC_MACOS_CI_GUARD RAWTONIC_MACOS_CI_LOCKED RAWTONIC_REPO RUST_TEST_THREADS
mkdir "$T/bin" "$T/tmp"
git config --global user.name Test
git config --global user.email test@example.org
git config --global init.defaultBranch main

# The stubs find their state beside themselves: the script clears the
# environment. A file $T/fail-WORD makes the step WORD fail.
stub() { { printf '#!/bin/bash\nT=%q\n' "$T"; cat; } >"$T/bin/$1"; chmod +x "$T/bin/$1"; }
stub uname <<<'case $1 in -s) echo Darwin ;; -m) echo arm64 ;; esac'
stub rustc <<<'echo "rustc ${RUSTUP_TOOLCHAIN:-none} (stub)"'
stub node <<<'echo 24'
for tool in nasm cmake cc cargo-nextest; do stub "$tool" <<<'exit 0'; done
stub npm <<'STUB'
echo "npm $* secret=${SECRET_TOKEN:-none} wrapper=${RUSTC_WRAPPER-unset}" >>"$T/steps"
echo "in $PWD target $CARGO_TARGET_DIR tmp $TMPDIR" >>"$T/steps"
git log -1 --format='head %H' >>"$T/steps"
[ ! -e "$T/fail-$1" ]
STUB
stub cargo <<'STUB'
echo "cargo $*" >>"$T/steps"
[ "$1" != nextest ] || {
  [ ! -e "$T/during" ] || bash "$T/during"
  if [ -e "$T/fail-nextest" ]; then echo '     Summary [   1.2s] 5 tests run: 4 passed, 1 failed, 2 skipped'; exit 100; fi
  echo '     Summary [   1.2s] 5 tests run: 5 passed, 2 skipped'
}
STUB
stub gh <<'STUB'
case "$1 $2" in
  "auth status") exit 0 ;;
  "api -X") [ ! -e "$T/fail-post" ] || exit 1; printf '%s\n' "$*" >>"$T/posted" ;;
  "api graphql")
    [ ! -e "$T/fail-ask" ] || exit 1
    printf '{"data": {"repository": {"object": {"history": {"pageInfo": {"hasNextPage": false}, "nodes": [{"oid": "%s", "status": {"context": {"state": "SUCCESS", "createdAt": "%s", "creator": {"login": "nielsfranke"}}}}]}}}}}\n' \
      "$(cat "$T/green")" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" ;;
  *) echo "gh stub: unexpected: $*" >&2; exit 1 ;;
esac
STUB
REALPATH=$PATH
export PATH="$T/bin:$PATH" SECRET_TOKEN=hush

ORIGIN=$T/rawtonic-app/rawtonic.git
git init -q --bare "$ORIGIN"
git clone -q "$ORIGIN" "$T/repo" 2>/dev/null
cd "$T/repo"
mkdir scripts
cp "$HERE/macos_ci.sh" "$HERE/main_ci.py" scripts/
{
  printf '#!/bin/bash\nT=%q\n' "$T"
  cat <<'STUB'
echo "metal $RAWTONIC_GPU_TEST_THREADS $#" >>"$T/steps"
[ ! -e "$T/fail-metal" ] || exit 100
n=$#
[ ! -e "$T/missing-metal" ] || n=$((n-1))
echo "     Summary [   1.2s] $n tests run: $n passed, 2 skipped"
STUB
} >scripts/gpu_tests.sh
chmod +x scripts/gpu_tests.sh
printf '[toolchain]\nchannel = "1.98.1"\n' >rust-toolchain.toml
git add .
git commit -q -m one
git commit -q --allow-empty -m two
git push -q origin main
OLD=$(git rev-parse HEAD~1) NEW=$(git rev-parse HEAD)
git commit -q --allow-empty -m "not on main"
LOCAL=$(git rev-parse HEAD)
echo none >"$T/green"

FAILS=0
fail() { echo "FAIL: $*"; sed 's/^/    /' "$T/out"; FAILS=$((FAILS + 1)); }
# expect NAME EXIT POSTED ARGS...: POSTED is a pattern of the one status posted,
# or `nothing`. The temporary folder must be empty afterwards.
expect() {
  local name=$1 want=$2 posted=$3 rc=0; shift 3
  rm -f "$T/posted" "$T/steps"
  scripts/macos_ci.sh "$@" >"$T/out" 2>&1 || rc=$?
  [ "$rc" = "$want" ] || fail "$name: exit $rc, wanted $want"
  if [ "$posted" = nothing ]; then
    [ ! -e "$T/posted" ] || fail "$name: posted $(cat "$T/posted")"
  else
    # shellcheck disable=SC2053  # a pattern on purpose
    [[ $(cat "$T/posted" 2>/dev/null) == $posted ]] || fail "$name: posted '$(cat "$T/posted" 2>/dev/null)'"
  fi
  [ -z "$(ls "$T/tmp")" ] || { fail "$name: left files behind"; rm -rf "$T/tmp"; mkdir "$T/tmp"; }
}

ok="*repos/rawtonic-app/rawtonic/statuses/$NEW -f state=success -f context=rawtonic/macos-ci -f description=Workspace and 10 Metal tests passed in * min --silent"
expect "newest commit" 0 "$ok"
grep -qx "metal 1 10" "$T/steps" || fail "missing serial Metal tests"
touch "$T/fail-metal"
expect "failed Metal test" 1 "*state=failure*description=Metal regression tests failed --silent"
mv "$T/fail-metal" "$T/missing-metal"
expect "missing Metal test" 1 "*state=failure*description=Incomplete Metal regression tests --silent"
rm "$T/missing-metal"
grep -q "secret=none wrapper=\$" "$T/steps" || fail "the steps see the caller's environment"
grep -qx "head $NEW" "$T/steps" || fail "not checked out at the commit"
! grep -qE "$T|$(id -un)|$(hostname)" "$T/posted" || fail "the public text names this machine"
expect "older commit" 0 "*statuses/$OLD *state=success*" "$OLD"
expect "dry run" 0 nothing --dry-run
expect "commit outside main" 2 nothing "$LOCAL"
[ ! -e "$T/steps" ] || fail "commit outside main: built"

# A hotfix release: the tip of release-check/VERSION and nothing else.
git push -q origin "$LOCAL:refs/heads/release-check/1.2.3"
expect "release check" 0 "*statuses/$LOCAL *state=success*context=rawtonic/macos-ci *" --release-check 1.2.3
grep -qx "head $LOCAL" "$T/steps" || fail "release check: not checked out at the tip"
expect "release check, tip named" 0 "*statuses/$LOCAL *" --release-check 1.2.3 "$LOCAL"
for args in "1.2.3 $NEW" "1.2.3 $OLD" 1.2.4 "../main" "1.2.3;x" ""; do
  # shellcheck disable=SC2086  # version and commit
  expect "release check of '$args'" 2 nothing --release-check $args
  [ ! -e "$T/steps" ] || fail "release check of '$args': built"
done
RAWTONIC_REPO=someone/fork expect "origin is another repository" 2 nothing

RUST_TEST_THREADS=3 expect "test threads" 0 "$ok"
grep -q -- '--no-fail-fast --test-threads 3$' "$T/steps" || fail "RUST_TEST_THREADS is not passed on"

# The build on another disk, with a space in its name; the tests keep TMPDIR.
mkdir "$T/other disk"
RAWTONIC_MACOS_CI_DIR="$T/other disk" expect "build folder elsewhere" 0 "$ok"
grep -q "^in $T/other disk/rawtonic-macos-ci\.[^/]*/src target $T/other disk/rawtonic-macos-ci\.[^/]*/target tmp $T/tmp\$" "$T/steps" ||
  fail "build folder elsewhere: $(grep '^in ' "$T/steps")"
[ -z "$(ls "$T/other disk")" ] || fail "build folder elsewhere: left files behind"
RAWTONIC_MACOS_CI_DIR="$T/gone" expect "build folder missing" 2 nothing
RAWTONIC_MACOS_CI_FREE_GB=99999999 expect "disk full" 2 nothing
[ ! -e "$T/steps" ] || fail "disk full: built"

touch "$T/fail-nextest"
expect "failed test" 1 "*state=failure*description=5 tests run: 4 passed, 1 failed, 2 skipped --silent"
mv "$T/fail-nextest" "$T/fail-run"
expect "failed frontend build" 1 "*state=failure*npm run build failed*"
! grep -q nextest "$T/steps" || fail "tests ran after the failed build"
mv "$T/fail-run" "$T/fail-ci"
expect "failed setup" 2 nothing
mv "$T/fail-ci" "$T/fail-post"
expect "status refused" 2 nothing
rm "$T/fail-post"

mv "$T/bin/nasm" "$T/nasm"
# The host may have its own nasm: look only where it is not.
CLEANPATH=$T/bin
for tool in bash git python3 sed awk df mktemp dirname basename rm env tee tr cut tail seq sleep date id cat ls; do
  ln -s "$(PATH=$REALPATH command -v "$tool")" "$T/bin/$tool" 2>/dev/null || true
done
PATH=$CLEANPATH expect "missing tool" 2 nothing
grep -q "nasm not found" "$T/out" || fail "missing tool: not named"
mv "$T/nasm" "$T/bin/nasm"

RAWTONIC_MACOS_CI_GUARD='exit 1' expect "busy" 2 nothing
[ ! -e "$T/steps" ] || fail "busy: built"
stub lock <<<'touch "$T/locked"; "$@"'
RAWTONIC_BUILD_LOCK="$T/bin/lock" RAWTONIC_MACOS_CI_GUARD="[ -e '$T/locked' ]" expect "guard asked under the lock" 0 "$ok"

echo "$NEW" >"$T/green"
expect "already green" 0 nothing --if-needed
[ ! -e "$T/steps" ] || fail "already green: built"
expect "another commit is green" 0 "*statuses/$OLD *" --if-needed "$OLD"
touch "$T/fail-ask"
expect "GitHub gone" 2 nothing --if-needed
rm "$T/fail-ask"

# Main moves while the tests run: the result belongs to the commit tested.
echo "git -C '$T/repo' push -q origin '$LOCAL:main'; git -C '$T/repo' fetch -q" >"$T/during"
expect "main moves" 0 "$ok"
[ "$(git -C "$ORIGIN" rev-parse main)" = "$LOCAL" ] || fail "main did not move"

# Interrupted: ends the step, posts nothing.
printf 'touch %q\nexec sleep 60\n' "$T/running" >"$T/during"
rm -f "$T/posted"
scripts/macos_ci.sh >"$T/out" 2>&1 & pid=$!
for _ in $(seq 200); do [ ! -e "$T/running" ] || break; sleep 0.1; done
kill -TERM "$pid"
rc=0; wait "$pid" || rc=$?
[ "$rc" = 2 ] || fail "interrupted: exit $rc"
[ ! -e "$T/posted" ] || fail "interrupted: posted"
[ -z "$(ls "$T/tmp")" ] || fail "interrupted: left files behind"

[ "$FAILS" = 0 ] || { echo "macos_ci_test: $FAILS failed"; exit 1; }
echo "macos_ci_test: OK"
