#!/usr/bin/env python3
"""Path filter of scripts/ui_scope.py (CHK2)."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from ui_scope import TEST_FILE, decide  # noqa: E402


def verdict(files, **env):
    return decide(files, env)[0]


class UiScope(unittest.TestCase):
    def test_backend_only_skips(self):
        self.assertEqual(verdict(["crates/engine/src/lib.rs", "Cargo.lock", "docs/A.md", "scripts/check.sh"]), "skip")

    def test_empty_change_skips(self):
        self.assertEqual(verdict([]), "skip")

    def test_ui_paths_run(self):
        for f in [
            "src/components/studio/Library.tsx", "src/locales/de.json", "src/styles.css",
            "index.html", "ui-shots.html", "public/x.svg", "package.json", "package-lock.json",
            "vite.config.mjs", "tailwind.config.js", "scripts/ui-shots/run.mjs", "scripts/ui-shots/baseline.json",
            "scripts/ui_scope.py", "some/other/theme.css", "tsconfig.json",
        ]:
            self.assertEqual(verdict(["crates/a.rs", f]), "run", f)

    def test_near_misses_skip(self):
        for f in ["src-tauri/src/lib.rs", "services/relay/src/a.ts", "scripts/ui-shotsx.sh", "docs/ui-shots.md"]:
            self.assertEqual(verdict([f]), "skip", f)

    def test_test_sources_skip_and_reach_no_page(self):
        for f in ["src/a.test.ts", "src/b/C.test.tsx", "src/b/C.testSupport.tsx"]:
            self.assertEqual(verdict([f]), "skip", f)
        root = Path(__file__).resolve().parents[2]
        for source in [*root.glob("src/**/*.ts"), *root.glob("src/**/*.tsx")]:
            if not TEST_FILE.search(source.name):
                self.assertNotRegex(source.read_text(), r"""from ['"][^'"]*\.(test|testSupport)['"]""", source)

    def test_unknown_base_runs(self):
        self.assertEqual(verdict(None), "run")

    def test_override_and_ci_run(self):
        self.assertEqual(verdict(["crates/a.rs"], RAWTONIC_UI_SHOTS="1"), "run")
        self.assertEqual(verdict(["crates/a.rs"], CI="true"), "run")
        self.assertEqual(verdict(["crates/a.rs"], RAWTONIC_UI_SHOTS="0"), "skip")


if __name__ == "__main__":
    unittest.main()
