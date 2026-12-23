#!/usr/bin/env python3
"""Does the change need the "frontend: UI shots" step of scripts/check.sh?

Prints one line, `run: REASON` or `skip: REASON`, and exits 0. The UI shots
render the interface in Chromium against mocked backend answers, so only files
that reach the rendered interface can change them: src/, public/, index.html,
ui-shots.html, style and Tailwind/Vite config, locales, package.json and
package-lock.json, scripts/ui-shots/. The change is compared with the merge base
of origin/main, working tree included. $CHECK_BASE is ignored on purpose: a
run against another base writes the same pass stamp, so the skip must be judged
against what will merge into main.

Always `run` when: RAWTONIC_UI_SHOTS=1 (override), CI is set, or the changed
files cannot be determined (no base): the skip must be honest, so doubt runs.
"""
import os
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

UI_PREFIXES = ("src/", "public/", "scripts/ui-shots/", "locales/")
UI_FILES = {
    "index.html", "ui-shots.html", "package.json", "package-lock.json",
    "scripts/ui_scope.py",
}
UI_PATTERNS = (".css", ".scss", ".less")
# Vitest sources: nothing the page loads imports them (tests/test_ui_scope.py).
TEST_FILE = re.compile(r"\.(test|testSupport)\.tsx?$")
UI_NAMES = ("vite.config.", "tailwind.config.", "postcss.config.", "tsconfig")


def is_ui_file(path):
    name = path.rsplit("/", 1)[-1]
    if TEST_FILE.search(name):
        return False
    return (
        path.startswith(UI_PREFIXES)
        or path in UI_FILES
        or path.endswith(UI_PATTERNS)
        or name.startswith(UI_NAMES)
    )


def decide(files, env):
    if env.get("RAWTONIC_UI_SHOTS") == "1":
        return "run", "forced by RAWTONIC_UI_SHOTS=1"
    if env.get("CI"):
        return "run", "CI always runs the full check"
    if files is None:
        return "run", "changed files unknown (no merge base with origin/main)"
    ui = [f for f in files if is_ui_file(f)]
    if ui:
        more = f" (+{len(ui) - 1} more)" if len(ui) > 1 else ""
        return "run", f"UI file changed vs origin/main: {ui[0]}{more}"
    return "skip", "no UI files changed vs origin/main (RAWTONIC_UI_SHOTS=1 forces the run)"


def changed_files():
    root = Path(__file__).resolve().parent.parent

    def git(*args):
        return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, text=True).stdout

    try:
        base = git("merge-base", "origin/main", "HEAD").strip()
        files = set(git("diff", "--no-renames", "--name-only", "-z", base).split("\0"))
        files.update(git("ls-files", "--others", "--exclude-standard", "-z").split("\0"))
    except subprocess.CalledProcessError:
        return None
    files.discard("")
    return sorted(files)


def main():
    verdict, reason = decide(changed_files(), os.environ)
    print(f"{verdict}: {reason}")


if __name__ == "__main__":
    main()
