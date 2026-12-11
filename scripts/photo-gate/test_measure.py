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


def _grey(v, h=160, w=240):
    """A flat sRGB grey (0..1) as 16-bit, with a little texture so no channel sits exactly at the boundary."""
    y = np.full((h, w), v, np.float32) + 0.002 * np.sin(np.arange(w, dtype=np.float32))[None, :]
    return _frame(y)


@unittest.skipIf(measure is None, "numpy / OpenCV not installed")
class ChangeMeasure(unittest.TestCase):
    """GATED1: edits are judged on their effect, the default render on its absolute distance."""

    def windows(self, ours_def, ours_edit, cr_def, cr_edit):
        ref, ref_def = measure.Reference(_grey(cr_edit)), measure.Reference(_grey(cr_def))
        valid = np.ones(ref.lab.shape[:2], bool)
        od = measure.f32(_grey(ours_def))
        _, _, def_lab = measure.measure(ref_def, od, valid)
        s, w, _ = measure.measure(ref, measure.f32(_grey(ours_edit)), valid, ref_def, def_lab)
        return s, w

    def test_a_base_offset_does_not_count_against_a_right_edit(self):
        # our default 0.08 darker than Camera Raw's, the edit lifts both by the same Lab change
        cr_def, cr_edit = 0.40, 0.60
        ours_def = 0.32
        lab = lambda v: measure.to_lab(measure.f32(_grey(v)))[0, 0, 0]
        target = lab(ours_def) + lab(cr_edit) - lab(cr_def)
        ours_edit = min(np.linspace(0.3, 0.7, 4001), key=lambda v: abs(lab(v) - target))
        s, _ = self.windows(ours_def, ours_edit, cr_def, cr_edit)
        self.assertGreater(s["worst_window"], 3.0)        # absolute: the base offset
        self.assertLess(s["chg_worst_window"], 0.2)       # change: the edit does what Camera Raw's does

    def test_clipped_white_keeps_the_absolute_distance(self):
        # both edits reach white: the default render's offset is gone, nothing to charge to the edit
        s, _ = self.windows(0.30, 1.0, 0.45, 1.0)
        self.assertLess(s["chg_worst_window"], 0.2)

    def test_an_edit_window_is_worse_only_when_both_measures_are(self):
        _, base = self.windows(0.40, 0.60, 0.40, 0.60)
        _, both = self.windows(0.40, 0.70, 0.40, 0.60)            # same default, edit overshoots: both worse
        _, base_only = self.windows(0.32, 0.60, 0.40, 0.60)       # absolute right, change looks too strong
        self.assertTrue(measure.worse_windows(base, both, 2.0, prefix="chg_"))
        self.assertTrue(measure.worse_windows(base, base_only, 2.0, prefix="chg_") == [])
        self.assertTrue(all(w["measure"] == "change" for w in measure.worse_windows(base, both, 2.0, prefix="chg_")))

    def spots(self, ours_def, base_edit, new_edit, cr_def, cr_edit):
        ref, ref_def = measure.Reference(_grey(cr_edit)), measure.Reference(_grey(cr_def))
        valid = np.ones(ref.lab.shape[:2], bool)
        def_lab = measure.to_lab(measure.f32(_grey(ours_def)))
        return measure.spots(ref, measure.f32(_grey(new_edit)), measure.f32(_grey(base_edit)), valid,
                             (ref_def, def_lab, def_lab))

    def test_an_edit_spot_needs_both_measures_to_agree(self):
        # review r1: absolute better (0.50 -> 0.60 = Camera Raw's edit) but change worse (dark default): no spot
        s = self.spots(0.25, 0.50, 0.60, 0.40, 0.60)
        self.assertEqual([x for x in s if x["kind"] == "worse"], [])
        # the other disagreement: change better, absolute worse
        s = self.spots(0.25, 0.60, 0.50, 0.40, 0.60)
        self.assertEqual([x for x in s if x["kind"] == "worse"], [])
        # both worse: a spot
        s = self.spots(0.40, 0.60, 0.80, 0.40, 0.60)
        self.assertTrue([x for x in s if x["kind"] == "worse"])


@unittest.skipIf(measure is None, "needs numpy and OpenCV (the gate's venv)")
class Mess1Measures(unittest.TestCase):
    """MESS1: Halo90 sees a band an edit draws beside an edge, not an even lift; clipping kinds."""

    def test_halo90_band_beside_an_edge(self):
        yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
        # vertical edges every 200 px: dark (L* ~ 20) and light (L* ~ 70) stripes
        dark = ((xx // 200) % 2 == 0)
        L_def = np.where(dark, 20.0, 70.0).astype(np.float32)
        valid = np.ones((H, W), bool)
        prof = measure.edge_profiles(L_def, valid, measure.halo_seed("t"))
        even = np.where(dark, 10.0, 2.0).astype(np.float32)     # an even lift of each side
        self.assertLess(measure.halo90(prof, L_def, even), 0.5)
        dist = np.minimum(xx % 200, 200 - xx % 200)            # px to the nearest edge
        band = even - np.where(dark & (dist < 12), 6.0, 0.0)   # the lift drops in a 12 px band beside each edge
        self.assertGreater(measure.halo90(prof, L_def, band), 3.0)

    def test_clip_kinds(self):
        rgb = np.array([[[1.0, 1.0, 1.0], [1.0, 0.5, 0.2], [1.0, 1.0, 0.3], [0.9, 0.9, 0.9]]], np.float32)
        n, p = measure.clip_kinds(rgb)
        self.assertEqual(n.tolist(), [[True, False, False, False]])
        self.assertEqual(p.tolist(), [[False, True, True, False]])
        ref = measure.Reference(np.rint(rgb * 65535).astype(np.uint16))
        self.assertEqual(ref.clip_n.tolist(), n.tolist())
        self.assertEqual(ref.clip_p.tolist(), p.tolist())


if __name__ == "__main__":
    unittest.main(verbosity=1)
