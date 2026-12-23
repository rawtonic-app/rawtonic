#!/bin/sh
# The speed gate: slider drags, releases, the next slider and photo switches of the real app, this commit against
# v0.1.0-beta.4, measured in turns. Options, limits and exit codes: scripts/speed-gate/gate.py.
exec python3 "$(cd "$(dirname "$0")" && pwd)/speed-gate/gate.py" "$@"
