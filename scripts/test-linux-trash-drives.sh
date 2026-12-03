#!/usr/bin/env bash
# The Linux system Trash on real second file systems (G40): runs the ignored
# `file_operations::tests::foreign_drive` tests of rawtonic-app.
#
# 1. In a private user and mount namespace (no root needed, unshare from
#    util-linux with --map-auto and a /etc/subuid range): tmpfs mounts for
#    the home Trash, a drive whose top folder the user cannot write (no own
#    Trash, so trash 5.4.0 falls back to the home Trash on another drive) and
#    a drive whose own Trash works. The tests run as an ordinary user there.
#    One test points the home Trash's `files` folder at the item's drive with
#    a symlink (its own XDG_DATA_HOME, restored afterwards).
# 2. With --btrfs DIR (a scratch folder on btrfs): a btrfs subvolume below
#    DIR is a second file system on the home Trash's mount, the case where
#    the Trash renames into the home Trash across devices.
#
# Exit 0 = PASS, 1 = FAIL, 2 = SKIP (no namespaces here). Linux only.
set -euo pipefail

if [[ "${1:-}" == "--inside" ]]; then
  # Root of the private namespace: build the drives, then run as uid 1000.
  bin="$2"
  mount -t tmpfs -o mode=1777 hlt-tmp /tmp
  mkdir /tmp/foreign /tmp/working /tmp/home /tmp/bin
  mount -t tmpfs -o mode=755 hlt-foreign /tmp/foreign
  mount -t tmpfs -o mode=1777 hlt-working /tmp/working
  mount -t tmpfs -o mode=755 hlt-home /tmp/home
  mkdir /tmp/foreign/photos /tmp/working/photos /tmp/home/data
  chown 1000:1000 /tmp/foreign/photos /tmp/working/photos /tmp/home /tmp/home/data
  cp "$bin" /tmp/bin/tests
  chmod 755 /tmp/bin/tests
  exec setpriv --reuid=1000 --regid=1000 --clear-groups \
    env -i PATH="$PATH" HOME=/tmp/home XDG_DATA_HOME=/tmp/home/data \
    RAWTONIC_TEST_FOREIGN_DRIVE=/tmp/foreign/photos RAWTONIC_TEST_TRASH_DIR=/tmp/working/photos \
    /tmp/bin/tests --ignored --test-threads=1 file_operations::tests::foreign_drive
fi

btrfs_dir=""
if [[ "${1:-}" == "--btrfs" ]]; then
  btrfs_dir="${2:?--btrfs needs a scratch folder}"
fi
if [[ "$(uname -s)" != Linux ]]; then
  echo "trash-drives: SKIP: Linux only. This is not a pass."
  exit 2
fi
if ! unshare --user --map-root-user --map-auto --mount --fork true 2>/dev/null; then
  echo "trash-drives: SKIP: no user namespaces with --map-auto (needs util-linux unshare and /etc/subuid). This is not a pass."
  exit 2
fi

self="$(realpath "$0")"
cd "$(dirname "$self")/.."
build_log="$(mktemp)"
cargo test --workspace --lib --locked --no-run 2>"$build_log" || { tail -40 "$build_log"; exit 1; }
bin="$(sed -n 's/.*Executable unittests src\/lib.rs (\(.*rapidraw_lib-[0-9a-f]*\))$/\1/p' "$build_log" | tail -1)"
rm -f "$build_log"
[[ -n "$bin" ]] || { echo "trash-drives: FAIL: test binary not found"; exit 1; }
bin="$(realpath "$bin")"

check() {
  local name="$1" out="$2" want="$3"
  if grep -q "SKIP" "$out" || ! grep -q "test result: ok. $want passed" "$out"; then
    cat "$out"
    echo "trash-drives: FAIL ($name)"
    return 1
  fi
  echo "trash-drives: $name: $want passed"
}

status=0
out="$(mktemp)"
unshare --user --map-root-user --map-auto --mount --fork "$self" --inside "$bin" >"$out" 2>&1 || true
check "tmpfs drives" "$out" 4 || status=1
rm -f "$out"

if [[ -n "$btrfs_dir" ]]; then
  # A fresh folder of this run only; nothing else below DIR is touched.
  run_dir="$(mktemp -d "$btrfs_dir/trash-drives.XXXXXX")"
  sub="$run_dir/subvolume"
  data="$run_dir/data"
  mkdir "$data"
  btrfs subvolume create "$sub" >/dev/null
  out="$(mktemp)"
  XDG_DATA_HOME="$data" RAWTONIC_TEST_FOREIGN_DRIVE="$sub" \
    "$bin" --ignored --test-threads=1 --skip a_refused_name_rolls_the_run_back \
    file_operations::tests::foreign_drive >"$out" 2>&1 || true
  check "btrfs subvolume" "$out" 3 || status=1
  rm -f "$out"
  rm -rf -- "$run_dir"
fi
[[ $status -eq 0 ]] && echo "trash-drives: PASS"
exit $status
