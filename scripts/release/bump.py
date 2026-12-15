#!/usr/bin/env python3
"""The version bump of a release (run by scripts/release.sh in the bump worktree).

    scripts/release/bump.py VERSION DATE [--root DIR] [--intro FILE] [--verify]

Sets VERSION in package.json, the two top entries of package-lock.json,
src-tauri/Cargo.toml, src-tauri/tauri.conf.json and the `rawtonic-app` rows of
both THIRD_PARTY_NOTICES.md copies, and turns the CHANGELOG's `## Unreleased`
text and ticket fragments into `## VERSION — DATE` under a new, empty `## Unreleased`. Workspace
crates stay 0.1.0. Cargo.lock is left to `cargo update -p rawtonic-app --offline`.
Fails without changing anything when a spot is not found or Unreleased is empty.
"""
import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

from changelog_fragments import FRAGMENT_LOCATION, assemble, collect


def bump(root: Path, version: str, date: str, intro="") -> dict:
    old = json.loads((root / "package.json").read_text())["version"]
    if old == version:
        raise ValueError(f"the version is {version} already")
    edits = {}

    def sub(rel, pattern, repl, count):
        text = edits.get(rel, (root / rel).read_text())
        new, n = re.subn(pattern, repl, text, count=count)
        if n != count:
            raise ValueError(f"{rel}: expected {count} match(es) of {pattern!r}, found {n}")
        edits[rel] = new

    q = re.escape(old)
    sub("package.json", rf'("version": )"{q}"', rf'\g<1>"{version}"', 1)
    sub("package-lock.json", rf'("version": )"{q}"', rf'\g<1>"{version}"', 2)
    sub("src-tauri/tauri.conf.json", rf'("version": )"{q}"', rf'\g<1>"{version}"', 1)
    sub("src-tauri/Cargo.toml", rf'(\[package\][^\[]*?\nversion = )"{q}"', rf'\g<1>"{version}"', 1)
    for rel in ("THIRD_PARTY_NOTICES.md", "src-tauri/resources/licenses/THIRD_PARTY_NOTICES.md"):
        sub(rel, rf"(\| rawtonic-app \| ){q}( \|)", rf"\g<1>{version}\g<2>", 1)

    changelog = (root / "CHANGELOG.md").read_text()
    edits["CHANGELOG.md"], fragments = release_text(changelog, version, date, intro,
                                                     lambda text: collect(root, text))
    return {"old": old, "edits": edits, "fragments": fragments}


def release_text(changelog, version, date, intro, gather):
    m = re.search(r"^## Unreleased\n(.*?)(?=^## )", changelog, re.S | re.M)
    if not m:
        raise ValueError("CHANGELOG.md has no '## Unreleased' section followed by a release")
    if re.search(r"^\s*#", intro, re.M):
        raise ValueError("intro must be prose without Markdown headings")
    text, fragments = gather(intro.strip() + "\n\n" + m.group(1).strip())
    if not text:
        raise ValueError("CHANGELOG.md: '## Unreleased' is empty and no fragments were found")
    if re.search(rf"^## {re.escape(version)} ", changelog, re.M):
        raise ValueError(f"CHANGELOG.md has a {version} section already")
    return (
        changelog[: m.start()] + f"## Unreleased\n\n## {version} — {date}\n\n{text}\n\n" + changelog[m.end():]
    ), fragments


def verify(root, version, date, intro):
    """Only allow deletions explained by replaying the bump from the branch base."""
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root).decode("utf-8")

    base = git("merge-base", "origin/main", "HEAD").strip()
    paths = git("ls-tree", "-rz", "--name-only", base, "--", "changelog.d").split("\0")
    entries = ((p, git("show", f"{base}:{p}")) for p in sorted(paths) if FRAGMENT_LOCATION.fullmatch(p))
    expected, consumed = release_text(git("show", f"{base}:CHANGELOG.md"), version, date, intro,
                                      lambda text: assemble(text, entries))
    if git("show", "HEAD:CHANGELOG.md") != expected:
        raise ValueError("committed CHANGELOG does not match the intro and collected fragments")
    deleted = set(git("diff", "--no-renames", "--name-only", "--diff-filter=D", "-z",
                      base, "HEAD").split("\0")) - {""}
    if deleted != set(consumed):
        raise ValueError(f"unexpected or missing deletions: {sorted(deleted ^ set(consumed))}")
    return consumed


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("version")
    parser.add_argument("date")
    parser.add_argument("--root", type=Path, default=Path.cwd())
    parser.add_argument("--intro", type=Path, help="prepared release introduction outside the worktree")
    parser.add_argument("--verify", action="store_true", help="print verified fragment deletions from HEAD")
    args = parser.parse_args()
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", args.date):
        sys.exit("bump: DATE must be YYYY-MM-DD")
    try:
        intro = args.intro.read_text(encoding="utf-8").strip() if args.intro else ""
        if args.intro and not intro:
            raise ValueError("empty intro")
        if args.verify:
            for path in verify(args.root, args.version, args.date, intro):
                print(path)
            return
        result = bump(args.root, args.version, args.date, intro)
    except (ValueError, OSError, KeyError) as error:
        sys.exit(f"bump: {error}")
    for rel, text in result["edits"].items():
        (args.root / rel).write_text(text)
    for rel in result["fragments"]:
        (args.root / rel).unlink()
    print(f"bump: {result['old']} -> {args.version} in {', '.join(sorted(result['edits']))}")


if __name__ == "__main__":
    main()
