"""Exact DET100 / NR100A / NRDOT1 / XTDOT2 metrics for LUMANR1N study."""
import json
import os
import subprocess
import sys
import time
from pathlib import Path

import cv2
import numpy as np

S = Path(os.environ.get("LUMANR1N_SCRATCH", str(Path.home() / "rawtonic-scratch/lumanr1n")))
REPO = Path(__file__).resolve().parents[2]
LENSFUN = REPO / "src-tauri/lensfun_db"
GATE_RAWS = Path(os.environ.get("RAWTONIC_PHOTO_GATE_REFS", str(Path.home() / "rawtonic-scratch/photo-gate-refs"))) / "raws"

sys.path.insert(0, str(REPO / "scripts/photo-gate"))
import logic  # noqa: E402

BASE_RECIPE = logic.gate_recipe(REPO)

EDITS = {
    "off": {"sharpness": 0, "lumaNoiseReduction": 0, "colorNoiseReduction": 0},
    "l0": {"sharpness": 0, "lumaNoiseReduction": 0},
    "def": {},
    "sh0": {"sharpness": 0},
    "s0l30": {"sharpness": 0, "lumaNoiseReduction": 30},
    "s0l60": {"sharpness": 0, "lumaNoiseReduction": 60},
    "ln30": {"lumaNoiseReduction": 30},
    "ln60": {"lumaNoiseReduction": 60},
    "cn0": {"colorNoiseReduction": 0},
    "cn0_sh0": {"sharpness": 0, "colorNoiseReduction": 0},
    "cn0_l0": {"sharpness": 0, "lumaNoiseReduction": 0, "colorNoiseReduction": 0},
}

NIND_EV = {"MVB-LouveFire_6400": 2.38}


def gt_id(scene: str) -> str:
    return "GT_" + scene.replace("MuseeL-", "").replace("MVB-", "")[:18]


def load16(path) -> np.ndarray:
    im = cv2.imread(str(path), cv2.IMREAD_UNCHANGED)
    if im is None:
        raise FileNotFoundError(path)
    if im.ndim == 3 and im.shape[2] == 4:
        im = im[..., :3]
    scale = 65535.0 if im.dtype == np.uint16 else 255.0
    return im[..., ::-1].astype(np.float32) / scale


def to_lin(x: np.ndarray) -> np.ndarray:
    return np.where(x <= 0.04045, x / 12.92, ((x + 0.055) / 1.055) ** 2.4).astype(np.float32)


def oklab(lin: np.ndarray) -> np.ndarray:
    M1 = np.array([
        [0.4122214708, 0.5363325363, 0.0514459929],
        [0.2119034982, 0.6806995451, 0.1073969566],
        [0.0883024619, 0.2817188376, 0.6299787005],
    ], np.float32)
    M2 = np.array([
        [0.2104542553, 0.7936177850, -0.0040720468],
        [1.9779984951, -2.4285922050, 0.4505937099],
        [0.0259040371, 0.7827717662, -0.8086757660],
    ], np.float32)
    l = lin[..., 0] * M1[0, 0] + lin[..., 1] * M1[0, 1] + lin[..., 2] * M1[0, 2]
    m = lin[..., 0] * M1[1, 0] + lin[..., 1] * M1[1, 1] + lin[..., 2] * M1[1, 2]
    s = lin[..., 0] * M1[2, 0] + lin[..., 1] * M1[2, 1] + lin[..., 2] * M1[2, 2]
    l = np.cbrt(np.maximum(l, 0.0))
    m = np.cbrt(np.maximum(m, 0.0))
    s = np.cbrt(np.maximum(s, 0.0))
    return np.stack([
        (l * M2[0, 0] + m * M2[0, 1] + s * M2[0, 2]) * 100.0,
        (l * M2[1, 0] + m * M2[1, 1] + s * M2[1, 2]) * 100.0,
        (l * M2[2, 0] + m * M2[2, 1] + s * M2[2, 2]) * 100.0,
    ], axis=-1).astype(np.float32)


def blur(x: np.ndarray, s: float) -> np.ndarray:
    return cv2.GaussianBlur(x, (0, 0), s) if s > 0 else x


def band(x: np.ndarray, lo: float, hi: float) -> np.ndarray:
    return blur(x, lo) - blur(x, hi)


def gain_match(N: np.ndarray, G: np.ndarray):
    nb, gb = blur(N, 8.0), blur(G, 8.0)
    y = gb.mean(axis=2)
    m = (y > 0.02) & (y < 0.7) & (nb.max(axis=2) < 0.95)
    g = np.array([
        (nb[..., k][m] * gb[..., k][m]).sum() / max((gb[..., k][m] ** 2).sum(), 1e-9)
        for k in range(3)
    ], np.float32)
    return N / g, g


def find_shift(NL: np.ndarray, GL: np.ndarray):
    h, w = GL.shape
    s = min(h, w, 2048)
    y0, x0 = (h - s) // 2, (w - s) // 2
    win = cv2.createHanningWindow((s, s), cv2.CV_32F)
    gb = np.ascontiguousarray(band(GL, 2.0, 8.0)[y0:y0 + s, x0:x0 + s])
    nb = np.ascontiguousarray(band(NL, 2.0, 8.0)[y0:y0 + s, x0:x0 + s])
    (dx, dy), resp = cv2.phaseCorrelate(gb, nb, win)
    return float(dx), float(dy), float(resp)


def shift_img(img: np.ndarray, dx: float, dy: float) -> np.ndarray:
    m = np.float32([[1, 0, dx], [0, 1, dy]])
    return cv2.warpAffine(img, m, (img.shape[1], img.shape[0]),
                          flags=cv2.INTER_LANCZOS4, borderMode=cv2.BORDER_REFLECT)


def nind_masks(G: np.ndarray) -> dict:
    L = G[..., 0]
    h, w = L.shape
    b = np.zeros_like(L, bool)
    mm = max(h, w) // 20
    b[mm:-mm, mm:-mm] = True
    lit = b & (L > 5) & (L < 97)
    e = cv2.boxFilter(band(L, 0.7, 4.0) ** 2, -1, (15, 15))
    flat = lit & (L > 20) & (L < 90) & (e <= np.percentile(e[lit], 25))
    tex = lit & (e >= np.percentile(e[lit], 90))
    wtex = lit & (e >= np.percentile(e[lit], 25)) & (e <= np.percentile(e[lit], 50))
    C = np.hypot(blur(G[..., 1], 3.0), blur(G[..., 2], 3.0))
    ntex = tex & (C < 2.5)
    g = np.hypot(cv2.Sobel(blur(L, 1.5), cv2.CV_32F, 1, 0),
                 cv2.Sobel(blur(L, 1.5), cv2.CV_32F, 0, 1))
    edge = (lit & (g >= np.percentile(g[lit], 98))).astype(np.uint8)
    k = lambda r: cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (2 * r + 1, 2 * r + 1))
    ring = lit & (cv2.dilate(edge, k(4)) > 0) & ~(cv2.dilate(edge, k(1)) > 0)
    ca, cb = blur(G[..., 1], 1.5), blur(G[..., 2], 1.5)
    cg = (np.hypot(cv2.Sobel(ca, cv2.CV_32F, 1, 0), cv2.Sobel(ca, cv2.CV_32F, 0, 1))
          + np.hypot(cv2.Sobel(cb, cv2.CV_32F, 1, 0), cv2.Sobel(cb, cv2.CV_32F, 0, 1)))
    cedge = lit & (cg >= np.percentile(cg[lit], 98))
    dark = b & (L > 3) & (L < 30)
    dk = b & (L > 5) & (L < 35)
    dtex = dk & (e >= np.percentile(e[dk], 75)) if dk.sum() > 1000 else np.zeros_like(dk)
    dflat = dk & (e <= np.percentile(e[dk], 25)) if dk.sum() > 1000 else np.zeros_like(dk)
    # True peaks mask (NR100B / NRDOT1 definition)
    r_gt, _ = residual_points(L)
    s_gt = 1.4826 * cv2.boxFilter(np.abs(r_gt), -1, (21, 21))
    peaks = lit & (r_gt > np.maximum(5.0 * s_gt, 6.0))
    return dict(
        lit=lit, flat=flat, tex=tex, wtex=wtex, ntex=ntex,
        ring=ring, cedge=cedge, dark=dark, dtex=dtex, dflat=dflat,
        peaks=peaks, r_gt=r_gt,
    )


def rms(x: np.ndarray, m: np.ndarray) -> float:
    return float(np.sqrt(np.mean(x[m] ** 2))) if m.any() else float("nan")


def slope(n: np.ndarray, g: np.ndarray, m: np.ndarray) -> float:
    return float((n[m] * g[m]).sum() / max((g[m] ** 2).sum(), 1e-9)) if m.any() else float("nan")


def residual_points(L: np.ndarray):
    q = np.clip(L / 100.0 * 65535.0, 0, 65535).astype(np.uint16)
    med = cv2.medianBlur(q, 5).astype(np.float32) / 65535.0 * 100.0
    med = cv2.medianBlur(np.clip(med / 100.0 * 65535.0, 0, 65535).astype(np.uint16), 5).astype(np.float32) / 65535.0 * 100.0
    r = L - med
    s = 1.4826 * cv2.boxFilter(np.abs(r), -1, (31, 31))
    return r, s


def detect_points(lab: np.ndarray, floor: float = 6.0, return_coords: bool = False) -> dict:
    L = lab[..., 0]
    h, w = L.shape
    mp = (h * w) / 1e6
    r, s = residual_points(L)
    thresh = np.maximum(6.0 * s, floor)
    C = np.hypot(lab[..., 1], lab[..., 2])

    def count_mask(mask):
        n, lbl, st, cen = cv2.connectedComponentsWithStats(mask.astype(np.uint8), connectivity=8)
        tot = col = 0
        coords = []
        for i in range(1, n):
            x, y, ww, hh, a = st[i]
            if a <= 9 and ww <= 4 and hh <= 4:
                tot += 1
                sl = lbl[y:y + hh, x:x + ww] == i
                if float(C[y:y + hh, x:x + ww][sl].mean()) > 6.0:
                    col += 1
                if return_coords:
                    coords.append((float(cen[i][0]), float(cen[i][1])))
        return tot / mp, col / mp, tot, coords

    pts_b, cpts_b, nb, cb = count_mask(r > thresh)
    pts_d, _, nd, cd = count_mask((-r) > thresh)
    out = dict(pts=pts_b, cpts=cpts_b, n_pts=nb, dpts=pts_d, n_dpts=nd)
    if return_coords:
        out["_b_coords"] = cb
        out["_d_coords"] = cd
    return out


def match_point_coords(a, b, tol: float = 3.0) -> int:
    if not a or not b:
        return 0
    bb = np.array(b, np.float32)
    grid = {}
    for i, (x, y) in enumerate(bb):
        grid.setdefault((int(x // 8), int(y // 8)), []).append(i)
    hit = 0
    for px, py in a:
        gx, gy = int(px // 8), int(py // 8)
        ok = False
        for dx in (-1, 0, 1):
            for dy in (-1, 0, 1):
                for i in grid.get((gx + dx, gy + dy), []):
                    if abs(bb[i][0] - px) <= tol and abs(bb[i][1] - py) <= tol:
                        ok = True
                        break
                if ok:
                    break
            if ok:
                break
        hit += int(ok)
    return hit


def nind_metrics(N: np.ndarray, G: np.ndarray, mk: dict, gt_b_coords=None,
                 compute_pts: bool = True, lab_raw_for_pts=None, luma_only: bool = False) -> dict:
    DL = N[..., 0] - G[..., 0]
    g07 = blur(DL, 0.7)
    g2 = blur(DL, 2.0)
    g8 = blur(DL, 8.0)
    b07_8 = g07 - g8
    o = {
        "nL": rms(b07_8, mk["flat"]),
        "nLd": rms(b07_8, mk["dflat"]),
    }
    if not luma_only:
        o["nLlo"] = rms(g8 - blur(DL, 32.0), mk["flat"])
    # Mottle (NR100A mottle.py): RMS(2-8 px) / RMS(0-2 px) on flat
    m_fine = rms(DL - g2, mk["flat"])
    m_coarse = rms(g2 - g8, mk["flat"])
    o["mottle_fine"] = m_fine
    o["mottle_coarse"] = m_coarse
    o["mottle"] = m_coarse / max(m_fine, 1e-6)
    o["b0"] = rms(DL - g07, mk["flat"])

    bN_07 = blur(N[..., 0], 0.7)
    bN_2 = blur(N[..., 0], 2.0)
    bN_f = bN_07 - bN_2
    bG_f = mk.get("bG_f")
    if bG_f is None:
        bG_f = band(G[..., 0], 0.7, 2.0)
    bG_m = mk.get("bG_m")
    if bG_m is None:
        bG_m = band(G[..., 0], 2.0, 4.0)
    o["sF"] = slope(bN_f, bG_f, mk["tex"])
    o["sM"] = slope(bN_2 - blur(N[..., 0], 4.0), bG_m, mk["tex"])
    o["sFd"] = slope(bN_f, bG_f, mk["dtex"])
    o["sFw"] = slope(bN_f, bG_f, mk["wtex"])

    dl = DL[mk["lit"]]
    o["eL"] = float(np.sqrt(np.mean((dl - dl.mean()) ** 2)))
    o["ring"] = rms(b07_8, mk["ring"])
    o["ringx"] = float(np.sqrt(max(0.0, o["ring"] ** 2 - o["nL"] ** 2)))
    o["ringa"] = float(np.hypot(o["ringx"], o["nL"]))

    if not luma_only:
        D = N - G
        dab = [band(D[..., k], 0.7, 32.0) for k in (1, 2)]
        o["nC"] = float(np.hypot(rms(dab[0], mk["flat"]), rms(dab[1], mk["flat"])))
        dab_lo = [band(D[..., k], 4.0, 32.0) for k in (1, 2)]
        o["nClo"] = float(np.hypot(rms(dab_lo[0], mk["flat"]), rms(dab_lo[1], mk["flat"])))
        nb = np.concatenate([band(N[..., k], 1.0, 4.0)[mk["cedge"]] for k in (1, 2)])
        gb = np.concatenate([band(G[..., k], 1.0, 4.0)[mk["cedge"]] for k in (1, 2)])
        o["sC"] = float((nb * gb).sum() / max((gb ** 2).sum(), 1e-9))
        if mk["ntex"].any():
            fa = N[..., 1] - blur(N[..., 1], 2.0)
            fb = N[..., 2] - blur(N[..., 2], 2.0)
            o["fcN"] = float(np.hypot(rms(fa, mk["ntex"]), rms(fb, mk["ntex"])))
        else:
            o["fcN"] = float("nan")
        o["eC"] = float(np.sqrt(np.mean(D[..., 1][mk["lit"]] ** 2 + D[..., 2][mk["lit"]] ** 2)))

    if compute_pts:
        # True peak preservation (NRDOT1)
        r_n, _ = residual_points(N[..., 0])
        o["spk"] = slope(r_n, mk["r_gt"], mk["peaks"])
        src_pts = lab_raw_for_pts if lab_raw_for_pts is not None else N
        p = detect_points(src_pts, return_coords=(gt_b_coords is not None))
        o["pts"] = p["pts"]
        o["dpts"] = p["dpts"]
        if gt_b_coords is not None:
            nb_coords = p["_b_coords"]
            hit = match_point_coords(nb_coords, gt_b_coords, tol=3.0)
            mp = (src_pts.shape[0] * src_pts.shape[1]) / 1e6
            o["fpts"] = (len(nb_coords) - hit) / mp
    return o


def render_cli(cli_path: Path, src: str, out_tif: Path, edit_overrides: dict,
               ev: float = 0.0, disable_lens: bool = False, extra_env: dict = None) -> float:
    rec = dict(BASE_RECIPE)
    rec.update(edit_overrides)
    if ev != 0.0:
        rec["exposure"] = rec.get("exposure", 0.0) + ev
    if disable_lens:
        rec["lensCorrectionMode"] = "manual"
        rec["lensDistortionEnabled"] = False
        rec["lensVignetteEnabled"] = False
        rec["lensTcaEnabled"] = False
    rp = out_tif.with_suffix(".recipe.json")
    rp.write_text(json.dumps(rec, sort_keys=True))
    out_tif.unlink(missing_ok=True)
    env = dict(os.environ)
    if extra_env:
        env.update(extra_env)
    t0 = time.perf_counter()
    r = subprocess.run(
        [str(cli_path), "export", src, "--output", str(out_tif), "--format", "tiff",
         "--tiff-bit-depth", "16", "--adjustments", str(rp), "--lensfun-db", str(LENSFUN)],
        capture_output=True, text=True, env=env,
    )
    dt = time.perf_counter() - t0
    rp.unlink(missing_ok=True)
    if r.returncode != 0 or not out_tif.exists():
        raise RuntimeError(f"CLI failed ({src}): {(r.stderr or r.stdout)[-500:]}")
    return dt
