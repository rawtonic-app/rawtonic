#!/usr/bin/env python3
"""Does the change need the "frontend: UI shots" step of scripts/check.sh?

Prints one line, `run: REASON` or `skip: REASON`, and exits 0. The UI shots
render the interface in Chromium against mocked backend answers, so only files
that reach the rendered interface can change them: src/, public/, index.html,
ui-shots.html, style and Tailwind/Vite config, locales, package.json and
package-lock.json, scripts/ui-shots/. The change is compared with the merge base
of $CHECK_BASE (default origin/main), working tree included (changed_scope.py).

Always `run` when: RAWTONIC_UI_SHOTS=1 (override), CI is set, or the changed
files cannot be determined (no base): the skip must be honest, so doubt runs.
"""
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

UI_PREFIXES = ("src/", "public/", "scripts/ui-shots/", "locales/")
UI_FILES = {
    "index.html", "ui-shots.html", "package.json", "package-lock.json",
    "scripts/ui_scope.py",
}
UI_PATTERNS = (".css", ".scss", ".less")
UI_NAMES = ("vite.config.", "tailwind.config.", "postcss.config.", "tsconfig")


def is_ui_file(path):
    name = path.rsplit("/", 1)[-1]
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


def main():
    import changed_scope

    verdict, reason = decide(changed_scope.changed_files(), os.environ)
    print(f"{verdict}: {reason}")


if __name__ == "__main__":
    main()
