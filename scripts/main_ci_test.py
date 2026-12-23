#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
import contextlib
import io
import subprocess
import unittest
from unittest.mock import patch

import main_ci


def run(number, status="completed", conclusion="success"):
    return {"run_number": number, "status": status, "conclusion": conclusion,
            "head_sha": f"{number:040x}", "html_url": f"https://example.invalid/{number}"}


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
                self.assertEqual(main_ci.main(), 3)
                self.assertIn("could not ask GitHub", out.getvalue())


if __name__ == "__main__":
    unittest.main()
