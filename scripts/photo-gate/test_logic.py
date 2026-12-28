"""Tests of the photo gate's decisions and of the frozen set (standard library only; run by scripts/check.sh)."""
import json
from collections import Counter
import sys
import unittest
import tempfile
import threading
from types import SimpleNamespace
from unittest.mock import patch
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import logic  # noqa: E402
import detail
import gate
import reference_sources
import series  # noqa: E402


class RenderAll(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.rdir = self.root / "renders" / "test"
        self.rdir.mkdir(parents=True)
        self.photos = {pid: {"id": pid, "raw_path": f"{pid}.raw", "raw_sha256": pid, "ref_w": 3, "ref_h": 2}
                       for pid in ("b", "a")}
        self.edits = [dict(id=pid, edit=str(i), recipe={"exposure": i})
                      for pid in self.photos for i in range(4)]
        self.starts = Counter()
        self.failed_edit = None
        self.barrier = None
        self.enterContext(patch.object(logic, "gate_recipe", return_value={}))
        self.enterContext(patch.object(gate.subprocess, "run", side_effect=self.export))
        self.enterContext(patch.dict(sys.modules, {"measure": SimpleNamespace(
            load16=Path.read_bytes, reduce_to=lambda image, _: image, save16=Path.write_bytes)}))

    def export(self, cmd, **kwargs):
        pid = Path(cmd[2]).stem
        edit = str(json.loads(Path(cmd[cmd.index("--adjustments") + 1]).read_text())["exposure"])
        key = pid, edit
        self.starts[key] += 1
        if self.barrier:
            self.barrier.wait(timeout=5)
        if key == self.failed_edit:
            return SimpleNamespace(returncode=1, stderr="test export failed", stdout="")
        Path(cmd[cmd.index("--output") + 1]).write_bytes(f"{pid}/{edit}".encode())
        return SimpleNamespace(returncode=0)

    def render(self, callback, workers=1):
        return gate.render_all(self.root, "cli", self.root, self.photos, self.edits, self.rdir, callback, workers)

    def assert_photo(self, pid):
        for i in range(4):
            self.assertEqual((self.rdir / pid / f"{i}.png").read_bytes(), f"{pid}/{i}".encode())
            self.assertTrue((self.rdir / pid / f"{i}.inputs").is_file())

    def test_complete_photos_are_reported_in_order_with_one_two_or_four_workers(self):
        for workers in (1, 2, 4):
            with self.subTest(workers=workers):
                self.rdir = self.root / "renders" / str(workers)
                self.rdir.mkdir()
                self.starts.clear()
                self.barrier = threading.Barrier(workers)
                measured = []

                def complete(pid):
                    self.assert_photo(pid)
                    measured.append(pid)

                self.assertEqual(self.render(complete, workers), {})
                self.assertEqual(measured, ["a", "b"])
                self.assertEqual(self.starts, Counter((e["id"], e["edit"]) for e in self.edits))

    def test_failed_edit_is_named_and_other_photos_finish(self):
        self.failed_edit = ("a", "2")
        measured = []
        errors = self.render(measured.append, 4)
        self.assertEqual(list(errors), [self.failed_edit])
        self.assertIn("test export failed", errors[self.failed_edit])
        self.assertEqual(measured, ["b"])
        self.assert_photo("b")
        self.assertEqual(self.starts, Counter((e["id"], e["edit"]) for e in self.edits))

    def test_stopped_run_resumes_without_exporting_completed_edits(self):
        def stop(pid):
            self.assertEqual(pid, "a")
            self.assert_photo(pid)
            raise InterruptedError("paused")

        with self.assertRaisesRegex(InterruptedError, "paused"):
            self.render(stop, 4)
        self.assertEqual(set(pid for pid, _ in self.starts), {"a"})
        # An interruption just before publishing a PNG can leave its inputs key behind.
        (self.rdir / "b").mkdir()
        (self.rdir / "b" / "0.inputs").write_text("interrupted")
        measured = []
        self.assertEqual(self.render(measured.append, 4), {})
        self.assertEqual(measured, ["a", "b"])
        self.assertEqual(self.starts, Counter((e["id"], e["edit"]) for e in self.edits))


class RenderMemory(unittest.TestCase):
    def test_worker_limit_with_low_memory_or_unknown_host(self):
        for gib, expected in ((0, 1), (11, 1), (12, 2), (13, 2), (14, 3), (16, 3), (17, 4), (18, 4), (20, 4)):
            with self.subTest(gib=gib), patch.object(gate, "available_memory", return_value=gib << 30):
                self.assertEqual(gate.render_workers(4), expected)
                self.assertEqual(gate.render_workers(2), min(2, expected))
        with patch.object(gate, "available_memory") as available:
            self.assertEqual(gate.render_workers(1), 1)
            available.assert_not_called()


class ReferenceSourceTests(unittest.TestCase):
    def test_private_selection_is_scoped_and_pinned(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            edits = {("photo", "exp+2"), ("photo", "def"), ("other", "exp+2")}
            self.assertEqual(reference_sources.load_sources(root, "fresh", edits), ({}, None))
            path = root / "fresh-reference-sources.tsv"
            header = "id\tedit\tsource\tversion\tsha256\tbase_sha256\n"
            row = f"photo\texp+2\tcapture-one\t16.6.6.9\t{'a' * 64}\t{'b' * 64}\n"
            path.write_text(header + row)
            sources, digest = reference_sources.load_sources(root, "fresh", edits)
            self.assertEqual(digest, gate.sha256_file(path))
            self.assertEqual(set(sources), {("photo", "exp+2")})
            source = sources["photo", "exp+2"]
            self.assertEqual(source.sha256, "a" * 64)
            self.assertEqual(source.base_sha256, "b" * 64)
            self.assertEqual(source.paths(root, "photo", "exp+2"), (
                root / "capture-one/16.6.6.9/photo/exp+2.tif",
                root / "capture-one/16.6.6.9/photo/def.tif",
            ))
            self.assertEqual(reference_sources.load_sources(root, "fresh-check", edits), ({}, None))
            for invalid in (row + row, row.replace("exp+2", "def"), row.replace("16.6.6.9", "../refs"),
                            row.replace("a" * 64, "z" * 64)):
                path.write_text(header + invalid)
                with self.assertRaises(ValueError):
                    reference_sources.load_sources(root, "fresh", edits)


class ReferenceSourceGuardTests(unittest.TestCase):
    def setUp(self):
        folder = self.enterContext(tempfile.TemporaryDirectory())
        self.root = Path(folder)
        (self.root / "refs").mkdir()
        self.photos = {"photo": {"id": "photo", "split": "val"}}
        edits = [{"id": "photo", "edit": edit, "cr_base": "def"} for edit in ("def", "exp+2")]
        self.enterContext(patch.object(logic, "load_set", return_value=(self.photos, edits)))
        self.enterContext(patch.object(logic, "check_set", return_value=[]))
        self.enterContext(patch.object(gate, "git", side_effect=["test-commit", ""]))
        self.cli = self.enterContext(patch.object(gate, "build_cli"))
        private = self.root / "capture-one/16.6.6.9/photo"
        private.mkdir(parents=True)
        target, neutral = private / "exp+2.tif", private / "def.tif"
        target.write_bytes(b"target")
        neutral.write_bytes(b"neutral")
        self.manifest = self.root / "val-reference-sources.tsv"
        self.manifest.write_text(
            "id\tedit\tsource\tversion\tsha256\tbase_sha256\n"
            f"photo\texp+2\tcapture-one\t16.6.6.9\t"
            f"{gate.sha256_file(target)}\t{gate.sha256_file(neutral)}\n"
        )
        self.target = target

    def assert_gate_exit(self, message, *args):
        with patch.object(sys, "argv", ["gate.py", "--refs", str(self.root), *args]):
            with self.assertRaisesRegex(SystemExit, message):
                gate.main()
        self.cli.assert_not_called()

    def test_sha256_mismatch(self):
        self.target.write_bytes(b"changed")
        self.assert_gate_exit(r"FAIL: reference sources: photo/exp\+2: capture-one exp\+2.tif SHA-256 mismatch",
                              "--photos", "photo")

    def test_manifest_differs_from_blessed_baseline(self):
        baseline = self.root / "baseline.json"
        baseline.write_text(json.dumps({"reference_sources_sha256": "a" * 64}))
        with (patch.object(logic, "baseline_path", return_value=baseline),
              patch.object(reference_sources, "check_srgb"),
              patch.object(gate, "verify_refs", return_value=[]),
              patch.object(gate, "fetch_raws", return_value=[])):
            self.assert_gate_exit("FAIL: val-reference-sources.tsv differs from the blessed baseline",
                                  "--photos", "photo")

    def test_holdout_rejects_even_an_empty_manifest(self):
        self.photos["photo"]["split"] = "hold1"
        (self.root / "hold1-reference-sources.tsv").touch()
        with patch.object(logic, "active_holdout", return_value="hold1"):
            self.assert_gate_exit("FAIL: reference sources: hold1-reference-sources.tsv is forbidden for holdouts",
                                  "--holdout", "--release", "v1")


class MissingDistances(unittest.TestCase):
    def test_shared_missing_maxima_warn_once(self):
        key = ("a", "wbc")
        summary = {"median": 0.1, "clip_pp": 0.0, "worst_window": None, "chg_worst_window": None}
        self.assertFalse(logic.parity(summary))
        self.assertEqual(logic.missing_distance_warnings({key: dict(summary)}, {key: summary}), [
            "a/wbc (current and baseline): missing worst_window, chg_worst_window (no valid unclipped windows)",
        ])

    def test_missing_pixel_distances_appear_in_report(self):
        key = ("a", "def")
        results = {key: {"median": None, "p95": None, "worst_window": None, "dL_bands": [None] * 10}}
        base = {key: {"median": 0.1, "p95": 0.2, "worst_window": 0.3, "clip_pp": 0.0}}
        warnings = logic.missing_distance_warnings(results, base)
        with tempfile.TemporaryDirectory() as folder:
            report = Path(folder) / "report.md"
            gate.write_report(report, {}, logic.PARTIAL, [], warnings, [], results, base, {"a": {"key": "mid", "tags": []}}, ["a"])
            self.assertEqual(report.read_text().count("a/def (current): missing median, p95 (no valid pixels)"), 1)

    def test_legacy_missing_distances_are_normalized(self):
        summary = {field: float("nan") for field in logic.PIXEL_DISTANCES + logic.WINDOW_MAXIMA}
        logic.normalize_distances(summary)
        self.assertTrue(all(value is None for value in summary.values()))
        json.dumps(summary, allow_nan=False)

    def test_holdout_cannot_pass_without_a_validation_median(self):
        results = {("a", "def"): {"median": 0.1, "p95": 0.2, "worst_window": 0.3, "clip_pp": 0.0}}
        base = {"renders": {"b/def": {"median": None, "p95": None}}}
        with tempfile.TemporaryDirectory() as folder:
            with patch.object(logic, "HOLDOUT_LOG", Path(folder) / "holdout.tsv"), patch.object(logic, "strata", return_value={}):
                verdict, failures, warnings, _ = gate.holdout_verdict({}, ["a"], results, base, "v1", "hold1", "commit")
        self.assertEqual(verdict, logic.FAIL)
        self.assertIn("no default median dE00", failures[0])
        self.assertEqual(warnings, ["b/def (baseline): missing median, p95 (no valid pixels)"])


class Detail(unittest.TestCase):
    def test_detail_baseline_covers_the_set(self):
        scores = json.loads(detail.BASELINE.read_text())["scores"]
        controls = {"stars/off", "stars/def", "c269/off", "c269/def"}
        self.assertEqual(scores.keys(), detail.PAIRS.keys() | controls)
        for name in detail.PAIRS:
            self.assertEqual(scores[name].keys(), {"nL", "nC", "nClo", "sF", "sFd", "sC", "ring", "false_mp"})
        self.assertEqual(detail.decide(scores, scores), [])

    def test_each_direction_and_boundary(self):
        for field, limit in detail.LIMITS.items():
            base = {"frame": {field: 1}}
            for delta in (limit, -2 * limit):
                self.assertFalse(detail.decide({"frame": {field: 1 + delta}}, base))
            self.assertTrue(detail.decide({"frame": {field: 1 + (2 * limit or 1)}}, base))
            for bad in ({}, {"frame": {}}, {"frame": {field: float("nan")}}):
                with self.assertRaises(ValueError):
                    detail.decide(bad, base)


class Series(unittest.TestCase):
    def test_zero_control_is_exact(self):
        series.verify_own("x", b"abc", b"abc")
        with self.assertRaisesRegex(ValueError, "changed rendered bytes"):
            series.verify_own("x", b"abc", b"abd")

    def test_ratchet_per_pair_and_statistic(self):
        base = {"a/top": [1.1, 2.5], "b/left": [0.1, 0.3]}
        self.assertEqual(series.decide(base, base), ([], 2))
        better = {"a/top": [1, 2], "b/left": [0, 0]}
        self.assertEqual(series.decide(better, base), ([], 0))
        self.assertEqual(series.decide({"a/top": [0.01, 0.10]}, {"a/top": [0, 0]}), ([], 0))
        worse = {"a/top": [1, 2.61], "b/left": [0.21, 0.2]}
        failures, misses = series.decide(worse, base)
        self.assertEqual(misses, 1)
        self.assertEqual(len(failures), 2)
        with self.assertRaises(ValueError):
            series.decide({"a/top": [1, 2]}, base)

    def test_windef4g_rounding_and_policy_boundary(self):
        key = "p580/nr/-0.3"
        base = {key: [0, 0], "p580/nr/-1": [0, 0]}
        for peak in (0.01, 0.10, 0.11):
            failures, _ = series.decide(base | {key: [0, peak]}, base)
            self.assertEqual(bool(failures), peak > 0.10)

    def test_step_per_direction(self):
        base = {"a/+1": [2, 2], "a/+0.3": [1.2, 1.2],
                "a/-1": [0.5, 0.5], "a/-0.3": [0.5, 0.5]}
        self.assertEqual(series.decide(base, base), ([], 1))
        failures, misses = series.decide(base | {"a/+1": [1.8, 2]}, base)
        self.assertEqual(misses, 2)
        self.assertEqual(len(failures), 1)
        self.assertIn("+0.3/step", failures[0])

    def test_a_decoder_change_needs_the_series_run(self):
        # SERGATE1 review: highlight reconstruction runs before the gate measures.
        import subprocess
        import tempfile
        with tempfile.TemporaryDirectory() as d:
            def git(*a):
                subprocess.run(["git", *a], cwd=d, check=True, capture_output=True)
            git("init", "-q")
            f = Path(d) / "crates/rawdecode/src/highlight_reconstruction.rs"
            f.parent.mkdir(parents=True)
            f.write_text("a")
            git("add", ".")
            git("-c", "user.email=t@t", "-c", "user.name=t", "commit", "-qm", "base")
            self.assertFalse(series.needed(d, "HEAD"))
            f.write_text("b")
            self.assertTrue(series.needed(d, "HEAD"))

    def test_a_series_bless_refuses_another_cli(self):
        # SERGATE1 review: a bless records HEAD as the source of the scores.
        import tempfile
        from unittest import mock
        import gate
        with tempfile.TemporaryDirectory() as d:
            argv = ["photo-gate", "--series", "--bless", "--cli", "/bin/true", "--refs", d]
            clean = mock.patch.object(gate, "git", side_effect=lambda *a, **k: "" if a[0] == "status" else "0" * 40)
            built = mock.patch.object(gate, "snapshot_cli", side_effect=AssertionError("CLI used"))
            with mock.patch.object(sys, "argv", argv), mock.patch("sys.stderr"), clean, built:
                with self.assertRaises(SystemExit) as e:
                    gate.main()
        self.assertEqual(e.exception.code, 2)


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
        """No lens mode, so the export applies the camera's lens correction as for a new RAW (CAMB1), and the
        gate's own luminance noise reduction, whatever a new edit starts with (NRDEF5); every other key is the
        editor's new-edit recipe."""
        repo = logic.HERE.parent.parent
        fixture = json.loads((repo / logic.NEW_EDIT_RECIPE).read_text())
        rec = logic.gate_recipe(repo)
        self.assertNotIn(logic.LENS_MODE_KEY, rec)
        fixture.pop(logic.LENS_MODE_KEY, None)
        self.assertEqual(rec["lumaNoiseReduction"], 15)
        fixture["lumaNoiseReduction"] = 15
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

    def test_window_regression_beyond_budget_warns(self):
        res = self.full()
        res[("p0", "def")] = summ(worse=[window(3.0, 5.1)])
        v, failures, f, _ = self.run_gate(res, self.full())
        self.assertEqual((v, failures), (logic.PASS, []))
        self.assertEqual(logic.decide(self.photos, self.ids, res, self.full(), strict=True)[0], logic.FAIL)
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
            return {"kind": kind, "area": area, "py": 1, "px": 2, "peak": 9.0, "excess": 5, "ref_clipped": clipped}
        res = self.full()
        res[("p2", "def")] = summ(spots=[spot(120)])
        self.assertEqual(self.run_gate(res, self.full())[0], logic.FAIL)
        for s in ([dict(spot(200), excess=0)], [spot(60)], [spot(400, clipped=True)], [spot(5000, kind="better")]):
            res[("p2", "def")] = summ(spots=s)
            v, f, w, _ = self.run_gate(res, self.full())
            self.assertEqual((v, f), (logic.PASS, []))
            self.assertEqual(len(w), 0 if s[0]["kind"] == "better" else 1)

    def test_edit_window_on_the_change_measure_is_named(self):
        res = self.full("exph")
        w = dict(window(3.0, 5.5), measure="change", grew=2.2)
        res[("p0", "exph")] = summ(worse=[w])
        v, failures, f, _ = self.run_gate(res, self.full("exph"))
        self.assertEqual((v, failures), (logic.PASS, []))
        self.assertEqual(logic.decide(self.photos, self.ids, res, self.full("exph"), strict=True)[0], logic.FAIL)
        self.assertIn("p0/exph: 1 whole change-measure window", f[0])

    def test_edit_window_counts_by_the_smaller_growth(self):
        # change measure +2.5, absolute only +1.9 (SHC2's h2_office208): not a regression
        res = self.full("exph")
        res[("p0", "exph")] = summ(worse=[dict(window(2.0, 4.5), measure="change", grew=1.9)])
        self.assertEqual(self.run_gate(res, self.full("exph"))[:2], (logic.PASS, []))

    def test_single_edit_median_drift_only_fails_in_strict_mode(self):
        base = self.full("exph", chg_median=1.0)
        res = self.full("exph", chg_median=1.0)
        res[("p1", "exph")] = summ(chg_median=2.2, median=2.2)          # TONEC1 v29's c193: broad drift
        v, failures, f, _ = self.run_gate(res, base)
        self.assertEqual((v, failures), (logic.PASS, []))
        self.assertEqual(logic.decide(self.photos, self.ids, res, base, strict=True)[0], logic.FAIL)
        self.assertIn("p1/exph: median", f[0])
        for chg, ab in ((2.2, 1.5), (1.5, 2.2), (0.5, 4.0)):            # one measure only: base image or compression
            res[("p1", "exph")] = summ(chg_median=chg, median=ab)
            self.assertEqual(self.run_gate(res, base)[:2], (logic.PASS, []), (chg, ab))

    def test_column_budgets_and_single_rank_crossing(self):
        for field in ("median", "chg_median"):
            base = self.full("exph", chg_median=1)
            self.assertEqual(self.run_gate(self.full("exph", **{field: 1.01}), base)[0], logic.PASS)
            res = self.full("exph", **{field: 1.011})
            self.assertEqual(self.run_gate(res, base)[0], logic.FAIL)
        self.assertEqual(self.run_gate(self.full(median=1.02), self.full())[0], logic.FAIL)
        base = self.full()
        for i in self.ids[:6]:
            base[i, "def"]["median"] = 3
        res = base | {(self.ids[-1], "def"): summ(median=4)}
        self.assertEqual(self.run_gate(res, base)[0], logic.PASS)
        self.assertTrue(self.run_gate(res, base)[2])

    def test_default_column_fault_on_both_frozen_sets(self):
        photos, _ = logic.load_set()
        for split in logic.GATED_SPLITS:
            ids = [i for i, p in photos.items() if p["split"] == split]
            rows = json.loads(logic.baseline_path(split).read_text())["renders"]
            base = {(i, "def"): summ(median=rows[i + "/def"]["median"]) for i in ids}
            worse = {k: summ(median=v["median"] + .1) for k, v in base.items()}
            one = next(iter(worse))
            verdict, _, warnings, _ = logic.decide(photos, ids, base | {one: worse[one]}, base)
            self.assertEqual(verdict, logic.PASS)
            self.assertTrue(warnings)
            self.assertEqual(logic.decide(photos, ids, worse, base)[0], logic.FAIL)

    def test_default_render_one_photo_warns(self):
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

    def test_moved_geometry_names_how_it_was_registered(self):
        res = self.full()
        sim = {"scale": 1.0945, "rotation": 0.0, "shift": [-56.7, -37.8], "corner_px": 68.2, "inliers": 900}
        res[("p5", "def")] = summ(geometry_moved=1.11, geometry_chain=dict(sim, used=True, residual_px=0.09))
        res[("p6", "def")] = summ(geometry_moved=0.8, geometry_chain={"used": False, "scale": 1.0, "rotation": 0.0,
                                                                      "shift": [0.4, 0.0], "corner_px": 0.4,
                                                                      "reason": "similarity within 1.0 px of identity"})
        v, f, w, _ = self.run_gate(res, self.full())
        self.assertEqual((v, f), (logic.PASS, []))
        self.assertIn("p5/def geometry moved by 1.11 px against the baseline; registered through the baseline's "
                      "registration and the measured geometry (scale 1.0945, rotation 0.000 deg, shift (-56.7, -37.8) "
                      "px, residual 0.09 px)", w)
        self.assertIn("p6/def geometry moved by 0.80 px against the baseline; registered to Camera Raw on its own "
                      "(similarity within 1.0 px of identity; scale 1.0000, rotation 0.000 deg, shift (0.4, 0.0) px)", w)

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


# Edits in edits.tsv whose baseline renders are not blessed yet (CLDGATE1: the references and rows came from a host
# without the gate's renders). `gate.py` fails every compared run on them ("bless the set first") until the next
# `--bless` (and `--split chk --bless`) on the gate's host; that commit empties this set, and the two coverage
# tests below then demand the full baseline again.
UNBLESSED_EDITS: set[str] = set()


class Fresh(unittest.TestCase):
    def test_fresh_baselines_cover_disjoint_photos_and_all_edits(self):
        public, edits = logic.load_set()
        expected = {e["edit"] for e in edits if public[e["id"]]["split"] == "val"}
        seen = set(public)
        for split, count in logic.FRESH_SPLITS.items():
            baseline = json.loads(logic.baseline_path(split).read_text())
            self.assertEqual((baseline["set_sha256"], baseline["edits_sha256"]), logic.FRESH_HASHES)
            keys = set(baseline["renders"])
            ids = {key.split("/")[0] for key in keys}
            self.assertEqual(len(ids), count)
            self.assertFalse(ids & seen)
            self.assertEqual(keys, {f"{pid}/{edit}" for pid in ids for edit in expected})
            seen.update(ids)

    def test_two_in_small_band_both_must_register(self):
        photos = {i: photo(i, split="fresh-check") for i in ("a", "b")}
        results = {(i, "def"): summ() for i in photos}
        self.assertEqual(logic.decide(photos, photos, results, results)[0], logic.PASS)
        bad = results | {("a", "def"): summ(unregistered=0.1)}
        self.assertEqual(logic.decide(photos, photos, bad, results)[0], logic.FAIL)

    def test_camera_limit_and_disjoint_splits(self):
        photos = {i: dict(photo(i, camera="m/c", split="fresh"), raw_sha256=i * 64) for i in "abc"}
        edits = [{"id": i, "edit": "def", "ref_sha256": "0" * 64} for i in photos]
        self.assertEqual(logic.check_set(photos, edits, []), [
            "m/c: at most two fresh photos, both in the same split"])
        photos["c"]["camera"] = "m/d"
        self.assertEqual(logic.check_set(photos, edits, []), [])
        photos["b"]["split"] = "fresh-check"
        self.assertTrue(any("same split" in m for m in logic.check_set(photos, edits, [])))
        photos["c"]["raw_sha256"] = photos["a"]["raw_sha256"]
        self.assertTrue(any("duplicate RAW" in m for m in logic.check_set(photos, edits, [])))

    def test_missing_private_raw_never_requests_a_download(self):
        row = dict(photo("f01", split="fresh"), raw_path="f01.raf")
        with tempfile.TemporaryDirectory() as tmp, patch("urllib.request.urlopen") as download:
            self.assertIn("missing private RAW", gate.fetch_raws(Path(tmp), [row])[0])
            download.assert_not_called()

    def test_changed_private_manifest_rejected_before_loading(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp) / "fresh"
            folder.mkdir()
            for name in ("set.tsv", "edits.tsv"):
                (folder / name).write_text("changed")
            with patch.object(sys, "argv", ["gate", "--refs", tmp, "--split", "fresh", "--check-set"]):
                with self.assertRaisesRegex(SystemExit, "checksum mismatch"):
                    gate.main()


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
        want = {f"{e['id']}/{e['edit']}" for e in edits if photos[e["id"]]["split"] == "val" and e["edit"] not in UNBLESSED_EDITS}
        self.assertEqual(want, set(base["renders"]))

    def test_check_split_baseline_covers_the_check_split(self):
        p = logic.baseline_path("chk")
        if not p.exists():
            self.skipTest("no check-split baseline yet")
        photos, edits = logic.load_set()
        want = {f"{e['id']}/{e['edit']}" for e in edits if photos[e["id"]]["split"] == "chk" and e["edit"] not in UNBLESSED_EDITS}
        self.assertEqual(want, set(json.loads(p.read_text())["renders"]))

    def test_check_split_shares_no_camera_with_val_or_holdouts(self):
        """The fit guard's photos are of other camera models (one per model over the whole set)."""
        photos, _ = logic.load_set()
        chk = [p for p in photos.values() if p["split"] == "chk"]
        self.assertGreaterEqual(len(chk), 30)
        others = {p["camera"] for p in photos.values() if p["split"] != "chk"}
        self.assertFalse(others & {p["camera"] for p in chk})

    def test_an_edit_names_a_known_camera_raw_base(self):
        photos = {"a": photo("a")}
        edits = [{"id": "a", "edit": "def", "ref_sha256": "0" * 64},
                 {"id": "a", "edit": "sh+100", "ref_sha256": "0" * 64, "cr_base": "def_x"}]
        self.assertTrue(any("not in bases.tsv" in p for p in logic.check_set(photos, edits, bases=[])))
        self.assertEqual([], [p for p in logic.check_set(photos, edits, bases=[{"id": "a", "name": "def_x"}])
                              if "bases" in p or "base reference" in p])

    def test_every_single_slider_edit_has_its_batch_default(self):
        photos, edits = logic.load_set()
        bases = {(b["id"], b["name"]) for b in logic.load_bases()}
        for e in edits:
            if e["cr_base"] != "def":
                self.assertIn((e["id"], e["cr_base"]), bases)


class Mess1Rules(unittest.TestCase):
    """MESS1: clipping by kind, Halo90 and the portrait family."""

    def setUp(self):
        self.photos = {f"p{i}": photo(f"p{i}", key=("low", "mid", "high")[i % 3]) for i in range(12)}
        self.ids = sorted(self.photos)

    def gate(self, res, base):
        return logic.decide(self.photos, self.ids, res, base)

    def full(self, edit="sh+100", **kw):
        return {(i, edit): summ(**kw) for i in self.ids}

    def test_partial_clipping_growth_fails_even_when_the_total_stays(self):
        """A shift from white to a colour cast keeps the total clipping (old rule) but grows the partial kind."""
        base = self.full(clipn_more=1.0, clipp_more=0.0)
        res = self.full(clipn_more=1.0, clipp_more=0.0)
        res[("p0", "sh+100")] = summ(clipn_more=0.0, clipp_more=1.0)
        v, f, _, _ = self.gate(res, base)
        self.assertEqual(v, logic.FAIL)
        self.assertIn("partial", f[0])

    def test_clipping_kinds_within_budget_pass(self):
        base = self.full(clipn_more=1.0, clipp_more=0.2)
        res = self.full(clipn_more=1.4, clipp_more=0.6)
        self.assertEqual(self.gate(res, base)[0], logic.PASS)

    def test_a_baseline_without_the_new_fields_is_not_judged(self):
        res = self.full(clipp_more=5.0, halo=3.0, halo_cr=1.0)
        self.assertEqual(self.gate(res, self.full())[0], logic.PASS)

    def test_halo_growth_above_camera_raw_fails(self):
        base = self.full(halo=1.0, halo_cr=1.2)
        res = self.full(halo=1.0, halo_cr=1.2)
        res[("p3", "sh+100")] = summ(halo=1.8, halo_cr=1.2)
        v, f, _, _ = self.gate(res, base)
        self.assertEqual(v, logic.FAIL)
        self.assertIn("Halo90", f[0])

    def test_halo_growth_below_camera_raws_passes(self):
        base = self.full(halo=0.5, halo_cr=2.0)
        res = self.full(halo=0.5, halo_cr=2.0)
        res[("p3", "sh+100")] = summ(halo=1.4, halo_cr=2.0)
        self.assertEqual(self.gate(res, base)[0], logic.PASS)

    def test_median_halo_drift_fails_the_edit(self):
        base = self.full(halo=1.0, halo_cr=1.0)
        res = self.full(halo=1.3, halo_cr=1.0)
        v, f, _, _ = self.gate(res, base)
        self.assertEqual(v, logic.FAIL)
        self.assertTrue(any(x.startswith("edit sh+100: median Halo90") for x in f))

    def test_halo_closing_on_camera_raws_passes(self):
        # Clarity: our band weaker than Camera Raw's; reaching it exactly is a gain, not a median drift
        base = self.full(halo=0.5, halo_cr=2.0)
        res = self.full(halo=2.0, halo_cr=2.0)
        self.assertEqual(self.gate(res, base)[0], logic.PASS)

    def test_halo_median_counts_each_photos_excess_above_camera_raw(self):
        # half the photos stay well below Camera Raw, half climb above it: the median of the floored excess grows
        base = {k: summ(halo=1.5 if i % 2 else 2.01, halo_cr=2.0) for i, k in enumerate(self.full())}
        res = {k: summ(halo=1.5 if i % 2 else 2.4, halo_cr=2.0) for i, k in enumerate(self.full())}
        v, f, _, _ = self.gate(res, base)
        self.assertEqual(v, logic.FAIL)
        self.assertTrue(any(x.startswith("edit sh+100: median Halo90") for x in f))

    def test_a_run_with_a_baseline_but_no_comparisons_fails(self):
        res = self.full()
        v, f, _, _ = logic.decide(self.photos, self.ids, res, {}, compared=True)
        self.assertEqual(v, logic.FAIL)
        self.assertTrue(any("have no baseline" in x for x in f))

    def test_portrait_blessed_but_not_measured_fails(self):
        import portrait
        m = {"band": 0.6, "sleeve": 7.0, "face": 45.0, "hair": 1.5, "head": 3.0, "chest": 3.0}
        base = {"shc1/sh+100": {"ours": m, "cr": m}, "shc1/def": {"ours": m, "cr": m}}
        f = portrait.decide({"shc1/def": {"ours": m, "cr": m}}, base)[0]
        self.assertEqual(len(f), 1)
        self.assertIn("shc1/sh+100", f[0])

    def test_portrait_band_and_coarse_contrast(self):
        import portrait
        m = {"band": 0.6, "sleeve": 7.0, "face": 45.0, "hair": 1.5, "head": 3.0, "chest": 3.0}
        cr = {"band": 0.0, "sleeve": 18.8, "face": 44.4, "hair": 2.9, "head": 4.2, "chest": 4.2}
        base = {"shc1/sh+100": {"ours": m, "cr": cr}}
        self.assertEqual(portrait.decide({"shc1/sh+100": {"ours": dict(m), "cr": cr}}, base)[0], [])
        worse = dict(m, band=1.0, hair=1.2, sleeve=4.0)
        f = portrait.decide({"shc1/sh+100": {"ours": worse, "cr": cr}}, base)[0]
        self.assertEqual(len(f), 3)
        self.assertTrue(any("band" in x for x in f) and any("hair" in x for x in f) and any("sleeve" in x for x in f))


class DirectedRules(unittest.TestCase):
    """MESSBAU1: saturated colours getting paler and black borders growing, against the baseline."""

    def setUp(self):
        self.photos = {f"p{i}": photo(f"p{i}", key=("low", "mid", "high")[i % 3]) for i in range(12)}
        self.ids = sorted(self.photos)

    def gate(self, res, base):
        return logic.decide(self.photos, self.ids, res, base)

    def full(self, edit="def", **kw):
        return {(i, edit): summ(**kw) for i in self.ids}

    def test_a_photo_whose_saturated_colours_get_paler_fails(self):
        base = self.full(chroma_sat=0.96)
        res = self.full(chroma_sat=0.96)
        res[("p0", "def")] = summ(chroma_sat=0.91)
        v, f, _, _ = self.gate(res, base)
        self.assertEqual(v, logic.FAIL)
        self.assertIn("saturated colours paler", f[0])

    def test_paler_but_still_at_camera_raw_or_within_budget_passes(self):
        base = self.full(chroma_sat=1.06)
        res = self.full(chroma_sat=1.06)
        res[("p0", "def")] = summ(chroma_sat=1.00)       # fell 0.06 onto Camera Raw's chroma: a gain, not a loss
        res[("p1", "def")] = summ(chroma_sat=1.04)       # fell 0.02: within the budget
        self.assertEqual(self.gate(res, base)[0], logic.PASS)

    def test_an_edit_counts_the_smaller_fall_of_both_measures(self):
        base = self.full("vib", chroma_sat=0.96, chg_chroma_sat=0.98)
        res = self.full("vib", chroma_sat=0.96, chg_chroma_sat=0.98)
        # the default render got paler (absolute fell), the edit's own change did not: not the edit's fault
        res[("p0", "vib")] = summ(chroma_sat=0.90, chg_chroma_sat=0.98)
        self.assertEqual(self.gate(res, base)[0], logic.PASS)
        res[("p0", "vib")] = summ(chroma_sat=0.90, chg_chroma_sat=0.92)
        v, f, _, _ = self.gate(res, base)
        self.assertEqual(v, logic.FAIL)
        self.assertIn("smaller growth", f[0])

    def test_a_small_fall_on_most_photos_fails_the_edit(self):
        base = self.full(chroma_sat=0.97)
        res = self.full(chroma_sat=0.955)
        v, f, _, _ = self.gate(res, base)
        self.assertEqual(v, logic.FAIL)
        self.assertTrue(any(x.startswith("edit def: saturated colours paler on most photos") for x in f))
        # the same fall where our colours stay above Camera Raw's is no loss
        self.assertEqual(self.gate(self.full(chroma_sat=1.035), self.full(chroma_sat=1.05))[0], logic.PASS)

    def test_oversaturated_photos_moving_to_camera_raw_are_no_loss(self):
        # review r1: half the photos too colourful and corrected onto Camera Raw, the rest unchanged below it
        base = {k: summ(chroma_sat=1.10 if i % 2 else 0.95) for i, k in enumerate(self.full())}
        res = {k: summ(chroma_sat=1.00 if i % 2 else 0.95) for i, k in enumerate(self.full())}
        self.assertEqual(self.gate(res, base)[0], logic.PASS)

    def test_unregistered_photos_do_not_add_up_to_an_edit_failure(self):
        # review r1: the only photos with saturated colours failed their registration: warnings, not an edit failure
        base, res = self.full(), self.full()
        for p in ("p0", "p1"):
            base[(p, "def")] = summ(chroma_sat=0.96)
            res[(p, "def")] = summ(chroma_sat=0.90, unregistered=0.3)
        v, f, w, _ = self.gate(res, base)
        self.assertEqual(f, [])
        self.assertEqual(len([x for x in w if "saturated colours paler" in x]), 2)

    def test_black_border_growth_beyond_camera_raws_fails(self):
        base = self.full(black_edge=0.0, black_edge_cr=0.0)
        res = self.full(black_edge=0.0, black_edge_cr=0.0)
        res[("p2", "def")] = summ(black_edge=2.7, black_edge_cr=0.0, unregistered=0.3)
        v, f, _, _ = self.gate(res, base)
        self.assertEqual(v, logic.FAIL)   # framing does not depend on the registration: an unregistered photo fails too
        self.assertTrue(any("pure black border" in x for x in f))

    def test_black_border_camera_raw_shares_passes(self):
        base = self.full(black_edge=0.2, black_edge_cr=3.0)     # a night sky reaching the frame's edge in both
        res = self.full(black_edge=0.2, black_edge_cr=3.0)
        res[("p2", "def")] = summ(black_edge=2.9, black_edge_cr=3.0)
        self.assertEqual(self.gate(res, base)[0], logic.PASS)
        # near-black shadows of a dark scene crossing L* 0.5 by a small tone change: within the budget
        res[("p2", "def")] = summ(black_edge=1.2, black_edge_cr=0.0)
        self.assertEqual(self.gate(res, self.full(black_edge=0.0, black_edge_cr=0.0))[0], logic.PASS)

    def test_a_baseline_without_the_directed_fields_is_not_judged(self):
        res = self.full(chroma_sat=0.5, black_edge=9.0, black_edge_cr=0.0)
        self.assertEqual(self.gate(res, self.full())[0], logic.PASS)


if __name__ == "__main__":
    unittest.main(verbosity=1)
