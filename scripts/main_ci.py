#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Is main's CI green? Read by scripts/ship.sh, scripts/release.sh and ci.yml.

Two workflows judge main. A push to main runs what the merge touches
(ci.yml), and every night, or when started by hand, everything runs
(nightly.yml). Main is green when the newest finished run of each is: the
conclusion `success` only, since a cancelled run or one whose runner died
proves nothing about the commit. ci.yml runs started by hand do not count,
they can cover a part of the jobs only. A red night stays red until a later
complete run passes: `gh workflow run nightly.yml --ref main` after the repair,
or a rerun of its failed jobs.

  main_ci.py                 one line. Exit 0: green, 1: not green,
                             3: GitHub could not be asked
  main_ci.py --last-green    the newest commit of main with a green run, for
                             the next push run to compare with; else `full`
  main_ci.py --complete SHA  is there a green complete run of exactly this
                             commit? Exit 0: yes, 1: no, 2: still running,
                             3: GitHub could not be asked
"""
import datetime
import json
import os
import subprocess
import sys

REPO = os.environ.get("RAWTONIC_REPO", "rawtonic-app/rawtonic")
PUSH = "ci.yml", "branch=main&event=push"
NIGHT = "nightly.yml", "branch=main"
# The night runs once a day: an older one means the schedule has stopped.
NIGHT_MAX_AGE = datetime.timedelta(days=3)


class Unreachable(Exception):
    pass


def fetch(workflow, query):
    """The workflow's runs, or None when main has no such workflow yet."""
    path = f"repos/{REPO}/actions/workflows/{workflow}/runs?{query}&per_page=30"
    try:
        out = subprocess.run(["gh", "api", path], capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise Unreachable(str(error)) from error
    if out.returncode != 0:
        if "HTTP 404" in out.stderr and workflow == NIGHT[0]:
            return None
        raise Unreachable((out.stderr or out.stdout).strip() or f"gh exited {out.returncode}")
    try:
        return json.loads(out.stdout)["workflow_runs"]
    except (ValueError, KeyError, TypeError) as error:
        raise Unreachable(f"unexpected answer from GitHub ({error!r})") from error


def newest_finished(runs):
    return max((r for r in runs if r["status"] == "completed"), key=lambda r: r["run_number"], default=None)


def verdict(runs, workflow="ci.yml"):
    """(green, sentence) for the newest finished run in `runs`."""
    run = newest_finished(runs)
    if run is None:
        return False, f"no finished {workflow} run on main found"
    text = f"{workflow} on main {run['head_sha'][:9]}: {run['conclusion']} ({run['html_url']})"
    newer = [r for r in runs if r["status"] != "completed" and r["run_number"] > run["run_number"]]
    if newer:
        text += f"; a newer run is {newer[0]['status']} ({newer[0]['html_url']})"
    return run["conclusion"] == "success", text


def night_verdict(runs, now):
    if runs is None:
        return True, "main has no nightly.yml yet"
    green, text = verdict(runs, "nightly.yml")
    run = newest_finished(runs)
    if green and now - datetime.datetime.fromisoformat(run["created_at"]) > NIGHT_MAX_AGE:
        return False, text + f", but it is older than {NIGHT_MAX_AGE.days} days"
    return green, text


def last_green(*lists):
    """The commit of the newest green run (GitHub's run ids grow with time)."""
    green = [r for runs in lists for r in runs or () if r["status"] == "completed" and r["conclusion"] == "success"]
    return max(green, key=lambda r: r["id"])["head_sha"] if green else "full"


def complete(runs, sha):
    """(exit code, sentence) for a complete run of exactly `sha`."""
    runs = [r for r in runs or () if r["head_sha"] == sha]
    if any(r["status"] != "completed" for r in runs):
        return 2, f"the complete run of {sha[:9]} is not finished"
    run = newest_finished(runs)
    if run is None:
        return 1, f"no complete run (nightly.yml) of {sha[:9]}"
    return int(run["conclusion"] != "success"), f"complete run of {sha[:9]}: {run['conclusion']} ({run['html_url']})"


def main(args):
    try:
        if args[:1] == ["--complete"] and len(args) == 2:
            code, text = complete(fetch(NIGHT[0], f"head_sha={args[1]}"), args[1])
        elif args == ["--last-green"]:
            code, text = 0, last_green(fetch(*PUSH), fetch(*NIGHT))
        elif not args:
            push, night = verdict(fetch(*PUSH)), night_verdict(
                fetch(*NIGHT), datetime.datetime.now(datetime.timezone.utc))
            code = 0 if push[0] and night[0] else 1
            text = "; ".join(t for ok, t in (push, night) if code == 0 or not ok)
        else:
            sys.exit(f"main_ci.py: unknown arguments {args}")
    except Unreachable as error:
        code, text = 3, f"could not ask GitHub for main's CI result: {error}"
    print(text)
    return code


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
