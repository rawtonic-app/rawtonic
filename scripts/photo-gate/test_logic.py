"""Tests of the photo gate's decisions and of the frozen set (standard library only; run by scripts/check.sh)."""
import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import logic  # noqa: E402


def photo(pid, key="mid", tags=(), split="val", camera=None):
    return {"id": pid, "split": split, "key": key, "tags": list(tags), "camera": camera or f"m/{pid}",
            "raw_sha256": "0" * 64}


def summ(more=0.5, less=0.5, effect=None, worse=(), **kw):
    """more / less: percent of pixels ours clips and Camera Raw does not / the other way round."""
    s = {"clip_hi_more": more, "clip_hi_less": less, "clip_lo_more": 0.0, "clip_lo_less": 0.0,
         "clip_pp": more + less, "effect": effect, "worse_windows": list(worse), "median": 1.0, "worst_window": 3.0}
    s.update(kw)
    return s


def window(base, new, kind="all", ref_clipped=False):
    return {"kind": kind, "y": 1, "x": 2, "base": base, "new": new, "ref_clipped": ref_clipped}


class GateRecipe(unittest.TestCase):
    def test_renders_as_a_never_edited_photo(self):
        """No lens mode, so the export applies the camera's lens correction as for a new RAW (CAMB1); every
        other key is the editor's new-edit recipe."""
        repo = logic.HERE.parent.parent
        fixture = json.loads((repo / logic.NEW_EDIT_RECIPE).read_text())
        rec = logic.gate_recipe(repo)
        self.assertNotIn(logic.LENS_MODE_KEY, rec)
        fixture.pop(logic.LENS_MODE_KEY, None)
        self.assertEqual(fixture, rec)
        for edit in logic.load_set()[1]:
            self.assertNotIn(logic.LENS_MODE_KEY, edit["recipe"])


class Decide(unittest.TestCase):
    def setUp(self):
        self.photos = {f"p{i}": photo(f"p{i}", key=("low", "mid", "high")[i % 3]) for i in range(12)}
        self.ids = sorted(self.photos)

    def run_gate(self, results, base, partial=False):
        return logic.decide(self.photos, self.ids, results, base, partial=partial)

    def full(self, edit="def", **kw):
        return {(i, edit): summ(**kw) for i in self.ids}

    def test_unchanged_passes(self):
        v, f, w, _ = self.run_gate(self.full(), self.full())
        self.assertEqual((v, f, w), (logic.PASS, [], []))

    def test_window_regression_beyond_budget_fails(self):
        res = self.full()
        res[("p0", "def")] = summ(worse=[window(3.0, 5.1)])
        v, f, _, _ = self.run_gate(res, self.full())
        self.assertEqual(v, logic.FAIL)
        self.assertIn("p0/def: 1 whole window", f[0])

    def test_window_regression_within_budget_passes(self):
        res = self.full()
        res[("p0", "def")] = summ(worse=[window(3.0, 4.9, kind="hi")])
        self.assertEqual(self.run_gate(res, self.full())[0], logic.PASS)

    def test_reference_clipped_window_only_warns(self):
        res = self.full()
        res[("p0", "def")] = summ(worse=[window(3.0, 9.0, ref_clipped=True)])
        v, f, w, _ = self.run_gate(res, self.full())
        self.assertEqual((v, f), (logic.PASS, []))
        self.assertIn("reference clipped", w[0])

    def test_spot_regression(self):
        def spot(area, clipped=False, kind="worse"):
            return {"kind": kind, "area": area, "py": 1, "px": 2, "peak": 9.0, "ref_clipped": clipped}
        res = self.full()
        res[("p2", "def")] = summ(spots=[spot(120)])
        self.assertEqual(self.run_gate(res, self.full())[0], logic.FAIL)
        for s in ([spot(60)], [spot(400, clipped=True)], [spot(5000, kind="better")]):
            res[("p2", "def")] = summ(spots=s)
            v, f, w, _ = self.run_gate(res, self.full())
            self.assertEqual((v, f), (logic.PASS, []))
            self.assertEqual(len(w), 0 if s[0]["kind"] == "better" else 1)

    def test_edit_window_on_the_change_measure_is_named(self):
        res = self.full("exph")
        w = dict(window(3.0, 5.5), measure="change", grew=2.2)
        res[("p0", "exph")] = summ(worse=[w])
        v, f, _, _ = self.run_gate(res, self.full("exph"))
        self.assertEqual(v, logic.FAIL)
        self.assertIn("p0/exph: 1 whole change-measure window", f[0])

    def test_edit_window_counts_by_the_smaller_growth(self):
        # change measure +2.5, absolute only +1.9 (SHC2's h2_office208): not a regression
        res = self.full("exph")
        res[("p0", "exph")] = summ(worse=[dict(window(2.0, 4.5), measure="change", grew=1.9)])
        self.assertEqual(self.run_gate(res, self.full("exph"))[:2], (logic.PASS, []))

    def test_edit_median_drift_fails_only_when_both_measures_drift(self):
        base = self.full("exph", chg_median=1.0)
        res = self.full("exph", chg_median=1.0)
        res[("p1", "exph")] = summ(chg_median=2.2, median=2.2)          # TONEC1 v29's c193: broad drift
        v, f, _, _ = self.run_gate(res, base)
        self.assertEqual(v, logic.FAIL)
        self.assertIn("p1/exph: median", f[0])
        for chg, ab in ((2.2, 1.5), (1.5, 2.2), (0.5, 4.0)):            # one measure only: base image or compression
            res[("p1", "exph")] = summ(chg_median=chg, median=ab)
            self.assertEqual(self.run_gate(res, base)[:2], (logic.PASS, []), (chg, ab))

    def test_default_render_has_no_median_budget(self):
        res = self.full()
        res[("p1", "def")] = summ(median=3.0)
        self.assertEqual(self.run_gate(res, self.full())[0], logic.PASS)

    def test_unregistered_photo_only_warns(self):
        res = self.full()
        spot = {"kind": "worse", "area": 900, "py": 1, "px": 2, "peak": 50.0, "ref_clipped": False}
        res[("p4", "def")] = summ(worse=[window(3.0, 9.0)], spots=[spot], unregistered=0.18)
        v, f, w, _ = self.run_gate(res, self.full())
        self.assertEqual((v, f), (logic.PASS, []))
        self.assertTrue(all("registration failed" in x for x in w) and len(w) == 2)

    def test_clipping_more_than_camera_raw_is_budgeted(self):
        res = self.full()
        res[("p3", "def")] = summ(more=1.1)
        v, f, _, _ = self.run_gate(res, self.full())
        self.assertEqual(v, logic.FAIL)
        self.assertIn("p3/def clips where Camera Raw does not", f[0])
        res[("p3", "def")] = summ(more=0.9)
        self.assertEqual(self.run_gate(res, self.full())[0], logic.PASS)

    def test_clipping_less_than_camera_raw_is_a_note_not_a_failure(self):
        res = self.full()
        res[("p3", "def")] = summ(more=0.5, less=22.0)   # PTW1: an out-of-gamut orange comes back inside sRGB
        v, f, w, n = self.run_gate(res, self.full())
        self.assertEqual((v, f, w), (logic.PASS, [], []))
        self.assertEqual(len(n), 1)
        self.assertIn("clip less", n[0])
        self.assertIn("p3/def", n[0])

    def test_clipping_in_the_shadows_counts_as_clipping_more(self):
        res = self.full()
        res[("p3", "def")] = summ(clip_lo_more=1.2)
        self.assertEqual(self.run_gate(res, self.full())[0], logic.FAIL)

    def test_unchecked_geometry_warns_once_per_photo(self):
        res = self.full()
        for e in ("def", "vib"):
            res[("p5", e)] = summ(geometry_unchecked=0.012)
        v, f, w, _ = self.run_gate({**res}, {**self.full(), **{("p5", "vib"): summ()}})
        self.assertEqual((v, f), (logic.PASS, []))
        self.assertEqual([x for x in w if "geometry not checked" in x], [
            "p5 geometry not checked: only 1.2 % of the frame has structure, the baseline's registration is kept"])

    def test_effect_falling_below_minimum_fails(self):
        base = {**self.full(), **self.full("vib", effect=0.9)}
        res = {**self.full(), **self.full("vib", effect=0.75)}
        v, f, _, _ = self.run_gate(res, base)
        self.assertEqual(v, logic.FAIL)
        self.assertIn("edit vib", f[0])

    def test_effect_known_below_minimum_is_a_ratchet(self):
        base = {**self.full(), **self.full("txsh", effect=0.30)}
        self.assertEqual(self.run_gate({**self.full(), **self.full("txsh", effect=0.27)}, base)[0], logic.PASS)
        self.assertEqual(self.run_gate({**self.full(), **self.full("txsh", effect=0.24)}, base)[0], logic.FAIL)

    def test_thin_stratum_is_inconclusive(self):
        res = self.full()
        for i in ("p0", "p3", "p6"):   # three of the four "low" photos fail to render
            res[(i, "def")] = {"error": "render failed: x"}
        v, f, _, _ = self.run_gate(res, self.full())
        self.assertEqual(v, logic.FAIL)
        self.assertTrue(any("stratum key:low" in x for x in f))

    def test_unregistered_photos_do_not_count_as_scored(self):
        res = self.full()
        for i in ("p1", "p4"):
            res[(i, "def")] = summ(unregistered=0.2)
        v, f, _, _ = self.run_gate(res, self.full())
        self.assertEqual(v, logic.FAIL)
        self.assertTrue(any("stratum key:mid has 2 usable" in x for x in f))

    def test_photos_without_valid_windows_do_not_count(self):
        res = self.full()
        for i in ("p2", "p5"):
            res[(i, "def")] = summ(windows=0)
        self.assertTrue(any("stratum key:high has 2 usable" in x for x in self.run_gate(res, self.full())[1]))

    def test_partial_run_skips_the_stratum_minimum(self):
        photos = {i: self.photos[i] for i in ("p0", "p1")}
        res = {(i, "def"): summ() for i in photos}
        v, f, _, _ = logic.decide(photos, sorted(photos), res, dict(res), partial=True)
        self.assertEqual((v, f), (logic.PARTIAL, []))

    def test_partial_run_is_never_a_pass(self):
        self.assertEqual(self.run_gate(self.full(), self.full(), partial=True)[0], logic.PARTIAL)
        self.assertEqual(logic.EXIT[logic.PARTIAL], 2)
        self.assertEqual(logic.EXIT[logic.SKIP], 2)

    def test_missing_baseline_entry_fails(self):
        base = self.full()
        del base[("p1", "def")]
        self.assertEqual(self.run_gate(self.full(), base)[0], logic.FAIL)


class FrozenSet(unittest.TestCase):
    def test_set_is_consistent(self):
        photos, edits = logic.load_set()
        self.assertEqual(logic.check_set(photos, edits), [])
        val = [p for p in photos.values() if p["split"] == "val"]
        self.assertGreaterEqual(len(val), 80)
        self.assertIsNotNone(logic.active_holdout(photos))

    def test_check_set_finds_a_second_photo_of_a_camera(self):
        photos = {"a": photo("a", camera="x/y"), "b": photo("b", camera="x/y")}
        edits = [{"id": i, "edit": "def", "ref_sha256": "0" * 64} for i in photos]
        self.assertTrue(any("one photo per camera model" in p for p in logic.check_set(photos, edits)))

    def test_baseline_covers_the_validation_set(self):
        if not logic.BASELINE.exists():
            self.skipTest("no baseline yet")
        photos, edits = logic.load_set()
        base = json.loads(logic.BASELINE.read_text())
        want = {f"{e['id']}/{e['edit']}" for e in edits if photos[e["id"]]["split"] == "val"}
        self.assertEqual(want, set(base["renders"]))


if __name__ == "__main__":
    unittest.main(verbosity=1)
