# SPDX-License-Identifier: AGPL-3.0-or-later
"""Shared format for the changelog gate and release bump."""

import re
from pathlib import Path

SECTIONS = ("Highlights", "Fixes", "Changes to existing edits", "Known gaps")
FRAGMENT = re.compile(r"changelog\.d/[A-Za-z0-9][A-Za-z0-9._-]*\.md")
FRAGMENT_LOCATION = re.compile(r"changelog\.d/[^/]+\.md")


def parse(text):
    lines = text.strip().splitlines()
    if not lines or not lines[0].startswith("### ") or lines[0][4:] not in SECTIONS:
        raise ValueError("start with a release subsection heading (" + ", ".join(SECTIONS) + ")")
    body = "\n".join(lines[1:]).strip()
    if not body.startswith("- ") or any(
        line.strip() and not (
            line.startswith("- ") and line[2:].strip()
            or line.startswith(("  ", "\t"))
        )
        for line in body.splitlines()
    ):
        raise ValueError("write one or more Markdown bullets, indenting continuation lines")
    return lines[0][4:], body


def collect(root: Path, unreleased: str):
    return assemble(unreleased, (
        (path.relative_to(root).as_posix(), path.read_text(encoding="utf-8"))
        for path in sorted((root / "changelog.d").glob("*.md"))
    ))


def assemble(unreleased, entries):
    """Use the same ordering and validation on disk and on committed blobs."""
    fragments = []
    additions = {}
    for rel, content in entries:
        if not FRAGMENT.fullmatch(rel):
            raise ValueError(f"{rel}: expected changelog.d/<ticket>.md")
        try:
            heading, body = parse(content)
        except ValueError as exc:
            raise ValueError(f"{rel}: {exc}") from exc
        additions.setdefault(heading, []).append(body)
        fragments.append(rel)

    if not fragments:
        return unreleased.strip(), fragments

    parts = re.split(r"^### (.+)\n", unreleased, flags=re.M)
    sections = [(parts[i].strip(), parts[i + 1].strip()) for i in range(1, len(parts), 2)]
    result = [parts[0].strip()]
    for heading, body in sections:
        result.append("\n\n".join([f"### {heading}", *filter(None, [body]), *additions.pop(heading, [])]))
    for heading in SECTIONS:
        if heading in additions:
            result.append("\n\n".join([f"### {heading}", *additions[heading]]))
    return "\n\n".join(filter(None, result)), fragments
