#!/bin/sh
# Contact sheet for a reviewer: sheet.sh OUT_DIR SHEET.png shot.png ... (2 per row, half-size)
out="$1"; sheet="$2"; shift 2
files=""
for f in "$@"; do files="$files $out/$f"; done
# shellcheck disable=SC2086
montage $files -tile 2x -geometry 760x+4+4 -background '#555' "$sheet"
