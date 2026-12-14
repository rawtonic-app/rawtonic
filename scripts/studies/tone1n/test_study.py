"""Unit tests for TONE1N study math, guards, and cache safety (no reference photos needed)."""
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import numpy as np

with patch.dict(os.environ, {"STUDY": ".", "RAWTONIC_PHOTO_GATE_REFS": "."}):
    import ramps
    import study


class Tone1nStudyTest(unittest.TestCase):
    def test_shoulders_match_knee_slope_asymptote_and_brightness(self):
        knee, white, beta = 0.88, 0.985, 2.0
        lam = ramps.solve_weibull_lambda(beta, t_ref=1.0)
        lc_k = ramps.solve_lc_krate(knee, white)
        xs = np.linspace(0.5, 8.0, 2000)
        params = {
            "rat": (beta, lam),
            "weib": (beta, lam),
            "lc": (lc_k, 0.0),
        }
        for shape, (b_val, l_val) in params.items():
            ys = ramps.shoulder_eval(xs, shape, knee, white, b_val, l_val)
            # Identity below knee
            self.assertTrue(np.allclose(ys[xs <= knee], xs[xs <= knee]))
            # Strictly monotone increasing
            self.assertTrue(np.all(np.diff(ys) >= 0.0))
            # Bounded by white target
            self.assertLessEqual(float(ys.max()), white + 1e-12)
            # C1 continuity at knee (slope = 1)
            eps = 1e-5
            slope = (ramps.shoulder_eval(np.array([knee + eps]), shape, knee, white, b_val, l_val)[0] - knee) / eps
            self.assertAlmostEqual(float(slope), 1.0, places=3)
        # Matched brightness at t = 1 (x = white) across all three forms
        yr = ramps.shoulder_eval(np.array([white]), "rat", knee, white, beta, lam)[0]
        yw = ramps.shoulder_eval(np.array([white]), "weib", knee, white, beta, lam)[0]
        ylc = ramps.shoulder_eval(np.array([white]), "lc", knee, white, lc_k, 0.0)[0]
        self.assertAlmostEqual(float(yr), float(yw), places=6)
        self.assertAlmostEqual(float(yr), float(ylc), places=6)

    def test_refuses_check_splits_for_sweep_and_shoulders_before_inputs(self):
        with patch.object(study, "inputs", side_effect=AssertionError):
            for split in ("chk", "fresh-check"):
                with self.assertRaises(ValueError):
                    study.run_shoulders(["post_rat_88"], split=split)
                with self.assertRaises(ValueError):
                    study.run_sweep("t", "sh=0;hl=1", split=split)

    def test_spec_cache_guard_rejects_mismatched_params_and_cli(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cli = root / "rawtonic"
            cli.write_bytes(b"binary-v1")
            d = root / "cfg"
            with patch.object(study, "CLI", cli):
                study.ensure_spec_dir(d, "sh=1;hl=0", {"split": "val"})
                study.ensure_spec_dir(d, "sh=1;hl=0", {"split": "val"})  # idempotent
                with self.assertRaises(ValueError):
                    study.ensure_spec_dir(d, "sh=2;hl=0", {"split": "val"})
                with self.assertRaises(ValueError):
                    study.ensure_spec_dir(d, "sh=1;hl=0", {"split": "fresh"})
                cli.write_bytes(b"binary-v2")
                with self.assertRaises(ValueError):
                    study.ensure_spec_dir(d, "sh=1;hl=0", {"split": "val"})
            # Changing regions.json changes the split input fingerprint
            reg_dir = root / "refs"
            reg_dir.mkdir()
            (reg_dir / "regions.json").write_text('{"f01": {"skin": [1, 2, 3, 4]}}')
            fp1 = study.split_input_fingerprint(reg_dir, "val", {"cli_sha256": "abc"})
            (reg_dir / "regions.json").write_text('{"f01": {"skin": [1, 2, 3, 5]}}')
            fp2 = study.split_input_fingerprint(reg_dir, "val", {"cli_sha256": "abc"})
            self.assertNotEqual(fp1, fp2)

    def test_shoulder_signature_detects_mismatched_reuse(self):
        s_rat = "sh=1;knee=0.93;white=0.9905;beta=2.0;lam=1.096745;hl=0"
        s_weib = "sh=8;knee=0.93;white=0.9905;beta=2.0;lam=1.096745;hl=1;xlo=-4.5"
        s_weib0 = "sh=8;knee=0.93;white=0.9905;beta=2.0;lam=1.096745;hl=0"
        self.assertEqual(study.shoulder_signature(s_weib), study.shoulder_signature(s_weib0))
        self.assertNotEqual(study.shoulder_signature(s_rat), study.shoulder_signature(s_weib))

    def test_flat_bright_patch_detail_and_skin_lookup(self):
        frame = np.full((300, 1200), 30, np.float32)
        frame[90:180, 250:310] = 70
        valid = np.ones_like(frame, bool)
        mask = study.bright_mask(frame, valid)
        self.assertTrue(mask[120, 280])
        self.assertFalse(mask[120, 200])
        self.assertAlmostEqual(study.detail(frame, frame == 70), 0.3, places=4)
        self.assertIsNone(study.detail(frame, ~valid))
        with tempfile.TemporaryDirectory() as td:
            p = Path(td)
            (p / "regions.json").write_text('{"f01": {"skin": [1, 2, 3, 4]}, "topic99": {"skin": [5, 6, 7, 8]}}')
            (p / "sources.json").write_text('[{"id": "f99", "topic": "topic99"}]')
            self.assertEqual(study.skin_box(p, "f01", {}), [1, 2, 3, 4])
            self.assertEqual(study.skin_box(p, "f99", {}), [5, 6, 7, 8])
            self.assertIsNone(study.skin_box(p, "f02", {}))
            # Single-annotation regions.json must NOT leak to an unrelated portrait ID
            p2 = Path(td) / "single"
            p2.mkdir()
            (p2 / "regions.json").write_text('{"f01": {"skin": [1, 2, 3, 4]}}')
            self.assertEqual(study.skin_box(p2, "f01", {}), [1, 2, 3, 4])
            self.assertIsNone(study.skin_box(p2, "f02", {}))


if __name__ == "__main__":
    unittest.main()
