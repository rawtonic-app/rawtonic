#!/usr/bin/env bash
# Run from the checked-out study commit under the host build lock.
set -euo pipefail
scratch=${1:?fresh absolute scratch directory}
[[ $scratch = /* && ! -e "$scratch/rawtonic" ]]
mkdir "$scratch/source"
git archive HEAD | tar -x -C "$scratch/source"
cd "$scratch/source"
python3 scripts/studies/tone1a/probe.py > "$scratch/probe.wgsl"
cp "$scratch/probe.wgsl" crates/gpu/src/shaders/shader.wgsl
cargo build --locked --release -p rawtonic-cli --target-dir "$scratch/target"
cp "$scratch/target/release/rawtonic" "$scratch/rawtonic"
