#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
import contextlib
import datetime
import io
import subprocess
import unittest
from unittest.mock import patch

import main_ci


def run(number, status="completed", conclusion="success"):
    return {"run_number": number, "status": status, "conclusion": conclusion,
            "head_sha": f"{number:040x}", "html_url": f"https://example.invalid/{number}",
            "id": 1000 + number, "created_at": "2026-12-23T01:17:00Z"}


NOW = datetime.datetime(2026, 12, 23, 12, tzinfo=datetime.timezone.utc)


def mac(number, state="success", hours=1, creator=main_ci.MACOS_CREATOR, now=NOW):
    return {"sha": f"{number:040x}", "state": state, "creator": creator,
            "created_at": (now - datetime.timedelta(hours=hours)).strftime("%Y-%m-%dT%H:%M:%SZ")}


def page(*nodes, more=None):
    """GitHub's GraphQL answer; a node is (number, status or None)."""
    nodes = [{"oid": f"{n:040x}", "status": s and {"context": s if s != "other" else None}} for n, s in nodes]
    answer = {"data": {"repository": {"object": {"history": {
        "pageInfo": {"hasNextPage": bool(more), "endCursor": more}, "nodes": nodes}}}}}
    return subprocess.CompletedProcess([], 0, main_ci.json.dumps(answer), "")


STATUS = {"state": "SUCCESS", "createdAt": "2026-12-23T11:00:00Z", "creator": {"login": main_ci.MACOS_CREATOR}}


def ask(args, push=(), night=(), macos=()):
    """(exit code, line) of main_ci.py with these answers from GitHub."""
    with patch.object(main_ci, "fetch", side_effect=lambda workflow, _: list(push if workflow == "ci.yml" else night)), \
            patch.object(main_ci, "fetch_macos", return_value=list(macos)), \
            contextlib.redirect_stdout(io.StringIO()) as out:
        return main_ci.main(args), out.getvalue()


class MainCiTest(unittest.TestCase):
    def test_only_success_is_green(self):
        self.assertTrue(main_ci.verdict([run(1)])[0])
        for conclusion in ("failure", "cancelled", "timed_out", "startup_failure", "skipped", "neutral", None):
            with self.subTest(conclusion=conclusion):
                self.assertFalse(main_ci.verdict([run(2, conclusion=conclusion), run(1)])[0])

    def test_newest_finished_run_decides_whatever_the_order(self):
        self.assertFalse(main_ci.verdict([run(1), run(2, conclusion="failure")])[0])
        self.assertTrue(main_ci.verdict([run(1, conclusion="failure"), run(2)])[0])

    def test_running_run_does_not_hide_a_red_one(self):
        green, text = main_ci.verdict([run(3, "in_progress", None), run(2, conclusion="failure"), run(1)])
        self.assertFalse(green)
        self.assertIn("newer run is in_progress", text)

    def test_no_finished_run_is_not_green(self):
        self.assertFalse(main_ci.verdict([])[0])
        self.assertFalse(main_ci.verdict([run(1, "queued", None)])[0])

    def test_unreachable_github_is_its_own_failure(self):
        answers = [
            {"side_effect": OSError("no gh")},
            {"side_effect": subprocess.TimeoutExpired("gh", 60)},
            {"return_value": subprocess.CompletedProcess([], 1, "", "error connecting to api.github.com")},
            {"return_value": subprocess.CompletedProcess([], 0, "<html>", "")},
        ]
        for answer in answers:
            with self.subTest(answer=answer), patch.object(main_ci.subprocess, "run", **answer), \
                    contextlib.redirect_stdout(io.StringIO()) as out:
                self.assertEqual(main_ci.main([]), 3)
                self.assertIn("could not ask GitHub", out.getvalue())

    def test_red_or_stale_night_is_not_green(self):
        self.assertTrue(main_ci.night_verdict([run(1)], NOW)[0])
        self.assertFalse(main_ci.night_verdict([run(2, conclusion="failure"), run(1)], NOW)[0])
        self.assertFalse(main_ci.night_verdict([], NOW)[0])
        self.assertFalse(main_ci.night_verdict([run(1)], NOW + datetime.timedelta(days=4))[0])
        # Until this workflow is on main itself.
        self.assertTrue(main_ci.night_verdict(None, NOW)[0])

    def test_red_night_is_not_hidden_by_a_green_push(self):
        answers = {"ci.yml": [run(9)], "nightly.yml": [run(4, conclusion="failure")]}
        with patch.object(main_ci, "fetch", side_effect=lambda workflow, query: answers[workflow]), \
                patch.object(main_ci, "fetch_macos", return_value=[]), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            self.assertEqual(main_ci.main([]), 1)
        self.assertIn("nightly.yml on main 000000000: failure", out.getvalue())

    def test_missing_workflow_is_only_accepted_for_the_night(self):
        gone = subprocess.CompletedProcess([], 1, "", "gh: Not Found (HTTP 404)")
        with patch.object(main_ci.subprocess, "run", return_value=gone):
            self.assertIsNone(main_ci.fetch(*main_ci.NIGHT))
            with self.assertRaises(main_ci.Unreachable):
                main_ci.fetch(*main_ci.PUSH)

    def test_last_green_skips_red_and_cancelled_runs(self):
        pushes = [run(5, conclusion="cancelled"), run(4, conclusion="failure"), run(3), run(1)]
        self.assertEqual(main_ci.last_green(pushes, None), f"{3:040x}")
        self.assertEqual(main_ci.last_green(pushes, [run(4)]), f"{4:040x}")
        self.assertEqual(main_ci.last_green([run(4, conclusion="failure")], []), "full")

    def test_complete_run_of_exactly_this_commit(self):
        sha = f"{2:040x}"
        self.assertEqual(main_ci.complete([run(2)], sha)[0], 0)
        self.assertEqual(main_ci.complete([run(3)], sha)[0], 1)
        self.assertEqual(main_ci.complete(None, sha)[0], 1)
        self.assertEqual(main_ci.complete([run(2, conclusion="cancelled")], sha)[0], 1)
        self.assertEqual(main_ci.complete([run(2, "in_progress", None)], sha)[0], 2)


class MacosTest(unittest.TestCase):
    def test_the_newest_status_decides_whatever_its_commit(self):
        self.assertTrue(main_ci.macos_verdict([mac(1)], NOW)[0])
        self.assertTrue(main_ci.macos_verdict([mac(1, "failure", 5), mac(1, hours=1)], NOW)[0])
        for state in ("failure", "error", "pending"):
            with self.subTest(state=state):
                self.assertFalse(main_ci.macos_verdict([mac(2, hours=5), mac(1, state, 1)], NOW)[0])

    def test_missing_old_or_foreign_status_is_not_green(self):
        self.assertFalse(main_ci.macos_verdict([], NOW)[0])
        self.assertTrue(main_ci.macos_verdict([mac(1, hours=71)], NOW)[0])
        self.assertFalse(main_ci.macos_verdict([mac(1, hours=73)], NOW)[0])
        self.assertFalse(main_ci.macos_verdict([mac(1, creator="github-actions[bot]"), mac(1, creator=None)], NOW)[0])
        # A stranger's success does not hide the maintainer's failure.
        self.assertFalse(main_ci.macos_verdict([mac(2, creator="x"), mac(1, "failure", 5)], NOW)[0])

    def test_main_needs_push_night_and_mac(self):
        now = datetime.datetime.now(datetime.timezone.utc)
        night = {**run(1), "created_at": now.isoformat()}
        self.assertEqual(ask([], [run(1)], [night], [mac(1, now=now)])[0], 0)
        for macos in ([], [mac(1, "failure", now=now)], [mac(1, hours=80, now=now)]):
            code, line = ask([], [run(1)], [night], macos)
            self.assertEqual(code, 1)
            self.assertIn("macOS check", line)
        self.assertEqual(ask([], [run(1, conclusion="failure")], [night], [mac(1, now=now)])[0], 1)

    def test_complete_needs_a_success_of_exactly_this_commit(self):
        args = ["--complete", f"{2:040x}"]
        self.assertEqual(ask(args, night=[run(2)], macos=[mac(2, hours=900)])[0], 0)
        # Still to come: release.sh waits for it.
        self.assertEqual(ask(args, night=[run(2)], macos=[mac(3)])[0], 2)
        self.assertEqual(ask(args, night=[run(2)], macos=[mac(2, "failure")])[0], 1)
        self.assertEqual(ask(args, night=[], macos=[mac(2)])[0], 1)
        self.assertEqual(ask(args, night=[run(2, conclusion="failure")], macos=[])[0], 1)

    def test_a_status_is_renewed_before_it_is_too_old(self):
        now = datetime.datetime.now(datetime.timezone.utc)
        args = ["--macos", f"{2:040x}"]
        self.assertEqual(ask(args, macos=[mac(2, hours=26, now=now)])[0], 0)
        for macos in ([], [mac(2, hours=50, now=now)], [mac(2, "failure", now=now)], [mac(3, now=now)]):
            self.assertEqual(ask(args, macos=macos)[0], 1)

    def test_statuses_are_read_from_all_pages_with_the_right_context(self):
        # Another context alone answers `context: null`, no status at all `status: null`.
        answers = [page((3, None), (2, "other"), more="cursor"), page((1, STATUS))]
        with patch.object(main_ci.subprocess, "run", side_effect=answers) as gh:
            self.assertEqual(main_ci.fetch_macos(), [
                {"sha": f"{1:040x}", "state": "success", "created_at": STATUS["createdAt"], "creator": main_ci.MACOS_CREATOR}])
        self.assertIn("context=rawtonic/macos-ci", gh.call_args.args[0])
        self.assertIn("after=cursor", gh.call_args.args[0])
        sha = f"{1:040x}"
        with patch.object(main_ci.subprocess, "run", side_effect=[page((1, STATUS), more="cursor")]) as gh:
            self.assertEqual(len(main_ci.fetch_macos(sha)), 1)
        self.assertIn(f"rev={sha}", gh.call_args.args[0])

    def test_another_publisher_does_not_hide_the_maintainers_failure(self):
        foreign = {**STATUS, "creator": {"login": "github-actions[bot]"}}
        rest = [{"context": main_ci.MACOS_CONTEXT, "state": state, "created_at": at, "creator": {"login": login}}
                for state, at, login in (("success", "2026-12-23T11:00:00Z", "github-actions[bot]"),
                                         ("failure", "2026-12-23T10:00:00Z", main_ci.MACOS_CREATOR))]
        rest.insert(1, {**rest[1], "context": "other", "state": "success"})
        older = {**STATUS, "createdAt": "2026-12-23T09:00:00Z"}
        answers = [page((2, foreign), (1, older)), subprocess.CompletedProcess([], 0, main_ci.json.dumps(rest), "")]
        with patch.object(main_ci.subprocess, "run", side_effect=answers):
            self.assertFalse(main_ci.macos_verdict(main_ci.fetch_macos(), NOW)[0])
        answers = [page((2, foreign)), subprocess.CompletedProcess([], 0, "[]", "")]
        with patch.object(main_ci.subprocess, "run", side_effect=answers):
            self.assertEqual(main_ci.fetch_macos(), [])

    def test_a_hotfix_status_does_not_turn_main_green(self):
        hotfix, main_tip = f"{9:040x}", f"{8:040x}"
        now = datetime.datetime.now(datetime.timezone.utc)
        fresh = {**STATUS, "createdAt": now.isoformat()}

        def github(command, **_):
            # The hotfix commit has a success, main's history holds none.
            rev = next(a for a in command if a.startswith("rev="))
            return page((9, fresh)) if rev == f"rev={hotfix}" else page((8, None))

        with patch.object(main_ci.subprocess, "run", side_effect=github), \
                patch.object(main_ci, "fetch", return_value=[{**run(9), "created_at": now.isoformat()}]), \
                contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(main_ci.main([]), 1)
            self.assertEqual(main_ci.main(["--complete", hotfix]), 0)
            self.assertNotEqual(main_ci.main(["--complete", main_tip]), 0)

    def test_unreachable_github_is_no_answer(self):
        for answer in (subprocess.CompletedProcess([], 1, "", "error connecting"),
                       subprocess.CompletedProcess([], 0, '{"data": {"repository": {"object": null}}}', "")):
            for args in (["--macos", "a" * 40], ["--complete", "a" * 40], []):
                with self.subTest(args=args), patch.object(main_ci.subprocess, "run", return_value=answer), \
                        patch.object(main_ci, "fetch", return_value=[]), \
                        contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(main_ci.main(args), 3)


if __name__ == "__main__":
    unittest.main()
