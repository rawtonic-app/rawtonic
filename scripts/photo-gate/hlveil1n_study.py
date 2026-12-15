"""HLVEIL1N study: counter-study to HLVEIL1A (Highlights -100 milky grey veil).

Study only, no product changes. Uses photo-gate's measure/logic helpers.
"""
import argparse
import csv
import hashlib
import json
from pathlib import Path
import sys

import cv2
import numpy as np

import logic
import measure as m


def contrast_hlveil1a(x, mask):
    """HLVEIL1A/GATEC2A K (11x11, sigma=1.5) and micro (5x5, sigma=0.8)."""
    out = {}
    for name, sigma, size in [("K", 1.5, 11), ("micro", 0.8, 5)]:
        y = cv2.GaussianBlur(x, (0, 0), sigma).astype(np.float64)
        k = (size, size)
        var = cv2.blur(y * y, k) - cv2.blur(y, k) ** 2
        out[name] = float(np.sqrt(max(0.0, float(np.median(var[mask])))))
    return out


def scharr_mag(x, sigma=0.8):
    """Scharr gradient magnitude in L*/px after light smoothing."""
    y = cv2.GaussianBlur(x.astype(np.float32), (0, 0), sigma)
    gx = cv2.Scharr(y, cv2.CV_32F, 1, 0) / 32.0
    gy = cv2.Scharr(y, cv2.CV_32F, 0, 1) / 32.0
    return np.hypot(gx, gy)


def indep_metrics(before, after, mask, tex_mask):
    """Independent veil metrics:
    1) grad_ratio: median Scharr gradient retention on textured highlight pixels.
    2) spread_ratio: (p90 - p10) L* tonal spread retention across highlight mask.
    """
    g0 = scharr_mag(before)
    g1 = scharr_mag(after)
    use = tex_mask if int(tex_mask.sum()) >= 64 else mask
    grad0 = float(np.median(g0[use]))
    grad1 = float(np.median(g1[use]))
    p10_0, p90_0 = np.percentile(before[mask], [10.0, 90.0])
    p10_1, p90_1 = np.percentile(after[mask], [10.0, 90.0])
    spread0 = float(p90_0 - p10_0)
    spread1 = float(p90_1 - p10_1)
    return {
        "grad0": grad0,
        "grad": grad1,
        "grad_ratio": grad1 / grad0 if grad0 > 1e-6 else float("nan"),
        "spread0": spread0,
        "spread": spread1,
        "spread_ratio": spread1 / spread0 if spread0 > 1e-6 else float("nan"),
        "tex_pixels": int(tex_mask.sum()),
    }


def checked_load16(path, sha):
    if hashlib.sha256(path.read_bytes()).hexdigest() != sha:
        raise ValueError(f"checksum mismatch: {path}")
    return m.load16(path)


def lstar(im16):
    return m.to_lab(m.f32(im16))[..., 0].copy()


def smoothstep(a, b, x):
    t = np.clip((x - a) / (b - a), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def bilateral_base(img, sigma_color=30.0, sigma_space=24.0):
    """Half-res bilateral base upsampled cleanly (stops at strong edges, keeps texture in detail)."""
    h, w = img.shape
    small = cv2.resize(img.astype(np.float32), (w // 2, h // 2), interpolation=cv2.INTER_AREA)
    # d=19 at half-res covers ~38 px diameter (~1.5*sigma_space)
    filt = cv2.bilateralFilter(small, d=19, sigmaColor=float(sigma_color), sigmaSpace=float(sigma_space / 2.0))
    return cv2.resize(filt, (w, h), interpolation=cv2.INTER_LINEAR).astype(np.float64)


def lstar_to_Y(L):
    f = (np.clip(L, 0.0, 100.0) + 16.0) / 116.0
    return np.where(L > 8.0, f ** 3, L / 903.3)


def Y_to_lstar(Y):
    Y = np.maximum(Y, 0.0)
    return np.where(Y > 0.008856, 116.0 * np.cbrt(Y) - 16.0, 903.3 * Y)


def apply_bilat_dg(L, mask, drop, base, g):
    """Family A: Bilateral Base-Detail Split with highlight-weighted detail gain g."""
    w = smoothstep(40.0, 100.0, base)
    detail = L - base
    # mean(L - out)[mask] = amp * mean(w[mask]) - g * mean((w * detail)[mask]) = drop
    w_mean = float(w[mask].mean())
    if w_mean <= 1e-6:
        return None, 0.0
    wd_mean = float((w * detail)[mask].mean())
    amp = (drop + g * wd_mean) / w_mean
    out = base - amp * w + (1.0 + g * w) * detail
    return out, amp


def apply_llap_dg(L, mask, drop, base, g, sigma_r):
    """Family D: Edge-gated Local-Laplacian-style detail gain (boosts texture |D|<sigma_r, zero on strong edges)."""
    w = smoothstep(40.0, 100.0, base)
    detail = L - base
    gated_detail = detail * np.exp(-((detail / sigma_r) ** 2))
    w_mean = float(w[mask].mean())
    if w_mean <= 1e-6:
        return None, 0.0
    wd_mean = float((w * gated_detail)[mask].mean())
    amp = (drop + g * wd_mean) / w_mean
    out = base - amp * w + detail + g * w * gated_detail
    return out, amp


def apply_log_dg(L, mask, drop, log_base, w, g):
    """Family B: Log-Luminance Bilateral Base-Detail Split with EV detail gain g."""
    Y = np.maximum(lstar_to_Y(L), 1e-6)
    logY = np.log2(Y)
    detail = logY - log_base

    def eval_amp(amp):
        out_log = log_base - amp * w + (1.0 + g * w) * detail
        out_L = Y_to_lstar(np.exp2(np.clip(out_log, -20.0, 2.0)))
        return out_L

    # Bisection for amp in [-1.0, 8.0] EV to match mean drop on mask
    lo, hi = -1.0, 8.0
    if float((L - eval_amp(hi))[mask].mean()) < drop:
        return None, hi
    for _ in range(20):
        mid = 0.5 * (lo + hi)
        d = float((L - eval_amp(mid))[mask].mean())
        if d < drop:
            lo = mid
        else:
            hi = mid
    amp = 0.5 * (lo + hi)
    return eval_amp(amp), amp


def apply_shoulder(L, mask, drop, pivot, k):
    """Family C: Strictly per-pixel shoulder-decompressing curve S_k(c * S_k^-1(z))."""
    u = np.clip(L / 100.0, 0.0, 1.0)
    above = u > pivot
    z = np.clip((u - pivot) / (1.0 - pivot), 0.0, 1.0)
    t = z / (1.0 + k * (1.0 - z))

    def eval_c(c):
        tc = c * t
        zp = (1.0 + k) * tc / (1.0 + k * tc)
        up = np.where(above, pivot + (1.0 - pivot) * zp, u)
        return up * 100.0

    # c=1 -> drop=0; c->0 -> max drop
    if float((L - eval_c(1e-4))[mask].mean()) < drop:
        return None, 1e-4
    lo, hi = 1e-4, 1.0
    for _ in range(22):
        mid = 0.5 * (lo + hi)
        d = float((L - eval_c(mid))[mask].mean())
        if d < drop:
            hi = mid
        else:
            lo = mid
    c = 0.5 * (lo + hi)
    return eval_c(c), c


def eval_candidate(out, L_before, cr0, mask, tex_mask, skin_mask, prof, c0, ind0, skin_k0):
    valid_range = bool(np.all((out >= -0.5) & (out <= 100.5)))
    out_c = np.clip(out, 0.0, 100.0)
    c1 = contrast_hlveil1a(out_c, mask)
    ind1 = indep_metrics(L_before, out_c, mask, tex_mask)
    halo = float(m.halo90(prof, cr0, out_c - L_before))
    drop = float((L_before - out_c)[mask].mean())
    k_rat = c1["K"] / c0["K"] if c0["K"] > 1e-6 else float("nan")
    m_rat = c1["micro"] / c0["micro"] if c0["micro"] > 1e-6 else float("nan")
    skin_dl = float(np.median(np.abs(out_c - L_before)[skin_mask])) if int(skin_mask.sum()) >= 64 else float("nan")
    skin_kr = float("nan")
    if int(skin_mask.sum()) >= 64 and skin_k0 is not None and skin_k0 > 1e-6:
        skin_kr = contrast_hlveil1a(out_c, skin_mask)["K"] / skin_k0
    return {
        "drop": drop,
        "K": c1["K"],
        "K_ratio": k_rat,
        "micro": c1["micro"],
        "micro_ratio": m_rat,
        "grad_ratio": ind1["grad_ratio"],
        "spread_ratio": ind1["spread_ratio"],
        "halo": halo,
        "skin_dL": skin_dl,
        "skin_K_ratio": skin_kr,
        "valid_range": valid_range,
    }


def run_fresh(refs, renders, c1_dir):
    paths = [refs.parent / name for name in ("set.tsv", "edits.tsv")]
    if tuple(hashlib.sha256(p.read_bytes()).hexdigest() for p in paths) != logic.FRESH_HASHES:
        raise ValueError("fresh manifest mismatch")
    photos, edits = logic.load_set(*paths)
    hashes = {(e["id"], e["edit"]): e["ref_sha256"] for e in edits}

    rows = []
    for pid in sorted(photos):
        cr0_16 = checked_load16(refs / pid / "def.png", hashes[pid, "def"])
        cr1_16 = checked_load16(refs / pid / "hl-100.png", hashes[pid, "hl-100"])
        cr0 = lstar(cr0_16)
        cr1 = lstar(cr1_16)
        valid = np.ones_like(cr0, dtype=bool)
        pairs = [("CR", 1.0, cr0, cr1)]

        for app, root, ext in [("RT", renders, ".png"), ("C1", c1_dir, ".tif")]:
            if root is None:
                continue
            f0 = root / pid / f"def{ext}"
            f1 = root / pid / f"hl-100{ext}"
            if app == "C1" and (not f0.exists() or not f1.exists()):
                continue
            im0 = m.load16(f0)
            im1 = m.load16(f1)
            reg = m.register(im0, cr0_16)
            if reg["quality"] < m.REG_QUALITY_MIN:
                raise ValueError(f"poor registration: {pid}/{app} ({reg['quality']:.3f})")
            u, v, ok = m.maps(reg)
            valid &= ok
            b0 = m.to_lab(m.warp(im0, u, v))[..., 0]
            b1 = m.to_lab(m.warp(im1, u, v))[..., 0]
            pairs.append((app, float(reg["quality"]), b0, b1))

        mask = valid & (cr0 > 70.0)
        tex_mask = mask & (scharr_mag(cr0) >= 0.5)
        prof = m.edge_profiles(cr0, valid, m.halo_seed(pid)) if int(mask.sum()) >= 64 else None
        if prof is not None and not prof[0].size:
            prof = None

        for app, quality, before, after in pairs:
            row = {
                "id": pid,
                "split": photos[pid]["split"],
                "app": app,
                "quality": f"{quality:.4f}",
                "pixels": int(mask.sum()),
                "tex_pixels": int(tex_mask.sum()),
            }
            if int(mask.sum()) >= 64:
                c0 = contrast_hlveil1a(before, mask)
                c1 = contrast_hlveil1a(after, mask)
                ind = indep_metrics(before, after, mask, tex_mask)
                drop = float((before - after)[mask].mean())
                halo = float(m.halo90(prof, cr0, after - before))
                row.update({
                    "drop": f"{drop:.4f}",
                    "K0": f"{c0['K']:.4f}",
                    "K": f"{c1['K']:.4f}",
                    "K_ratio": f"{c1['K'] / c0['K']:.4f}" if c0["K"] > 1e-6 else "nan",
                    "micro0": f"{c0['micro']:.4f}",
                    "micro": f"{c1['micro']:.4f}",
                    "micro_ratio": f"{c1['micro'] / c0['micro']:.4f}" if c0["micro"] > 1e-6 else "nan",
                    "grad0": f"{ind['grad0']:.4f}",
                    "grad": f"{ind['grad']:.4f}",
                    "grad_ratio": f"{ind['grad_ratio']:.4f}",
                    "spread0": f"{ind['spread0']:.4f}",
                    "spread": f"{ind['spread']:.4f}",
                    "spread_ratio": f"{ind['spread_ratio']:.4f}",
                    "halo": f"{halo:.4f}",
                })
            rows.append(row)
    return rows


def run_ceiling(refs, renders, out_tsv, only_llap=False):
    photos, edits = logic.load_set()
    bases = {(r["id"], r["name"]): r["ref_sha256"] for r in logic.load_bases()}

    fields = [
        "id", "method", "param", "pixels", "drop",
        "K0", "K", "K_ratio", "micro_ratio", "grad_ratio", "spread_ratio",
        "halo", "skin_dL", "skin_K_ratio", "valid_range",
    ]
    rows = []

    val_edits = [e for e in edits if photos[e["id"]]["split"] == "val" and e["edit"] == "hl-100"]
    for idx, e in enumerate(val_edits):
        pid = e["id"]
        base_name = e["cr_base"]
        cr0_16 = checked_load16(refs / pid / f"{base_name}.png", bases[pid, base_name])
        cr1_16 = checked_load16(refs / pid / "hl-100.png", e["ref_sha256"])
        rt0_16 = m.load16(renders / pid / "def.png")
        rt1_16 = m.load16(renders / pid / "hl-100.png")

        reg_path = renders / pid / "registration-v2.json"
        if reg_path.exists():
            reg = json.loads(reg_path.read_text())
        else:
            reg = m.register(rt0_16, cr0_16)
        if reg["quality"] < m.REG_QUALITY_MIN:
            raise ValueError(f"poor registration: {pid}")
        u, v, valid = m.maps(reg)

        cr0_lab = m.to_lab(m.f32(cr0_16))
        cr0 = cr0_lab[..., 0].copy()
        cr1 = lstar(cr1_16)
        rt0_lab = m.to_lab(m.warp(rt0_16, u, v))
        rt0 = rt0_lab[..., 0].copy()
        rt1 = m.to_lab(m.warp(rt1_16, u, v))[..., 0].copy()

        mask = valid & (cr0 > 70.0)
        if int(mask.sum()) < 64:
            continue
        cr_drop = float((cr0 - cr1)[mask].mean())
        if cr_drop <= 0.0:
            continue

        tex_mask = mask & (scharr_mag(cr0) >= 0.5)
        skin_mask = (
            valid
            & (cr0_lab[..., 0] >= 35.0) & (cr0_lab[..., 0] <= 80.0)
            & (cr0_lab[..., 1] >= 10.0) & (cr0_lab[..., 1] <= 35.0)
            & (cr0_lab[..., 2] >= 10.0) & (cr0_lab[..., 2] <= 35.0)
        )
        prof = m.edge_profiles(cr0, valid, m.halo_seed(pid))
        if prof is not None and not prof[0].size:
            prof = None

        c0_cr = contrast_hlveil1a(cr0, mask)
        c0_rt = contrast_hlveil1a(rt0, mask)
        if c0_cr["K"] <= 1e-6 or c0_cr["micro"] <= 1e-6 or c0_rt["K"] <= 1e-6 or c0_rt["micro"] <= 1e-6:
            continue
        ind0_cr = indep_metrics(cr0, cr0, mask, tex_mask)
        ind0_rt = indep_metrics(rt0, rt0, mask, tex_mask)
        skin_k0_cr = contrast_hlveil1a(cr0, skin_mask)["K"] if int(skin_mask.sum()) >= 64 else None
        skin_k0_rt = contrast_hlveil1a(rt0, skin_mask)["K"] if int(skin_mask.sum()) >= 64 else None

        res_cr = eval_candidate(cr1, cr0, cr0, mask, tex_mask, skin_mask, prof, c0_cr, ind0_cr, skin_k0_cr)
        res_rt = eval_candidate(rt1, rt0, cr0, mask, tex_mask, skin_mask, prof, c0_rt, ind0_rt, skin_k0_rt)

        def emit(method, param, res, k0_val):
            rows.append({
                "id": pid,
                "method": method,
                "param": param,
                "pixels": int(mask.sum()),
                "drop": f"{res['drop']:.4f}",
                "K0": f"{k0_val:.4f}",
                "K": f"{res['K']:.4f}",
                "K_ratio": f"{res['K_ratio']:.4f}",
                "micro_ratio": f"{res['micro_ratio']:.4f}",
                "grad_ratio": f"{res['grad_ratio']:.4f}",
                "spread_ratio": f"{res['spread_ratio']:.4f}",
                "halo": f"{res['halo']:.4f}",
                "skin_dL": f"{res['skin_dL']:.4f}" if not np.isnan(res["skin_dL"]) else "",
                "skin_K_ratio": f"{res['skin_K_ratio']:.4f}" if not np.isnan(res["skin_K_ratio"]) else "",
                "valid_range": int(res["valid_range"]),
            })

        emit("CR", "-", res_cr, c0_cr["K"])
        emit("RT", "-", res_rt, c0_rt["K"])

        halo_cap = res_rt["halo"] + 1e-4
        k_target = 0.90 * res_cr["K_ratio"]

        def pick_best(cands):
            """Ceiling selection: prefer halo <= RT_today and K_ratio >= 0.90*CR_K_ratio,
            closest to CR_K_ratio without overshooting wildly; fallback to max K_ratio under halo_cap;
            fallback to min halo."""
            ok_halo = [c for c in cands if c[1]["halo"] <= halo_cap]
            pool = ok_halo if ok_halo else cands
            hit = [c for c in pool if c[1]["K_ratio"] >= k_target]
            if hit:
                # pick closest to CR K_ratio (least distortion/overshoot)
                return min(hit, key=lambda c: abs(c[1]["K_ratio"] - res_cr["K_ratio"]))
            return max(pool, key=lambda c: c[1]["K_ratio"])

        if not only_llap:
            # Family A: Bilateral Base-Detail + Detail Gain
            b_base = bilateral_base(rt0, sigma_color=30.0, sigma_space=24.0)
            cands_a = []
            for g in (0.0, 0.2, 0.4, 0.7, 1.0, 1.4, 1.8, 2.4):
                out, amp = apply_bilat_dg(rt0, mask, cr_drop, b_base, g)
                if out is None:
                    continue
                r = eval_candidate(out, rt0, cr0, mask, tex_mask, skin_mask, prof, c0_rt, ind0_rt, skin_k0_rt)
                cands_a.append((f"g={g:.1f},a={amp:.2f}", r))
            if cands_a:
                p_best, r_best = pick_best(cands_a)
                emit("bilat_dg", p_best, r_best, c0_rt["K"])

            # Family B: Log-Luminance Bilateral Base-Detail + EV Detail Gain
            logY = np.log2(np.maximum(lstar_to_Y(rt0), 1e-6))
            log_base = bilateral_base(logY, sigma_color=1.2, sigma_space=24.0)
            w_log = smoothstep(40.0, 100.0, b_base)
            cands_b = []
            for g in (0.0, 0.25, 0.5, 0.8, 1.2, 1.6, 2.2, 3.0):
                out, amp = apply_log_dg(rt0, mask, cr_drop, log_base, w_log, g)
                if out is None:
                    continue
                r = eval_candidate(out, rt0, cr0, mask, tex_mask, skin_mask, prof, c0_rt, ind0_rt, skin_k0_rt)
                cands_b.append((f"g={g:.2f},a={amp:.2f}", r))
            if cands_b:
                p_best, r_best = pick_best(cands_b)
                emit("log_dg", p_best, r_best, c0_rt["K"])

            # Family C: Per-Pixel Shoulder-Decompressing Curve
            cands_c = []
            for pivot in (0.35, 0.50, 0.60):
                for k in (1.0, 3.0, 6.0, 12.0, 24.0):
                    out, c_val = apply_shoulder(rt0, mask, cr_drop, pivot, k)
                    if out is None:
                        continue
                    r = eval_candidate(out, rt0, cr0, mask, tex_mask, skin_mask, prof, c0_rt, ind0_rt, skin_k0_rt)
                    cands_c.append((f"p={pivot:.2f},k={k:.0f},c={c_val:.3f}", r))
            if cands_c:
                p_best, r_best = pick_best(cands_c)
                emit("shoulder", p_best, r_best, c0_rt["K"])

        # Family D: Edge-Gated Local-Laplacian-style Detail Gain (tight bilateral sigmaColor=15 + Gaussian edge gate)
        l_base = bilateral_base(rt0, sigma_color=15.0, sigma_space=24.0)
        cands_d = []
        for sr in (10.0, 15.0):
            for g in (0.0, 0.25, 0.5, 0.8, 1.2, 1.6, 2.2, 3.0):
                out, amp = apply_llap_dg(rt0, mask, cr_drop, l_base, g, sr)
                if out is None:
                    continue
                r = eval_candidate(out, rt0, cr0, mask, tex_mask, skin_mask, prof, c0_rt, ind0_rt, skin_k0_rt)
                cands_d.append((f"sr={sr:.0f},g={g:.2f},a={amp:.2f}", r))
        if cands_d:
            p_best, r_best = pick_best(cands_d)
            emit("llap_dg", p_best, r_best, c0_rt["K"])

        if (idx + 1) % 15 == 0:
            print(f"progress: {idx + 1}/{len(val_edits)}", file=sys.stderr, flush=True)

    with out_tsv.open("w", newline="") as f:
        w = csv.DictWriter(f, fields, delimiter="\t", lineterminator="\n")
        w.writeheader()
        w.writerows(rows)

    summarize_ceiling(rows)


def summarize_ceiling(rows):
    by_id = {}
    for r in rows:
        by_id.setdefault(r["id"], {})[r["method"]] = r
    pids = sorted(by_id)
    print(f"Scored photos: {len(pids)}")
    methods = ["CR", "RT", "bilat_dg", "log_dg", "shoulder", "llap_dg"]
    hdr = f"{'method':10s} {'n':>3s} {'drop':>6s} {'K_rat':>7s} {'mic_r':>7s} {'grd_r':>7s} {'spr_r':>7s} {'halo':>6s} {'K>=90%CR':>9s} {'H<=RT':>6s} {'both':>6s} {'skin_dL':>7s}"
    print(hdr)
    for meth in methods:
        vals = [by_id[p][meth] for p in pids if meth in by_id[p]]
        if not vals:
            continue
        def med(col):
            arr = [float(v[col]) for v in vals if v[col] != "" and v[col] != "nan"]
            return float(np.median(arr)) if arr else float("nan")
        k_hit = 0
        h_ok = 0
        both = 0
        for p in pids:
            if meth not in by_id[p]:
                continue
            v = by_id[p][meth]
            cr = by_id[p]["CR"]
            rt = by_id[p]["RT"]
            ok_k = float(v["K_ratio"]) >= 0.90 * float(cr["K_ratio"])
            ok_h = float(v["halo"]) <= float(rt["halo"]) + 1e-4
            k_hit += int(ok_k)
            h_ok += int(ok_h)
            both += int(ok_k and ok_h)
        print(
            f"{meth:10s} {len(vals):3d} {med('drop'):6.2f} {med('K_ratio'):7.3f} "
            f"{med('micro_ratio'):7.3f} {med('grad_ratio'):7.3f} {med('spread_ratio'):7.3f} "
            f"{med('halo'):6.3f} {k_hit:9d} {h_ok:6d} {both:6d} {med('skin_dL'):7.3f}"
        )


def apply_llap_fixed(L, base, amp, g, sigma_r):
    """Fixed-parameter edge-gated Local-Laplacian-style highlight pull (zero global key)."""
    w = smoothstep(40.0, 100.0, base)
    detail = L - base
    gated_detail = detail * np.exp(-((detail / sigma_r) ** 2))
    return base - amp * w + detail + g * w * gated_detail


def run_fixed(refs, renders, split, amp, g, sigma_r, out_tsv):
    if split in ("fresh", "fresh-check"):
        paths = [refs.parent / name for name in ("set.tsv", "edits.tsv")]
        if tuple(hashlib.sha256(p.read_bytes()).hexdigest() for p in paths) != logic.FRESH_HASHES:
            raise ValueError("fresh manifest mismatch")
        photos, edits = logic.load_set(*paths)
        hashes = {(e["id"], e["edit"]): e["ref_sha256"] for e in edits}
        selected = [pid for pid in sorted(photos) if photos[pid]["split"] == split]
    else:
        photos, edits = logic.load_set()
        bases = {(r["id"], r["name"]): r["ref_sha256"] for r in logic.load_bases()}
        hl_edits = {e["id"]: e for e in edits if e["edit"] == "hl-100"}
        selected = [pid for pid in sorted(photos) if photos[pid]["split"] == split and pid in hl_edits]

    fields = [
        "id", "method", "pixels", "drop", "K0", "K", "K_ratio",
        "micro_ratio", "grad_ratio", "spread_ratio", "halo",
        "bright_err", "skin_dL", "skin_K_ratio", "valid_range",
    ]
    rows = []

    for pid in selected:
        if split in ("fresh", "fresh-check"):
            cr0_16 = checked_load16(refs / pid / "def.png", hashes[pid, "def"])
            cr1_16 = checked_load16(refs / pid / "hl-100.png", hashes[pid, "hl-100"])
        else:
            e = hl_edits[pid]
            base_name = e["cr_base"]
            cr0_16 = checked_load16(refs / pid / f"{base_name}.png", bases[pid, base_name])
            cr1_16 = checked_load16(refs / pid / "hl-100.png", e["ref_sha256"])

        rt0_16 = m.load16(renders / pid / "def.png")
        rt1_16 = m.load16(renders / pid / "hl-100.png")

        reg_path = renders / pid / "registration-v2.json"
        if reg_path.exists():
            reg = json.loads(reg_path.read_text())
        else:
            reg = m.register(rt0_16, cr0_16)
        if reg["quality"] < m.REG_QUALITY_MIN:
            raise ValueError(f"poor registration: {pid}")
        u, v, valid = m.maps(reg)

        cr0_lab = m.to_lab(m.f32(cr0_16))
        cr0 = cr0_lab[..., 0].copy()
        cr1 = lstar(cr1_16)
        rt0_lab = m.to_lab(m.warp(rt0_16, u, v))
        rt0 = rt0_lab[..., 0].copy()
        rt1 = m.to_lab(m.warp(rt1_16, u, v))[..., 0].copy()

        mask = valid & (cr0 > 70.0)
        if int(mask.sum()) < 64:
            continue

        tex_mask = mask & (scharr_mag(cr0) >= 0.5)
        skin_mask = (
            valid
            & (cr0_lab[..., 0] >= 35.0) & (cr0_lab[..., 0] <= 80.0)
            & (cr0_lab[..., 1] >= 10.0) & (cr0_lab[..., 1] <= 35.0)
            & (cr0_lab[..., 2] >= 10.0) & (cr0_lab[..., 2] <= 35.0)
        )
        prof = m.edge_profiles(cr0, valid, m.halo_seed(pid))
        if prof is not None and not prof[0].size:
            prof = None

        c0_cr = contrast_hlveil1a(cr0, mask)
        c0_rt = contrast_hlveil1a(rt0, mask)
        if c0_cr["K"] <= 1e-6 or c0_cr["micro"] <= 1e-6 or c0_rt["K"] <= 1e-6 or c0_rt["micro"] <= 1e-6:
            continue
        ind0_cr = indep_metrics(cr0, cr0, mask, tex_mask)
        ind0_rt = indep_metrics(rt0, rt0, mask, tex_mask)
        skin_k0_cr = contrast_hlveil1a(cr0, skin_mask)["K"] if int(skin_mask.sum()) >= 64 else None
        skin_k0_rt = contrast_hlveil1a(rt0, skin_mask)["K"] if int(skin_mask.sum()) >= 64 else None

        l_base = bilateral_base(rt0, sigma_color=15.0, sigma_space=24.0)
        out = apply_llap_fixed(rt0, l_base, amp, g, sigma_r)

        if pid == "f01":
            # GATEC2A cheek box: x 580..601, y 150..165
            c_cr0 = float(np.median(cr0[150:165, 580:601]))
            c_cr1 = float(np.median(cr1[150:165, 580:601]))
            c_rt0 = float(np.median(rt0[150:165, 580:601]))
            c_rt1 = float(np.median(rt1[150:165, 580:601]))
            c_fx = float(np.median(np.clip(out, 0.0, 100.0)[150:165, 580:601]))
            print(f"f01 cheek L*: CR {c_cr0:.2f}->{c_cr1:.2f} ({c_cr1-c_cr0:+.2f}), RT {c_rt0:.2f}->{c_rt1:.2f} ({c_rt1-c_rt0:+.2f}), fixed {c_rt0:.2f}->{c_fx:.2f} ({c_fx-c_rt0:+.2f})")

        for name, before, after, c0_v, ind0_v, sk0 in [
            ("CR", cr0, cr1, c0_cr, ind0_cr, skin_k0_cr),
            ("RT", rt0, rt1, c0_rt, ind0_rt, skin_k0_rt),
            ("fixed", rt0, out, c0_rt, ind0_rt, skin_k0_rt),
        ]:
            r = eval_candidate(after, before, cr0, mask, tex_mask, skin_mask, prof, c0_v, ind0_v, sk0)
            be = float((np.clip(after, 0.0, 100.0) - cr1)[mask].mean())
            rows.append({
                "id": pid,
                "method": name,
                "pixels": int(mask.sum()),
                "drop": f"{r['drop']:.4f}",
                "K0": f"{c0_v['K']:.4f}",
                "K": f"{r['K']:.4f}",
                "K_ratio": f"{r['K_ratio']:.4f}",
                "micro_ratio": f"{r['micro_ratio']:.4f}",
                "grad_ratio": f"{r['grad_ratio']:.4f}",
                "spread_ratio": f"{r['spread_ratio']:.4f}",
                "halo": f"{r['halo']:.4f}",
                "bright_err": f"{be:.4f}",
                "skin_dL": f"{r['skin_dL']:.4f}" if not np.isnan(r["skin_dL"]) else "",
                "skin_K_ratio": f"{r['skin_K_ratio']:.4f}" if not np.isnan(r["skin_K_ratio"]) else "",
                "valid_range": int(r["valid_range"]),
            })

    with out_tsv.open("w", newline="") as f:
        w = csv.DictWriter(f, fields, delimiter="\t", lineterminator="\n")
        w.writeheader()
        w.writerows(rows)

    by_id = {}
    for r in rows:
        by_id.setdefault(r["id"], {})[r["method"]] = r
    pids = sorted(by_id)
    print(f"Split={split} (amp={amp}, g={g}, sr={sigma_r}) scored={len(pids)}")
    print(f"{'method':8s} {'n':>3s} {'drop':>6s} {'K_rat':>7s} {'mic_r':>7s} {'grd_r':>7s} {'spr_r':>7s} {'halo':>6s} {'K>=90%CR':>9s} {'H<=RT':>6s} {'both':>6s} {'skin_dL':>7s} {'skinK':>6s} {'b_err':>7s}")
    for meth in ("CR", "RT", "fixed"):
        vals = [by_id[p][meth] for p in pids]
        def med(col):
            arr = [float(v[col]) for v in vals if v[col] != "" and v[col] != "nan"]
            return float(np.median(arr)) if arr else float("nan")
        k_hit = sum(1 for p in pids if float(by_id[p][meth]["K_ratio"]) >= 0.90 * float(by_id[p]["CR"]["K_ratio"]))
        h_ok = sum(1 for p in pids if float(by_id[p][meth]["halo"]) <= float(by_id[p]["RT"]["halo"]) + 1e-4)
        both = sum(1 for p in pids if float(by_id[p][meth]["K_ratio"]) >= 0.90 * float(by_id[p]["CR"]["K_ratio"]) and float(by_id[p][meth]["halo"]) <= float(by_id[p]["RT"]["halo"]) + 1e-4)
        print(
            f"{meth:8s} {len(vals):3d} {med('drop'):6.2f} {med('K_ratio'):7.3f} "
            f"{med('micro_ratio'):7.3f} {med('grad_ratio'):7.3f} {med('spread_ratio'):7.3f} "
            f"{med('halo'):6.3f} {k_hit:9d} {h_ok:6d} {both:6d} {med('skin_dL'):7.3f} {med('skin_K_ratio'):6.3f} {med('bright_err'):+7.2f}"
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_fresh = sub.add_parser("fresh")
    p_fresh.add_argument("refs", type=Path)
    p_fresh.add_argument("renders", type=Path)
    p_fresh.add_argument("--c1", type=Path, default=None)

    p_ceil = sub.add_parser("ceiling")
    p_ceil.add_argument("refs", type=Path)
    p_ceil.add_argument("renders", type=Path)
    p_ceil.add_argument("--out", type=Path, required=True)
    p_ceil.add_argument("--only-llap", action="store_true")

    p_fix = sub.add_parser("fixed")
    p_fix.add_argument("refs", type=Path)
    p_fix.add_argument("renders", type=Path)
    p_fix.add_argument("--split", required=True, choices=["val", "chk", "fresh", "fresh-check"])
    p_fix.add_argument("--amp", type=float, default=20.0)
    p_fix.add_argument("--g", type=float, default=0.8)
    p_fix.add_argument("--sr", type=float, default=15.0)
    p_fix.add_argument("--out", type=Path, required=True)

    args = parser.parse_args()
    cv2.setNumThreads(1)

    if args.cmd == "fresh":
        fields = [
            "id", "split", "app", "quality", "pixels", "tex_pixels",
            "drop", "K0", "K", "K_ratio", "micro0", "micro", "micro_ratio",
            "grad0", "grad", "grad_ratio", "spread0", "spread", "spread_ratio", "halo",
        ]
        rows = run_fresh(args.refs, args.renders, args.c1)
        w = csv.DictWriter(sys.stdout, fields, delimiter="\t", lineterminator="\n")
        w.writeheader()
        w.writerows(rows)
    elif args.cmd == "ceiling":
        run_ceiling(args.refs, args.renders, args.out, only_llap=args.only_llap)
    elif args.cmd == "fixed":
        run_fixed(args.refs, args.renders, args.split, args.amp, args.g, args.sr, args.out)


if __name__ == "__main__":
    main()
