#!/usr/bin/env python3
"""A change to user-facing code needs a changelog fragment (gate of scripts/check.sh).

Compares $(git merge-base $CHECK_BASE HEAD)..HEAD (default $CHECK_BASE:
origin/main) and fails when that diff changes user-facing code without
adding or updating a valid changelog.d/<ticket>.md fragment. User-facing is decided by path only:

  src/**            except *.test.ts(x) and src/test/
  src-tauri/src/**
  crates/*/src/**
  src-tauri/resources/**   except the licence copies
  src-tauri/tauri.conf.json

Docs, tests, CI files, scripts, vendor/ and third_party/ are not user-facing.

Opt-out: when any commit message on the branch has a line `Changelog: none`
(a refactor with no user-visible effect), the gate passes. On main itself
the diff is empty, so the gate (and CI after the merge) passes.

Exit 0 = pass, 1 = fail, 2 = git could not answer.
"""
import os
import subprocess
import sys
from pathlib import Path

from release.changelog_fragments import FRAGMENT, FRAGMENT_LOCATION, parse

ROOT = Path(__file__).resolve().parent.parent

USER_FACING_FILES = {"src-tauri/tauri.conf.json"}
TEST_DIRS = ("src/test/",)
LICENCE_PREFIX = "src-tauri/resources/licenses/"
OPT_OUT = "changelog: none"

MESSAGE = (
    "The branch changes user-facing code without a changelog fragment: "
    "add changelog.d/<ticket>.md (or put a line 'Changelog: none' in "
    "a commit message when the change has no user-visible effect)."
)


class GitError(Exception):
    pass


def git(*args):
    try:
        return subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True,
                              text=True).stdout
    except (OSError, subprocess.CalledProcessError) as exc:
        detail = getattr(exc, "stderr", "") or exc
        raise GitError(f"could not run git {' '.join(args)}: {str(detail).strip()}") from exc


def is_user_facing(path):
    if path in USER_FACING_FILES:
        return True
    if path.startswith(LICENCE_PREFIX) or path.startswith(TEST_DIRS):
        return False
    if path.startswith("src/"):
        return not path.endswith((".test.ts", ".test.tsx"))
    if path.startswith(("src-tauri/src/", "src-tauri/resources/")):
        return True
    # A crate's sources, not its tests/ and benches/ directories.
    parts = path.split("/")
    return len(parts) >= 4 and parts[0] == "crates" and parts[2] == "src"


def report():
    """(user-facing files changed, entry changed, opt-out) of $CHECK_BASE..HEAD."""
    base = git("merge-base", os.environ.get("CHECK_BASE", "origin/main"), "HEAD").strip()
    files = git("diff", "--no-renames", "--name-only", "-z", f"{base}..HEAD").split("\0")
    user_facing = sorted(f for f in files if f and is_user_facing(f))
    fragments = git("diff", "--no-renames", "--diff-filter=AMT", "--name-only",
                    "-z", f"{base}..HEAD", "--", "changelog.d/").split("\0")
    logged = False
    for path in fragments:
        if not FRAGMENT_LOCATION.fullmatch(path):
            continue
        if not FRAGMENT.fullmatch(path):
            raise ValueError(f"{path}: expected changelog.d/<ticket>.md")
        try:
            parse(git("show", f"HEAD:{path}"))
        except ValueError as exc:
            raise ValueError(f"{path}: {exc}") from exc
        logged = True
    messages = git("log", "--format=%B", f"{base}..HEAD")
    opt_out = any(line.strip().lower() == OPT_OUT for line in messages.splitlines())
    return user_facing, logged, opt_out


def main():
    try:
        user_facing, logged, opt_out = report()
    except GitError as exc:
        print(f"changelog gate: {exc}", file=sys.stderr)
        return 2
    except ValueError as exc:
        print(f"changelog gate: {exc}", file=sys.stderr)
        return 1
    if not user_facing or logged or opt_out:
        return 0
    print(MESSAGE, file=sys.stderr)
    for path in user_facing[:20]:
        print(f"  user-facing: {path}", file=sys.stderr)
    if len(user_facing) > 20:
        print(f"  … and {len(user_facing) - 20} more", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
