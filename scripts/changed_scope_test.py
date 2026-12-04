#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import changed_scope


class ArtefactScopeTest(unittest.TestCase):
    def test_direct_inputs(self):
        for path in ("crates/engine/src/a.rs", "crates/gpu/tests/data/a.tsv",
                     "crates/rawdecode/src/a.rs", "src/assets/shader space.wgsl",
                     "src/shaders/include.inc", "Cargo.lock", "vendor/wgpu/a.rs"):
            with self.subTest(path=path):
                self.assertTrue(changed_scope.artefact_needed([path]))

    def test_dependencies_and_unrelated_changes(self):
        dirs = {"crates/recipe": "recipe", "crates/catalog": "catalog",
                "third_party/rawler": "rawler"}
        users = {"recipe": {"rawtonic-engine"}, "rawler": {"recipe"}}
        with patch.object(changed_scope, "workspace", return_value=(dirs, users)):
            self.assertTrue(changed_scope.artefact_needed(["third_party/rawler/source.rs"]))
            self.assertFalse(changed_scope.artefact_needed(["crates/catalog/src/lib.rs"]))
        self.assertFalse(changed_scope.artefact_needed(["src/App.tsx", "docs/gpu.md"]))

    def test_unavailable_diff_or_dependency_graph_runs_gate(self):
        self.assertTrue(changed_scope.artefact_needed(None))
        with patch.object(changed_scope, "workspace", side_effect=OSError):
            self.assertTrue(changed_scope.artefact_needed(["crates/recipe/src/lib.rs"]))

    def test_rename_away_from_shader_and_untracked_shader(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(changed_scope, "ROOT", Path(tmp)):
            def git(*args):
                subprocess.run(["git", *args], cwd=tmp, check=True, capture_output=True)

            git("init", "-q")
            Path(tmp, "original shader.wgsl").write_text("shader")
            git("add", ".")
            git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                "commit", "-qm", "base")
            git("branch", "origin/main")
            git("mv", "original shader.wgsl", "new name.txt")
            Path(tmp, "untracked shader.wgsl").touch()
            with patch.dict(changed_scope.os.environ, {"CHECK_BASE": "origin/main"}):
                files = changed_scope.changed_files()
            self.assertIn("original shader.wgsl", files)
            self.assertIn("untracked shader.wgsl", files)
            self.assertTrue(changed_scope.artefact_needed(files))


if __name__ == "__main__":
    unittest.main()
