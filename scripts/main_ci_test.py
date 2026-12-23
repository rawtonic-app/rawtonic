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


if __name__ == "__main__":
    unittest.main()
