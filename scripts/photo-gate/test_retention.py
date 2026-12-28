"""Tests of the render set cleanup on made-up folders (standard library only; run by scripts/check.sh)."""
import concurrent.futures as cf
import contextlib
import fcntl
import io
import json
import multiprocessing as mp
import os
import select
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from types import ModuleType
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gate  # noqa: E402
import logic  # noqa: E402
import retention  # noqa: E402

DAY = 86400
HOLD = """
import sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import retention
retention.hold(Path(sys.argv[2]))
print("held", flush=True)
sys.stdin.read()
"""


def name(n):
    return f"{n:016x}"


def commit(n):
    return f"{n:040x}"


def age(path, days):
    t = time.time() - days * DAY
    os.utime(path, (t, t))


class Folder(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.fresh = self.root / "fresh"
        self.lines = []
        self.addCleanup(self.release)

    def release(self):
        while retention._held:
            os.close(retention._held.pop())

    def set(self, n, days=30, root=None):
        d = (root or self.root) / "renders" / name(n)
        (d / "c000").mkdir(parents=True)
        (d / "about.json").write_text('{"cli_sha256": "x"}')
        (d / "c000/def.png").write_bytes(b"x" * 5000)
        for p in (d / "c000/def.png", d / "about.json", d / "c000", d):
            age(p, days)
        return d

    def bless(self, n, days, root=None):
        p = (root or self.root) / "baselines" / f"{commit(n)}.json"
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps({"renders": name(n)}))
        age(p, days)

    def run_folder(self, stamp, days, report=None, marker=False):
        d = self.root / "runs" / f"{stamp}-val-abcdef0123"
        d.mkdir(parents=True)
        if report:
            (d / "report.md").write_text(report)
        if marker:
            (d / retention.RUN_MARKER).write_text("{}")
        age(d, days)

    def clean(self, *current, commits=(), dry_run=False):
        return retention.clean(self.root, list(current), {commit(c) for c in commits}, self.lines.append, dry_run)

    def left(self, root=None):
        return {int(d.name, 16) for d in ((root or self.root) / "renders").iterdir() if len(d.name) == 16}


class Rules(Folder):
    def test_keeps_run_baselines_two_before_newer_and_recent(self):
        for n in range(1, 10):
            self.set(n)
        for n, days in ((1, 29), (2, 28), (3, 27), (4, 26), (5, 25), (6, 5)):
            self.bless(n, days)
        self.set(10, days=2)
        # 5 = this checkout's baseline, 6 = blessed later on main, 7 = this run; 3 and 4 = the two before
        self.assertTrue(self.clean(self.root / "renders" / name(7), commits=[5]))
        self.assertEqual(self.left(), {3, 4, 5, 6, 7, 10})

    def test_all_splits_and_both_folders(self):
        for n in range(1, 7):
            self.set(n)
            self.bless(n, 30 - n)
            self.set(n + 100, root=self.fresh)
            self.bless(n + 100, 30 - n, root=self.fresh)
        self.clean(commits=[6, 1, 106, 102])   # val, an older chk, fresh, an older fresh-check
        self.assertEqual(self.left(), {1, 4, 5, 6})
        self.assertEqual(self.left(self.fresh), {102, 104, 105, 106})

    def test_a_blessed_set_gone_from_disk_does_not_count_as_one_of_the_two(self):
        for n in (1, 2, 4):
            self.set(n)
        for n in (1, 2, 3, 4):
            self.bless(n, 30 - n)
        self.clean(commits=[4])
        self.assertEqual(self.left(), {1, 2, 4})

    def test_no_baseline_here_keeps_the_last_two_blessed(self):
        for n in (1, 2, 3):
            self.set(n)
            self.bless(n, 30 - n)
        self.clean(commits=[9])
        self.assertEqual(self.left(), {2, 3})

    def test_age_limit(self):
        self.set(1, days=2.9)
        self.set(2, days=3.1)
        age(self.set(3) / "c000", 1)   # another gate wrote a registration into it
        self.clean()
        self.assertEqual(self.left(), {1, 3})

    def test_a_finished_run_counts_as_use(self):
        d = self.set(1)
        retention.hold(d)
        self.release()
        self.clean()
        self.assertEqual(self.left(), {1})
        age(self.root / "locks" / name(1), 4)
        self.clean()
        self.assertEqual(self.left(), set())

    def test_the_cleanup_itself_is_no_use(self):
        self.set(1)
        with patch.object(retention.shutil, "rmtree", side_effect=OSError("busy")):
            self.clean()
        self.assertTrue((self.root / "renders" / f".removing-{name(1)}").exists())
        self.assertIn("could not remove", "\n".join(self.lines))
        self.assertFalse((self.root / "renders" / name(1)).exists())
        self.assertTrue(self.clean())   # the next cleanup finishes it
        self.assertEqual(list((self.root / "renders").iterdir()), [])

    def test_runs_of_gate_versions_without_locks(self):
        for n in range(1, 7):
            self.set(n)
            self.bless(n, 30 - n)
        self.set(7)
        self.run_folder("20260101-000000", 2, report=f"# Photo gate: PASS\n\n- baseline: {commit(1)}\n\n## Failures\n")
        self.run_folder("20260101-000001", 5, report=f"# Photo gate: PASS\n\n- baseline: {commit(2)}\n\n## Failures\n")
        self.run_folder("20260101-000002", 0.1, marker=True)
        self.run_folder("20260101-000003", 2)   # killed long ago
        self.clean(commits=[6], dry_run=True)
        self.assertTrue(any("would remove renders/" + name(2) in ln for ln in self.lines))
        self.run_folder("20260101-000004", 0.1)   # perhaps still running, on any blessed set
        self.clean(commits=[6])
        self.assertEqual(self.left(), {1, 2, 3, 4, 5, 6})

    def test_only_render_sets_and_never_symlinks(self):
        outside = self.root / "outside"
        outside.mkdir()
        target = self.set(1, root=outside)
        renders = self.root / "renders"
        renders.mkdir()
        (renders / name(1)).symlink_to(target)
        inner = self.set(2)
        (inner / "link").symlink_to(target)
        age(inner, 30)
        os.utime(inner / "link", (0, 0), follow_symlinks=False)
        no_about = self.set(3)
        (no_about / "about.json").unlink()
        age(no_about, 30)
        linked_about = self.set(4)
        (linked_about / "about.json").unlink()
        (linked_about / "about.json").symlink_to(target / "about.json")
        others = []
        for other in ("renders/ABCDEF0123456789", "renders/0123456789abcdef0", "renders/notes", f"refs/{name(5)}",
                      f"raws/{name(5)}", f"baselines/{name(5)}", f"cli/{name(5)}", f"runs/{name(5)}",
                      f"series/{name(5)}", f"detail/{name(5)}", f"renders/{name(6)}/{name(5)}"):
            d = self.root / other
            d.mkdir(parents=True)
            (d / "about.json").write_text('{"cli_sha256": "x"}')
            age(d / "about.json", 30)
            age(d, 30)
            others.append(d)
        self.clean()
        self.assertFalse(inner.exists())
        self.assertTrue((target / "c000/def.png").exists())
        for d in (renders / name(1), no_about, linked_about, *others):
            self.assertTrue(d.exists(), d)

    def test_a_folder_someone_moved_aside_is_left_alone(self):
        d = self.set(1)
        d.rename(d.with_name(f".removing-{name(1)}"))
        self.clean()
        self.assertTrue((self.root / "renders" / f".removing-{name(1)}/c000/def.png").exists())

    def test_a_rebuild_keeps_the_blessing_order(self):
        for n in range(1, 7):
            self.set(n)
            self.bless(n, 30 - n)
        pointers = self.root / "baselines"
        retention.write_pointer(pointers / f"{commit(1)}.json", name(1), "2026-01-01")
        self.clean(commits=[1])   # everything else was blessed later
        self.assertEqual(self.left(), {1, 2, 3, 4, 5, 6})
        (pointers / f"{commit(1)}.json").unlink()   # never rendered here: the baseline's own date counts
        retention.write_pointer(pointers / f"{commit(1)}.json", name(1), "2026-01-01")
        self.assertEqual(time.strftime("%Y-%m-%d", time.localtime((pointers / f"{commit(1)}.json").stat().st_mtime)),
                         "2026-01-01")
        retention.write_pointer(pointers / f"{commit(2)}.json", name(2))   # a bless is new
        self.clean(commits=[2])
        self.assertEqual(self.left(), {2, 5, 6})

    def test_baselines_of_one_day_all_stay(self):
        """Rebuilt on another host they share one date, whatever their real order; one blessed here has a time."""
        for needed_here in (False, True):
            with self.subTest(needed_here):
                for n in range(1, 8):
                    if not (self.root / "renders" / name(n)).exists():
                        self.set(n)
                    retention.write_pointer(self.root / f"baselines/{commit(n)}.json", name(n),
                                            "2026-01-05" if n > 3 else f"2026-01-0{n}")
                if needed_here:
                    t = time.mktime((2026, 1, 5, 15, 0, 0, 0, 0, -1))
                    os.utime(self.root / f"baselines/{commit(4)}.json", (t, t))
                self.clean(commits=[4])
                self.assertEqual(self.left(), {2, 3, 4, 5, 6, 7})

    def test_symlinked_parents_are_skipped(self):
        real = self.root / "elsewhere"
        for n in (1, 2):
            self.set(n, root=real / str(n))
        (self.root / "renders").symlink_to(real / "1/renders")
        self.fresh.symlink_to(real / "2")
        self.clean()
        self.assertTrue((real / "1/renders" / name(1)).exists())
        self.assertTrue((real / "2/renders" / name(2)).exists())

    def test_temporary_files(self):
        gone, kept = [], []
        for root in (self.root, self.fresh):
            work = root / "work"
            (work / "base-1").mkdir(parents=True)
            (work / ".rawtonic-tmp-folder").mkdir()
            for f, days, stays in ((".rawtonic-tmp-a.tif-x", 4, False), (".rawtonic-tmp-b.tif-x", 2, True),
                                   ("c000.def.tif", 9, True), ("base-1/.rawtonic-tmp-c", 9, True)):
                (work / f).write_bytes(b"x")
                age(work / f, days)
                (kept if stays else gone).append(work / f)
            age(work / ".rawtonic-tmp-folder", 9)
            (work / ".rawtonic-tmp-link").symlink_to(work / "c000.def.tif")
            os.utime(work / ".rawtonic-tmp-link", (0, 0), follow_symlinks=False)
            kept += [work / ".rawtonic-tmp-folder", work / ".rawtonic-tmp-link"]
        self.clean(dry_run=True)
        self.assertTrue(all(p.exists() for p in gone))
        self.clean()
        self.assertFalse(any(p.exists() for p in gone))
        self.assertTrue(all(p.exists() for p in kept))

    def test_output_and_dry_run(self):
        self.set(1)
        self.set(2, root=self.fresh)
        self.set(3)
        self.bless(3, 9)
        before = sorted(self.root.rglob("*"))
        self.clean(commits=[3], dry_run=True)
        self.assertEqual(sorted(self.root.rglob("*")), before)
        self.assertTrue(any(ln.startswith(f"cleanup: would remove renders/{name(1)} (0.0 MB") for ln in self.lines))
        self.assertIn(f"cleanup: keeps renders/{name(3)}: baseline of this checkout", self.lines)
        self.lines.clear()
        self.clean(commits=[3])
        self.assertTrue(any(ln.startswith(f"cleanup: removed renders/{name(1)} (") for ln in self.lines))
        self.assertTrue(any(ln.startswith(f"cleanup: removed fresh/renders/{name(2)} (") for ln in self.lines))

    def test_an_unreadable_pointer_removes_nothing(self):
        self.set(1)
        self.bless(2, 9)
        (self.root / "baselines" / f"{commit(2)}.json").write_text("{")
        self.assertFalse(self.clean())
        self.assertEqual(self.left(), {1})


class Running(Folder):
    def holder(self, d):
        p = subprocess.Popen([sys.executable, "-c", HOLD, str(Path(retention.__file__).parent), str(d)],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.addCleanup(p.communicate)
        self.addCleanup(p.kill)
        self.assertEqual(p.stdout.readline(), "held\n")
        age(self.root / "locks" / d.name, 30)   # not even a run of many days loses its set
        return p

    def test_two_running_gates_keep_their_sets(self):
        a, b, _ = self.set(1), self.set(2), self.set(3)
        first, second, also_first = self.holder(a), self.holder(b), self.holder(a)
        self.clean()
        self.assertEqual(self.left(), {1, 2})
        first.kill()
        first.wait()
        second.kill()   # a killed gate leaves no lock behind
        second.wait()
        self.clean()
        self.assertEqual(self.left(), {1})   # the other gate on the same set still runs
        also_first.kill()
        also_first.wait()
        self.clean()
        self.assertEqual(self.left(), set())

    def test_a_gate_starting_during_a_removal_waits_for_it(self):
        d = self.set(1)
        rmtree = retention.shutil.rmtree
        seen = []

        def slow(path):
            waiting = subprocess.Popen([sys.executable, "-c", HOLD, str(Path(retention.__file__).parent), str(d)],
                                       stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
            self.addCleanup(waiting.communicate)
            self.addCleanup(waiting.kill)
            seen.append(select.select([waiting.stdout], [], [], 0.5)[0])
            rmtree(path)
            seen.append(waiting)
        # c000 is deleted with rmtree, between the rename and the end
        with patch.object(retention.shutil, "rmtree", slow):
            self.clean()
        self.assertEqual(seen[0], [])   # nothing said yet: it waits
        self.assertEqual(seen[1].stdout.readline(), "held\n")
        self.assertFalse(d.exists())

    def test_without_working_locks_nothing_is_removed(self):
        d = self.set(1)
        with patch.object(fcntl, "flock", side_effect=OSError("not supported")):
            self.clean()
            with contextlib.redirect_stdout(io.StringIO()) as out:
                gate.hold(d)   # and the run goes on
        self.assertIn("not locked", out.getvalue())
        self.assertEqual(self.left(), {1})


class GateFixture(Folder):
    def setUp(self):
        super().setUp()
        (self.root / "refs").mkdir()
        self.old = self.set(1)
        self.base = self.set(2)
        self.bless(2, 20)
        self.mine = self.root / "renders" / name(3)
        baselines = self.root / "checkout"
        baselines.mkdir()
        (baselines / "baseline-chk.json").write_text(json.dumps({"commit": commit(2), "renders": {}}))
        self.photos = {"p": {"id": "p", "split": "chk"}}
        self.edits = [{"id": "p", "edit": "def", "cr_base": "def"}]
        for target, attr, value in (
                (logic, "load_set", lambda *a: (self.photos, self.edits)), (logic, "check_set", lambda *a, **k: []),
                (logic, "load_bases", lambda: []),
                (logic, "baseline_path", lambda split: baselines / f"baseline-{split}.json"),
                (gate, "git", lambda *a, **k: "" if a[0] == "status" else commit(3)),
                (gate, "verify_refs", lambda *a: []), (gate, "fetch_raws", lambda *a: []),
                (gate, "build_cli", lambda *a: Path(__file__)), (gate, "render_set", lambda *a: self.mine),
                (gate, "available_memory", lambda: 20 << 30),
                (gate, "write_report", lambda *a: None),
                (gate, "check_log", lambda *a: None)):
            self.enterContext(patch.object(target, attr, value))

    def gate(self, *args):
        if (self.root / "runs").exists():   # run folders are named by the second
            (self.root / "runs").rename(self.root / f"runs-{time.time_ns()}")
        out = io.StringIO()
        with patch.object(sys, "argv", ["gate", "--refs", str(self.root), "--split", "chk", *args]), \
                contextlib.redirect_stdout(out):
            code = gate.main()
        self.release()
        return code, out.getvalue()


def measure_in_child(job):
    pid, edits, _, _, _, _, _, _, photo, _, _ = job
    if photo.get("measurement_error"):
        # The production worker catches per-photo failures and sends the error back with the photo ID.
        return {"id": pid, "error": "measurement failed: synthetic measurement error"}
    return {"id": pid, "base": {}, "results": {
        edit: {"start_method": mp.get_start_method(), "worker_pid": os.getpid()} for edit in edits}}


class GateSpawn(GateFixture):
    def test_render_callback_submits_picklable_jobs_to_spawned_worker(self):
        self.photos["q"] = {"id": "q", "split": "chk", "measurement_error": True}
        self.edits.append({"id": "q", "edit": "def", "cr_base": "def"})
        for photo in self.photos.values():
            photo.update(raw_sha256=photo["id"], ref_w=3, ref_h=2)
        for edit in self.edits:
            edit["recipe"] = {}

        def reuse_render(*args):
            self.assertIsNot(threading.current_thread(), threading.main_thread())
            return True

        # Stub render reuse and the numeric measurement only. Keep the real
        # render threads, completion callback, process pool and verdict.
        with (patch.dict(sys.modules, {"measure": ModuleType("measure")}),
              patch.object(logic, "gate_recipe", return_value={}),
              patch.object(gate, "reuse_render", side_effect=reuse_render),
              patch.object(gate, "measure_photo", measure_in_child)):
            code, out = self.gate("--src", str(self.root), "--photos", "p,q", "--jobs", "1")
        self.assertEqual(code, logic.EXIT[logic.FAIL])
        self.assertIn("FAIL q/def: measurement failed: synthetic measurement error", out)
        metrics_path, = (self.root / "runs").glob("*/metrics.json")
        results = json.loads(metrics_path.read_text())["results"]
        self.assertEqual(results["p/def"]["start_method"], "spawn")
        self.assertNotEqual(results["p/def"]["worker_pid"], os.getpid())


class GateRun(GateFixture):
    """A chk run with rendering and measuring replaced, to test cleanup."""

    def setUp(self):
        super().setUp()
        self.decided = logic.PASS

        def render(refs, cli, src, photos, edits, rdir, done, workers):
            self.assertTrue(rdir.is_dir())
            for d in (rdir, self.base):   # both locked while the gate works
                with retention._exclusive(self.root, d.name, False) as last:
                    self.assertIsNone(last)
            done("p")
            return {}

        self.enterContext(patch.object(logic, "decide", lambda *a, **k: (self.decided, [], [], [])))
        self.enterContext(patch.object(gate, "render_all", render))
        self.enterContext(patch.object(gate, "measure_photo", lambda job: {"id": "p", "results": {"def": {}}, "base": {}}))
        self.enterContext(patch.object(cf, "ProcessPoolExecutor",
                                       lambda max_workers, **kw: cf.ThreadPoolExecutor(max_workers=max_workers)))

    def test_a_pass_cleans_up(self):
        code, out = self.gate()
        self.assertEqual(code, logic.EXIT[logic.PASS])
        self.assertIn("render jobs: 4 of 4 requested", out)
        self.assertIn(f"cleanup: removed renders/{name(1)}", out)
        self.assertEqual({d.name for d in (self.root / "renders").iterdir()}, {name(2), name(3)})
        self.assertTrue(list((self.root / "runs").glob(f"*/{retention.RUN_MARKER}")))

    def test_a_bless_cleans_up_and_keeps_the_former_baseline(self):
        code, out = self.gate("--bless")
        self.assertIn("BLESSED", out)
        self.assertEqual(code, 0)
        self.assertTrue(self.base.exists())
        self.assertFalse(self.old.exists())

    def test_no_cleanup_after_a_failure_or_when_switched_off(self):
        self.decided = logic.FAIL
        self.assertEqual(self.gate()[0], logic.EXIT[logic.FAIL])
        self.decided = logic.PASS
        self.assertEqual(self.gate("--no-prune")[0], logic.EXIT[logic.PASS])
        self.assertTrue(self.old.exists())

    def test_cleanup_trouble_keeps_the_verdict(self):
        for target, attr in ((retention, "clean"), (retention, "_scan"), (retention, "_pointers"),
                             (retention.shutil, "rmtree")):
            with self.subTest(attr), patch.object(target, attr, side_effect=PermissionError("no")):
                code, out = self.gate()
                self.assertEqual(code, logic.EXIT[logic.PASS])
                self.assertIn("cleanup", out)

    def test_dry_run_neither_renders_nor_removes(self):
        with patch.object(gate, "build_cli", side_effect=AssertionError("rendered")):
            code, out = self.gate("--prune-dry-run")
        self.assertEqual(code, 0)
        self.assertIn(f"would remove renders/{name(1)}", out)
        self.assertTrue(self.old.exists())
        self.assertFalse((self.root / "locks").exists())


class Shell(Folder):
    def test_a_dry_run_sets_up_nothing(self):
        (self.root / "refs").mkdir()
        self.set(1)
        before = sorted(self.root.rglob("*"))
        env = {k: v for k, v in os.environ.items() if not k.startswith("RAWTONIC_")}
        script = Path(__file__).resolve().parent.parent / "photo-gate.sh"
        r = subprocess.run([str(script), "--prune-dry-run"], env=env | {"RAWTONIC_PHOTO_GATE_REFS": str(self.root)},
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"would remove renders/{name(1)}", r.stdout)
        self.assertEqual(sorted(self.root.rglob("*")), before)


class Checkout(unittest.TestCase):
    def test_every_split_baseline_names_its_commit(self):
        for split in (*logic.GATED_SPLITS, *logic.FRESH_SPLITS):
            self.assertRegex(json.loads(logic.baseline_path(split).read_text())["commit"], r"^[0-9a-f]{40}$")


if __name__ == "__main__":
    unittest.main()
