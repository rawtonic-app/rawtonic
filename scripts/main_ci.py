#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Is main's CI green? Read by scripts/ship.sh, scripts/release.sh and ci.yml.

Two workflows and one Mac judge main. A push to main runs what the merge
touches (ci.yml), every night, or when started by hand, everything runs
(nightly.yml), and a maintainer's Mac runs the workspace tests on macOS and
posts the result as a commit status (scripts/macos_ci.sh). Main is green when
its macOS check is and the newest finished run of each workflow is: the
conclusion `success` only, since a cancelled run or one whose runner died
proves nothing about the commit. ci.yml runs started by hand do not count,
they can cover a part of the jobs only. A red night stays red until a later
complete run passes: `gh workflow run nightly.yml --ref main` after the repair,
or a rerun of its failed jobs. The macOS check that counts is the newest
finished one of the newest commit of main that has any: a success posted later
on an older commit does not hide the failure of a newer one.

  main_ci.py                 one line. Exit 0: green, 1: not green,
                             3: GitHub could not be asked
  main_ci.py --last-green    the newest commit of main with a green run, for
                             the next push run to compare with; else `full`
  main_ci.py --complete SHA  are the complete run and the macOS check of
                             exactly this commit green? Exit 0: yes, 1: no,
                             2: still running or the macOS check is missing,
                             3: GitHub could not be asked
  main_ci.py --macos SHA     has this commit a macOS success that stays valid
                             until tomorrow's check? Exit 0: yes, 1: no,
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
MACOS_CONTEXT = "rawtonic/macos-ci"
# Whose statuses count. The repository belongs to an organization, which posts
# none itself, so this is the maintainer's login.
MACOS_CREATOR = "nielsfranke"
# --macos: a commit checked longer ago is checked again, so that a daily check
# renews the status of a quiet main before NIGHT_MAX_AGE.
MACOS_RENEW_AGE = datetime.timedelta(days=2)
# How far back on main statuses are looked for (300 commits; main got 224 in the
# week before 2026-12-23).
MACOS_PAGES = 3
# Of these states the check is over; `pending` is no result yet.
MACOS_FINISHED = "success", "failure", "error"
# How many statuses of one commit are searched for the maintainer's (100 each).
STATUS_PAGES = 10
MACOS_QUERY = """
query($owner: String!, $name: String!, $rev: String!, $count: Int!, $context: String!, $after: String) {
  repository(owner: $owner, name: $name) { object(expression: $rev) { ... on Commit {
    history(first: $count, after: $after) {
      pageInfo { hasNextPage endCursor }
      nodes { oid status { context(name: $context) { state createdAt creator { login } } } }
    } } } } }
"""


class Unreachable(Exception):
    pass


def gh_api(*args):
    try:
        return subprocess.run(["gh", "api", *args], capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise Unreachable(str(error)) from error


def fetch(workflow, query):
    """The workflow's runs, or None when main has no such workflow yet."""
    out = gh_api(f"repos/{REPO}/actions/workflows/{workflow}/runs?{query}&per_page=30")
    if out.returncode != 0:
        if "HTTP 404" in out.stderr and workflow == NIGHT[0]:
            return None
        raise Unreachable((out.stderr or out.stdout).strip() or f"gh exited {out.returncode}")
    try:
        return json.loads(out.stdout)["workflow_runs"]
    except (ValueError, KeyError, TypeError) as error:
        raise Unreachable(f"unexpected answer from GitHub ({error!r})") from error


def trusted_status(sha):
    """The maintainer's newest finished status of a commit whose newest is
    someone else's or pending: GraphQL names only the newest per context, so it
    could hide a failure. None when there is none."""
    for number in range(1, STATUS_PAGES + 1):
        out = gh_api(f"repos/{REPO}/commits/{sha}/statuses?per_page=100&page={number}")
        if out.returncode != 0:
            raise Unreachable((out.stderr or out.stdout).strip() or f"gh exited {out.returncode}")
        statuses = json.loads(out.stdout)  # newest first
        for s in statuses:
            if (s["context"] == MACOS_CONTEXT and s["state"] in MACOS_FINISHED
                    and (s["creator"] or {}).get("login") == MACOS_CREATOR):
                return {"state": s["state"], "createdAt": s["created_at"], "creator": s["creator"]}
        if len(statuses) < 100:
            return None
    raise Unreachable(f"{sha[:9]} has more than {STATUS_PAGES * 100} statuses, the macOS check is not among the newest")


def fetch_macos(sha=None):
    """Yields the macOS check of each commit that has one, the newest commit
    first: on main, or on `sha` alone (the first commit of its own history).
    Lazy, so that older commits are not asked about once one has decided."""
    owner, name = REPO.split("/")
    after = None
    for _ in range(1 if sha else MACOS_PAGES):
        out = gh_api("graphql", "-f", f"query={MACOS_QUERY}", "-f", f"owner={owner}", "-f", f"name={name}",
                     "-f", f"rev={sha or 'refs/heads/main'}", "-F", f"count={1 if sha else 100}",
                     "-f", f"context={MACOS_CONTEXT}", *(["-f", f"after={after}"] if after else []))
        if out.returncode != 0:
            raise Unreachable((out.stderr or out.stdout).strip() or f"gh exited {out.returncode}")
        try:
            history = json.loads(out.stdout)["data"]["repository"]["object"]["history"]
            for node in history["nodes"]:
                status = (node["status"] or {}).get("context")
                if status and ((status["creator"] or {}).get("login") != MACOS_CREATOR
                               or status["state"].lower() not in MACOS_FINISHED):
                    status = trusted_status(node["oid"])
                if status:
                    yield {"sha": node["oid"], "state": status["state"].lower(), "created_at": status["createdAt"],
                           "creator": (status["creator"] or {}).get("login")}
            page = history["pageInfo"]
            if not page["hasNextPage"]:
                break
            after = page["endCursor"]
        except (ValueError, KeyError, TypeError, AttributeError) as error:
            raise Unreachable(f"unexpected answer from GitHub ({error!r})") from error


def age(created_at, now):
    # Python before 3.11 does not know the Z, and macOS's own is 3.9.
    return now - datetime.datetime.fromisoformat(created_at.replace("Z", "+00:00"))


def macos_verdict(statuses, now, sha=None, max_age=NIGHT_MAX_AGE):
    """(green, sentence) for the first accepted of `statuses` (newest commit
    first), of `sha` alone if given; green is None when there is none."""
    status = next((s for s in statuses if s["creator"] == MACOS_CREATOR and s["state"] in MACOS_FINISHED
                   and sha in (None, s["sha"])), None)
    if status is None:
        return None, f"no macOS check of {sha[:9] if sha else 'main'} (scripts/macos_ci.sh{' ' + sha if sha else ''})"
    text = f"macOS check of {status['sha'][:9]}: {status['state']}"
    if status["state"] == "success" and max_age and age(status["created_at"], now) > max_age:
        return False, text + f", but it is older than {max_age.days} days (scripts/macos_ci.sh)"
    return status["state"] == "success", text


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
    if green and age(run["created_at"], now) > NIGHT_MAX_AGE:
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
    now = datetime.datetime.now(datetime.timezone.utc)
    try:
        if args[:1] == ["--complete"] and len(args) == 2:
            code, text = complete(fetch(NIGHT[0], f"head_sha={args[1]}"), args[1])
            green, macos = macos_verdict(fetch_macos(args[1]), now, args[1], None)
            text += f"; {macos}"
            if green is False:
                code = 1
            elif green is None and code == 0:
                code = 2  # still to come: release.sh waits and starts no second complete run
        elif args[:1] == ["--macos"] and len(args) == 2:
            green, text = macos_verdict(fetch_macos(args[1]), now, args[1], MACOS_RENEW_AGE)
            code = 0 if green else 1
        elif args == ["--last-green"]:
            code, text = 0, last_green(fetch(*PUSH), fetch(*NIGHT))
        elif not args:
            answers = (verdict(fetch(*PUSH)), night_verdict(fetch(*NIGHT), now), macos_verdict(fetch_macos(), now))
            code = 0 if all(ok for ok, _ in answers) else 1
            text = "; ".join(t for ok, t in answers if code == 0 or not ok)
        else:
            sys.exit(f"main_ci.py: unknown arguments {args}")
    except Unreachable as error:
        code, text = 3, f"could not ask GitHub for main's CI result: {error}"
    print(text)
    return code


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
