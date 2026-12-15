#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Read-only release preview for the GitHub job summary and local use."""
import argparse
import json
from pathlib import Path
import re

from changelog_fragments import FRAGMENT_LOCATION, assemble
import docs_check as docs


def preview(app, head, tag, site):
    head = docs.git(app, "rev-parse", "--verify", f"{head}^{{commit}}").strip()
    prev = tag.removeprefix("v")
    log = docs.git(app, "show", f"{head}:CHANGELOG.md")
    published = re.search(rf"^## {re.escape(prev)} — ", log, re.M)
    if not published:
        raise ValueError(f"missing CHANGELOG section for {tag}")
    # The bump consumes fragments before publication. Keep that section in
    # scope until its tag becomes the comparison base.
    pending = re.search(r"^## Unreleased\n(.*?)(?=^## |\Z)", log[:published.start()], re.S | re.M)
    if not pending:
        raise ValueError("missing Unreleased section before the previous release")
    paths = docs.git(app, "ls-tree", "-rz", "--name-only", head, "--", "changelog.d").split("\0")
    text, fragments = assemble(pending.group(1), (
        (p, docs.git(app, "show", f"{head}:{p}")) for p in sorted(paths) if FRAGMENT_LOCATION.fullmatch(p)
    ))
    section = "\n\n".join(filter(None, (text, log[pending.end():published.start()].strip())))
    tools = json.loads(Path(__file__).with_name("docs_map.json").read_text())["tools"]
    changed = docs.changed_tools(app, tag, head, tools, section)
    base = docs.site_base(site, prev)
    branches = docs.docs_branches(site, [])
    main = docs.git(site, "rev-parse", "origin/main").strip()
    refs = [commit for _, commit in branches] + [main]
    rows, stale = docs.check(changed, docs.doc_pages(site, refs), docs.touched_pages(site, base, refs))

    # Indent all repository text as literal Markdown, including branch names.
    def literal(value):
        for line in value.splitlines():
            print("    " + line)

    print(f"## Release preview at `{head[:12]}`\n")
    print(f"### Documentation review ({len(stale)} pending)\n")
    print("Advisory only. Check both languages before release.\n")
    literal(f"App since {tag}, website since {base[:12]} through origin/main {main[:12]}")
    for branch, commit in branches:
        literal(f"Included {branch} {commit[:12]}")
    for tool, why, state in rows:
        literal(state if state.startswith(tool + ":") else f"{tool}: {state}")
        for reason in why:
            literal("  " + reason)
    if not rows:
        literal("No tool changes found.")
    print(f"\n### Pending changelog ({len(fragments)} fragments)\n")
    for path in fragments:
        literal(path)
    print()
    literal(section or "No pending entries.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", default=".")
    parser.add_argument("--head", default="HEAD")
    parser.add_argument("--prev-tag", required=True)
    parser.add_argument("--website", required=True)
    args = parser.parse_args()
    preview(args.app, args.head, args.prev_tag, args.website)
