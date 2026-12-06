#!/usr/bin/env python3
"""The documentation shot list (scripts/docs-shots/shots.json) still fits the app:
every step is one capture.py knows, every i18n key exists in each interface
language, every tool title and tab is one Develop has. A renamed string or tool
fails here, in scripts/check.sh, instead of at the next release's screenshots.

    python3 scripts/docs-shots/test_shots.py
"""
import json
import re
import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
sys.path.insert(0, str(HERE))
import capture  # noqa: E402

LANGS = ("en", "de")


def steps(shot):
    yield from shot.get("steps", [])
    for part in shot.get("crop", {}).get("union", []):
        yield {"op": "crop", **part}


class ShotList(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.spec = json.loads((HERE / "shots.json").read_text())
        cls.strings = {lang: json.loads((REPO / f"src/i18n/locales/{lang}.json").read_text()) for lang in LANGS}
        source = (HERE / "capture.py").read_text()
        cls.ops = set(re.findall(r'op == "([a-z_]+)"', source)) | {"crop"}
        studio = "".join(p.read_text() for p in (REPO / "src/components/studio").glob("*.tsx"))
        cls.tool_titles = set(re.findall(r'<ToolGroup[^>]*?\btitle="([^"]+)"', studio, re.S))

    def test_ids_are_unique_and_plain(self):
        ids = [s["id"] for s in self.spec["shots"]]
        self.assertEqual(len(ids), len(set(ids)))
        for i in ids:
            self.assertRegex(i, r"^[a-z0-9-]+$")

    def test_every_step_is_known(self):
        for shot in self.spec["shots"]:
            for step in steps(shot):
                self.assertIn(step["op"], self.ops, f"{shot['id']}: unknown step {step['op']}")

    def test_every_string_exists_in_each_language(self):
        for shot in self.spec["shots"]:
            for step in steps(shot):
                keys = [step[k] for k in ("name_key", "text_key") if k in step] + list(step.get("var_keys", {}).values())
                for key in keys:
                    for lang in LANGS:
                        with self.subTest(shot=shot["id"], key=key, lang=lang):
                            capture.lookup(self.strings[lang], key)

    def test_tools_and_tabs_exist(self):
        for shot in self.spec["shots"]:
            for step in steps(shot):
                if step["op"] == "tool":
                    self.assertIn(step["tool"], self.tool_titles, f"{shot['id']}: no ToolGroup titled {step['tool']}")
                if step["op"] == "tab":
                    self.assertIn(step["tab"], capture.DEVELOP_TABS)

    def test_crops_lie_in_the_window(self):
        w, h = self.spec["window"]
        for shot in self.spec["shots"]:
            rect = shot.get("crop", {}).get("rect")
            if rect:
                x, y, cw, ch = rect
                self.assertTrue(0 <= x and 0 <= y and x + cw <= w and y + ch <= h, shot["id"])


    def test_requires_are_known_and_catalog_import_checks_its_result(self):
        by_id = {s["id"]: s for s in self.spec["shots"]}
        for shot in self.spec["shots"]:
            self.assertLessEqual(set(shot.get("requires", {})), {"files", "tether_camera"}, shot["id"])
        catalog = by_id["catalog-import"]
        self.assertEqual(catalog["requires"]["files"], ["catalog/Catalog.lrcat"])
        typed = [s["path"] for s in catalog["steps"] if s["op"] == "type"]
        self.assertEqual(typed, catalog["requires"]["files"])
        # The picture is taken only after the preview (an error line aborts the shot).
        last = catalog["steps"][-1]
        self.assertEqual((last["op"], last["selector"], last["absent"]), ("expect", ".session-import-preview", [".session-error"]))
        self.assertTrue(by_id["tether-panel"]["requires"]["tether_camera"])
        self.assertEqual(by_id["tether-panel"]["steps"][-1]["selector"], ".tether-panel .tether-camera")


class Preconditions(unittest.TestCase):
    """A shot with an unmet precondition is skipped; a shot whose app shows an error aborts."""

    def test_missing_file_and_camera_are_reported(self):
        shot = {"id": "x", "requires": {"files": ["/nope/a.lrcat"], "tether_camera": True}}
        shot["requires"]["files"] = ["catalog/a.lrcat"]
        reasons = capture.unmet(shot, "/demo", exists=lambda p: False)
        self.assertEqual(len(reasons), 2)
        self.assertIn("catalog/a.lrcat", reasons[0])
        self.assertEqual(capture.unmet(shot, "/demo", tether_camera=True, exists=lambda p: True), [])
        self.assertEqual(capture.unmet({"id": "plain"}, "/demo"), [])
        # A file outside the demo folder (a working catalog) is never accepted.
        for outside in ("/Users/Shared/Lightroom/Catalog.lrcat", "../x.lrcat"):
            self.assertTrue(capture.unmet({"requires": {"files": [outside]}}, "/demo", exists=lambda p: True))

    def test_a_skipped_shot_writes_nothing_and_does_not_start_the_app(self):
        with tempfile.TemporaryDirectory() as d:
            args = type("A", (), {"tether_camera": False})()
            cap = capture.Capture.__new__(capture.Capture)
            cap.args, cap.results, cap.out, cap.spec, cap.demo = args, [], Path(d), {}, Path(d)
            cap.prepare = lambda *a, **k: self.fail("the app profile was prepared")
            ran = cap.run_shot("en", {"id": "tether-panel", "requires": {"tether_camera": True}})
            self.assertFalse(ran)
            self.assertTrue(cap.results[0]["skipped"])
            self.assertEqual(list(Path(d).iterdir()), [])

    def test_a_tether_shot_keeps_its_library_and_others_remove_theirs(self):
        """Connecting frees the camera's queued photos into the shot's library, so that
        library may hold their only copy: it is never removed (AGENTS.md)."""
        for shot, kept in (({"id": "tether-panel", "requires": {"tether_camera": True}}, True),
                           ({"id": "plain"}, False)):
            with tempfile.TemporaryDirectory() as d:
                home = Path(d) / "profile" / "home"
                home.mkdir(parents=True)
                cap = capture.Capture.__new__(capture.Capture)
                cap.args = type("A", (), {"tether_camera": True})()
                cap.results, cap.out, cap.spec, cap.demo, cap.run = [], Path(d) / "out", {}, Path(d), Path(d)
                cap.prepare = lambda *a, **k: (home, home / "session")
                cap.launch = lambda *a, **k: None
                cap.quit = lambda: None
                cap.wait_state = lambda *a: (_ for _ in ()).throw(capture.ShotFailed("no app"))
                cap.qa = type("Q", (), {"screenshot": staticmethod(lambda p: None)})()
                cap.run_shot("en", shot)
                self.assertEqual(home.parent.exists(), kept, shot["id"])
                self.assertEqual("kept" in cap.results[0], kept)

    def fake(self, elements):
        """A Capture whose QA channel answers from ELEMENTS (selector -> text)."""
        def call(method, params=None):
            if method == "ui.elements":
                return [{"tag": "div"}] if params["selector"] in elements else []
            if method == "ui.text":
                return elements[params["selector"]]
            raise AssertionError(method)
        cap = capture.Capture.__new__(capture.Capture)
        cap.qa = type("Q", (), {"call": staticmethod(call)})()
        return cap

    def test_expect_passes_on_the_preview_and_fails_on_an_error_or_a_zero_count(self):
        step = {"op": "expect", "selector": ".p", "text_matches": "^[^:]*:\\s*[1-9]", "absent": [".err"], "timeout_ms": 50}
        self.fake({".p": "Catalog: 12 photos, 0 albums."}).expect(step)
        with self.assertRaisesRegex(capture.ShotFailed, "err is shown"):
            self.fake({".p": "Catalog: 12 photos", ".err": "cannot open"}).expect(step)
        with self.assertRaisesRegex(capture.ShotFailed, "not shown"):
            self.fake({".p": "Catalog: 0 photos, 0 with edits, 3 albums."}).expect(step)
        with self.assertRaisesRegex(capture.ShotFailed, "not shown"):
            self.fake({}).expect(step)


class DemoSession(unittest.TestCase):
    """A clone of the demo session must not reach live folders outside it."""

    def make(self, folder, capture="Capture", root=".", external=0):
        (folder / "session.json").write_text(json.dumps({"name": "Demo", "capture": capture, "output": "Output"}))
        con = sqlite3.connect(folder / "session.sqlite")
        con.execute("CREATE TABLE roots(id TEXT PRIMARY KEY, path TEXT NOT NULL, external INTEGER NOT NULL DEFAULT 0)")
        con.execute("INSERT INTO roots VALUES ('session', ?, ?)", (root, external))
        con.commit()
        con.close()
        return capture_problems(folder)

    def test_a_self_contained_session_passes(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(self.make(Path(d)), [])

    def test_links_and_jobs_the_app_would_resume_are_refused(self):
        with tempfile.TemporaryDirectory() as d:
            self.make(Path(d))
            (Path(d) / "Capture").symlink_to(tempfile.gettempdir())
            self.assertTrue(capture_problems(Path(d)))
        with tempfile.TemporaryDirectory() as d:
            self.make(Path(d))
            con = sqlite3.connect(Path(d) / "session.sqlite")
            con.execute("CREATE TABLE hot_folder(id INTEGER PRIMARY KEY, folder TEXT NOT NULL)")
            con.execute("INSERT INTO hot_folder VALUES (1, '/Volumes/Card')")
            con.commit()
            con.close()
            self.assertTrue(capture_problems(Path(d)))

    def test_outside_folders_are_refused(self):
        for kwargs in ({"capture": "/Volumes/Card/Capture"}, {"capture": "../Capture"},
                       {"root": "/Volumes/Photos"}, {"external": 1}):
            with self.subTest(**kwargs), tempfile.TemporaryDirectory() as d:
                self.assertTrue(self.make(Path(d), **kwargs))


class PresetsGridShot(unittest.TestCase):
    """DSHOTF1: a Develop tool group's header buttons are invisible (opacity 0) until
    the header is pointed at, and the QA channel finds visible elements only (a
    synthetic pointer move gives no :hover). The presets grid is therefore set
    through its stored setting, never by clicking the switch."""

    def test_the_grid_is_a_setting_not_a_click(self):
        shot = next(s for s in json.loads((HERE / "shots.json").read_text())["shots"] if s["id"] == "presets-grid")
        self.assertEqual(shot["settings"]["presetLayout"], "grid")
        for step in shot["steps"]:
            self.assertNotEqual(step.get("name_key"), "studio.presets.showGrid", step)
        source = (REPO / "src/components/studio/StudioPresets.tsx").read_text()
        self.assertIn("presetLayout === 'grid'", source)


capture_problems = capture.self_contained


if __name__ == "__main__":
    unittest.main(verbosity=1)
