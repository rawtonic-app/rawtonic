#!/usr/bin/env bash
# Real-photo window gate (PGATE1): renders the frozen photo set with this checkout's release CLI and
# compares every window of every photo x edit with frozen Camera Raw references and the blessed baseline.
# Needs the reference folder (RAWTONIC_PHOTO_GATE_REFS, never in git) and a GPU; without the references it
# prints SKIP, which is not a pass. Exit 0 = PASS, 1 = FAIL, 2 = SKIP or a partial run. docs/DEVELOPMENT.md
# "Photo gate".
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
refs="${RAWTONIC_PHOTO_GATE_REFS:-}"
for arg in "$@"; do
  case "$arg" in
    --refs=*) refs="${arg#--refs=}" ;;
  esac
done
if [[ " $* " == *" --check-set "* ]]; then
  exec python3 "$here/photo-gate/gate.py" "$@"
fi
if [[ -z "$refs" || ( ! -d "$refs/refs" && ! -d "$refs/fresh/refs" && " $* " != *" --series "* && " $* " != *" --detail "* ) ]]; then
  echo "photo-gate: SKIP: no references (set RAWTONIC_PHOTO_GATE_REFS to the reference folder, docs/DEVELOPMENT.md \"Photo gate\"). This is not a pass."
  exit 2
fi
export RAWTONIC_PHOTO_GATE_REFS="$refs"
if [[ " $* " == *" --prune-dry-run "* ]]; then   # standard library only: lists, sets up nothing
  exec python3 -B "$here/photo-gate/gate.py" "$@"
fi
venv="${RAWTONIC_PHOTO_GATE_VENV:-$refs/.venv}"
if [[ ! -x "$venv/bin/python" ]]; then
  py=""
  for cand in python3.12 python3.13 python3.11; do
    if command -v "$cand" >/dev/null 2>&1; then py="$cand"; break; fi
  done
  if [[ -z "$py" ]]; then
    echo "photo-gate: FAIL: needs Python 3.11–3.13 for numpy/OpenCV wheels (or set RAWTONIC_PHOTO_GATE_VENV)"
    exit 1
  fi
  echo "photo-gate: creating $venv ($py, numpy, OpenCV, FLIP)"
  "$py" -m venv "$venv"
fi
# a venv made from an older requirements.txt gets the new pins once (MESSBAU1 added FLIP)
if ! cmp -s "$here/photo-gate/requirements.txt" "$venv/.requirements.txt"; then
  if "$venv/bin/python" -m pip install --quiet -r "$here/photo-gate/requirements.txt"; then
    cp "$here/photo-gate/requirements.txt" "$venv/.requirements.txt"
  else
    echo "photo-gate: warning: pip could not install requirements.txt (no network?); without FLIP its column stays empty"
  fi
fi
exec "$venv/bin/python" "$here/photo-gate/gate.py" "$@"
