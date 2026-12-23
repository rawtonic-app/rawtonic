#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
import contextlib
import io
import os
import unittest
from unittest.mock import patch

import export_bytes


class ExportBytesTest(unittest.TestCase):
    def test_differences_and_failures_are_named(self):
        pairs = {"a/tone": ("1", "1"), "b/tone": ("1", "2"), "c/tone": ("1", "failed: x"),
                 "d/tone": ("failed: y", "failed: y")}
        self.assertEqual(export_bytes.judge(pairs),
                         ["b/tone: differs", "c/tone: this checkout failed: x", "d/tone: this checkout failed: y"])

    def run_main(self, blessed, env):
        def git(*args):
            return blessed if args[0] == "diff" else "0" * 40
        with patch.object(export_bytes, "git", side_effect=git), patch.dict(os.environ, env), \
                patch("sys.argv", ["export_bytes.py"]), contextlib.redirect_stdout(io.StringIO()) as out:
            return export_bytes.main(), out.getvalue()

    def test_a_blessed_change_is_the_photo_gates(self):
        code, out = self.run_main("scripts/photo-gate/baseline.json", {"RAWTONIC_PHOTO_GATE_REFS": ""})
        self.assertEqual(code, 0)
        self.assertIn("photo gate", out)

    def test_no_photos_is_no_pass(self):
        for refs in ("", "/nowhere"):
            code, out = self.run_main("", {"RAWTONIC_PHOTO_GATE_REFS": refs})
            self.assertEqual(code, 2)
            self.assertIn("not a pass", out)


if __name__ == "__main__":
    unittest.main()
