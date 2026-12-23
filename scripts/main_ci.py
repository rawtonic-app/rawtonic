#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Is main's CI green? Read by scripts/ship.sh and scripts/release.sh.

Looks at the newest finished run of .github/workflows/ci.yml that a push to
main started. Only the conclusion `success` is green: a cancelled run or one
whose runner died proves nothing about the commit. Runs started by hand do not
count, since they can cover a part of the jobs only.

Prints one line. Exit 0: green, 1: not green, 3: GitHub could not be asked.
"""
import json
import subprocess
import sys

REPO = "rawtonic-app/rawtonic"
PATH = f"repos/{REPO}/actions/workflows/ci.yml/runs?branch=main&event=push&per_page=30"


class Unreachable(Exception):
    pass


def fetch(path):
    try:
        out = subprocess.run(["gh", "api", path], capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise Unreachable(str(error)) from error
    if out.returncode != 0:
        raise Unreachable((out.stderr or out.stdout).strip() or f"gh exited {out.returncode}")
    try:
        return json.loads(out.stdout)["workflow_runs"]
    except (ValueError, KeyError, TypeError) as error:
        raise Unreachable(f"unexpected answer from GitHub ({error!r})") from error


def verdict(runs):
    """(green, sentence) for the newest finished run in `runs`."""
    done = [r for r in runs if r["status"] == "completed"]
    if not done:
        return False, "no finished ci.yml run on main found"
    run = max(done, key=lambda r: r["run_number"])
    text = f"ci.yml on main {run['head_sha'][:9]}: {run['conclusion']} ({run['html_url']})"
    newer = [r for r in runs if r["status"] != "completed" and r["run_number"] > run["run_number"]]
    if newer:
        text += f"; a newer run is {newer[0]['status']} ({newer[0]['html_url']})"
    return run["conclusion"] == "success", text


def main():
    try:
        green, text = verdict(fetch(PATH))
    except Unreachable as error:
        print(f"could not ask GitHub for main's CI result: {error}")
        return 3
    print(text)
    return 0 if green else 1


if __name__ == "__main__":
    sys.exit(main())
