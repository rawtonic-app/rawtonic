#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import changed_scope


class ExportScopeTest(unittest.TestCase):
    def test_speed_gate(self):
        for path in ("crates/gpu/src/shaders/a.wgsl", "crates/engine/src/tone.rs", "crates/rawdecode/src/lib.rs",
                     "crates/export/src/encode.rs", "src-tauri/src/export_queue.rs", "Cargo.lock", "unknown/input"):
            self.assertEqual(changed_scope.export_files([path]), [path])
            self.assertEqual(changed_scope.speed_files([path]), [path])
        self.assertTrue(changed_scope.export_files(None))
        preview = ["src-tauri/src/editor_preview.rs"]
        self.assertFalse(changed_scope.export_files(preview))
        self.assertEqual(changed_scope.speed_files(preview), preview)
        with patch.object(changed_scope, "workspace", side_effect=ValueError):
            self.assertTrue(changed_scope.export_files(["crates/other/input.rs"]))
        self.assertFalse(changed_scope.export_files(["docs/a.md", "src/App.tsx", "scripts/speed-gate/gate.py"]))


    def test_no_export_from_checks_tests_or_windows(self):
        files = ["scripts/free_space.sh", "scripts/check.sh", "scripts/check_order_test.py",
                 "scripts/git-hooks/pre-push", "crates/tether/tests/helper.rs",
                 "crates/gpu/src/gpu_processing_tests.rs", "crates/export/src/tests.rs",
                 "crates/export/src/encode/tests/jpeg.rs", "src-tauri/resources/licenses/LICENSE.txt"]
        files += ["src-tauri/src/" + item for item in ("app_quit/windows_session.rs", "app_quit.rs",
                  "camera_tethering.rs", "second_window.rs", "proxy_worker.rs", "file_management/quick_tiles.rs")]
        self.assertEqual(changed_scope.speed_files(files), [])
        for file in ("Cargo.toml", "src-tauri/Cargo.toml", "rust-toolchain.toml", "scripts/unknown.sh"):
            self.assertEqual(changed_scope.speed_files([file]), [file])
        graph = ({"crates/test": "example"}, {}, {"example": {"rawtonic-export"}})
        with patch.object(changed_scope, "workspace", return_value=graph):
            self.assertFalse(changed_scope.speed_files(["crates/test/src/lib.rs"]))

    def test_shared_modules_keep_their_export_paths(self):
        for file, addition in [
            ("crates/gpu/src/idle_compiles.rs", "#[cfg(test)]\nmod tests {\n    fn check() {}\n}\n"),
            ("src-tauri/src/photo_activity.rs", "    pub(super) fn previews() -> Self {\n        foo()\n    }\n"),
            ("src-tauri/src/lib.rs", "            #[cfg(windows)]\n            if !is_headless {\n"
                                     "                app_quit::set_shutdown_order();\n            }\n"),
            ("src-tauri/src/app_settings.rs", "    #[serde(default)]\n    pub zoom_click: Option<bool>,\n"),
        ]:
            for extra, expected in [("", []), ("fn export() {}\n", [file])]:
                with self.subTest(file=file, extra=extra), patch.object(
                        changed_scope, "git", side_effect=["fn shared() {}\n", "fn shared() {}\n" + addition + extra]):
                    self.assertEqual(changed_scope.speed_files([file], ("base", "head")), expected)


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
        with patch.object(changed_scope, "workspace", return_value=(dirs, users, {})):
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


def scope(*files):
    s = changed_scope.scope(list(files))
    return {**s, "packages": {p.replace("rawtonic-", "") for p in s["packages"]}}


def ci(*files, full=False):
    return dict(line.split("=", 1) for line in changed_scope.ci(list(files), full))


SAFETY = {"fs", "fileops", "ingest", "catalog", "metadata", "tether"}


class ScopeTest(unittest.TestCase):
    """Against this repository's own packages and sources."""

    def test_frontend_only(self):
        s = scope("src/components/studio/StudioDevelop.tsx")
        self.assertTrue(s["frontend"])
        self.assertFalse(s["rust"] or s["deps"] or s["relay"] or s["pixels"] or s["gpu_tests"])

    def test_docs_select_nothing(self):
        s = scope("docs/ARCHITECTURE.md", "README.md", "changelog.d/x.md", "AGENTS.md")
        self.assertFalse(any(s.values()), s)

    def test_unknown_files_select_everything(self):
        for path in ("scripts/new_tool.sh", "scripts/check.sh", "scripts/changed_scope.py", "new/thing.txt", "Makefile"):
            with self.subTest(path=path):
                s = scope("README.md", path)
                self.assertTrue(s["frontend"] and s["rust"] and s["deps"] and s["relay"] and s["pixels"])
                self.assertEqual(s["packages"], set())
                self.assertTrue(s["gpu_tests"])

    def test_unknown_change_and_unreadable_workspace_select_everything(self):
        self.assertTrue(all(changed_scope.scope(None)[k] for k in ("frontend", "rust", "deps", "relay", "pixels")))
        with patch.object(changed_scope, "workspace", side_effect=OSError):
            self.assertTrue(scope("crates/catalog/src/lib.rs")["pixels"])

    def test_lockfile_and_vendor_run_the_whole_workspace(self):
        for path in ("Cargo.lock", "vendor/wgpu-hal/src/lib.rs", "rust-toolchain.toml"):
            s = scope(path)
            self.assertTrue(s["rust"] and s["pixels"], path)
            self.assertEqual(s["packages"], set(), path)

    def test_safety_tests_with_every_file_operation(self):
        for path in ("crates/fs/src/lib.rs", "crates/fileops/src/lib.rs", "crates/catalog/tests/cull.rs",
                     "crates/runtime/src/lib.rs", "crates/raw-format/src/lib.rs", "crates/tether/src/lib.rs",
                     "src-tauri/src/file_operations.rs", "src-tauri/src/session_bridge.rs",
                     "crates/export/src/existing_files.rs", "crates/export/src/deleted_file.rs"):
            with self.subTest(path=path):
                self.assertLessEqual(SAFETY, scope(path)["packages"])

    def test_dependents_are_tested(self):
        self.assertLessEqual({"gpu", "engine", "export", "cli", "app"}, scope("crates/gpu/src/tone_proxy.rs")["packages"])
        # Only merge's and ingest's tests use each other's crates.
        self.assertIn("ingest", scope("crates/merge/src/lib.rs")["packages"])

    def test_sources_read_across_packages(self):
        self.assertTrue(scope("src-tauri/src/editor_preview.rs")["frontend"])
        self.assertTrue(scope("CHANGELOG.md")["frontend"])
        self.assertIn("app", scope("src/contracts/multiViewLayout.json")["packages"])
        self.assertIn("contribute", scope("services/relay/src/schema.ts")["packages"])
        self.assertIn("engine", scope("crates/gpu/src/shaders/shader.wgsl")["packages"])
        self.assertIn("app", scope("licenses/models/any.txt")["packages"])

    def test_every_path_built_from_the_root_is_listed(self):
        """A source that starts from the repository root reads something the
        scan cannot see: list it in READS_FROM_ROOT."""
        # `".."` alone is mostly a spelling in tests of path checks; only a
        # source that knows its own folder can start from the root.
        found = {source for reader, source, path, _ in changed_scope.foreign_reads()
                 if not path and "CARGO_MANIFEST_DIR" in (changed_scope.ROOT / source).read_text()}
        self.assertEqual(found - set(changed_scope.READS_FROM_ROOT), set())
        for source, paths in changed_scope.READS_FROM_ROOT.items():
            for path in (source, *paths):
                self.assertTrue((changed_scope.ROOT / path).exists(), path)

    def test_gpu_tests(self):
        shader = scope("crates/gpu/src/shaders/shader.wgsl")["gpu_tests"]
        self.assertIn("tone_sliders_render_under_a_compile_limit", shader)
        self.assertGreater(len(shader), 200)
        self.assertFalse({n for n in shader if n.endswith(("_timing_probe", "_render_time"))})
        self.assertNotIn("artefact_gate", shader)
        own = scope("crates/gpu/src/probe_variant_tests.rs")["gpu_tests"]
        self.assertIn("tone_sliders_render_under_a_compile_limit", own)
        self.assertLess(len(own), 40)  # its own, not every test the shader needs
        self.assertFalse(scope("src-tauri/src/file_operations.rs")["gpu_tests"] - shader)

    def test_known_red_tests_exist_and_run_elsewhere(self):
        with patch.object(changed_scope.sys, "platform", "linux"):
            self.assertLessEqual(changed_scope.KNOWN_RED_ON_METAL, changed_scope.scope(None)["gpu_tests"])
        with patch.object(changed_scope.sys, "platform", "darwin"):
            self.assertFalse(changed_scope.KNOWN_RED_ON_METAL & changed_scope.scope(None)["gpu_tests"])

    def test_regression_tests_are_not_taken_for_manual_ones(self):
        every = changed_scope.scope(None)["gpu_tests"]
        for name in ("hlsh_v30_render_the_engine_model", "gpu_matches_the_cpu_kernel",
                     "a_zoomed_drags_clipping_marks_are_the_release_frames", "a_refused_guard_probe_leaves_the_full_correction",
                     "levels_input_probe_stores_the_clipped_base_not_the_hue_restored_output",
                     "lifted_midtone_survives_highlight_recovery", "reduced_base_probe_is_the_exports_colour_beyond_srgb"):
            self.assertIn(name, every)
        for name in ("hlsh_v30_render_cost", "whole_render_hash_probe", "the_reference_render_is_the_cli_export",
                     "replace_if_changed_through_the_desktop_worker", "pipeline_compilation_probe"):
            self.assertNotIn(name, every)

    def test_every_render_path_selects_renders(self):
        for path in ("src-tauri/src/editor_preview.rs", "crates/export/src/export_processing.rs",
                     "crates/cli/src/main.rs", "crates/gpu/src/lib.rs", "crates/engine/src/lib.rs"):
            with self.subTest(path=path):
                s = scope(path)
                self.assertTrue(s["pixels"])
                self.assertTrue(s["gpu_tests"])
        self.assertTrue(scope("crates/metadata/src/lib.rs")["pixels"])
        for path in ("src/components/studio/StudioDevelop.tsx", "crates/catalog/src/lib.rs", "src-tauri/src/file_operations.rs"):
            self.assertFalse(scope(path)["pixels"], path)


class CiScopeTest(unittest.TestCase):
    def test_react_test_runs_the_frontend_job_only(self):
        jobs = ci("src/components/studio/StudioDevelop.test.tsx")
        self.assertEqual({k for k, v in jobs.items() if v == "true"}, {"frontend"})

    def test_shader_runs_the_artefact_jobs(self):
        jobs = ci("crates/gpu/src/shaders/shader.wgsl")
        self.assertEqual({k for k, v in jobs.items() if v == "true"},
                         {"lint", "test", "artefacts", "windows_core", "windows_app"})

    def test_full_and_changes_to_ci_itself_run_every_job(self):
        for jobs in (ci(full=True), ci(".github/workflows/ci.yml"), ci("scripts/changed_scope.py"),
                     dict(line.split("=", 1) for line in changed_scope.ci(None, False))):
            self.assertEqual(set(jobs.values()), {"true"})

    def test_job_names_match_the_workflow(self):
        text = (changed_scope.ROOT / ".github/workflows/ci.yml").read_text()
        for name in ci("README.md"):
            self.assertIn(f"{name}: ${{{{ steps.scope.outputs.{name} }}}}", text)


if __name__ == "__main__":
    unittest.main()
