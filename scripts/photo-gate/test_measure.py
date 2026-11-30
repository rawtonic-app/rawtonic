"""Tests of the photo gate's geometry check on synthetic frames (needs numpy and OpenCV, the gate's venv;
skipped without them, so `scripts/check.sh` on a host without the venv still runs test_logic.py).
Run: <refs>/.venv/bin/python scripts/photo-gate/test_measure.py"""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
try:
    import cv2
    import numpy as np
    import measure
except ImportError:   # no numpy / OpenCV on this host
    measure = None

W, H = 1200, 800


def _noise(seed, sigma):
    """Sensor noise of a raw is the same in two renders of it; what a processing change alters is only part of it
    (0.8 shared, 0.6 new: the same total variance)."""
    n = lambda k: np.random.default_rng(k).normal(0, sigma, (H, W)).astype(np.float32)
    return 0.8 * n(7) + 0.6 * n(seed)


def _frame(y):
    return np.rint(np.repeat(np.clip(y, 0, 1)[..., None], 3, -1) * 65535).astype(np.uint16)


def moon(noise_seed, dx=0.0):
    """A cratered disc on black sky with sensor noise (the c140 case), 16-bit RGB: the disc and its texture
    move by dx px, the noise comes from noise_seed."""
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    disc = 1 / (1 + np.exp((np.hypot(xx - 700 - dx, yy - 380) - 100) / 2.0))
    tex = cv2.GaussianBlur(np.random.default_rng(99).random((H, W + 20), np.float32), (0, 0), 4)
    tex = cv2.warpAffine((tex - tex.mean()) / tex.std(), np.float32([[1, 0, -dx], [0, 1, 0]]), (W + 20, H),
                         flags=cv2.INTER_LINEAR)[:, 10:W + 10]
    y = disc * (0.5 + 0.06 * tex)
    return _frame(y + _noise(noise_seed, 0.0006) * (1 + 4 * y))


def textured(noise_seed, dx=0.0):
    """Smooth random texture over the whole frame, shifted by dx px, plus fine noise."""
    base = cv2.GaussianBlur(np.random.default_rng(98).random((H, W + 20), np.float32), (0, 0), 3)
    base = (base - base.min()) / (base.max() - base.min())
    y = cv2.warpAffine(base, np.float32([[1, 0, -dx], [0, 1, 0]]), (W + 20, H), flags=cv2.INTER_LINEAR)[:, 10:W + 10]
    return _frame(y + _noise(noise_seed, 0.003))


@unittest.skipIf(measure is None, "numpy / OpenCV not installed")
class GeometryShift(unittest.TestCase):
    def test_moon_on_black_with_changed_noise_is_not_a_shift(self):
        a = moon(1)
        b = moon(2)   # same geometry, other noise
        shift, structured = measure.geometry_shift(a, b)
        self.assertIsNotNone(shift)
        self.assertGreaterEqual(structured, measure.GEOM_MIN_STRUCTURED)
        self.assertLess(shift, 0.5)

    def test_moon_on_black_that_moved_by_one_pixel_is_a_shift(self):
        a = moon(1)
        b = moon(2, dx=1.0)
        shift, _ = measure.geometry_shift(a, b)
        self.assertGreater(shift, 0.5)

    def test_textured_frame_one_pixel_shift_is_detected_and_noise_is_not(self):
        a = textured(3)
        same = textured(4)
        moved = textured(4, dx=1.0)
        self.assertLess(measure.geometry_shift(a, same)[0], 0.25)
        self.assertGreater(measure.geometry_shift(a, moved)[0], 0.5)

    def test_sparse_frame_is_not_judged(self):
        def dot(rng, dx=0.0):
            y = np.clip(rng.normal(0, 0.002, (H, W)), 0, 1).astype(np.float32)
            cv2.circle(y, (700 + int(dx), 380), 10, 0.6, -1, cv2.LINE_AA)
            return np.rint(np.repeat(y[..., None], 3, -1) * 65535).astype(np.uint16)
        shift, structured = measure.geometry_shift(dot(np.random.default_rng(1)), dot(np.random.default_rng(2), dx=1))
        self.assertIsNone(shift)
        self.assertLess(structured, measure.GEOM_MIN_STRUCTURED)

    def test_different_sizes_are_a_shift(self):
        a = moon(1)
        self.assertEqual(measure.geometry_shift(a, a[:-1])[0], float("inf"))


if __name__ == "__main__":
    unittest.main(verbosity=1)
