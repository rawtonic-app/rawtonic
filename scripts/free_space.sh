#!/bin/sh
# Stops a script that writes many gigabytes before the disk is full: every PATH's volume needs MIN_GB (GiB) free.
#
#   scripts/free_space.sh MIN_GB PATH... [-- COMMAND...]
#
# A PATH that does not exist yet is judged by its nearest existing parent folder. Exit 0 enough, 3 too little,
# 4 not measurable (which never reads as enough), 2 usage. With COMMAND it runs that if there is enough: put a lock
# before this script, so that it measures when the work starts and not before the wait. Called by speed-gate/gate.py and release.sh.
set -u
[ $# -ge 2 ] || { echo "usage: free_space.sh MIN_GB PATH... [-- COMMAND...]" >&2; exit 2; }
min=$1; shift
case $min in ''|*[!0-9]*|0?*|????????*) echo "free_space.sh: MIN_GB '$min' is not a whole number" >&2; exit 2 ;; esac
while [ $# -gt 0 ] && [ "$1" != -- ]; do
  path=$1; shift
  case $path in /*) ;; *) path=$PWD/$path ;; esac
  while [ ! -e "$path" ]; do path=$(dirname "$path"); done
  free=$(LC_ALL=C df -Pk "$path" 2>/dev/null | awk 'NR == 2 { for (i = 1; i <= NF; i++) if ($i ~ /%$/) { print $(i - 1); exit } }')
  case $free in ''|*[!0-9]*) echo "free space of $path cannot be measured" >&2; exit 4 ;; esac
  if [ "$free" -lt $((min * 1048576)) ]; then
    echo "only $((free / 1048576)) GB free on the disk of $path, $min GB needed: free some space, then run this again" >&2
    exit 3
  fi
done
[ $# -lt 2 ] || { shift; exec "$@"; }
