"""Small controls with the gate environment, no reference photos needed."""
import os
import unittest
from unittest.mock import patch

import numpy as np

with patch.dict(os.environ, {"STUDY": ".", "RAWTONIC_PHOTO_GATE_REFS": "."}):
    import run
    import score


class StudyTest(unittest.TestCase):
    def test_sweep_refuses_both_checks_before_reading_inputs(self):
        with patch.object(run, "inputs", side_effect=AssertionError):
            for split in ("chk", "fresh-check"):
                with self.assertRaises(ValueError):
                    run.render(split, True)

    def test_flat_bright_patch_is_not_edge_contrast(self):
        frame = np.full((300, 1200), 30, np.float32)
        frame[90:180, 250:310] = 70
        valid = np.ones_like(frame, bool)
        mask = score.bright_mask(frame, valid)
        self.assertTrue(mask[120, 280])
        self.assertFalse(mask[120, 200])
        self.assertAlmostEqual(score.detail(frame, frame == 70), .3, places=4)
        self.assertIsNone(score.detail(frame, ~valid))

    def test_strength_does_not_depend_on_photo(self):
        for name in ("exph", "hl-100"):
            self.assertIn(run.levels(name, False)[0], run.GRID)
        for name in ("def", "exp+2"):
            self.assertEqual(run.levels(name, False), (0,))


if __name__ == "__main__":
    unittest.main()
