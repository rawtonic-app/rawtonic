# SPDX-License-Identifier: AGPL-3.0-or-later
"""Exercise the real stage runner and record with local stand-ins for release services."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import candidate


class Candidate(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = self.root = Path(tmp.name)
        self.work = root / "work/1.2.3"
        self.state = self.work / "state"
        source = Path(__file__).resolve().parent
        shutil.copytree(source, root / "scripts/release")
        shutil.copy(source.parent / "free_space.sh", root / "scripts")
        (root / "scripts/docs-shots").mkdir()
        (root / "scripts/speed-gate").mkdir()
        self.script = root / "scripts/release.sh"
        runner = (source.parent / "release.sh").read_text()
        self.assertTrue(runner.endswith("main; exit $?\n"))
        self.script.write_text(runner.rsplit("main; exit", 1)[0] + r"""
remote() { echo linux; }
check_release_commit() { :; }
originals_unchanged() { :; }
for step in "${PREBUILD[@]}" draft; do
  eval "st_${step//-/_}() { mocked $step; }"
done
mocked() {
  echo "$1" >> "$HOME/called"
  case "$1" in
    preflight) echo "$PREV" > "$STATE/prev" ;;
    bump) keep_sha "$SHA_ARG" ;;
    source) mkdir -p "$WT" "$WTQA" ;;
    prev) mkdir "$PREVD" ;;
    docs) touch "$STATE/docs-branches" ;;
    qa-app) mkdir -p "$WORK/gui-app" ;;
    docs-shots) mkdir -p "$WORK/docs-shots/png"; touch "$WORK/docs-shots/result.json" ;;
    dmg-arm64) mkdir -p "$WORK/smoke-aarch64/apps"; touch "$WORK/smoke-aarch64/exports.txt" ;;
    dmg-x86_64) mkdir -p "$WORK/smoke-x86_64/apps"; touch "$WORK/smoke-x86_64/exports.txt" ;;
    linux-smoke) touch "$WORK/linux-smoke.txt" ;;
    windows) echo 42 > "$STATE/windows-run"; mkdir -p "$WORK/win/defender"; touch "$WORK/win/run.log" "$WORK/win/defender/defender-verdicts.txt" ;;
    sums) mkdir -p "$ASSETS"; (cd "$ASSETS" && echo artifact > file && shasum -a 256 file > SHA256SUMS.txt) ;;
    notes) touch "$WORK/notes.md" "$WORK/CHANGELOG.md" ;;
    site) mkdir -p "$WEBWT"; touch "$WEBWT/release.json" ;;
  esac
}
main; exit $?
""")
        for folder in ("photos", "recipes", "demo", "site", "bin"):
            (root / folder).mkdir()
        for file in ("photos/one.cr3", "photos/SHA256SUMS", "recipes/one.json", "sign"):
            (root / file).touch()
        for tool in ("git", "gh", "rustc", "cargo", "node", "npm", "xcrun", "sw_vers"):
            path = root / "bin" / tool
            path.write_text(r"""#!/bin/sh
case "$*" in
  "release view "*) echo '{"databaseId":1,"assets":[],"body":"text"}' ;;
  "run view "*) echo '{"headSha":"abcd","workflowName":"Windows installer","conclusion":"success","attempt":1}' ;;
  *"branch --show-current") echo release-1.2.3 ;;
  *"rev-parse origin/main") echo "${SITE_HEAD:-main}" ;;
  *"rev-parse "*) echo abcd ;;
  *--version*) echo "${TOOL_VERSION:-1}" ;;
esac
""")
            path.chmod(0o755)
        self.env = dict(HOME=str(root), PATH=f"{root}/bin:{os.environ['PATH']}",
                        RAWTONIC_RELEASE_WORK=str(self.work.parent), RAWTONIC_RELEASE_PHOTOS=str(root / "photos"),
                        RAWTONIC_IDENT_RECIPES=str(root / "recipes"), RAWTONIC_SIGNING_ENV=str(root / "sign"),
                        RAWTONIC_LINUX_PHOTOS="photos", RAWTONIC_DOCS_DEMO=str(root / "demo"),
                        RAWTONIC_WEBSITE_DIR=str(root / "site"), RAWTONIC_MIN_FREE_GB="0")

    def invoke(self, *options, success=True, prev="1.2.2"):
        called = self.root / "called"
        called.write_text("")
        result = subprocess.run(["bash", str(self.script), "--no-bump", "--sha", "abcd", "--prev", prev,
                                 *options, "1.2.3"], env=self.env, text=True, capture_output=True)
        self.assertEqual(result.returncode == 0, success, result.stdout + result.stderr)
        return called.read_text().splitlines()

    def test_prebuild_refresh_and_resume(self):
        first = self.invoke("--no-draft")
        self.assertTrue({"docs-shots", "ident", "linux-smoke"} <= set(first))
        self.assertNotIn("draft", first)
        self.assertFalse((self.state / "draft.ok").exists())
        self.assertEqual(self.invoke("--no-draft"), [])
        (self.root / "recipes/one.json").write_text("new")
        self.assertEqual(self.invoke(), ["ident", "creds"])
        self.env["SITE_HEAD"] = "updated"
        self.assertEqual(self.invoke(), ["docs", "docs-shots", "site", "creds"])
        self.assertEqual(self.invoke(), ["creds", "draft"])

    def test_rejects_stale_inputs_tampering_and_partial_resume(self):
        self.invoke("--no-draft")
        self.assertEqual(self.invoke("--only", "draft", success=False), [])
        self.assertEqual(self.invoke("--from", "site", success=False), [])
        self.assertEqual(self.invoke(prev="1.2.1", success=False), [])
        self.env["TOOL_VERSION"] = "2"
        self.assertEqual(self.invoke(success=False), [])
        del self.env["TOOL_VERSION"]
        for name in ("state/sha", "state/prev", "state/candidate.json", "state/linux-smoke.ok",
                     "logs/ident.log", "assets/file", "assets/SHA256SUMS.txt", "website/release.json"):
            path = self.work / name
            saved = path.read_bytes()
            path.write_bytes(saved + b"changed")
            self.assertEqual(self.invoke(success=False), [], name)
            path.write_bytes(saved)
        (self.work / "assets/extra").touch()
        self.assertEqual(self.invoke(success=False), [])
        (self.work / "assets/extra").unlink()
        (self.state / "docs-shots.ok").unlink()
        self.assertEqual(self.invoke(success=False), [])

    def test_consumers(self):
        old = {"build": 1, **dict.fromkeys(candidate.CONSUMERS, 1)}
        with self.assertRaisesRegex(ValueError, "new work folder"):
            candidate.affected(old, dict(old, build=2))
        self.assertEqual(candidate.affected(old, dict(old, linux=2)), {"linux-smoke", "creds"})
        self.assertEqual(candidate.affected(old, dict(old, photos=2)),
                         {"dmg-arm64", "dmg-x86_64", "ident", "gui", "sums", "notes", "site", "creds"})


if __name__ == "__main__":
    unittest.main()
