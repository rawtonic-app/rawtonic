"""Tests of the speed gate's decisions with made-up numbers (standard library only; run by scripts/check.sh)."""
import argparse
import contextlib
import hashlib
import json
import random
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]
import changed_scope  # noqa: E402
import exports  # noqa: E402
import gate  # noqa: E402
import logic  # noqa: E402
import probe  # noqa: E402
import session  # noqa: E402


def perf(**record):
    return "[PERF] " + json.dumps(record)


def drag_log(start=1000.0, moves=60, frame=20.0, gpu=15.0, settle=30.0, photo_after=None):
    """The app log of one drag of a second: frames one after the other, then the settled frame."""
    lines, t, end = [], start + 5, start + 1000
    while t < end:
        lines += [f"x [gpu-span] {t + 1}|{t + 1 + gpu}", f"x [gpu-span] {t + 2}|{t + gpu / 2}",
                  perf(stage="display_present", epoch_ms=t + frame - 1),
                  perf(stage="preview_job", start_epoch_ms=t, end_epoch_ms=t + frame, interactive=True, ok=True)]
        t += frame
    lines.append(perf(stage="pointer_session", mask_type="slider", start_epoch_ms=start, end_epoch_ms=end, moves=moves))
    if photo_after is not None:
        lines.append(perf(stage="photo_selected", at_epoch_ms=end + photo_after))
    begin = max(t, end + (photo_after or 0))
    lines += [perf(stage="preview_job", start_epoch_ms=begin, end_epoch_ms=begin + settle, interactive=False, ok=True),
              perf(stage="display_frame_bound", epoch_ms=begin + settle),
              perf(stage="display_present", epoch_ms=begin + settle)]
    return lines


DRAG = [{"kind": "drag", "cell": "c", "measured": True, "count": 1}]


def turns(reference, candidate, name="gpu", spread=0.01, per_turn=3, blocks=2, cell="c"):
    rnd = random.Random(7)
    return [{"side": side, "samples": [(cell, name, value * rnd.gauss(1, spread)) for _ in range(per_turn)]}
            for _ in range(blocks) for side, value in
            zip(gate.BLOCK, (reference, candidate, candidate, reference), strict=True)]


def outcome(rows, expected=(("c", "gpu"),)):
    return logic.verdict(rows, list(expected))[0]


class MeasureTests(unittest.TestCase):
    def test_a_drag(self):
        got = {m: v for _, m, v in logic.measure(DRAG, logic.Log(drag_log()))}
        self.assertEqual(set(got), {"gpu", "pace", "first", "release", "thumbnail", "gap"})
        self.assertAlmostEqual(got["gpu"], 15, delta=0.5)   # the second, overlapping buffer counts once
        self.assertAlmostEqual(got["pace"], 20)
        self.assertAlmostEqual(got["first"], 24)
        self.assertAlmostEqual(got["gap"], 20)

    def test_the_release_does_not_depend_on_the_moment_within_a_frame(self):
        waits = []
        for shift in range(0, 200, 20):
            last = (900.0 - shift, 1100.0 - shift)   # a 200 ms frame, met at another point each time
            shown = max(last[1], 1000) + 30
            waits.append(logic.release_wait(1000.0, shown, last))
        self.assertEqual({w for w in waits if w != 30}, {130.0})
        self.assertEqual(logic.release_wait(1000.0, 1030.0, (900.0, 990.0)), 30)

    def test_nothing_unusable_is_measured(self):
        good = drag_log()
        hidden = [*good, perf(stage="display_present_missed", epoch_ms=1500)]
        stalled = [line for line in good if "display_present" not in line]
        no_probe = [line for line in good if "gpu-span" not in line]
        no_settle = [line for line in good if '"interactive": false' not in line]
        for lines in (hidden, stalled, no_probe, no_settle, drag_log(moves=20), drag_log(frame=400.0), [], good + good):
            with self.assertRaises(logic.Invalid):
                logic.measure(DRAG, logic.Log(lines))

    def test_next_slider_and_photo_switch(self):
        second = drag_log(start=2010.0, frame=40.0)
        events = [{"kind": "next", "cell": "a > b", "measured": True, "count": 2}]
        self.assertEqual(logic.measure(events, logic.Log(drag_log() + second)), [("a > b", "next", 44.0)])
        events = [{"kind": "switch", "cell": "p > q", "measured": True, "count": 1}]
        (_, name, wait), = logic.measure(events, logic.Log(drag_log(photo_after=8, settle=50)))
        self.assertEqual((name, wait), ("switch", 50.0))
        with self.assertRaises(logic.Invalid):
            logic.measure(events, logic.Log(drag_log()))   # no photo was selected
        warm = [{**events[0], "measured": False}]
        self.assertEqual(logic.measure(warm, logic.Log(drag_log(photo_after=8))), [])


class VerdictTests(unittest.TestCase):
    def test_same_build_passes(self):
        self.assertEqual(outcome(logic.compare(turns(20, 20))), "pass")

    def test_frame_limit_needs_ten_percent_and_three_ms(self):
        for reference, candidate, want in ((20, 22.5, "pass"), (20, 23.6, "fail"),    # 12 % but 2.5 ms; 18 % and 3.6 ms
                                           (100, 108, "pass"), (100, 114, "fail"), (20, 12, "pass")):
            with self.subTest((reference, candidate)):
                rows = logic.compare(turns(reference, candidate, spread=0.005))
                self.assertEqual(outcome(rows), want)

    def test_wait_limits(self):
        for name in ("first", "release", "next", "switch"):
            with self.subTest(name):
                self.assertEqual(outcome(logic.compare(turns(13, 110, name)), [("c", name)]), "fail")
                self.assertEqual(outcome(logic.compare(turns(13, 37, name)), [("c", name)]), "pass")
                self.assertEqual(outcome(logic.compare(turns(13, 39, name)), [("c", name)]), "fail")

    def test_a_change_within_the_control_scatter_is_not_over(self):
        def row(reference, candidate):
            sides = [("reference", reference[0]), ("candidate", candidate[0]), ("candidate", candidate[1]),
                     ("reference", reference[1])]
            return logic.compare([{"side": s, "samples": [("c", "first", v)]} for s, v in sides])[0]
        self.assertEqual(row((100, 101), (140, 141))["state"], "over")
        self.assertEqual(row((80, 120), (100, 160))["state"], "unclear")   # +30 ms, scatter far above it
        self.assertEqual(row((100, 104), (102, 108))["state"], "ok")
        # Noisy, but so much faster that no slowdown can hide in it.
        self.assertEqual(row((480, 500), (170, 190))["state"], "ok")

    def test_a_noisy_row_is_no_pass(self):
        rows = logic.compare(turns(200, 200, spread=0.3))
        self.assertEqual(rows[0]["state"], "unclear")
        self.assertEqual(outcome(rows), "invalid")
        self.assertEqual(logic.undecided(rows), {"c"})
        self.assertEqual(logic.undecided(logic.compare(turns(20, 20))), set())

    def test_missing_is_no_pass(self):
        rows = logic.compare(turns(20, 20))
        self.assertEqual(outcome(rows, [("c", "gpu"), ("d", "gpu")]), "invalid")
        self.assertEqual(outcome([], []), "invalid")
        self.assertEqual(outcome(logic.compare(turns(20, 20, blocks=1)[:3])), "invalid")
        # A regression beside a missing cell is still no usable result.
        self.assertEqual(outcome(logic.compare(turns(20, 30)), [("c", "gpu"), ("d", "gpu")]), "invalid")

    def test_there_and_back_may_cost_differently(self):
        both = turns(18, 18)
        for turn in both:   # as Sharpening does: 18 ms there, 16.5 ms back
            turn["samples"] = [(c, m, v * f) for (c, m, v), f in zip(turn["samples"], (1, 0.92, 1), strict=True)]
        self.assertEqual(outcome(logic.compare(both)), "pass")
        both[1]["samples"].pop()
        with self.assertRaises(logic.Invalid):
            logic.compare(both)

    def test_the_longest_gap_has_no_limit(self):
        rows = logic.compare(turns(20, 90, "gap"))
        self.assertEqual(rows[0]["state"], "note")
        self.assertIn("longest gap", logic.table(rows))

    def test_the_limits(self):
        self.assertEqual((logic.FRAME_SHARE, logic.FRAME_MS, logic.WAIT_MS), (0.10, 3.0, 25.0))   # Niels, 2026-12-22
        self.assertEqual(gate.REFERENCE, "v0.1.0-beta.4")


class GateTests(unittest.TestCase):
    def test_matrix(self):
        for name, matrix in gate.MATRIX.items():
            steps = gate.cell_plan(matrix)
            want = gate.expected(steps)
            self.assertEqual(len(want), len(set(want)))
            self.assertTrue({m for _, m in want} >= {"gpu", "first", "release", "next", "switch"}, name)
            for window, _, _, sliders, _, _ in matrix:
                self.assertIn(window, session.WINDOWS)
                self.assertTrue(set(sliders) <= set(session.SLIDERS))
            one = next(c for c, m in want if m == "switch")
            again = gate.cell_plan(matrix, {one})
            self.assertEqual([t[0] for s in again for t in s[3]], ["switch"])
        full = {c for c, _ in gate.expected(gate.cell_plan(gate.FULL))}
        self.assertTrue({c for c, _ in gate.expected(gate.cell_plan(gate.MERGE))} <= full)

    def test_the_short_run_never_opens_the_large_window(self):
        """A display that shows only the small window can make the short run; the release run needs the large one."""
        for name, windows in (("merge", ["small"]), ("full", ["large"])):
            opened = []

            class Launch:
                def __init__(self, *_):
                    pass

                def start(self, window):
                    opened.append(window)
                    raise logic.Invalid("only the window counts here")

                def stop(self):
                    pass

            with self.subTest(name), tempfile.TemporaryDirectory() as folder, patch.object(session, "Session", Launch), \
                    patch.object(gate, "photos", lambda: []), patch.object(gate.subprocess, "run") as ran:
                ran.return_value.returncode = 0
                run = gate.Run(argparse.Namespace(matrix=name), {"reference": Path(folder)}, Path(folder))
                with self.assertRaises(logic.Invalid):
                    run.prepare("reference", gate.cell_plan(gate.MATRIX[name]))
                self.assertEqual(opened, windows)
            measured = {window for window, *_ in gate.MATRIX[name]}
            self.assertEqual(measured, {"small"} if name == "merge" else {"small", "large"})

    def test_a_window_that_does_not_fit_is_no_measurement(self):
        run = session.Session.__new__(session.Session)
        run.window = "small"
        for width, height, scale in ((1440, 868, 2), (1440, 900, 1), (1280, 900, 2)):
            info = {"width": width, "height": height, "scale": scale, "focused": True}
            run.qa = type("Qa", (), {"call": lambda self, _, info=info: info})()
            with self.subTest(info), self.assertRaises(logic.Invalid):
                run.check_window()
        run.qa = type("Qa", (), {"call": lambda self, _: {"width": 1440, "height": 900, "scale": 2, "focused": True}})()
        run.check_window()

    def test_probe_fits_the_vendored_file_once(self):
        source = (gate.ROOT / probe.DIAGNOSTICS).read_text()
        done = probe.patched(source)
        self.assertIn("speed_watch(raw);", done)
        for bad in (done, "other"):
            with self.assertRaises(ValueError):
                probe.patched(bad)

    def test_range_sequence_is_never_used(self):
        for name in ("session.py", "gate.py"):
            self.assertIsNone(re.search(r"call\(\s*[\"']ui\.range_sequence", (HERE / name).read_text()))

    def test_a_yes_names_its_value_and_reason(self):
        lines = (gate.HERE / "accepted.tsv").read_text().splitlines()
        for tag, cell, measure, change, reason in (x.split("	") for x in lines if x and not x.startswith("#")):
            self.assertTrue(tag.startswith("v") and measure in logic.LIMITS and float(change) and reason.strip(), cell)
            self.assertIn((cell, measure), gate.expected(gate.cell_plan(gate.FULL)))

    def test_the_switch_is_the_new_photo(self):
        """Neither the old photo's refused frame nor a later render of the new one; its first may carry a sequence."""
        for sequence in (None, 47):
            lines = [perf(stage="photo_selected", at_epoch_ms=1000),
                     perf(stage="preview_job", start_epoch_ms=1002, end_epoch_ms=1027, interactive=False, sequence=46),
                     perf(stage="display_present", epoch_ms=1020),
                     perf(stage="preview_job", start_epoch_ms=1027, end_epoch_ms=1188, interactive=False,
                          sequence=sequence),
                     perf(stage="display_frame_bound", epoch_ms=1186), perf(stage="display_present", epoch_ms=1187),
                     perf(stage="preview_job", start_epoch_ms=1944, end_epoch_ms=2005, interactive=False, sequence=None),
                     perf(stage="display_frame_bound", epoch_ms=2004), perf(stage="display_present", epoch_ms=2004)]
            self.assertEqual(logic.switch_wait(logic.Log(lines), 990, 3000), 187)

    def test_every_drag_is_taken_back(self):
        """Also in the warm-up (no measured repeat): the edit of the photographs must stay what it was."""
        class Page(session.Session):
            def __init__(self):
                self.value, self.events, self.shown = {"a": 0, "b": 0}, [], "a"
            guard = lambda self: None
            tab = lambda self, name: None
            tile = lambda self, photo: photo
            path = lambda self: self.shown
            def plan(self, sid, back, turn):
                return sid, 0, -1 if back else 1
            def done(self, kind, cell, measured, count, pause=0):
                self.events.append((cell, measured))
            @property
            def qa(self):
                return self
            def call(self, name, params):
                if name == "ui.drag":
                    self.value[self.shown] += params
                else:
                    self.shown = params["name"]

        for repeats in (0, 1, 3):
            page = Page()
            with patch.object(session.time, "sleep"):
                page.switch(("go", "return"), "a", "b", repeats)
            self.assertEqual(page.value, {"a": 0, "b": 0})
            self.assertEqual([c for c, measured in page.events if measured], ["go", "return"] * repeats)

    def test_a_drag_as_the_thumbnail_is_saved(self):
        log = logic.Log([])
        log.thumbnails = [(100.0, 150.0), (1900.0, 1901.0), (1901.0, 2070.0)]
        logic.begun_while_saving(log, 1000.0, 1912.0)
        for press in (1500.0, 2100.0):
            with self.assertRaises(logic.Invalid):
                logic.begun_while_saving(log, 1000.0, press)


class RecordTests(unittest.TestCase):
    """What a run leaves for --passed, which ship.sh and release.sh ask."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.dir = Path(folder.name)

    def judge(self, result, matrix="merge", **options):
        """The exit code of a run that measures this candidate against 20 ms, or ends with this error."""
        args = argparse.Namespace(**{"candidate": "c" * 40, "reference": None, "matrix": matrix, "cells": "",
                                     "blocks": None, "exports_only": False, **options})

        def measure(_, accepted):
            if isinstance(result, Exception):
                raise result
            return logic.compare(result), [("c", "gpu")]

        with self.host(), patch.object(gate.Run, "measure", measure), patch.object(gate, "say"), \
                patch("builtins.print"), patch.object(gate.time, "strftime", lambda _: str(len(list(self.dir.iterdir())))):
            return gate.judge(args)

    def host(self):
        """Commits are named by themselves; nothing is built, fetched or launched."""
        stack = contextlib.ExitStack()
        stack.enter_context(patch.dict(gate.os.environ, {"RAWTONIC_BUILD_LOCK": "locked"}))
        stack.enter_context(patch.object(exports, "measure", lambda cell, *_: logic.export_row(cell, [100]*3, [100]*3)))
        stack.enter_context(patch.multiple(
            gate, needs=lambda _: (True, False), host=contextlib.nullcontext, cannot_run=lambda: "", enough_space=lambda: None, photos=lambda: [], build=lambda sha: self.dir, runs=lambda: self.dir,
            approved=lambda _: {}, stamp_file=lambda sha: self.dir / "stamps" / f"{sha}.json",
            git=lambda *a: "{}" if a[0] == "show" else a[-1].replace("^{commit}", "")))
        return stack

    def passed(self, full=False):
        with self.host():
            return gate.recorded("c" * 40, full)[0] is not None

    def test_a_failed_rerun_takes_an_earlier_pass_back(self):
        good, slow = turns(20, 20), turns(20, 30)
        for first in ("merge", "full"):
            for second, options in (("merge", {}), ("full", {}), ("merge", {"cells": "c"}), ("merge", {"blocks": 2})):
                with self.subTest(first=first, second=second, **options):
                    self.assertEqual(self.judge(good, first), 0)
                    self.assertEqual((self.passed(), self.passed(full=True)), (True, first == "full"))
                    self.assertEqual(self.judge(slow, second, **options), 1)
                    self.assertEqual((self.passed(), self.passed(full=True)), (False, False))
        with self.host():
            self.assertIn("newest speed gate run of ccccccccc failed", gate.recorded("c" * 40)[1])
            with patch.object(gate, "approved", lambda _: {("c", "gpu"): 99.0}):   # a yes given later needs a new run
                self.assertIsNone(gate.recorded("c" * 40)[0])
        self.assertEqual(self.judge(good), 0)
        self.assertTrue(self.passed())

    def test_a_run_without_a_result_changes_nothing(self):
        noisy = turns(200, 200, spread=0.3)
        for before, passes in ((turns(20, 20), True), (turns(20, 30), False)):
            self.judge(before, "full")
            self.assertEqual(self.judge(noisy, "full"), 2)
            self.assertEqual(self.passed(full=True), passes)
            for error in (session.UserActive("someone uses this Mac"), logic.Invalid("hidden window")):
                with self.assertRaises(type(error)):
                    self.judge(error, "full")
                self.assertEqual(self.passed(full=True), passes)

    def test_a_look_never_passes_and_another_reference_never_counts(self):
        self.assertEqual(self.judge(turns(20, 20), cells="c"), 2)
        self.assertFalse(self.passed())
        self.judge(turns(20, 20))
        self.assertEqual(self.judge(turns(20, 30), reference="v0.1.0-beta.5"), 1)
        self.assertTrue(self.passed())


    def test_diagnostic_export_never_grants_a_pass(self):
        self.assertEqual(self.judge(None, exports_only=True), 2)
        self.assertFalse(self.passed())

    def test_export_only_change_records_only_export(self):
        with self.host(), patch.object(gate, "needs", return_value=(False, True)), \
                patch.object(gate, "photos", side_effect=AssertionError), \
                patch.object(gate.Run, "measure", side_effect=AssertionError):
            args = argparse.Namespace(candidate="c"*40, reference=None, matrix="merge", cells="", blocks=None,
                                      exports_only=False)
            self.assertEqual(gate.judge(args), 0)
            stamp, _ = gate.recorded(args.candidate)
            self.assertEqual((stamp["sliders"], stamp["exports"]), (False, True))
            self.assertIsNone(gate.recorded(args.candidate, True)[0])
        self.assertFalse(self.passed())

    def test_preview_pass_cannot_cover_export(self):
        self.judge(turns(20, 20))
        with self.host(), patch.object(gate, "needs", return_value=(False, True)):
            self.assertIsNone(gate.recorded("c" * 40)[0])


    def measure_blocks(self, accepted):
        args = argparse.Namespace(candidate="c" * 40, reference=None, matrix="merge", cells="Rotation,Exposure",
                                  blocks=None, exports_only=False)
        measured = []

        def turn(_, side, steps, label):
            measured.append(label)
            samples = []
            for cell, name in gate.expected(steps):
                value = 20
                if cell.endswith("Rotation") and name == "first" and side == "candidate":
                    value = 55
                if cell.endswith("Exposure") and name == "gpu" and label[0] == "1":
                    value = 18 if label[1] in "ab" else 22
                samples.append((cell, name, value))
            return samples

        with self.host(), patch.object(gate, "approved", return_value=accepted), patch.object(gate, "say"), \
                patch("builtins.print"), patch.object(gate.Run, "prepare"), patch.object(gate.Run, "turn", turn):
            return gate.judge(args), measured

    def test_approved_over_does_not_stop_unclear_preview(self):
        result, measured = self.measure_blocks({("small Fit z6 Rotation", "first"): 35})
        self.assertEqual((result, measured), (2, ["1a", "1b", "1c", "1d", "2a", "2b", "2c", "2d"]))

    def test_unapproved_over_stops_unclear_preview(self):
        result, measured = self.measure_blocks({})
        self.assertEqual((result, measured), (1, ["1a", "1b", "1c", "1d"]))


class ExportTests(unittest.TestCase):
    def test_export_limit_and_approval(self):
        key = ("exp19", "export")
        def result(times, approved={}):
            row = logic.export_row(key[0], [1000, 999, 1001], times)
            return logic.verdict([row], [key], approved)[0]
        self.assertEqual(result([1050]*3), "pass")
        self.assertEqual(result([1051]*3), "fail")
        self.assertEqual(result([1051]*3, {key: 51}), "accepted")
        for times in ([1000]*2, [30000]*3, [0]*3):
            with self.assertRaises(logic.Invalid):
                result(times)

    def measure(self, reference, candidate):
        values = {"A": iter([9000] + reference), "B": iter([9000] + candidate)}
        series = []
        held = False

        @contextlib.contextmanager
        def series_host():
            nonlocal held
            self.assertFalse(held)
            held = True
            series.append([])
            try:
                yield
            finally:
                held = False

        def launch(side, *_):
            self.assertTrue(held)
            series[-1].append(side)
            return next(values[side])

        with tempfile.TemporaryDirectory() as tmp, patch.object(exports, "launch", launch), \
                patch.object(exports, "inputs", return_value=(None, None, {})):
            row = exports.measure("exp19", dict(zip(exports.SIDES, "AB")),
                                  dict.fromkeys(exports.SIDES, {"toneVersion": 1}), Path(tmp), lambda _: None,
                                  series_host)
        return row, ["".join(order) for order in series]

    def test_warm_up_and_three_alternating_rounds(self):
        row, series = self.measure([1000]*3, [1000]*3)
        self.assertEqual(series, ["ABABBAAB"])
        self.assertEqual(row["samples"], ([1000]*3, [1000]*3))
        self.assertEqual(row["state"], "ok")

    def test_unclear_export_pools_further_launches(self):
        launches = [960, 1000, 1040] * 4
        first = logic.export_row("exp19", launches[:3], launches[:3])
        self.assertEqual(first["state"], "unclear")
        row, series = self.measure(launches, launches)
        self.assertEqual(series, ["ABABBAAB", "BAABBA"])
        self.assertEqual(row["samples"], (launches[:6], launches[:6]))
        self.assertEqual(row["launches"], [6, 6])
        self.assertEqual(row["limit"], first["limit"])
        self.assertEqual(logic.verdict([row], [("exp19", "export")])[0], "pass")

    def test_eight_percent_slower_export_is_over_after_more_launches(self):
        reference = [960, 1000, 1040] * 2
        candidate = [value + 80 for value in reference]
        self.assertEqual(logic.export_row("exp19", reference[:3], candidate[:3])["state"], "unclear")
        row, series = self.measure(reference, candidate)
        self.assertEqual(series, ["ABABBAAB", "BAABBA"])
        self.assertEqual(row["samples"], (reference, candidate))
        self.assertEqual(row["change"], 80)
        self.assertEqual(row["state"], "over")

    def test_exp19_from_mac_mini_is_unclear_after_three_launches_per_side(self):
        # Mac mini, 2027-01-02, process wall times in ms.
        row = logic.export_row("exp19", [7014.9, 7252.4, 7334.6], [7049.3, 7108.6, 7493.7])
        self.assertAlmostEqual(row["limit"], 360.03, places=2)
        self.assertEqual(row["state"], "unclear")

    def test_export_still_unclear_at_the_cap_is_no_result(self):
        launches = [900, 1000, 1100] * 4
        row, series = self.measure(launches, launches)
        self.assertEqual(series, ["ABABBAAB", "BAABBA", "ABBAAB", "BAABBA"])
        self.assertEqual(row["samples"], (launches, launches))
        self.assertEqual(logic.verdict([row], [("exp19", "export")])[0], "invalid")

    def test_over_export_stops(self):
        row, series = self.measure([1000]*3, [1080, 1100, 1120])
        self.assertEqual(series, ["ABABBAAB"])
        self.assertEqual(logic.verdict([row], [("exp19", "export")])[0], "fail")

    def test_version_keys_and_missing_inputs(self):
        self.assertEqual(exports.adjustments({"clarity": 15, "oldVersion": 3}, {"adjustments": {"toneVersion": 28}}),
                         {"clarity": 15, "toneVersion": 28})
        with patch.dict(gate.os.environ, {"RAWTONIC_SPEED_EXPORT": ""}), self.assertRaises(logic.Invalid):
            exports.inputs("exp19")
        with tempfile.TemporaryDirectory() as tmp, self.assertRaises(logic.Invalid):
            exports.check_output(Path(tmp), "sony37")


class FreeSpace(unittest.TestCase):
    """The gate stops before the disk is full; the limit is set high here, the disk is never filled."""

    def limit(self, value):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        return patch.dict(gate.os.environ, {"RAWTONIC_MIN_FREE_GB": value, "RAWTONIC_SPEED_DIR": f"{folder.name}/not/yet",
                                            "RAWTONIC_SPEED_RUNS": f"{folder.name}/runs"})

    def test_enough(self):
        with self.limit("0"):
            gate.enough_space()

    def test_too_little_or_unreadable_is_no_result(self):
        for value, words in (("999999", "999999 GB needed"), ("15 GB", "not a whole number"),
                             ("015", "not a whole number")):
            with self.subTest(value), self.limit(value), self.assertRaisesRegex(logic.Invalid, words):
                gate.enough_space()

    def test_no_run_and_no_build_starts(self):
        args = argparse.Namespace(candidate="c" * 40, reference=None, matrix="merge", cells="", blocks=None)
        with self.limit("999999"), patch.multiple(
                gate, cannot_run=lambda: "", git=lambda *a: a[-1].replace("^{commit}", ""), say=lambda _: None,
                photos=lambda: self.fail("photographs fetched")):
            with self.assertRaisesRegex(logic.Invalid, "free on the disk of"):
                gate.judge(args)
            with self.assertRaisesRegex(logic.Invalid, "free on the disk of"):
                gate.build("c" * 40)

    def test_the_disk_fills_during_the_wait_for_the_lock(self):
        with tempfile.TemporaryDirectory() as folder, self.limit("0"):
            lock, begun = Path(folder) / "lock", Path(folder) / "begun"
            # The lock's wait: only now the limit is out of reach.
            lock.write_text('#!/bin/sh\n[ "$3" = 0 ] || exit 9\na=$1 b=$2; shift 3\nexec "$a" "$b" 999999 "$@"\n')
            lock.chmod(0o755)
            with patch.dict(gate.os.environ, {"RAWTONIC_BUILD_LOCK": str(lock)}):
                done = gate.subprocess.run(gate.locked([*gate.space_guard(), "--", "touch", str(begun)]), capture_output=True,
                                           text=True)
            self.assertEqual((done.returncode, begun.exists()), (3, False), done.stderr)
            gate.subprocess.run([*gate.space_guard(), "--", "touch", str(begun)], check=True)
            self.assertTrue(begun.exists())

    def test_the_next_block_does_not_start(self):
        args = argparse.Namespace(matrix="merge", cells="", blocks=None)
        run, begun, held = gate.Run(args, {}, Path("unused")), [], []

        @contextlib.contextmanager
        def host():
            held.append(True)
            yield
            held.pop()

        def space():
            self.assertTrue(held, "measured before the lock was held")
            if run.prepare.call_count == 2:
                raise logic.Invalid("full")

        with patch.object(gate, "enough_space", space), \
                patch.object(gate, "host", host), patch.object(gate, "say"), \
                patch.object(run, "prepare"), patch.object(run, "block", lambda *a: begun.append(a)):
            with self.assertRaisesRegex(logic.Invalid, "full"):
                run.measure({})
        self.assertEqual(begun, [])


class ScopeTests(unittest.TestCase):
    def test_paths(self):
        for path in ("crates/gpu/src/shaders/shader.wgsl", "crates/gpu/src/gpu_processing.rs",
                     "src-tauri/src/editor_preview.rs"):
            self.assertTrue((gate.ROOT / path).is_file(), path)
            self.assertEqual(changed_scope.speed_files(["README.md", path]), [path])
        self.assertEqual(changed_scope.speed_files(["README.md", "src/App.tsx"]), [])
        self.assertTrue(changed_scope.speed_files(None))   # an unreadable change is measured


class Accepted(unittest.TestCase):
    """The user's yes counts for one value up to its size, never for another one."""

    def row(self, change, cell="small NR", scatter=2.0):
        row = {"cell": cell, "measure": "first", "reference": 50.0, "candidate": 50.0 + change, "change": change,
               "scatter": scatter, "limit": 25.0, "launches": [2, 2]}
        return {**row, "state": logic.state(row)}

    def outcome(self, *rows):
        return logic.verdict(rows, [(r["cell"], "first") for r in rows], {("small NR", "first"): 30.0})

    def test_only_the_approved_value(self):
        self.assertEqual(self.outcome(self.row(31))[0], "accepted")
        self.assertIn("[approved]", self.outcome(self.row(31))[1][0])
        self.assertEqual(self.outcome(self.row(20))[0], "pass")
        self.assertEqual(self.outcome(self.row(40))[0], "fail")
        self.assertEqual(self.outcome(self.row(31), self.row(31, "large NR"))[0], "fail")
        self.assertEqual(self.outcome(self.row(28, scatter=30.0))[0], "invalid")


class Files(unittest.TestCase):
    """The gate never touches files it did not make."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.dir = Path(folder.name).resolve()

    def test_a_download_replaces_nothing(self):
        source, target = self.dir / "source", self.dir / "z6.nef"
        source.write_bytes(b"raw")
        wanted = hashlib.sha256(b"raw").hexdigest()
        (self.dir / "z6.part").write_bytes(b"mine")
        with self.assertRaises(logic.Invalid):
            gate.fetch(source.as_uri(), target, "0" * 64)
        self.assertFalse(target.exists())
        gate.fetch(source.as_uri(), target, wanted)
        self.assertEqual(target.read_bytes(), b"raw")
        target.write_bytes(b"another")
        gate.fetch(source.as_uri(), target, wanted)
        self.assertEqual(target.read_bytes(), b"another")
        self.assertEqual((self.dir / "z6.part").read_bytes(), b"mine")
        self.assertEqual(sorted(p.name for p in self.dir.iterdir()), ["source", "z6.nef", "z6.part"])

    def test_only_its_own_worktree_is_reset(self):
        def git(*args, cwd):
            subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", *args], cwd=cwd,
                           check=True, capture_output=True)
        for case in ("checkout", "folder in a checkout", "own, on a branch", "own, with a new file"):
            with self.subTest(case):
                work = self.dir / case
                src = work / "src"
                src.mkdir(parents=True)
                own = case.startswith("own")
                git("init", "-q", cwd=work if case == "folder in a checkout" else src)
                (src / "kept.nef").write_text("committed")
                git("add", ".", cwd=src)
                git("commit", "-qm", "x", cwd=src)
                if own:
                    (src / ".git/rawtonic-speed-gate").touch()
                if case == "own, with a new file":
                    git("checkout", "-q", "--detach", cwd=src)
                else:
                    (src / "kept.nef").write_text("edited")
                (src / "new.nef").write_text("untracked")
                done = subprocess.run(["bash", str(HERE / "build.sh"), "HEAD", str(work), str(work / "out"), "id", "p"],
                                      cwd=HERE, capture_output=True, text=True)
                self.assertEqual(done.returncode, 1, done.stderr)
                self.assertIn("holds changes or new files" if own else "not the speed gate's own worktree", done.stdout)
                self.assertEqual((src / "kept.nef").read_text(), "committed" if case.endswith("new file") else "edited")
                self.assertTrue((src / "new.nef").exists())

    def test_only_its_own_builds_are_removed(self):
        builds = self.dir / "builds"
        other, mixed = "f" * 40 + "-00000000", "e" * 40 + "-00000000"
        for name in [f"{i:040x}-{0:08x}" for i in range(3)] + ["photos", other, mixed]:
            (builds / name / f"{gate.PRODUCT}.app").mkdir(parents=True)
            (builds / name / "rawtonic").touch()
            if name != other:
                (builds / name / "build.json").write_text("{}")
        (builds / mixed / "mine.nef").touch()
        with patch.object(gate, "work", lambda: self.dir):
            gate.prune(keep=set(), newest=0)
        self.assertEqual(sorted(p.name for p in builds.iterdir()), [mixed, other, "photos"])
        self.assertTrue((builds / mixed / "rawtonic").exists())


if __name__ == "__main__":
    unittest.main()
