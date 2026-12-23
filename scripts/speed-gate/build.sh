#!/bin/bash
# build.sh SHA WORK OUT BUNDLE_ID PRODUCT: the speed gate's app and CLI of one commit (called by gate.py).
# A detached worktree in WORK, the probe patched in, release code with the performance log and the QA channel.
set -euo pipefail
sha=$1 work=$2 out=$3 id=$4 product=$5
root=$(git rev-parse --show-toplevel)
probe="$root/scripts/speed-gate/probe.py"
export PATH="$HOME/.cargo/bin:$PATH" CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="$work/target"
export VITE_RAWTONIC_PERF=1 VITE_RAWTONIC_QA=1
unset NODE_ENV
src="$work/src"
if [ -d "$src" ]; then
  git -C "$src" checkout -q -f --detach "$sha"
  git -C "$src" clean -fdq
else
  git -C "$root" worktree add -q --detach "$src" "$sha"
fi
cd "$src"
python3 "$probe" "$src"
npm ci --no-audit --no-fund
# shellcheck source=/dev/null
[ ! -f scripts/sccache_env.sh ] || { set +u; . scripts/sccache_env.sh || true; set -u; }
npx tauri build --features performance-profiling,qa-control --bundles app \
  --config "{\"identifier\":\"$id\",\"productName\":\"$product\"}"
cargo build --release --locked -p rawtonic-cli
app="$CARGO_TARGET_DIR/release/bundle/macos/$product.app"
for text in assets/qaControl '[gpu-span]'; do
  # No pipe: grep ends at the first match, and pipefail would take the writer's SIGPIPE for a missing text.
  LC_ALL=C grep -aqF "$text" "$app/Contents/MacOS/rawtonic-app" || { echo "the build lacks $text"; exit 1; }
done
rm -rf "$out.part"
mkdir -p "$out.part"
ditto "$app" "$out.part/$product.app"
cp "$CARGO_TARGET_DIR/release/rawtonic" "$out.part/"
codesign --force --deep -s "${RAWTONIC_SPEED_SIGN:--}" "$out.part/$product.app"
printf '{"sha": "%s", "built": "%s"}\n' "$sha" "$(date '+%Y-%m-%d %H:%M')" >"$out.part/build.json"
mv "$out.part" "$out"
