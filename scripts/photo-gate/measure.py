"""Photo gate measurement (numpy + OpenCV): ours vs frozen Camera Raw references, per photo x edit.

Both images are 16-bit sRGB. Ours is exported at full size and reduced to the reference's long edge with
INTER_AREA (as the references were). A registration of our default render to Camera Raw's default render
(ECC affine, then a smooth cubic displacement field from phase correlation of gradient tiles: lens and
geometry only, never local tone) is made once per baseline and reused for every edit and for the change
under test, so a change is measured on the same pixels as its baseline; a change that moved the geometry is
registered from it through the measured geometry between our two renders (`chain_registration`, GATEREG1).

Per photo x edit (CIEDE2000 on CIELAB D65):
  median, p95          over the registered pixels
  windows              mean dE00 of every window of 1/16 of the long edge, overlapping by half; also over the
                       highlight (Camera Raw L* >= 90) and shadow (L* <= 10) pixels alone where they fill at
                       least 10 % of a window
  reference clipped    Camera Raw pixels with some but not all channels at 0 or 65535 lie on the sRGB
                       boundary (its colour was clipped there); a window with >= 25 % of them is marked and
                       is only warned about
  clip_pp              clipping disagreement in percentage points: pixels clipped (a channel >= 0.996, or
                       every channel <= 0.004) in one image and not in the other
  effect               how much of Camera Raw's effect (CIELAB change from its default render) our edit makes
                       along the same direction: sum(dOurs . dCR) / sum(|dCR|^2) over pixels where Camera Raw
                       changes by >= 2; effect_err = mean |dOurs - dCR| / mean |dCR|
  dL_bands             signed mean L* difference per 10-L* band of Camera Raw
  chg_*                (edits only) the same windows, classes and summary on the change measure: dE00 between
                       Lab(ours edit) - Lab(ours default) + Lab(Camera Raw default) and Lab(Camera Raw edit),
                       so a base-image error of our default render is not charged to the edit
                       (GATED1; notes: benchmark-results/c162d-2026-12-11). A pixel counts as reference
                       clipped where either Camera Raw render (edit or default) is; where either edit render
                       touches the sRGB boundary the absolute dE00 is kept (`change_de`).
  clipn_*, clipp_*     (MESS1) highlight clipping split by kind, percent of the registered pixels: neutral = all
                       three channels >= CLIP_HI (white), partial = one or two (a colour shift); `_ours`/`_cr` the
                       shares of each image, `clipn_more` ours neutral where Camera Raw is not, `clipp_more` ours
                       partial where Camera Raw is not (Camera Raw white or unclipped there)
  halo, halo_cr        (MESS1, edits only) Halo90 (LOCAL1/HALO1/FOSSCMP1): at the strongest edges of Camera Raw's
                       default render, the 90th percentile over both edge sides of |dL*(4-8 px) - dL*(16-24 px)| on
                       locally flat sides, dL* = the edit's L* change from its default render (ours: our two renders;
                       Camera Raw: its two); a band or halo the edit draws along edges. Pixels of the reference grid
                       (1200/900 px).

Directed columns (MESSBAU1, METRIC_VERSION 5; notes: benchmark-results/messbau1-2026-12-12). MESS2A and MESS2B found
that no symmetric distance (dE00, FLIP, SSIM, LPIPS, ...) follows a photographer's verdict, while directed errors do:
paler saturated colours, a tone band lifted too much or too little, lost highlight detail, black corners the
registration cuts away. Each column has a direction; 1 (ratios) or 0 (differences) is Camera Raw's value.
  chroma_sat           mean C* of ours over mean C* of Camera Raw on Camera Raw's saturated colours (C* > 30); < 1 paler
  chroma_top           the same on Camera Raw's most colourful tenth (C* >= its p90, where that tenth has C* >= 10)
  chg_chroma_*         (edits) the same on the change measure (our edit's change put on Camera Raw's default)
  tone_sh/mid/hi       signed mean L* ours - Camera Raw on Camera Raw's shadows (L* < 20), mid tones (20-70) and
                       highlights (>= 70)
  lift_*, lift_*_cr    (edits) the edit's mean L* change from its default render in the same bands of Camera Raw's
                       default: ours and Camera Raw's (too strong or too weak, with sign)
  hi_detail            highlight detail: mean gradient of L* (blurred 0.8 px) of ours over Camera Raw's in Camera
                       Raw's highlights (L* >= 80, eroded 2 px); < 1 flatter highlights
  flip                 LDR-FLIP (NVIDIA, BSD-3-Clause, `flip-evaluator`, no weights) mean over the registered
                       pixels at 67 pixels per degree; information only, None without the package
  frame_* (def only)   framing apart from the registration's fit, per photo: frame_scale = field of view of Camera Raw
                       over ours along the frame's centre lines (< 1: ours shows more, a lens crop missing), frame_cover
                       = percent of Camera Raw's frame our render covers; unregistered, on each image's own frame:
                       black_edge(_cr) = percent of the frame that is pure black (L* <= 0.5, blurred 1.5 px) and connected to
                       its border (black lens corners), corner(_cr) = mean L* of the four 12 % corners minus the
                       centre (35-65 %)
"""
import zlib

import cv2
import numpy as np

try:   # LDR-FLIP (BSD-3-Clause, no weights): an information column; the gate runs without it
    import flip_evaluator as _flip
except ImportError:
    _flip = None

REG_VERSION = 2      # registration: two affine starts and a quality score
METRIC_VERSION = 5   # 3: change-measure windows of the edits (GATED1); 4: clipping split and Halo90 (MESS1);
                     # 5: directed columns, framing and FLIP (MESSBAU1)
REG_QUALITY_MIN = 0.5
HI_L, SH_L = 90.0, 10.0
CLASS_SHARE = 0.10
REFCLIP_SHARE = 0.25
VALID_SHARE = 0.5
EFFECT_MIN_DE = 2.0
CLIP_HI, CLIP_LO = 0.996, 0.004
REF_EDGE_HI, REF_EDGE_LO = 65500, 32
GEOM_STRUCT_GRAD = 0.01      # geometry check: luminance per pixel (blurred 1.5 px) that counts as structure
GEOM_TILE_SHARE = 0.05       # a 48 px tile holds structure when this share of its pixels does
GEOM_MIN_STRUCTURED = 0.02   # fewer structured tiles than this share of the frame: geometry not judged


def load16(path):
    im = cv2.imread(str(path), cv2.IMREAD_UNCHANGED)
    if im is None:
        raise RuntimeError(f"cannot read {path}")
    if im.ndim == 2:
        im = cv2.cvtColor(im, cv2.COLOR_GRAY2BGR)
    im = im[:, :, :3][:, :, ::-1]
    if im.dtype != np.uint16:
        im = (im.astype(np.uint32) * 257).astype(np.uint16)
    return np.ascontiguousarray(im)


def save16(path, rgb16):
    tmp = str(path) + ".part.png"
    if not cv2.imwrite(tmp, np.ascontiguousarray(rgb16[:, :, ::-1])):
        raise RuntimeError(f"cannot write {path}")
    import os
    os.replace(tmp, path)


def reduce_to(rgb16, long_edge):
    h, w = rgb16.shape[:2]
    s = long_edge / max(h, w)
    size = (max(1, round(w * s)), max(1, round(h * s)))
    out = cv2.resize(rgb16.astype(np.float32), size, interpolation=cv2.INTER_AREA)
    return np.clip(np.rint(out), 0, 65535).astype(np.uint16)


def f32(rgb16):
    return rgb16.astype(np.float32) / 65535.0


def lum(rgb):
    return (0.2126 * rgb[..., 0] + 0.7152 * rgb[..., 1] + 0.0722 * rgb[..., 2]).astype(np.float32)


def equalise(y):
    v = y.ravel()[:: max(1, y.size // 200000)]
    qs = np.quantile(v, np.linspace(0, 1, 257))
    qs = np.maximum.accumulate(qs + np.arange(257) * 1e-9)
    return np.interp(y, qs, np.linspace(0, 1, 257)).astype(np.float32)


np.seterr(over="ignore", divide="ignore", invalid="ignore")  # Accelerate's matmul raises spurious flags


def _basis(x, y, w, h):
    u, v = x / w * 2 - 1, y / h * 2 - 1
    return np.stack([np.ones_like(u), u, v, u * u, u * v, v * v, u ** 3, u * u * v, u * v * v, v ** 3], -1)


def register(ours16, cr16):
    """Registration parameters mapping Camera Raw's grid onto ours: affine (2x3) and cubic displacement
    coefficients (2x10), both in reference pixels. Rank-equalised log luminance, so tone differences
    between the editors do not move it."""
    hc, wc = cr16.shape[:2]
    ho, wo = ours16.shape[:2]
    eo = equalise(np.log(lum(f32(ours16)) + 1e-3))
    ec = equalise(np.log(lum(f32(cr16)) + 1e-3))
    # two starts for the affine: rank-equalised log luminance (robust to tone differences) and plain
    # luminance blurred by 3 px (needed where noise fills most of the frame: a moon on black); keep the one
    # whose warp matches Camera Raw's structure better
    candidates = []
    for a, b in ((ec, eo), (cv2.GaussianBlur(lum(f32(cr16)), (0, 0), 3), cv2.GaussianBlur(lum(f32(ours16)), (0, 0), 3))):
        A0 = np.array([[wo / wc, 0, 0], [0, ho / hc, 0]], np.float32)
        try:
            _, A0 = cv2.findTransformECC(a, b, A0, cv2.MOTION_AFFINE,
                                         (cv2.TERM_CRITERIA_EPS | cv2.TERM_CRITERIA_COUNT, 200, 1e-6), None, 5)
        except cv2.error:
            pass
        candidates.append((_affine_quality(ours16, cr16, A0), A0))
    A = max(candidates, key=lambda t: t[0])[1]
    eo_w = cv2.warpAffine(eo, A, (wc, hc), flags=cv2.INTER_LINEAR | cv2.WARP_INVERSE_MAP,
                          borderMode=cv2.BORDER_REPLICATE)

    def gm(x):
        return np.hypot(cv2.Sobel(x, cv2.CV_32F, 1, 0), cv2.Sobel(x, cv2.CV_32F, 0, 1))
    ga, gb = gm(ec), gm(eo_w)
    T = 64
    win = cv2.createHanningWindow((T, T), cv2.CV_32F)
    pts = []
    for y in range(0, hc - T + 1, T // 2):
        for x in range(0, wc - T + 1, T // 2):
            ta, tb = ga[y:y + T, x:x + T], gb[y:y + T, x:x + T]
            if ta.std() < 1e-3 or tb.std() < 1e-3:
                continue
            (dx, dy), r = cv2.phaseCorrelate(ta, tb, win)
            if r > 0.15 and abs(dx) < 15 and abs(dy) < 15:
                pts.append((x + T / 2, y + T / 2, dx, dy, r))
    pts = np.array(pts, np.float64).reshape(-1, 5)
    cx, cy = np.zeros(10), np.zeros(10)
    if len(pts) >= 20:
        keep = np.ones(len(pts), bool)
        for _ in range(4):
            B = _basis(pts[keep, 0], pts[keep, 1], wc, hc) * pts[keep, 4:5]
            cx = np.linalg.lstsq(B, pts[keep, 2] * pts[keep, 4], rcond=None)[0]
            cy = np.linalg.lstsq(B, pts[keep, 3] * pts[keep, 4], rcond=None)[0]
            Bb = _basis(pts[:, 0], pts[:, 1], wc, hc)
            res = np.hypot(Bb @ cx - pts[:, 2], Bb @ cy - pts[:, 3])
            keep = res < max(0.75, np.percentile(res, 80))
    reg = {"affine": A.astype(float).tolist(), "cx": cx.tolist(), "cy": cy.tolist(), "ref": [wc, hc],
           "ours": [wo, ho], "tiles": int(len(pts)), "refine": []}
    # refinement: a smooth residual field from smaller tiles (lens profiles a cubic cannot follow), twice
    for _ in range(2):
        mx, my, _v = maps(reg)
        ew = cv2.remap(eo, mx, my, interpolation=cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)
        reg["refine"].append(_residual_field(ga, gm(ew)))
    mx, my, valid = maps(reg)
    reg["quality"] = structure_match(cv2.remap(f32(ours16), mx, my, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REFLECT),
                                     f32(cr16), valid)
    return reg


def structure_match(ours, cr, valid):
    """Correlation of gradient magnitudes of luminance blurred by 2 px (noise and grain do not count):
    about 0.75–1.0 for a registered photo, far lower when the registration failed."""
    def g(x):
        y = cv2.GaussianBlur(lum(x), (0, 0), 2)
        return np.hypot(cv2.Sobel(y, cv2.CV_32F, 1, 0), cv2.Sobel(y, cv2.CV_32F, 0, 1))
    a, b = g(ours)[valid], g(cr)[valid]
    return float(np.corrcoef(a, b)[0, 1]) if a.size > 100 and a.std() > 0 and b.std() > 0 else 0.0


def _affine_quality(ours16, cr16, A):
    hc, wc = cr16.shape[:2]
    w = cv2.warpAffine(f32(ours16), A, (wc, hc), flags=cv2.INTER_LINEAR | cv2.WARP_INVERSE_MAP,
                       borderMode=cv2.BORDER_REFLECT)
    return structure_match(w, f32(cr16), np.ones((hc, wc), bool))


def _residual_field(ga, gb, T=48):
    """Tile shifts (phase correlation of gradient magnitude) smoothed by normalised convolution with
    outliers dropped: a field in tile units that maps() adds to the sampling positions."""
    step = T // 2
    hc, wc = ga.shape
    ny, nx = (hc - T) // step + 1, (wc - T) // step + 1
    win = cv2.createHanningWindow((T, T), cv2.CV_32F)
    d = np.zeros((ny, nx, 2), np.float32)
    w = np.zeros((ny, nx), np.float32)
    for j in range(ny):
        for i in range(nx):
            ta, tb = ga[j * step:j * step + T, i * step:i * step + T], gb[j * step:j * step + T, i * step:i * step + T]
            if ta.std() < 1e-3 or tb.std() < 1e-3:
                continue
            (dx, dy), r = cv2.phaseCorrelate(ta, tb, win)
            if r > 0.2 and abs(dx) < 10 and abs(dy) < 10:
                d[j, i], w[j, i] = (dx, dy), r
    for _ in range(2):
        den = cv2.GaussianBlur(w, (0, 0), 1.5) + 1e-6
        f = np.stack([cv2.GaussianBlur(d[..., c] * w, (0, 0), 1.5) / den for c in range(2)], -1)
        w = np.where(np.hypot(*(d - f).transpose(2, 0, 1)) > 1.0, 0, w).astype(np.float32)
    den = cv2.GaussianBlur(w, (0, 0), 1.5)
    f = np.stack([cv2.GaussianBlur(d[..., c] * w, (0, 0), 1.5) / (den + 1e-6) for c in range(2)], -1)
    f[den < 0.05] = 0
    return {"T": T, "step": step, "dx": np.round(f[..., 0], 3).tolist(), "dy": np.round(f[..., 1], 3).tolist()}


def maps(reg):
    """Full-resolution remap (map_x, map_y) on Camera Raw's grid sampling ours, and the validity mask."""
    wc, hc = reg["ref"]
    wo, ho = reg["ours"]
    A = np.array(reg["affine"])
    yq, xq = np.mgrid[0:hc:8, 0:wc:8].astype(np.float64)
    Bq = _basis(xq, yq, wc, hc)
    fx = cv2.resize((Bq @ np.array(reg["cx"])).astype(np.float32), (wc, hc), interpolation=cv2.INTER_LINEAR)
    fy = cv2.resize((Bq @ np.array(reg["cy"])).astype(np.float32), (wc, hc), interpolation=cv2.INTER_LINEAR)
    xx, yy = np.meshgrid(np.arange(wc, dtype=np.float32), np.arange(hc, dtype=np.float32))
    px, py = xx + fx, yy + fy
    mx = (A[0, 0] * px + A[0, 1] * py + A[0, 2]).astype(np.float32)
    my = (A[1, 0] * px + A[1, 1] * py + A[1, 2]).astype(np.float32)
    for r in reg.get("refine", []):
        # field value at tile centres (T/2 + k * step); resample to every pixel, then compose
        dx, dy = np.array(r["dx"], np.float32), np.array(r["dy"], np.float32)
        gx = ((xx - r["T"] / 2) / r["step"]).astype(np.float32)
        gy = ((yy - r["T"] / 2) / r["step"]).astype(np.float32)
        ox = cv2.remap(dx, gx, gy, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)
        oy = cv2.remap(dy, gx, gy, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)
        mx, my = (cv2.remap(mx, xx + ox, yy + oy, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE),
                  cv2.remap(my, xx + ox, yy + oy, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE))
    if reg.get("chain"):
        # a geometry-moved render registered from the baseline's registration (chain_registration): the positions
        # above are in the baseline render, the chain takes them to the same scene points in this render
        mx, my = chain_apply(reg["chain"], mx, my)
    valid = (mx >= 2) & (my >= 2) & (mx < wo - 3) & (my < ho - 3)
    return mx, my, valid


def warp(rgb16, mx, my):
    return cv2.remap(f32(rgb16), mx, my, interpolation=cv2.INTER_LINEAR, borderMode=cv2.BORDER_REFLECT)


def to_lab(rgb):
    x = np.clip(rgb, 0, 1)
    lin = np.where(x <= 0.04045, x / 12.92, ((x + 0.055) / 1.055) ** 2.4).astype(np.float32)
    M = np.array([[0.4124564, 0.3575761, 0.1804375], [0.2126729, 0.7151522, 0.0721750],
                  [0.0193339, 0.1191920, 0.9503041]], np.float32)
    xyz = lin @ M.T / np.array([0.95047, 1.0, 1.08883], np.float32)
    f = np.where(xyz > 0.008856, np.cbrt(xyz), 7.787 * xyz + 16 / 116).astype(np.float32)
    return np.stack([116 * f[..., 1] - 16, 500 * (f[..., 0] - f[..., 1]), 200 * (f[..., 1] - f[..., 2])], -1)


def de2000(l1, l2):
    L1, a1, b1 = l1[..., 0], l1[..., 1], l1[..., 2]
    L2, a2, b2 = l2[..., 0], l2[..., 1], l2[..., 2]
    C1, C2 = np.hypot(a1, b1), np.hypot(a2, b2)
    Cb = (C1 + C2) / 2
    G = 0.5 * (1 - np.sqrt(Cb ** 7 / (Cb ** 7 + 25.0 ** 7)))
    a1p, a2p = (1 + G) * a1, (1 + G) * a2
    C1p, C2p = np.hypot(a1p, b1), np.hypot(a2p, b2)
    h1p = np.degrees(np.arctan2(b1, a1p)) % 360
    h2p = np.degrees(np.arctan2(b2, a2p)) % 360
    dLp, dCp = L2 - L1, C2p - C1p
    dh = h2p - h1p
    dh = np.where(dh > 180, dh - 360, np.where(dh < -180, dh + 360, dh))
    dh = np.where(C1p * C2p == 0, 0, dh)
    dHp = 2 * np.sqrt(C1p * C2p) * np.sin(np.radians(dh / 2))
    Lbp, Cbp = (L1 + L2) / 2, (C1p + C2p) / 2
    hs = h1p + h2p
    hbp = np.where(C1p * C2p == 0, hs,
                   np.where(np.abs(h1p - h2p) > 180, np.where(hs < 360, hs + 360, hs - 360) / 2, hs / 2))
    T = (1 - 0.17 * np.cos(np.radians(hbp - 30)) + 0.24 * np.cos(np.radians(2 * hbp))
         + 0.32 * np.cos(np.radians(3 * hbp + 6)) - 0.20 * np.cos(np.radians(4 * hbp - 63)))
    dth = 30 * np.exp(-(((hbp - 275) / 25) ** 2))
    RC = 2 * np.sqrt(Cbp ** 7 / (Cbp ** 7 + 25.0 ** 7))
    SL = 1 + 0.015 * (Lbp - 50) ** 2 / np.sqrt(20 + (Lbp - 50) ** 2)
    SC, SH = 1 + 0.045 * Cbp, 1 + 0.015 * Cbp * T
    RT = -np.sin(np.radians(2 * dth)) * RC
    return np.sqrt((dLp / SL) ** 2 + (dCp / SC) ** 2 + (dHp / SH) ** 2 + RT * (dCp / SC) * (dHp / SH)).astype(np.float32)


def window_grid(h, w):
    win = max(8, round(max(h, w) / 16))
    step = max(1, win // 2)
    ys = list(range(0, h - win + 1, step))
    xs = list(range(0, w - win + 1, step))
    return win, ys, xs


def window_means(values, mask, win, ys, xs):
    """Mean of values over mask in each window, and the masked pixel count."""
    S = cv2.integral((values * mask).astype(np.float64))
    C = cv2.integral(mask.astype(np.float64))
    Y, X = np.array(ys)[:, None], np.array(xs)[None, :]

    def box(I):
        return I[Y + win, X + win] - I[Y, X + win] - I[Y + win, X] + I[Y, X]
    s, c = box(S), box(C)
    with np.errstate(invalid="ignore", divide="ignore"):
        return s / c, c


class Reference:
    """One Camera Raw reference: its CIELAB, class masks and clip masks."""

    def __init__(self, cr16):
        self.rgb16 = cr16
        self.lab = to_lab(f32(cr16))
        edge = (cr16 >= REF_EDGE_HI) | (cr16 <= REF_EDGE_LO)
        self.ref_clipped = edge.any(-1) & ~edge.all(-1)
        hi = cr16 >= round(CLIP_HI * 65535)
        self.clip_hi = hi.any(-1)
        self.clip_lo = (cr16 <= round(CLIP_LO * 65535)).all(-1)
        self.clip_n = hi.all(-1)
        self.clip_p = self.clip_hi & ~self.clip_n


def clip_masks(rgb):
    return (rgb >= CLIP_HI).any(-1), (rgb <= CLIP_LO).all(-1)


def clip_kinds(rgb):
    """Highlight clipping by kind: neutral (every channel clipped: white) and partial (one or two channels: the
    colour shifts towards the clipped channels)."""
    hi = rgb >= CLIP_HI
    n = hi.all(-1)
    return n, hi.any(-1) & ~n


HALO_NEAR, HALO_FAR = (4, 5, 6, 7, 8), (16, 18, 20, 22, 24)
HALO_EDGE_PCT, HALO_SAMPLES, HALO_FLAT_L, HALO_MIN = 95, 3000, 6.0, 50


def edge_profiles(L_def, valid, seed):
    """Edge pixels of a default render's L* (top 5 % of the gradient of L* blurred 1 px, 30 px from the border,
    at most HALO_SAMPLES drawn with `seed`) with their unit normals (LOCAL1's `edge_profiles`)."""
    Lb = cv2.GaussianBlur(L_def.astype(np.float32), (0, 0), 1.0)
    gx = cv2.Sobel(Lb, cv2.CV_32F, 1, 0, ksize=3) / 8
    gy = cv2.Sobel(Lb, cv2.CV_32F, 0, 1, ksize=3) / 8
    mag = np.hypot(gx, gy)
    h, w = L_def.shape
    inner = np.zeros_like(valid)
    inner[30:h - 30, 30:w - 30] = True
    m = valid & inner
    if m.sum() < 100:
        return None
    ys, xs = np.nonzero(m & (mag >= np.percentile(mag[m], HALO_EDGE_PCT)) & (mag > 0))
    rng = np.random.default_rng(seed)
    if ys.size > HALO_SAMPLES:
        k = rng.choice(ys.size, HALO_SAMPLES, replace=False)
        ys, xs = ys[k], xs[k]
    nx, ny = gx[ys, xs] / mag[ys, xs], gy[ys, xs] / mag[ys, xs]
    return ys.astype(np.float32), xs.astype(np.float32), nx, ny


def _along(img, prof, ds):
    ys, xs, nx, ny = prof
    out = []
    for d in ds:
        mx = (xs + d * nx).astype(np.float32)[None]
        my = (ys + d * ny).astype(np.float32)[None]
        out.append(cv2.remap(img.astype(np.float32), mx, my, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REFLECT)[0])
    return np.mean(out, 0)


def halo90(prof, L_def, dL):
    """Halo90 (LOCAL1/HALO1/FOSSCMP1): p90 over both sides of every edge of |dL near (4-8 px) - dL far (16-24 px)|,
    only on sides that are flat in the default render (|L* near - L* far| < 6): a band the edit draws beside an
    edge. None with fewer than HALO_MIN flat sides."""
    if prof is None:
        return None
    vals = []
    for sgn in (1, -1):
        near, far = [sgn * d for d in HALO_NEAR], [sgn * d for d in HALO_FAR]
        flat = np.abs(_along(L_def, prof, near) - _along(L_def, prof, far)) < HALO_FLAT_L
        vals.append(np.abs(_along(dL, prof, near) - _along(dL, prof, far))[flat])
    v = np.concatenate(vals)
    return float(np.percentile(v, 90)) if v.size >= HALO_MIN else None


def halo_seed(pid):
    return zlib.crc32(pid.encode())


# Directed columns (MESSBAU1). Definitions follow BLIND2 (C* > 30, L* bands, highlight detail, corners) and MESS2A
# (most colourful tenth), notes: benchmark-results/blind2-2026-12-11, mess2a-2026-12-12.
CHROMA_SAT = 30.0            # Camera Raw C* from which a colour counts as saturated
CHROMA_TOP_PCT = 90          # Camera Raw's most colourful tenth ...
CHROMA_TOP_MIN = 10.0        # ... judged only where it holds colour (mean C* >= 10): no column for a grey photo
MIN_SHARE = 0.005            # a chroma or tone mask needs this share of the valid pixels (and >= 64 px)
TONE_BANDS = (("sh", -1.0, 20.0), ("mid", 20.0, 70.0), ("hi", 70.0, 101.0))   # Camera Raw L*
HI_DETAIL_L, HI_DETAIL_SHARE = 80.0, 0.002
BLACK_L, BLACK_BLUR = 0.5, 1.5   # pure black (sRGB about 2 of 255): dark shadows of a scene stay out
CORNER, CENTRE = 0.12, (0.35, 0.65)
FLIP_PPD = 67.0              # FLIP's default viewing condition


def chroma(lab):
    return np.hypot(lab[..., 1], lab[..., 2])


def _ratio(a, b, m):
    s = float(b[m].astype(np.float64).sum())
    return float(a[m].astype(np.float64).sum()) / s if s > 0 else None


def chroma_ratios(lab, ref_lab, valid):
    """(saturated, top): our mean C* over Camera Raw's on Camera Raw's saturated colours (C* > CHROMA_SAT) and on its
    most colourful tenth (mean C* >= CHROMA_TOP_MIN there); None where the mask is too small. Same pixels, so the
    ratio says paler (< 1) or more colourful (> 1) where Camera Raw's colour is strongest."""
    c, cr = chroma(lab), chroma(ref_lab)
    nmin = max(64, MIN_SHARE * int(valid.sum()))
    sat = valid & (cr > CHROMA_SAT)
    out_sat = _ratio(c, cr, sat) if sat.sum() >= nmin else None
    out_top = None
    if valid.sum() >= nmin:
        top = valid & (cr >= np.percentile(cr[valid], CHROMA_TOP_PCT))
        if top.sum() >= nmin and cr[top].mean() >= CHROMA_TOP_MIN:
            out_top = _ratio(c, cr, top)
    return out_sat, out_top


def band_means(d, ref_L, valid):
    """{band: mean of d over Camera Raw's L* band} for TONE_BANDS; None where a band is too small."""
    nmin = max(64, MIN_SHARE * int(valid.sum()))
    out = {}
    for name, lo, hi in TONE_BANDS:
        m = valid & (ref_L >= lo) & (ref_L < hi)
        out[name] = float(d[m].astype(np.float64).mean()) if m.sum() >= nmin else None
    return out


def hi_detail(L, ref_L, valid):
    """Highlight detail: mean |gradient| of our L* over Camera Raw's in Camera Raw's highlights (L* >= HI_DETAIL_L,
    eroded 2 px off their border), both blurred 0.8 px; None with too few highlight pixels (BLIND2)."""
    m = cv2.erode((valid & (ref_L >= HI_DETAIL_L)).astype(np.uint8), np.ones((5, 5), np.uint8)).astype(bool)
    if m.sum() < max(64, HI_DETAIL_SHARE * int(valid.sum())):
        return None

    def g(x):
        x = cv2.GaussianBlur(x.astype(np.float32), (0, 0), 0.8)
        return np.hypot(cv2.Sobel(x, cv2.CV_32F, 1, 0), cv2.Sobel(x, cv2.CV_32F, 0, 1))
    return _ratio(g(L), g(ref_L), m)


def flip_mean(ref_rgb, ours_w, valid):
    """Mean LDR-FLIP error over the valid pixels (both sRGB 0..1 on the reference grid), or None without FLIP."""
    if _flip is None or not valid.any():
        return None
    e = _flip.evaluate(np.ascontiguousarray(ref_rgb, np.float32), np.ascontiguousarray(np.clip(ours_w, 0, 1), np.float32),
                       "LDR", inputsRGB=True, applyMagma=False, computeMeanError=False,
                       parameters={"ppd": FLIP_PPD})[0]
    return float(np.squeeze(e)[valid].astype(np.float64).mean())


def black_edge(L):
    """Percent of the frame that is black (L* <= BLACK_L after a 1.5 px blur, so sensor noise does not break it up)
    and connected to the frame's border: black lens corners or stripes, not a dark subject inside the frame."""
    black = (cv2.GaussianBlur(L.astype(np.float32), (0, 0), BLACK_BLUR) <= BLACK_L).astype(np.uint8)
    n, lab = cv2.connectedComponents(black, connectivity=8)
    if n <= 1:
        return 0.0
    border = np.unique(np.concatenate([lab[0], lab[-1], lab[:, 0], lab[:, -1]]))
    border = border[border > 0]
    return 100.0 * float(np.isin(lab, border).mean()) if border.size else 0.0


def corner_minus_centre(L):
    """Mean L* of the four corners (CORNER of each side) minus the centre (CENTRE of each side)."""
    h, w = L.shape
    cy, cx = max(1, int(h * CORNER)), max(1, int(w * CORNER))
    corners = np.concatenate([L[:cy, :cx].ravel(), L[:cy, -cx:].ravel(), L[-cy:, :cx].ravel(), L[-cy:, -cx:].ravel()])
    centre = L[int(h * CENTRE[0]):int(h * CENTRE[1]), int(w * CENTRE[0]):int(w * CENTRE[1])]
    return float(corners.astype(np.float64).mean() - centre.astype(np.float64).mean())


def frame(ours16, cr16, mx, my, valid):
    """Framing of one photo's default render against Camera Raw's (MESSBAU1): the registration maps Camera Raw's
    frame into ours and the valid mask keeps only the overlap, so a missing lens crop (ours wider, black corners)
    or a tighter frame vanishes from every other measure (c043, h2_int242). frame_scale: Camera Raw's field of view
    over ours along the frame's centre lines (< 1 ours shows more); frame_cover: percent of Camera Raw's frame our
    render covers. black_edge and corner on each image's own, unregistered frame (what a viewer sees)."""
    h, w = mx.shape
    ho, wo = ours16.shape[:2]
    sx = float(mx[h // 2, -1] - mx[h // 2, 0]) / max(1, wo - 1)
    sy = float(my[-1, w // 2] - my[0, w // 2]) / max(1, ho - 1)
    out = {"frame_scale": float(np.sqrt(abs(sx * sy))), "frame_cover": 100.0 * float(valid.mean())}
    for suffix, im in (("", ours16), ("_cr", cr16)):
        L = to_lab(f32(im))[..., 0]
        out["black_edge" + suffix] = black_edge(L)
        out["corner" + suffix] = corner_minus_centre(L)
    return out


def directed(lab, ref, valid, ours_w, ref_def=None, ours_def_lab=None):
    """The directed columns of one registered render (MESSBAU1; module doc): chroma ratios, signed tone per band,
    highlight detail, FLIP; for an edit also the change-measure chroma and the lift per band, ours and Camera Raw's."""
    s = {}
    s["chroma_sat"], s["chroma_top"] = chroma_ratios(lab, ref.lab, valid)
    ref_L = ref.lab[..., 0]
    for b, v in band_means(lab[..., 0] - ref_L, ref_L, valid).items():
        s["tone_" + b] = v
    s["hi_detail"] = hi_detail(lab[..., 0], ref_L, valid)
    s["flip"] = flip_mean(f32(ref.rgb16), ours_w, valid)
    if ref_def is not None and ours_def_lab is not None:
        s["chg_chroma_sat"], s["chg_chroma_top"] = chroma_ratios(change_lab(lab, ours_def_lab, ref_def), ref.lab, valid)
        base_L = ref_def.lab[..., 0]
        ours_lift = band_means(lab[..., 0] - ours_def_lab[..., 0], base_L, valid)
        cr_lift = band_means(ref_L - base_L, base_L, valid)
        for b in ours_lift:
            s["lift_" + b], s["lift_" + b + "_cr"] = ours_lift[b], cr_lift[b]
    return s


def _windows(de, valid, ref_clipped, ref_L):
    """Window arrays of a dE00 map: whole windows (mean over pixels that are not reference clipped, or over
    all valid pixels where at least REFCLIP_SHARE of them are, which marks the window), highlight and
    shadow windows (Camera Raw L* classes), and the summary numbers drawn from them."""
    h, w = de.shape
    win, ys, xs = window_grid(h, w)
    area = win * win
    v = valid.astype(np.float32)
    good = valid & ~ref_clipped
    m_all, n_valid = window_means(de, v, win, ys, xs)
    m_good, n_good = window_means(de, good.astype(np.float32), win, ys, xs)
    _, n_rc = window_means(de, (valid & ref_clipped).astype(np.float32), win, ys, xs)
    ok = n_valid >= VALID_SHARE * area
    refclip = ok & (n_rc >= REFCLIP_SHARE * np.maximum(n_valid, 1))
    w_all = np.where(ok, np.where(refclip, m_all, m_good), np.nan)
    out = {"all": w_all.astype(np.float32), "refclip": refclip}
    for kind, cls in (("hi", ref_L >= HI_L), ("sh", ref_L <= SH_L)):
        mk = (valid & cls).astype(np.float32)
        mm, nn = window_means(de, mk, win, ys, xs)
        out[kind] = np.where(ok & (nn >= max(64, CLASS_SHARE * area)), mm, np.nan).astype(np.float32)
    dv = de[valid]
    unclipped = np.where(refclip, np.nan, w_all)
    s = {
        "median": float(np.median(dv)) if dv.size else float("nan"),
        "p95": float(np.percentile(dv, 95)) if dv.size else float("nan"),
        "mean_hi": _mean(de, valid & (ref_L >= HI_L)),
        "mean_sh": _mean(de, valid & (ref_L <= SH_L)),
        "worst_window": float(np.nanmax(unclipped)) if np.isfinite(unclipped).any() else float("nan"),
        "windows": int(ok.sum()), "window_px": int(win),
    }
    return s, out


def change_lab(lab, ours_def_lab, ref_def):
    """Our edit's change from our default render, put on Camera Raw's default render (the change measure)."""
    return lab - ours_def_lab + ref_def.lab


def change_de(lab, ours_w, ours_def_lab, ref, ref_def):
    """dE00 map of the change measure. Where our edit or Camera Raw's touches the sRGB boundary (a channel at
    white or every channel at black) the absolute distance is kept: clipping erases the default render's offset
    (both editors' clipped white is the same white), so carrying our default's error over would charge a
    base-image error to the edit there (SONYWB1's c203 Exposure +2 highlights)."""
    o_hi, o_lo = clip_masks(ours_w)
    at_edge = o_hi | o_lo | ref.clip_hi | ref.clip_lo
    de_c = de2000(change_lab(lab, ours_def_lab, ref_def), ref.lab)
    return np.where(at_edge, de2000(lab, ref.lab), de_c)


def measure(ref, ours_w, valid, ref_def=None, ours_def_lab=None, halo_prof=None):
    """Summary and window arrays of one registered render (float sRGB on the reference grid) vs Camera Raw.
    With Camera Raw's and our default render (an edit), also the change measure: windows `chg_all`,
    `chg_hi`, `chg_sh`, `chg_refclip` and summary fields `chg_median`, `chg_p95`, `chg_worst_window`,
    `chg_mean_hi`, `chg_mean_sh`; with `halo_prof` (edge_profiles of Camera Raw's default) also Halo90 of both
    edits (`halo`, `halo_cr`). Every render also gets the directed columns (`directed`, MESSBAU1)."""
    lab = to_lab(ours_w)
    de = de2000(lab, ref.lab)
    s, out = _windows(de, valid, ref.ref_clipped, ref.lab[..., 0])
    o_hi, o_lo = clip_masks(ours_w)
    nv = max(1, int(valid.sum()))
    pct = lambda m: 100.0 * float((m & valid).sum()) / nv
    s.update({
        "clip_hi_more": pct(o_hi & ~ref.clip_hi), "clip_hi_less": pct(~o_hi & ref.clip_hi),
        "clip_lo_more": pct(o_lo & ~ref.clip_lo), "clip_lo_less": pct(~o_lo & ref.clip_lo),
        "refclip_pct": pct(ref.ref_clipped),
    })
    s["clip_pp"] = s["clip_hi_more"] + s["clip_hi_less"] + s["clip_lo_more"] + s["clip_lo_less"]
    o_n, o_p = clip_kinds(ours_w)
    s.update({"clipn_ours": pct(o_n), "clipp_ours": pct(o_p), "clipn_cr": pct(ref.clip_n), "clipp_cr": pct(ref.clip_p),
              "clipn_more": pct(o_n & ~ref.clip_n), "clipp_more": pct(o_p & ~ref.clip_p)})
    bands = []
    dl = lab[..., 0] - ref.lab[..., 0]
    for b in range(10):
        m = valid & (ref.lab[..., 0] >= 10 * b) & (ref.lab[..., 0] < 10 * b + 10 + (b == 9))
        bands.append(round(float(dl[m].mean()), 3) if m.sum() >= 0.005 * nv else None)
    s["dL_bands"] = bands
    s["effect"], s["effect_err"] = None, None
    if ref_def is not None and ours_def_lab is not None:
        dc = ref.lab - ref_def.lab
        do = lab - ours_def_lab
        mag = np.linalg.norm(dc, axis=-1)
        m = valid & ~ref.ref_clipped & ~ref_def.ref_clipped & (mag >= EFFECT_MIN_DE)
        if m.sum() >= 0.01 * nv:
            c, o = dc[m].astype(np.float64), do[m].astype(np.float64)
            s["effect"] = float((o * c).sum() / (c * c).sum())
            s["effect_err"] = float(np.linalg.norm(o - c, axis=-1).mean() / np.linalg.norm(c, axis=-1).mean())
        de_c = change_de(lab, ours_w, ours_def_lab, ref, ref_def)
        cs, cw = _windows(de_c, valid, ref.ref_clipped | ref_def.ref_clipped, ref.lab[..., 0])
        for k in ("median", "p95", "worst_window", "mean_hi", "mean_sh"):
            s["chg_" + k] = cs[k]
        for k, v in cw.items():
            out["chg_" + k] = v
        if halo_prof is not None:
            Ld = ref_def.lab[..., 0]
            s["halo"] = halo90(halo_prof, Ld, lab[..., 0] - ours_def_lab[..., 0])
            s["halo_cr"] = halo90(halo_prof, Ld, ref.lab[..., 0] - Ld)
    s.update(directed(lab, ref, valid, ours_w, ref_def, ours_def_lab))
    return s, out, lab


def _mean(x, m):
    return float(x[m].mean()) if m.sum() >= 64 else None


def worse_windows(base_w, new_w, limit=0.5, prefix=""):
    """Every window whose dE00 grew by more than `limit` (`grew`), worst first (the verdict judges all of them).
    prefix "" compares the absolute windows. prefix "chg_" judges an edit (`measure` "change"): a window counts
    by the smaller of its growth on the change measure and on the absolute measure, so it is worse only where the
    slider's effect AND the photo moved away from Camera Raw. The change measure alone would also charge an
    unchanged edit for a changed default render where the edit compresses tones or colours (Shadows lift,
    Exposure into the highlights: carrying the full default offset over is then wrong; GATED1 measured it on
    SONYWB1's c203 and SHC2's h2_office208); the absolute measure alone charges an edit for its base image."""
    out = []
    for kind in ("all", "hi", "sh"):
        d = new_w[prefix + kind] - base_w[prefix + kind]
        if prefix:
            d = np.minimum(d, new_w[kind] - base_w[kind])
        ys, xs = np.where(np.isfinite(d) & (d > limit))
        for y, x in zip(ys, xs):
            out.append({"kind": kind, "measure": "change" if prefix else "absolute", "y": int(y), "x": int(x),
                        "base": float(base_w[prefix + kind][y, x]), "new": float(new_w[prefix + kind][y, x]),
                        "grew": float(d[y, x]),
                        "ref_clipped": bool(new_w[prefix + "refclip"][y, x] or base_w[prefix + "refclip"][y, x])})
    out.sort(key=lambda w: -w["grew"])
    return out


SPOT_DE, SPOT_MIN_PX, SPOT_SIGMA = 5.0, 25, 1.5


def spots(ref, new_w, base_w, valid, change=None):
    """Connected areas (>= SPOT_MIN_PX reference pixels) where this change moved >= SPOT_DE dE00 (smoothed) further from
    (worse) or closer to (better) Camera Raw than the baseline: small local artefacts a window mean hides.
    change = (Camera Raw's default Reference, our new default's Lab, the baseline default's Lab): judge an edit on
    the change measure (each render's change from its own default, put on Camera Raw's default)."""
    clipped = ref.ref_clipped
    def grew(de_new, de_base):
        # on dE00 maps smoothed by a Gaussian of 1.5 px: coherent areas count, single-pixel texture and noise
        # differences (a local-contrast change moves foliage both ways) do not
        return cv2.GaussianBlur(de_new, (0, 0), SPOT_SIGMA) - cv2.GaussianBlur(de_base, (0, 0), SPOT_SIGMA)
    new_lab, base_lab = to_lab(new_w), to_lab(base_w)
    d = grew(de2000(new_lab, ref.lab), de2000(base_lab, ref.lab))
    if change is not None:
        # as worse_windows: an edit's pixel got worse (better) only by the smaller move of the two measures when
        # both got worse (better); where they disagree it did not move
        ref_def, new_def_lab, base_def_lab = change
        dc = grew(change_de(new_lab, new_w, new_def_lab, ref, ref_def),
                  change_de(base_lab, base_w, base_def_lab, ref, ref_def))
        d = np.where((d > 0) & (dc > 0), np.minimum(d, dc), np.where((d < 0) & (dc < 0), np.maximum(d, dc), 0))
        clipped = clipped | ref_def.ref_clipped
    d = np.where(valid, d, 0)
    out = []
    for sign, kind in ((1, "worse"), (-1, "better")):
        n, lab, st, _ = cv2.connectedComponentsWithStats((sign * d >= SPOT_DE).astype(np.uint8), connectivity=8)
        for i in np.where(st[1:, 4] >= SPOT_MIN_PX)[0] + 1:
            m = lab == i
            # A colour offset across a frame is not a blotch. Require excess
            # contrast against an 8 px collar, in lightness or either colour axis.
            excess = 0.0
            if kind == "worse":
                collar = (cv2.dilate(m.astype(np.uint8), np.ones((17, 17), np.uint8)) > 0) & valid & ~m
                if collar.any():
                    def contrast(image):
                        return float(np.linalg.norm(image[m].mean(0, dtype=np.float64)
                                                    - image[collar].mean(0, dtype=np.float64)))
                    excess = contrast(new_lab) - max(contrast(base_lab), contrast(ref.lab))
            out.append({"kind": kind, "excess": excess, "area": int(st[i, 4]), "py": int(st[i, 1]), "px": int(st[i, 0]),
                        "h": int(st[i, 3]), "w": int(st[i, 2]), "peak": float(sign * d[m].max()),
                        "ref_clipped": bool(clipped[m].mean() > 0.5)})
    out.sort(key=lambda x: -x["area"])
    return out


def better_windows(base_w, new_w, limit=2.0, prefix=""):
    d = new_w[prefix + "all"] - base_w[prefix + "all"]
    return int((np.isfinite(d) & (d < -limit)).sum())


def structure_mask(a16, b16):
    """Pixels where either render has real structure: gradient of luminance blurred 1.5 px above
    GEOM_STRUCT_GRAD (luminance per pixel; sensor noise stays far below it: 90th percentile 0.005 on a noisy
    flat frame (hi13), 99th percentile 0.003 on c140's black sky), grown by 2 px so an edge that moved is
    inside the mask in both renders."""
    def g(x):
        y = cv2.GaussianBlur(lum(f32(x)), (0, 0), 1.5)
        return np.hypot(cv2.Sobel(y, cv2.CV_32F, 1, 0), cv2.Sobel(y, cv2.CV_32F, 0, 1)) / 8
    m = np.maximum(g(a16), g(b16)) > GEOM_STRUCT_GRAD
    return cv2.dilate(m.astype(np.uint8), np.ones((5, 5), np.uint8)).astype(bool)


def geometry_shift(a16, b16, inside=None):
    """(shift, structured): p99 displacement (px) between two of our renders of one photo over the tiles that
    hold structure, and the share of 48 px tiles that do; inf when their sizes differ, None when the
    structured share is below GEOM_MIN_STRUCTURED (the frame is too sparse to tell a shift from noise).
    Comparing our two renders, not each against Camera Raw, keeps tone changes from reading as geometry:
    registrations to Camera Raw differ by up to 4 px between renders of the same geometry.
    The smooth field comes from 48 px tiles of gradient magnitude of rank-equalised log luminance, which
    turns noise on black into strong gradients: a moon on black read 0.59 px for two renders that differ only
    in noise (c140, renderVersion 25 vs 26). So the gradients count only inside `structure_mask`, and the p99
    is taken over tiles holding structure, not over a field that is zero where nothing was measured.
    inside: only these pixels count (b warped onto a's grid has no content outside their overlap)."""
    if a16.shape != b16.shape:
        return float("inf"), 1.0
    mask = structure_mask(a16, b16)
    if inside is not None:
        mask &= inside

    def gm(x):
        e = equalise(np.log(lum(f32(x)) + 1e-3))
        return np.hypot(cv2.Sobel(e, cv2.CV_32F, 1, 0), cv2.Sobel(e, cv2.CV_32F, 0, 1)) * mask
    f = _residual_field(gm(a16), gm(b16))
    mag = np.hypot(np.array(f["dx"]), np.array(f["dy"]))
    T, step = f["T"], f["step"]
    ny, nx = mag.shape
    covered = np.array([[mask[j * step:j * step + T, i * step:i * step + T].mean() >= GEOM_TILE_SHARE
                         for i in range(nx)] for j in range(ny)], bool).reshape(ny, nx)
    structured = float(covered.mean()) if covered.size else 0.0
    if structured < GEOM_MIN_STRUCTURED:
        return None, structured
    return float(np.percentile(mag[covered], 99)), structured


# A render whose geometry moved (geometry_shift > GEOM_MOVED_PX) is registered from the baseline's registration
# composed with the measured geometry between our two renders (GATEREG1): an intended framing or distortion change
# then lands on the same Camera Raw pixels as its baseline, instead of a fresh registration to Camera Raw whose
# border fit differs from the baseline's and reads as edge spots (LENSK1F: 12 failures within 60 px of the border).
GEOM_MOVED_PX = 0.5
CHAIN_VERSION = 2   # 2: metrics of a moved render split into its own and the shared-pixel comparison
CHAIN_MIN_PX = 1.0         # the similarity must move a frame corner by at least this much (see chain_registration)
CHAIN_MAX_RESIDUAL = GEOM_MOVED_PX
CHAIN_MIN_INLIERS = 50


def similarity(a16, b16):
    """(S, inliers): the similarity (2x3: scale, rotation, shift) taking a pixel of render a to the same scene point
    in render b, fitted with RANSAC (fixed seed: the gate is deterministic) to SIFT matches of rank-equalised log
    luminance (robust to the tone differences of two builds); None with fewer than CHAIN_MIN_INLIERS agreeing
    matches."""
    def u8(x):
        return np.clip(equalise(np.log(lum(f32(x)) + 1e-3)) * 255 + 0.5, 0, 255).astype(np.uint8)
    sift = cv2.SIFT_create(nfeatures=6000)
    ka, da = sift.detectAndCompute(u8(a16), None)
    kb, db = sift.detectAndCompute(u8(b16), None)
    if da is None or db is None or len(ka) < CHAIN_MIN_INLIERS or len(kb) < CHAIN_MIN_INLIERS:
        return None
    good = [m[0] for m in cv2.BFMatcher(cv2.NORM_L2).knnMatch(da, db, k=2)
            if len(m) == 2 and m[0].distance < 0.75 * m[1].distance]
    if len(good) < CHAIN_MIN_INLIERS:
        return None
    pa = np.float32([ka[g.queryIdx].pt for g in good])
    pb = np.float32([kb[g.trainIdx].pt for g in good])
    cv2.setRNGSeed(20261212)
    S, inl = cv2.estimateAffinePartial2D(pa, pb, method=cv2.RANSAC, ransacReprojThreshold=1.0, maxIters=5000,
                                         confidence=0.999, refineIters=50)
    if S is None or int(inl.sum()) < CHAIN_MIN_INLIERS:
        return None
    return S.astype(np.float64), int(inl.sum())


def _field_at(r, qx, qy):
    """A residual field (`_residual_field`, tile units) sampled at pixel positions."""
    gx = ((qx - r["T"] / 2) / r["step"]).astype(np.float32)
    gy = ((qy - r["T"] / 2) / r["step"]).astype(np.float32)
    ox = cv2.remap(np.array(r["dx"], np.float32), gx, gy, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)
    oy = cv2.remap(np.array(r["dy"], np.float32), gx, gy, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)
    return ox, oy


def chain_apply(chain, qx, qy):
    """Positions in the baseline render -> the same scene points in the new render: the residual fields (the last
    refinement first, as maps() composes them) and then the similarity."""
    for r in reversed(chain["refine"]):
        ox, oy = _field_at(r, qx, qy)
        qx, qy = qx + ox, qy + oy
    S = np.array(chain["similarity"])
    return ((S[0, 0] * qx + S[0, 1] * qy + S[0, 2]).astype(np.float32),
            (S[1, 0] * qx + S[1, 1] * qy + S[1, 2]).astype(np.float32))


def chain_registration(base_reg, old16, new16, cr16):
    """(reg, info): the registration of `new16` (a render whose geometry moved against the baseline render `old16`)
    as the baseline's registration `base_reg` composed with the geometry from old16 to new16: a similarity (SIFT +
    RANSAC), then two passes of the smooth residual field `register` uses (a distortion change a similarity cannot
    follow; our two renders differ in geometry only, so this fit is far steadier than one to Camera Raw's tones).
    reg is None, and the caller registers new16 to Camera Raw on its own, when
      - no similarity was found,
      - the similarity moves no frame corner by CHAIN_MIN_PX (1 px) or more: the moved geometry is then not a
        framing change. Measured on renders of the same geometry with a strong tone change, not a bound
        (GATEREG1, notes: benchmark-results/gatereg1-2026-12-12): default vs Exposure +2 of the val photos, where
        the cutoff was chosen, fit at most 0.25 px from identity (median 0.02 px; 89 of 90, c140, a moon on
        black, gives no fit); held out, the chk photos' default vs Exposure +2 and both custom white balances
        (108 pairs) at most 0.12 px. 1 px is four times the largest and twice the 0.5 px move that starts this
        path, so a fit near identity does not replace the registration of a local warp,
      - the composed geometry still leaves more than CHAIN_MAX_RESIDUAL (the 0.5 px move threshold) between
        the two renders over their overlap, or too little structure to tell,
      - or the composed registration matches Camera Raw's structure below REG_QUALITY_MIN (an unregistered
        result only warns; a fresh registration may register where the baseline's did not).
    info (for the report): scale, rotation (degrees), shift (px), corner_px, inliers, residual_px, quality, used,
    and the reason when it was not used."""
    info = {"used": False}
    sim = similarity(old16, new16)
    if sim is None:
        info["reason"] = "no similarity between the two renders"
        return None, info
    S, n = sim
    ho, wo = old16.shape[:2]
    hn, wn = new16.shape[:2]
    corners = np.array([[0, 0], [wo - 1, 0], [0, ho - 1], [wo - 1, ho - 1]], np.float64)
    corner_px = float(np.hypot(*(corners @ S[:, :2].T + S[:, 2] - corners).T).max())
    info.update({"scale": round(float(np.sqrt(abs(np.linalg.det(S[:, :2])))), 5),
                 "rotation": round(float(np.degrees(np.arctan2(S[1, 0], S[0, 0]))), 4),
                 "shift": [round(float(S[0, 2]), 2), round(float(S[1, 2]), 2)],
                 "corner_px": round(corner_px, 3), "inliers": n})
    if corner_px < CHAIN_MIN_PX:
        info["reason"] = f"similarity within {CHAIN_MIN_PX} px of identity"
        return None, info
    chain = {"version": CHAIN_VERSION, "similarity": S.tolist(), "refine": []}
    eo = equalise(np.log(lum(f32(old16)) + 1e-3))
    en = equalise(np.log(lum(f32(new16)) + 1e-3))
    xx, yy = np.meshgrid(np.arange(wo, dtype=np.float32), np.arange(ho, dtype=np.float32))

    def gm(x):
        return np.hypot(cv2.Sobel(x, cv2.CV_32F, 1, 0), cv2.Sobel(x, cv2.CV_32F, 0, 1))

    def onto_old():
        cx, cy = chain_apply(chain, xx, yy)
        inside = (cx >= 2) & (cy >= 2) & (cx < wn - 3) & (cy < hn - 3)
        inside = cv2.erode(inside.astype(np.uint8), np.ones((5, 5), np.uint8)).astype(bool)
        return cx, cy, inside
    for _ in range(2):
        cx, cy, inside = onto_old()
        ew = cv2.remap(en, cx, cy, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)
        chain["refine"].append(_residual_field(gm(eo) * inside, gm(ew) * inside))
    cx, cy, inside = onto_old()
    nw = np.clip(np.rint(cv2.remap(new16.astype(np.float32), cx, cy, cv2.INTER_LINEAR,
                                   borderMode=cv2.BORDER_REPLICATE)), 0, 65535).astype(np.uint16)
    residual, structured = geometry_shift(old16, nw, inside)
    info["residual_px"] = None if residual is None else round(residual, 3)
    if residual is None or residual > CHAIN_MAX_RESIDUAL:
        info["reason"] = ("too little structure to check the composed geometry" if residual is None else
                          f"composed geometry leaves {residual:.2f} px > {CHAIN_MAX_RESIDUAL} px")
        return None, info
    reg = {k: v for k, v in base_reg.items() if k != "inputs"}
    reg.update(ours=[wn, hn], chain=chain)
    mx, my, valid = maps(reg)
    reg["quality"] = structure_match(cv2.remap(f32(new16), mx, my, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REFLECT),
                                     f32(cr16), valid)
    info["quality"] = round(reg["quality"], 3)
    if reg["quality"] < REG_QUALITY_MIN:
        # the baseline's registration did not match Camera Raw (or no longer does for this framing): composing it
        # would carry that misregistration over and turn this render's failures into warnings
        info["reason"] = f"composed registration matches Camera Raw only {reg['quality']:.2f} < {REG_QUALITY_MIN}"
        return None, info
    info["used"] = True
    return reg, info


def crop_strip(images, labels, y0, x0, win, scale=2):
    """Side-by-side crops (window with half a window of context each side) as an 8-bit BGR image."""
    h, w = images[0].shape[:2]
    pad = win // 2
    ya, yb = max(0, y0 - pad), min(h, y0 + win + pad)
    xa, xb = max(0, x0 - pad), min(w, x0 + win + pad)
    tiles = []
    for im, lab in zip(images, labels):
        c = np.clip(im[ya:yb, xa:xb] * 255 + 0.5, 0, 255).astype(np.uint8)[:, :, ::-1].copy()
        c = cv2.resize(c, (c.shape[1] * scale, c.shape[0] * scale), interpolation=cv2.INTER_NEAREST)
        ry, rx = (y0 - ya) * scale, (x0 - xa) * scale
        cv2.rectangle(c, (rx, ry), (rx + win * scale - 1, ry + win * scale - 1), (0, 255, 255), 1)
        bar = np.full((22, c.shape[1], 3), 32, np.uint8)
        cv2.putText(bar, lab, (4, 16), cv2.FONT_HERSHEY_SIMPLEX, 0.45, (235, 235, 235), 1, cv2.LINE_AA)
        tiles.append(np.vstack([bar, c]))
        tiles.append(np.full((tiles[-1].shape[0], 4, 3), 0, np.uint8))
    return np.hstack(tiles[:-1])
