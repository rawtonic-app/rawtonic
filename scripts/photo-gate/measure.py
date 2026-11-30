"""Photo gate measurement (numpy + OpenCV): ours vs frozen Camera Raw references, per photo x edit.

Both images are 16-bit sRGB. Ours is exported at full size and reduced to the reference's long edge with
INTER_AREA (as the references were). A registration of our default render to Camera Raw's default render
(ECC affine, then a smooth cubic displacement field from phase correlation of gradient tiles: lens and
geometry only, never local tone) is made once per baseline and reused for every edit and for the change
under test, so a change is measured on the same pixels as its baseline.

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
"""
import cv2
import numpy as np

METRIC_VERSION = 2   # 2: registration with two affine starts and a quality score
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
        self.clip_hi = (cr16 >= round(CLIP_HI * 65535)).any(-1)
        self.clip_lo = (cr16 <= round(CLIP_LO * 65535)).all(-1)


def clip_masks(rgb):
    return (rgb >= CLIP_HI).any(-1), (rgb <= CLIP_LO).all(-1)


def measure(ref, ours_w, valid, ref_def=None, ours_def_lab=None):
    """Summary and window arrays of one registered render (float sRGB on the reference grid) vs Camera Raw."""
    lab = to_lab(ours_w)
    de = de2000(lab, ref.lab)
    h, w = de.shape
    win, ys, xs = window_grid(h, w)
    area = win * win
    v = valid.astype(np.float32)
    good = valid & ~ref.ref_clipped
    m_all, n_valid = window_means(de, v, win, ys, xs)
    m_good, n_good = window_means(de, good.astype(np.float32), win, ys, xs)
    _, n_rc = window_means(de, (valid & ref.ref_clipped).astype(np.float32), win, ys, xs)
    ok = n_valid >= VALID_SHARE * area
    refclip = ok & (n_rc >= REFCLIP_SHARE * np.maximum(n_valid, 1))
    w_all = np.where(ok, np.where(refclip, m_all, m_good), np.nan)
    out = {"all": w_all.astype(np.float32), "refclip": refclip}
    for kind, cls in (("hi", ref.lab[..., 0] >= HI_L), ("sh", ref.lab[..., 0] <= SH_L)):
        mk = (valid & cls).astype(np.float32)
        mm, nn = window_means(de, mk, win, ys, xs)
        out[kind] = np.where(ok & (nn >= max(64, CLASS_SHARE * area)), mm, np.nan).astype(np.float32)
    dv = de[valid]
    o_hi, o_lo = clip_masks(ours_w)
    nv = max(1, int(valid.sum()))
    pct = lambda m: 100.0 * float((m & valid).sum()) / nv
    s = {
        "median": float(np.median(dv)) if dv.size else float("nan"),
        "p95": float(np.percentile(dv, 95)) if dv.size else float("nan"),
        "mean_hi": _mean(de, valid & (ref.lab[..., 0] >= HI_L)),
        "mean_sh": _mean(de, valid & (ref.lab[..., 0] <= SH_L)),
        "worst_window": float(np.nanmax(np.where(refclip, np.nan, w_all))) if np.isfinite(np.where(refclip, np.nan, w_all)).any() else float("nan"),
        "clip_hi_more": pct(o_hi & ~ref.clip_hi), "clip_hi_less": pct(~o_hi & ref.clip_hi),
        "clip_lo_more": pct(o_lo & ~ref.clip_lo), "clip_lo_less": pct(~o_lo & ref.clip_lo),
        "refclip_pct": pct(ref.ref_clipped),
        "windows": int(ok.sum()), "window_px": int(win),
    }
    s["clip_pp"] = s["clip_hi_more"] + s["clip_hi_less"] + s["clip_lo_more"] + s["clip_lo_less"]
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
    return s, out, lab


def _mean(x, m):
    return float(x[m].mean()) if m.sum() >= 64 else None


def worse_windows(base_w, new_w, limit=0.5):
    """Every window whose dE00 grew by more than `limit`, worst first (the verdict judges all of them)."""
    out = []
    for kind in ("all", "hi", "sh"):
        d = new_w[kind] - base_w[kind]
        ys, xs = np.where(np.isfinite(d) & (d > limit))
        for y, x in zip(ys, xs):
            out.append({"kind": kind, "y": int(y), "x": int(x), "base": float(base_w[kind][y, x]),
                        "new": float(new_w[kind][y, x]),
                        "ref_clipped": bool(new_w["refclip"][y, x] or base_w["refclip"][y, x])})
    out.sort(key=lambda w: w["base"] - w["new"])
    return out


SPOT_DE, SPOT_MIN_PX, SPOT_SIGMA = 5.0, 25, 1.5


def spots(ref, new_w, base_w, valid):
    """Connected areas (>= SPOT_MIN_PX reference pixels) where this change moved >= SPOT_DE dE00 (smoothed) further from
    (worse) or closer to (better) Camera Raw than the baseline: small local artefacts a window mean hides."""
    # on dE00 maps smoothed by a Gaussian of 1.5 px: coherent areas count, single-pixel texture and noise
    # differences (a local-contrast change moves foliage both ways) do not
    d = (cv2.GaussianBlur(de2000(to_lab(new_w), ref.lab), (0, 0), SPOT_SIGMA)
         - cv2.GaussianBlur(de2000(to_lab(base_w), ref.lab), (0, 0), SPOT_SIGMA))
    d = np.where(valid, d, 0)
    out = []
    for sign, kind in ((1, "worse"), (-1, "better")):
        n, lab, st, _ = cv2.connectedComponentsWithStats((sign * d >= SPOT_DE).astype(np.uint8), connectivity=8)
        for i in np.where(st[1:, 4] >= SPOT_MIN_PX)[0] + 1:
            m = lab == i
            out.append({"kind": kind, "area": int(st[i, 4]), "py": int(st[i, 1]), "px": int(st[i, 0]),
                        "h": int(st[i, 3]), "w": int(st[i, 2]), "peak": float(sign * d[m].max()),
                        "ref_clipped": bool(ref.ref_clipped[m].mean() > 0.5)})
    out.sort(key=lambda x: -x["area"])
    return out


def better_windows(base_w, new_w, limit=2.0):
    d = new_w["all"] - base_w["all"]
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


def geometry_shift(a16, b16):
    """(shift, structured): p99 displacement (px) between two of our renders of one photo over the tiles that
    hold structure, and the share of 48 px tiles that do; inf when their sizes differ, None when the
    structured share is below GEOM_MIN_STRUCTURED (the frame is too sparse to tell a shift from noise).
    Comparing our two renders, not each against Camera Raw, keeps tone changes from reading as geometry:
    registrations to Camera Raw differ by up to 4 px between renders of the same geometry.
    The smooth field comes from 48 px tiles of gradient magnitude of rank-equalised log luminance, which
    turns noise on black into strong gradients: a moon on black read 0.59 px for two renders that differ only
    in noise (c140, renderVersion 25 vs 26). So the gradients count only inside `structure_mask`, and the p99
    is taken over tiles holding structure, not over a field that is zero where nothing was measured."""
    if a16.shape != b16.shape:
        return float("inf"), 1.0
    mask = structure_mask(a16, b16)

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
