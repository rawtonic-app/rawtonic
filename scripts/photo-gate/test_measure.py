"""Tests of the photo gate's geometry check on synthetic frames (needs numpy and OpenCV, the gate's venv;
skipped without them, so `scripts/check.sh` on a host without the venv still runs test_logic.py).
Run: <refs>/.venv/bin/python scripts/photo-gate/test_measure.py"""
import json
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


@unittest.skipIf(measure is None, "needs numpy and OpenCV")
class CaptureOneTest(unittest.TestCase):
    def test_tiff_pixels(self):
        import reference_sources
        import tempfile

        photo = {"ref_h": "3", "ref_w": "4"}
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "test.tif"
            for pixels in (np.zeros((3, 4, 3), np.uint8), np.zeros((4, 3, 3), np.uint16),
                           np.zeros((3, 4), np.uint16)):
                self.assertTrue(cv2.imwrite(str(path), pixels))
                with self.assertRaisesRegex(ValueError, "RGB16"):
                    reference_sources.image(path, photo)
            bgr = np.full((3, 4, 3), [0, 256, 65535], np.uint16)
            self.assertTrue(cv2.imwrite(str(path), bgr))
            np.testing.assert_array_equal(reference_sources.image(path, photo), bgr[..., ::-1])

    def test_tiff_profile(self):
        import tempfile

        from PIL import Image, ImageCms

        import reference_sources

        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "test.tif"
            tiff = Image.new("RGB", (4, 3))
            srgb = ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes()
            tiff.save(path, icc_profile=srgb)
            reference_sources.check_srgb(path)
            for icc in (None, b"invalid ICC",
                        ImageCms.ImageCmsProfile(ImageCms.createProfile("LAB")).tobytes()):
                with self.subTest(icc=icc is not None):
                    tiff.save(path, icc_profile=icc)
                    with self.assertRaisesRegex(ValueError, "embedded sRGB"):
                        reference_sources.check_srgb(path)

    def test_gate_uses_target_and_its_own_neutral_for_one_edit(self):
        import tempfile
        from unittest.mock import patch

        import gate
        import reference_sources

        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            neutral = textured(1)
            camera_default = neutral // 2
            edited = 32768 + neutral // 2
            for directory, images in (
                ("refs/photo", {"def.png": camera_default, "exp+2.png": camera_default, "hl-100.png": neutral}),
                ("renders/photo", {"def.png": neutral, "exp+2.png": edited, "hl-100.png": neutral}),
                ("capture-one/16.6.6.9/photo", {"def.tif": neutral, "exp+2.tif": edited}),
            ):
                (root / directory).mkdir(parents=True)
                for filename, rgb in images.items():
                    self.assertTrue(cv2.imwrite(str(root / directory / filename), rgb[..., ::-1]))
            private = root / "capture-one/16.6.6.9/photo"
            source = reference_sources.Source("capture-one", "16.6.6.9", gate.sha256_file(private / "exp+2.tif"),
                                              gate.sha256_file(private / "def.tif"))
            photo = {"id": "photo", "ref_w": W, "ref_h": H}
            edits = ["def", "exp+2", "hl-100"]
            job = ("photo", edits, dict.fromkeys(edits, "def"), root, root / "renders",
                   None, root, True, photo)
            legacy = gate.measure_photo((*job, {}, root))
            bad_registration = dict(gate.registration(root / "renders", "photo", root), quality=0.0)
            with patch.object(measure, "register", return_value=bad_registration):
                failure = gate.measure_photo((*job, {"exp+2": source}, root))
            self.assertIn("capture-one 16.6.6.9: registration failed", failure["error"])
            self.assertEqual(failure["id"], "photo")
            self.assertEqual(failure["results"], {})
            mixed = gate.measure_photo((*job, {"exp+2": source}, root))
            self.assertNotIn("error", legacy)
            self.assertNotIn("error", mixed)
            for edit in ("def", "hl-100"):
                self.assertEqual(mixed["results"][edit], legacy["results"][edit])
            with patch.object(reference_sources, "align", side_effect=AssertionError("cache should skip alignment")):
                replay = gate.measure_photo((*job, {"exp+2": source}, root))
            self.assertEqual(json.dumps(replay, sort_keys=True), json.dumps(mixed, sort_keys=True))
            measured = mixed["results"]["exp+2"]
            self.assertEqual(measured["ref_sha256"], source.sha256)
            self.assertEqual(measured["base_sha256"], source.base_sha256)
            self.assertLess(measured["chg_median"], legacy["results"]["exp+2"]["chg_median"])


@unittest.skipIf(measure is None, "numpy / OpenCV not installed")
class SeriesFrames(unittest.TestCase):
    def test_round_trip_and_one_bright_tile(self):
        import io
        from types import SimpleNamespace
        import series

        dark = np.zeros((16, 24, 4), np.uint16)
        bright = dark.copy()
        bright[:2, :2, :3] = 65535
        values = [{"noise_level": i} for i in range(11)]
        header = json.dumps([24, 16, values]).encode() + b"\n"
        frames = dark.tobytes()*2 + bright.tobytes() + dark.tobytes()*9
        proc = SimpleNamespace(stdin=io.BytesIO(), stdout=io.BytesIO(header + frames*len(series.EDITS)))
        group = list(map(Path, series.GROUPS[0]))
        scores = series.score(proc, group, {})
        self.assertEqual(scores["car2/def/left"], [0, 100])
        self.assertEqual(scores["car2/exph/car1"], [0, 0])
        self.assertEqual(json.loads(proc.stdin.getvalue().splitlines()[1])["measures"], values)
        proc.stdout = io.BytesIO(header + dark.tobytes() + bright.tobytes())
        with self.assertRaisesRegex(ValueError, "changed rendered bytes"):
            series.score(proc, group, {})


@unittest.skipIf(measure is None, "numpy / OpenCV not installed")
class SeriesTiles(unittest.TestCase):
    """SERTILE1: the series tiles must let the whole frame contribute. The old grid dropped the bottom rows and
    right columns that did not fill a whole tile, so a change confined to those still moved nothing."""

    W, H = 125, 84   # rows=8, cols=12: a fixed-size grid kept only lab[:80, :120] and dropped 4 rows and 5 cols

    def _frame(self, y):
        rgb = np.repeat(y[..., None], 3, -1).astype(np.uint16)
        a4 = np.zeros((self.H, self.W, 4), np.uint16)
        a4[..., :3] = rgb
        return a4.tobytes()

    def test_change_only_in_the_last_row_moves_a_tile(self):
        import series
        y = np.full((self.H, self.W), 0.4 * 65535, np.float32)
        y2 = y.copy()
        y2[-1, :] = 0.9 * 65535
        moved = np.abs(series.tiles(self._frame(y2), self.W, self.H)[..., 0]
                       - series.tiles(self._frame(y), self.W, self.H)[..., 0]) > 0
        self.assertTrue(moved.any())                              # a tile moved
        self.assertTrue(np.all(np.any(moved, axis=1)[:-1] == 0))  # only the bottom row of tiles

    def test_change_only_in_the_last_column_moves_a_tile(self):
        import series
        y = np.full((self.H, self.W), 0.4 * 65535, np.float32)
        y2 = y.copy()
        y2[:, -1] = 0.9 * 65535
        moved = np.abs(series.tiles(self._frame(y2), self.W, self.H)[..., 0]
                       - series.tiles(self._frame(y), self.W, self.H)[..., 0]) > 0
        self.assertTrue(moved.any())                              # a tile moved
        self.assertTrue(np.all(np.any(moved, axis=0)[:-1] == 0))  # only the right column of tiles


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

    def test_no_unclipped_windows_produce_missing_maxima(self):
        rgb = _grey(0.5)
        rgb[..., 0] = 65535  # one clipped channel in every reference pixel
        ref = measure.Reference(rgb)
        ref_def = measure.Reference(_grey(0.4))
        s, w, _ = measure.measure(ref, measure.f32(rgb), np.ones(rgb.shape[:2], bool),
                                  ref_def, ref_def.lab)
        self.assertGreater(s["windows"], 0)
        self.assertTrue(w["refclip"].all())
        self.assertTrue(w["chg_refclip"].all())
        self.assertIsNone(s["worst_window"])
        self.assertIsNone(s["chg_worst_window"])
        json.dumps(s, allow_nan=False)

    def test_no_valid_pixels_produce_missing_distances(self):
        rgb = _grey(0.5)
        ref, ref_def = measure.Reference(rgb), measure.Reference(_grey(0.4))
        valid = np.zeros(rgb.shape[:2], bool)
        s, _, _ = measure.measure(ref, measure.f32(rgb), valid, ref_def, ref_def.lab)
        for field in ("median", "p95", "chg_median", "chg_p95"):
            self.assertIsNone(s[field], field)
        json.dumps(s, allow_nan=False)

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

    def test_blotch_but_not_a_uniform_offset_has_excess_contrast(self):
        ref = measure.Reference(_grey(.4))
        base = measure.f32(ref.rgb16)
        valid = np.ones(base.shape[:2], bool)
        for uniform in (False, True):
            new = base.copy()
            patch = new if uniform else new[32:64, 32:64]
            patch += .16
            spots = measure.spots(ref, new, base, valid)
            self.assertEqual(len(spots), 1)
            self.assertGreaterEqual(spots[0]["area"], 100)
            self.assertEqual(spots[0]["excess"] >= 5, not uniform)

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


def _lab_patch(L, a, b, h=120, w=160):
    """A flat CIELAB colour as 16-bit sRGB (OpenCV's float conversion, D65)."""
    lab = np.zeros((h, w, 3), np.float32)
    lab[..., 0], lab[..., 1], lab[..., 2] = L, a, b
    rgb = cv2.cvtColor(lab, cv2.COLOR_LAB2RGB)
    return np.rint(np.clip(rgb, 0, 1) * 65535).astype(np.uint16)


@unittest.skipIf(measure is None, "needs numpy and OpenCV (the gate's venv)")
class DirectedMeasures(unittest.TestCase):
    """MESSBAU1: the directed columns have the right sign and stay out of grey and dark scenes."""

    def test_chroma_ratio_reads_paler_saturated_colours(self):
        cr = measure.to_lab(measure.f32(np.concatenate([_lab_patch(55, 40, 30), _lab_patch(60, 2, 3)], 1)))
        ours = measure.to_lab(measure.f32(np.concatenate([_lab_patch(55, 36, 27), _lab_patch(60, 2, 3)], 1)))
        valid = np.ones(cr.shape[:2], bool)
        sat, top = measure.chroma_ratios(ours, cr, valid)
        self.assertAlmostEqual(sat, 0.9, delta=0.02)
        self.assertAlmostEqual(top, 0.9, delta=0.02)
        grey = measure.to_lab(measure.f32(_lab_patch(60, 2, 3)))
        self.assertEqual(measure.chroma_ratios(grey, grey, np.ones(grey.shape[:2], bool)), (None, None))

    def test_lift_per_band_has_a_sign(self):
        ref_def = measure.Reference(_lab_patch(45, 0, 0))
        ref = measure.Reference(_lab_patch(55, 0, 0))            # Camera Raw lifts the mid tones by 10
        ours_def = measure.f32(_lab_patch(45, 0, 0))
        valid = np.ones(ref.lab.shape[:2], bool)
        _, _, def_lab = measure.measure(ref_def, ours_def, valid)
        s, _, _ = measure.measure(ref, measure.f32(_lab_patch(40, 0, 0)), valid, ref_def, def_lab)   # ours darkens
        self.assertAlmostEqual(s["lift_mid_cr"], 10, delta=0.3)
        self.assertAlmostEqual(s["lift_mid"], -5, delta=0.3)
        self.assertIsNone(s["lift_sh"])
        self.assertAlmostEqual(s["tone_mid"], -15, delta=0.3)
        self.assertIn("flip", s)

    def test_highlight_detail_reads_flattened_highlights(self):
        yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
        tex = 88 + 6 * np.sin(xx / 3.0) * np.sin(yy / 4.0)
        flat = 88 + 1.5 * np.sin(xx / 3.0) * np.sin(yy / 4.0)
        valid = np.ones((H, W), bool)
        self.assertAlmostEqual(measure.hi_detail(flat, tex, valid), 0.25, delta=0.05)
        self.assertIsNone(measure.hi_detail(tex - 40, tex - 40, valid))    # no highlights

    def test_black_edge_sees_lens_corners_not_a_dark_subject(self):
        L = np.full((H, W), 50.0, np.float32)
        L[300:500, 500:700] = 0.0                                 # a black object inside the frame
        self.assertEqual(measure.black_edge(L), 0.0)
        yy, xx = np.mgrid[0:H, 0:W]
        L[np.hypot((xx - W / 2) / (W / 2), (yy - H / 2) / (H / 2)) > 1.25] = 0.0   # outside a lens's image circle
        self.assertGreater(measure.black_edge(L), 1.0)
        L[np.hypot((xx - W / 2) / (W / 2), (yy - H / 2) / (H / 2)) > 1.25] = 4.0   # dark grey corners are not black
        self.assertEqual(measure.black_edge(L), 0.0)

    def test_frame_of_a_wider_view(self):
        """Ours shows 10 % more around the same centre: scale 0.9 along both centre lines, Camera Raw's frame covered."""
        ours = np.full((VH, VW, 3), 30000, np.uint16)
        cr = ours.copy()
        reg = {"affine": [[0.9, 0, 0.05 * VW], [0, 0.9, 0.05 * VH]], "cx": [0] * 10, "cy": [0] * 10,
               "ref": [VW, VH], "ours": [VW, VH], "refine": []}
        mx, my, valid = measure.maps(reg)
        f = measure.frame(ours, cr, mx, my, valid)
        self.assertAlmostEqual(f["frame_scale"], 0.9, delta=0.005)
        self.assertGreater(f["frame_cover"], 99.0)
        self.assertEqual((f["black_edge"], f["black_edge_cr"]), (0.0, 0.0))
        self.assertAlmostEqual(f["corner"], 0.0, delta=1e-6)


VW, VH = 900, 600


def _scene(seed=5):
    """A colour scene larger than every view: smooth random texture in each channel plus hard-edged rectangles."""
    rng = np.random.default_rng(seed)
    ch = []
    for s in (2.5, 4.0, 6.0):
        c = cv2.GaussianBlur(rng.random((1500, 2200), np.float32), (0, 0), s)
        ch.append((c - c.min()) / (c.max() - c.min()))
    img = np.ascontiguousarray(np.stack(ch, -1) * 0.6 + 0.2)
    for _ in range(60):
        x, y = int(rng.integers(0, 2100)), int(rng.integers(0, 1400))
        cv2.rectangle(img, (x, y), (x + int(rng.integers(20, 120)), y + int(rng.integers(20, 120))),
                      tuple(float(v) for v in rng.random(3)), -1)
    return cv2.GaussianBlur(img, (0, 0), 1.0)


def _view(scene, wide=1.0, k=0.0, k2=0.0, zoom=1.0, shift=(0.0, 0.0), gamma=1.0, patch=None):
    """A 900x600 render of the scene: Camera Raw's framing at wide=1; `wide` > 1 shows more, k bends lines (barrel),
    k2 adds an r^4 term (a wavy profile the registration's cubic only approximates, so a fresh registration of
    another framing fits the border differently); zoom/shift then reframe that render as a similarity about the
    centre (a framing change of the same render). gamma changes the tone (another editor); patch = (y, x, size)
    pushes a square towards magenta (a real defect)."""
    cx, cy = (VW - 1) / 2, (VH - 1) / 2
    u, v = np.meshgrid(np.arange(VW, dtype=np.float64), np.arange(VH, dtype=np.float64))
    qx, qy = cx + (u - cx) / zoom + shift[0], cy + (v - cy) / zoom + shift[1]
    r2 = ((qx - cx) ** 2 + (qy - cy) ** 2) / (cx * cx + cy * cy)
    f = 1.6 * wide * (1 + k * r2 + k2 * r2 * r2)
    sx, sy = 1100 + f * (qx - cx), 750 + f * (qy - cy)
    out = cv2.remap(scene, sx.astype(np.float32), sy.astype(np.float32), cv2.INTER_LINEAR) ** gamma
    if patch is not None:
        y, x, s = patch
        out[y:y + s, x:x + s, 0] += 0.15
        out[y:y + s, x:x + s, 1] -= 0.15
    return np.rint(np.clip(out, 0, 1) * 65535).astype(np.uint16)


@unittest.skipIf(measure is None, "numpy / OpenCV not installed")
class ChainRegistration(unittest.TestCase):
    """GATEREG1: a render whose framing changed is registered from the baseline's registration and the measured
    geometry between our two renders, so an intended framing change leaves no edge spots and a real defect is
    still found."""

    @classmethod
    def setUpClass(cls):
        cls.scene = _scene()
        cls.cr = _view(cls.scene, k=-0.04, k2=0.08)   # Camera Raw's own, wavy lens correction
        cls.old = _view(cls.scene, wide=1.09, k=0.015, gamma=1.08)   # baseline: wider than Camera Raw, barrel

    def gate(self, new, old=None, folder=None):
        """measure_photo on a one-photo set (default render only) against the baseline render (`old`, default the
        class's), and the verdict; in `folder` (kept, so its caches are reused) or a temporary one."""
        import tempfile
        with tempfile.TemporaryDirectory() as t:
            return self._gate(Path(folder or t), new, old)

    def _gate(self, t, new, old):
        import gate
        import logic
        for d, im in (("refs/p", self.cr), ("base/p", self.old if old is None else old), ("new/p", new)):
            (t / d).mkdir(parents=True, exist_ok=True)
            measure.save16(t / d / "def.png", im)
        (t / "crops").mkdir(exist_ok=True)
        o = gate.measure_photo(("p", ["def"], {"def": "def"}, str(t), str(t / "new"), str(t / "base"),
                                str(t / "crops"), False, {}, {}, t))
        self.assertNotIn("error", o)
        r = o["results"]["def"]
        verdict, failures, warnings, _ = logic.decide({}, ["p"], {("p", "def"): r}, {("p", "def"): o["base"]["def"]},
                                                      partial=True, compared=True)
        return r, failures, warnings

    def test_similarity_recovers_a_framing_change(self):
        new = _view(self.scene, wide=1.09, k=0.015, gamma=1.08, zoom=1.09, shift=(3.0, -2.0))
        S, n = measure.similarity(self.old, new)
        # new pixel u shows old position c + (u - c) / 1.09 + shift: old q -> new c + 1.09 (q - shift - c)
        c = np.array([(VW - 1) / 2, (VH - 1) / 2])
        want = np.array([[1.09, 0, 0], [0, 1.09, 0]])
        want[:, 2] = c - 1.09 * (np.array([3.0, -2.0]) + c)
        corners = np.array([[0, 0], [VW - 1, 0], [0, VH - 1], [VW - 1, VH - 1]], np.float64)
        err = (corners @ S[:, :2].T + S[:, 2]) - (corners @ want[:, :2].T + want[:, 2])
        self.assertLess(np.abs(err).max(), 0.2)
        self.assertGreater(n, measure.CHAIN_MIN_INLIERS)

    def test_framing_change_passes_without_edge_spots(self):
        new = _view(self.scene, wide=1.09, k=0.015, gamma=1.08, zoom=1.09, shift=(3.0, -2.0))
        r, failures, warnings = self.gate(new)
        self.assertTrue(r["geometry_moved"] > measure.GEOM_MOVED_PX)
        self.assertTrue(r["geometry_chain"]["used"], r["geometry_chain"])
        self.assertEqual(failures, [])
        self.assertEqual([x for x in r["spots"] if x["kind"] == "worse"], [])
        self.assertEqual(r["worse_windows"], [])

    def test_a_fresh_registration_of_the_framing_change_reads_as_edge_spots(self):
        # the defect this path fixes (LENSK1F): registering the reframed render to Camera Raw on its own fits the
        # border differently from the baseline's registration, and the gate reports spots there
        new = _view(self.scene, wide=1.09, k=0.015, gamma=1.08, zoom=1.09, shift=(3.0, -2.0))
        keep = measure.CHAIN_MIN_PX
        measure.CHAIN_MIN_PX = float("inf")
        try:
            r, failures, warnings = self.gate(new)
        finally:
            measure.CHAIN_MIN_PX = keep
        self.assertFalse(r["geometry_chain"]["used"])
        worse = [x for x in r["spots"] if x["kind"] == "worse" and x["area"] >= 100]
        self.assertTrue(worse and any("spot" in w for w in warnings), warnings)
        self.assertEqual(failures, [])  # misregistration alone adds no local contrast
        for x in worse:   # all of them near the frame's border
            self.assertLess(min(x["px"], x["py"], VW - x["px"] - x["w"], VH - x["py"] - x["h"]), 60, x)

    def test_a_reframing_that_covers_less_of_the_frame_passes(self):
        # the baseline already shows Camera Raw's framing and the new render is 9 % tighter, so it covers only the
        # middle of the frame: both renders are measured on the pixels both cover, else border windows lose their
        # outer pixels in one render only and read as worse
        old = _view(self.scene, k=0.015, gamma=1.08, patch=(200, 40, 50))   # an error both keep, at the crop edge
        new = old.astype(np.float32)
        yy, xx = np.mgrid[0:VH, 0:VW].astype(np.float32)
        cx, cy = (VW - 1) / 2, (VH - 1) / 2
        new = cv2.remap(new, cx + (xx - cx) / 1.09, cy + (yy - cy) / 1.09, cv2.INTER_LINEAR)
        r, failures, _ = self.gate(np.rint(new).astype(np.uint16), old=old)
        self.assertTrue(r["geometry_chain"]["used"], r["geometry_chain"])
        self.assertEqual(failures, [])

    def test_a_moved_render_keeps_its_own_numbers_for_a_bless_and_caches_them_apart(self):
        # the comparison uses the pixels both renders cover; a bless records the render's own numbers, and the two
        # measurements never share a cache entry (a rerun from the caches gives the same result)
        # here the lens correction widens the frame: the new render covers the border the baseline did not
        import tempfile
        import gate
        new = _view(self.scene, k=0.015, gamma=1.08, patch=(200, 40, 50))
        yy, xx = np.mgrid[0:VH, 0:VW].astype(np.float32)
        cx, cy = (VW - 1) / 2, (VH - 1) / 2
        old = np.rint(cv2.remap(new.astype(np.float32), cx + (xx - cx) / 1.09, cy + (yy - cy) / 1.09,
                                cv2.INTER_LINEAR)).astype(np.uint16)
        with tempfile.TemporaryDirectory() as t:
            t = Path(t)
            first = self.gate(new, old=old, folder=t)
            again = self.gate(new, old=old, folder=t)
            caches = sorted(x.name for x in (t / "new/p").glob("metrics-*.json"))
            r = first[0]
            self.assertEqual(len(caches), 2, caches)
            self.assertEqual((again[0]["median"], again[0]["standalone"]["median"], again[1]),
                             (r["median"], r["standalone"]["median"], first[1]))
            self.assertNotEqual(r["standalone"]["median"], r["median"])
            gate.bless(t, t / "new", "c0", "cli", {("p", "def"): r}, t / "baseline.json")
            stored = json.loads((t / "baseline.json").read_text())["renders"]["p/def"]
        self.assertEqual(stored["median"], round(r["standalone"]["median"], 4))
        self.assertNotIn("standalone", stored)

    def test_a_poor_composed_registration_falls_back(self):
        keep = measure.REG_QUALITY_MIN
        measure.REG_QUALITY_MIN = 1.01   # no registration can reach it
        try:
            new = _view(self.scene, wide=1.09, k=0.015, gamma=1.08, zoom=1.09)
            reg, info = measure.chain_registration(measure.register(self.old, self.cr), self.old, new, self.cr)
        finally:
            measure.REG_QUALITY_MIN = keep
        self.assertIsNone(reg)
        self.assertIn("matches Camera Raw only", info["reason"])

    def test_framing_and_distortion_change_passes(self):
        # LENSK1F-like: the lens correction changed (less barrel) and the render was reframed
        new = _view(self.scene, wide=1.09, k=0.03, gamma=1.08, zoom=1.08)
        r, failures, _ = self.gate(new)
        self.assertTrue(r["geometry_chain"]["used"], r["geometry_chain"])
        self.assertEqual(failures, [])

    def test_real_defect_is_still_found_after_a_framing_change(self):
        for patch in ((280, 400, 30), (250, 20, 20)):   # inside the frame and 20 px from its left border
            new = _view(self.scene, wide=1.09, k=0.015, gamma=1.08, zoom=1.09, shift=(3.0, -2.0), patch=patch)
            r, failures, _ = self.gate(new)
            self.assertTrue(r["geometry_chain"]["used"])
            worse = [x for x in r["spots"] if x["kind"] == "worse"]
            self.assertEqual(len(worse), 1, worse)
            y, x, s = patch
            self.assertLess(abs(worse[0]["py"] + worse[0]["h"] / 2 - (y + s / 2)), s)
            self.assertLess(abs(worse[0]["px"] + worse[0]["w"] / 2 - (x + s / 2)), s)
            self.assertTrue(any("spot" in f for f in failures), failures)

    def test_tone_change_keeps_the_baselines_registration(self):
        r, failures, _ = self.gate(_view(self.scene, wide=1.09, k=0.015, gamma=1.1))
        self.assertNotIn("geometry_moved", r)
        self.assertNotIn("geometry_chain", r)
        self.assertEqual(failures, [])

    def test_near_identity_is_not_chained(self):
        base_reg = measure.register(self.old, self.cr)
        new = _view(self.scene, wide=1.09, k=0.015, gamma=1.08, shift=(0.6, 0.0))
        reg, info = measure.chain_registration(base_reg, self.old, new, self.cr)
        self.assertIsNone(reg)
        self.assertFalse(info["used"])
        self.assertLess(info["corner_px"], measure.CHAIN_MIN_PX)

    def test_a_local_warp_after_a_framing_change_is_still_found(self):
        # the reframed render also has a small region pushed 8 px sideways (a geometry bug): the smooth residual
        # field does not follow it, so it stays a difference the gate reports
        new = _view(self.scene, wide=1.09, k=0.015, gamma=1.08, zoom=1.09).astype(np.float32)
        yy, xx = np.mgrid[0:VH, 0:VW].astype(np.float32)
        bump = 8 * np.exp(-(((xx - 600) / 8) ** 2 + ((yy - 300) / 8) ** 2))
        new = cv2.remap(new, xx + bump, yy, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)
        r, failures, _ = self.gate(np.rint(new).astype(np.uint16))
        self.assertTrue(r["geometry_chain"]["used"])
        worse = [x for x in r["spots"] if x["kind"] == "worse"]
        self.assertTrue(worse and all(abs(x["px"] + x["w"] / 2 - 600) < 30 and abs(x["py"] + x["h"] / 2 - 300) < 30
                                      for x in worse), worse)

    def test_a_change_the_composed_geometry_cannot_follow_is_registered_on_its_own(self):
        # a much stronger barrel than the residual field can follow: the old path (own registration to Camera Raw)
        new = _view(self.scene, wide=1.09, k=0.08, gamma=1.08, zoom=1.09)
        reg, info = measure.chain_registration(measure.register(self.old, self.cr), self.old, new, self.cr)
        self.assertIsNone(reg, info)
        self.assertGreater(info["residual_px"], measure.CHAIN_MAX_RESIDUAL)
        r, _, warnings = self.gate(new)
        self.assertFalse(r["geometry_chain"]["used"])
        self.assertTrue(any("registered to Camera Raw on its own" in w for w in warnings), warnings)


@unittest.skipIf(measure is None, "needs OpenCV")
class Detail(unittest.TestCase):
    def test_only_unmatched_points_count(self):
        import detail_metrics as dm
        clean = np.full((100, 100), 30, np.float32)
        clean[40, 40] = 80
        image = np.full_like(clean, 30)
        image[43, 43] = 80
        self.assertEqual(dm.false_mp(image, clean), 0)
        image[80, 80] = 80
        self.assertEqual(dm.false_mp(image, clean), 100)

    def test_smoothing_loses_fine_and_colour_detail(self):
        import detail_metrics as dm
        rng = np.random.default_rng(4)
        clean = rng.uniform(0.01, 0.6, (200, 200, 3)).astype(np.float32)
        clean[:70] *= .05
        base = dm.pair(clean, clean, (0, 0))
        soft = dm.pair(dm.blur(clean, 2), clean, (0, 0))
        for field in ("sF", "sFd", "sC"):
            self.assertLess(soft[field], base[field] - .1)
        self.assertGreater(soft["ring"], base["ring"] + .01)


if __name__ == "__main__":
    unittest.main(verbosity=1)
