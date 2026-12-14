#!/usr/bin/env bash
# Build the parameterized TONE1N study CLI in a fresh private build directory (never touches product tree).
set -euo pipefail
scratch=${1:?fresh absolute scratch directory}
[[ $scratch = /* && ! -e "$scratch/rawtonic" ]]
mkdir -p "$scratch"
build_dir=$(mktemp -d "$scratch/build.XXXXXX")
trap 'rm -rf "$build_dir"' EXIT
mkdir -p "$build_dir/source"
git archive HEAD | tar -x -C "$build_dir/source"
python3 scripts/studies/tone1n/probe.py "$build_dir/source"
cd "$build_dir/source"
export CARGO_BUILD_JOBS=4
export CARGO_INCREMENTAL=0
export PATH="$HOME/.cargo/bin:$PATH"
if [[ -z "${SDKROOT:-}" ]] && command -v xcrun >/dev/null 2>&1; then
    SDKROOT=$(xcrun --show-sdk-path)
    export SDKROOT
fi
cargo build --locked --release -p rawtonic-cli --target-dir "$build_dir/target"
cp "$build_dir/target/release/rawtonic" "$build_dir/rawtonic.tmp"
mv -n "$build_dir/rawtonic.tmp" "$scratch/rawtonic"
