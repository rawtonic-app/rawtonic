#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Exercise check.sh's scheduling without builds, network access or a GPU."""
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path

CHECK = Path(__file__).with_name("check.sh")

# Names captured from the original script with every optional tool present.
COMMON = """
legal: notices shipped with the app
changelog: entry for user-facing changes
scripts: export comparison
scripts: selection of checks
scripts: changelog gate test
scripts: main CI verdict
scripts: macOS check of main
scripts: ship.sh test
scripts: compiler cache helper
scripts: UI shots path filter
scripts: silent revert guard
scripts: macOS packaging test
scripts: macOS file types test
scripts: verified review input
scripts: earlier review round
scripts: Git hooks test
scripts: release helpers
scripts: docs screenshot list
scripts: photo gate decisions and set
scripts: speed gate decisions
scripts: photo gate render set cleanup
scripts: photo gate geometry check (skipped without numpy and OpenCV)
scripts: dependency report
scripts: shellcheck
""".strip().splitlines()
FRONTEND = """
frontend: formatting
frontend: typecheck
frontend: lint (errors only)
frontend: tests
frontend: i18n
frontend: UI shots
frontend: production build
recipe: generated TS recipe type is current
""".strip().splitlines()
RUST_AND_RELAY = """
rust: format
rust: clippy
rust: layering
rust: tether helper with libgphoto2
rust: windows clippy (fs, tether, display-profile)
rust: windows clippy (metadata, fileops, catalog, ingest, contribute)
dependencies: licenses, bans, sources
dependencies: advisories (unmaintained warns)
dependencies: unused (cargo-shear)
relay: install
relay: typecheck
relay: tests
""".strip().splitlines()
RUST_TESTS = ["rust: tests (nextest 0.9.104)", "rust: artefact gate (GPU)"]
SELECTED = [
    "gpu: renders under the compile limit",
    "exports: byte comparison with main",
    "gpu: tests of the touched modules",
]

STUB = """#!/bin/sh
tool=${0##*/}
case "$tool" in
  git)
    case "$*" in
      "rev-parse HEAD") echo test-head ;;
      "rev-parse --git-dir") echo .git ;;
    esac
    ;;
  python3)
    case "$*" in
      scripts/ui_scope.py) echo 'run: test fixture' ;;
      'scripts/changed_scope.py --artefact-skip-reason') ;;
      scripts/changed_scope.py) printf '%s\\n' "$TEST_SCOPE" ;;
    esac
    ;;
  cargo)
    if [ "$*" = 'nextest --version' ]; then echo 'cargo-nextest 0.9.104'; fi
    ;;
  rustup) echo x86_64-pc-windows-gnu ;;
  uname) echo "$TEST_OS" ;;
esac
case "$tool:$*" in
  'npm:ci --no-audit --no-fund')
    printf 'frontend install: NODE_ENV=%s\\n' "${NODE_ENV-unset}" >> "$INSTALL_CALLS"
    ;;
  'npm:run -s format:check'|'python3:scripts/third_party_licenses.py --check')
    printf '%s\\n' "$tool:$*" >> "$INSTALL_CALLS"
    ;;
  'cargo:nextest run '*)
    printf 'cargo:nextest run threads=%s\\n' "$NEXTEST_TEST_THREADS" >> "$HEAVY_CALLS" ;;
  'cargo:clippy '*|'npm:test '*|'npm:run -s build'|'npm:ci '*)
    printf '%s\\n' "$tool:$*" >> "$HEAVY_CALLS" ;;
esac
case ",$FAIL_STEPS," in
  *",$tool:$*,"*) exit 1 ;;
esac
exit 0
"""


class CheckOrderTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        for name in ("bin", "scripts", "scripts/bench", ".git"):
            (self.root / name).mkdir()
        self.stub = self.root / "stub"
        self.stub.write_text(STUB)
        self.stub.chmod(0o755)
        for tool in ("git", "python3", "node", "cargo", "rustup", "npm", "pkg-config", "cmp",
                     "cargo-deny", "cargo-shear", "x86_64-w64-mingw32-gcc", "shellcheck", "uname"):
            (self.root / "bin" / tool).symlink_to(self.stub)
        for script in ("check_layering.sh", "artefact_gate.sh", "gpu_tests.sh", "bench/ab.sh",
                       "macos_ci_test.sh", "ship_test.sh", "sccache_env_test.sh", "git-hooks_test.sh"):
            (self.root / "scripts" / script).symlink_to(self.stub)
        (self.root / "scripts/sccache_env.sh").touch()
        shutil.copyfile(CHECK, self.root / "scripts/check.sh")
        (self.root / "package-lock.json").touch()
        marker = self.root / "node_modules/.package-lock.json"
        marker.parent.mkdir()
        marker.touch()
        os.utime(marker, (2, 2))
        os.utime(self.root / "package-lock.json", (1, 1))

    def run_check(self, *options, failures="", frontend_only=False, ci=False, frontend=True, system="Darwin"):
        scope = (
            "FRONTEND=1 RUST=0 DEPS=0 RELAY=0 PIXELS=0 GPU_TESTS=''"
            if frontend_only
            else "FRONTEND=1 RUST=1 DEPS=1 RELAY=1 PIXELS=1 GPU_TESTS=sample"
        )
        if not frontend:
            scope = scope.replace("FRONTEND=1", "FRONTEND=0")
        return subprocess.run(
            ["sh", "scripts/check.sh", *options], cwd=self.root, text=True,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=60,
            env={**os.environ, "PATH": f"{self.root / 'bin'}:{os.environ['PATH']}",
                 "TMPDIR": str(self.root), "TEST_SCOPE": scope, "TEST_OS": system, "FAIL_STEPS": failures,
                 "HEAVY_CALLS": str(self.root / "heavy"), "CI": "1" if ci else "",
                 "INSTALL_CALLS": str(self.root / "install"), "NODE_ENV": "production",
                 "CHECK_BASE": "origin/main"},
        )

    def test_frontend_install_precedes_checks_only_if_needed(self):
        marker = self.root / "node_modules/.package-lock.json"
        calls = self.root / "install"
        for state, frontend, expected in [
            ("current", True, False),
            ("stale", False, False),
            ("stale", True, True),
            ("missing", True, True),
        ]:
            with self.subTest(state=state, frontend=frontend):
                if state == "stale":
                    os.utime(marker, (0, 0))
                elif state == "missing":
                    marker.unlink()
                calls.unlink(missing_ok=True)
                result = self.run_check("--brief", "--changed", frontend=frontend)
                self.assertEqual(result.returncode, 0, result.stdout)
                log = calls.read_text().splitlines()
                setup = "frontend install: NODE_ENV=unset"
                if expected:
                    self.assertEqual(log[0], setup)
                    self.assertEqual(log.count(setup), 1)
                else:
                    self.assertFalse(any(line.startswith("frontend install:") for line in log))

    def test_frontend_install_failure_stops_checks(self):
        (self.root / "node_modules/.package-lock.json").unlink()
        result = self.run_check("--brief", failures="npm:ci --no-audit --no-fund")
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertEqual((self.root / "install").read_text(), "frontend install: NODE_ENV=unset\n")

    def test_step_names_in_each_mode(self):
        full = COMMON + FRONTEND + RUST_AND_RELAY + RUST_TESTS
        for options, frontend_only, ci, names in [
            (("--brief",), False, False, full),
            ((), False, False, full),
            (("--brief", "--quick"), False, False, COMMON + FRONTEND + RUST_AND_RELAY),
            (("--brief", "--changed"), True, False, COMMON + FRONTEND + RUST_TESTS[1:]),
            (("--brief", "--selected"), False, False, full + SELECTED),
            (("--brief", "--bench"), False, True, full + ["benchmarks: A/B against origin/main"]),
        ]:
            with self.subTest(options=options):
                result = self.run_check(*options, frontend_only=frontend_only, ci=ci)
                self.assertEqual(result.returncode, 0, result.stdout)
                pattern = r"^ok +(.+?) +\d+s$" if "--brief" in options else r"^== (.+)$"
                self.assertCountEqual(re.findall(pattern, result.stdout, re.M), names)

    def test_quick_failures_are_all_named_before_heavy_checks(self):
        formatting = "npm:run -s format:check"
        lint = "npm:run -s lint -- --quiet"
        typecheck = "npm:run -s typecheck"
        for options, failures, names in [
            (("--brief",), formatting, ["frontend: formatting"]),
            (("--brief",), f"{formatting},{lint}", ["frontend: formatting", "frontend: lint (errors only)"]),
            ((), f"{formatting},{typecheck}", ["frontend: formatting", "frontend: typecheck"]),
        ]:
            with self.subTest(options=options, failures=failures):
                (self.root / "heavy").unlink(missing_ok=True)
                result = self.run_check(*options, failures=failures)
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertCountEqual(re.findall(r"^FAIL +(.+?) +\d+s$", result.stdout, re.M), names)
                self.assertFalse((self.root / "heavy").exists(), result.stdout)

    def test_only_parallel_local_linux_checks_share_cpus_with_rust_tests(self):
        for options, system, ci, frontend_only, limited in [
            (("--brief",), "Linux", False, False, True),
            (("--brief",), "Darwin", False, False, False),
            (("--brief",), "Linux", True, False, False),
            (("--brief", "--changed"), "Linux", False, True, False),
            (("--brief", "--quick"), "Linux", False, False, False),
            ((), "Linux", False, False, False),
        ]:
            with self.subTest(options=options, system=system, ci=ci, frontend_only=frontend_only):
                calls = self.root / "heavy"
                calls.unlink(missing_ok=True)
                result = self.run_check(*options, system=system, ci=ci, frontend_only=frontend_only)
                self.assertEqual(result.returncode, 0, result.stdout)
                command = "npm:test --silent" + (" -- --maxWorkers=50%" if limited else "")
                self.assertIn(command, calls.read_text().splitlines())

    def test_local_linux_finishes_both_vitest_suites_before_nextest(self):
        # A failure in either suite must stop this phase before nextest
        # starts. Checking only start order would miss concurrent lanes.
        for failure in ("npm:test --silent -- --maxWorkers=50%", "npm:--prefix services/relay test --silent"):
            with self.subTest(failure=failure):
                calls = self.root / "heavy"
                calls.unlink(missing_ok=True)
                result = self.run_check("--brief", system="Linux", failures=failure)
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertNotIn("cargo:nextest run", calls.read_text())

    def test_linux_nextest_respects_the_host_test_budget_and_explicit_override(self):
        for system, ci, override, expected in [
            ("Linux", False, "", "3"),
            ("Linux", False, "1", "1"),
            ("Darwin", False, "", ""),
            ("Linux", True, "", ""),
        ]:
            with self.subTest(system=system, ci=ci, override=override):
                calls = self.root / "heavy"
                calls.unlink(missing_ok=True)
                with patch.dict(os.environ, RUST_TEST_THREADS="3", NEXTEST_TEST_THREADS=override):
                    result = self.run_check("--brief", system=system, ci=ci)
                self.assertEqual(result.returncode, 0, result.stdout)
                self.assertIn(f"cargo:nextest run threads={expected}", calls.read_text().splitlines())

    def test_brief_reports_failures_from_both_heavy_lanes(self):
        result = self.run_check(
            "--brief",
            failures="npm:test --silent,cargo:clippy --workspace --all-targets --locked -- -D warnings",
        )
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertCountEqual(
            re.findall(r"^FAIL +(.+?) +\d+s$", result.stdout, re.M),
            ["frontend: tests", "rust: clippy"],
        )


if __name__ == "__main__":
    unittest.main()
