"""Step 1: Render tune baseline with rawtonic-main, score against Camera Raw 18.7,
and validate the blind 8x8 colored DCT noise PSD estimator against ground-truth noise.
STRICTLY TUNE SPLIT + PROTECTION CONTROLS ONLY (blind split untouched).
"""
import json
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import cv2
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import metrics as M  # noqa: E402
import candidates as C  # noqa: E402

S = M.S
CLI_MAIN = S / "bin/rawtonic-main"
CACHE = S / "tune_cache"
CACHE.mkdir(parents=True, exist_ok=True)
RES = S / "results"
RES.mkdir(parents=True, exist_ok=True)

# Import synth_dng from notes repo to generate exact XTDOT2 synthetic stars DNG
sys.path.insert(0, "~/coding/rawtonic-notes/scripts/reference/xtdot1n")
import synth_dng  # noqa: E402


def prepare_synth_stars():
    sdir = S / "src/synth"
    sdir.mkdir(parents=True, exist_ok=True)
    if not (sdir / "synth_stars_iso6400.dng").exists():
        synth_dng.make_starfield(sdir)
    return sdir / "synth_stars_iso6400.dng", json.loads((sdir / "synth_stars_meta.json").read_text())


def render_cached(pid: str, src: str, edit: str, ev: float = 0.0, disable_lens: bool = False) -> Path:
    out = CACHE / f"{pid}__{edit}.tif"
    if not out.exists():
        M.render_cli(CLI_MAIN, src, out, M.EDITS[edit], ev=ev, disable_lens=disable_lens)
    return out


def eval_synth_stars_lab(lab: np.ndarray, meta: dict) -> dict:
    L = lab[..., 0]
    y0s, y1s, x0s, x1s = meta["sky_roi"]
    sky = lab[y0s:y1s, x0s:x1s]
    sky_pts = M.detect_points(sky)
    sky_L = sky[..., 0]
    sky_nL = float(np.sqrt(np.mean(M.band(sky_L, 0.7, 8.0) ** 2)))
    sky_std = float(np.std(sky_L))
    by_fwhm = {}
    for st in meta["stars"]:
        cy, cx = int(round(st["cy"])), int(round(st["cx"]))
        patch = L[cy - 8:cy + 9, cx - 8:cx + 9]
        yy, xx = np.mgrid[-8:9, -8:9]
        rr = np.hypot(yy, xx)
        bg_loc = float(np.median(patch[(rr >= 5.0) & (rr <= 8.0)]))
        peak_dL = float(patch[rr <= 2.5].max() - bg_loc)
        by_fwhm.setdefault(str(st["fwhm"]), []).append(peak_dL)
    trail_dLs = []
    for tr in meta["trails"]:
        cy, cx = int(round(tr["cy"])), int(round(tr["cx"]))
        ang = np.deg2rad(tr["deg"])
        dx, dy = np.cos(ang), np.sin(ang)
        hl = tr["half_len"]
        patch = L[cy - 34:cy + 35, cx - 34:cx + 35]
        yy, xx = np.mgrid[-34:35, -34:35].astype(np.float32)
        along = xx * dx + yy * dy
        across = np.abs(-xx * dy + yy * dx)
        bg_m = (np.abs(along) <= hl) & (across >= 7.0) & (across <= 12.0)
        tr_m = (np.abs(along) <= hl - 2.0) & (across <= 0.8)
        trail_dLs.append(float(patch[tr_m].mean() - float(np.median(patch[bg_m]))))
    out = dict(
        sky_pts=sky_pts["pts"], sky_dpts=sky_pts["dpts"], sky_nL=sky_nL,
        trail_dL=float(np.mean(trail_dLs)),
    )
    for fw, pks in sorted(by_fwhm.items()):
        out[f"fwhm_{fw}_med"] = float(np.median(pks))
        out[f"fwhm_{fw}_p10"] = float(np.percentile(pks, 10))
        out[f"fwhm_{fw}_det"] = int(sum(p > max(5.0 * sky_std, 6.0) for p in pks))
    return out


def extract_c269_lights(base_lab: np.ndarray):
    r0, _ = M.residual_points(base_lab[..., 0])
    lm = ((base_lab[..., 0] > 75.0) & (r0 > 20.0)).astype(np.uint8)
    n, _, st, _ = cv2.connectedComponentsWithStats(lm, connectivity=8)
    coords, peaks = [], []
    for i in range(1, n):
        x, y, ww, hh, a = st[i]
        if a <= 16:
            coords.append((y, y + hh, x, x + ww))
            peaks.append(float(base_lab[y:y + hh, x:x + ww, 0].max()))
    return coords, peaks


def eval_c269_lights(lab: np.ndarray, coords, base_peaks) -> dict:
    diffs = np.array([float(lab[y0:y1, x0:x1, 0].max()) - bp
                      for (y0, y1, x0, x1), bp in zip(coords, base_peaks)])
    return dict(
        lights_n=len(diffs),
        lights_med_dL=float(np.median(diffs)),
        lights_min_dL=float(np.min(diffs)),
        lights_lost_gt2=int((diffs < -2.0).sum()),
    )


def eval_true_vs_blind_psd(U_noisy: np.ndarray, U_gt: np.ndarray, L_noisy: np.ndarray, mk: dict):
    """Compare blind 8x8 DCT noise PSD against ground-truth (U_noisy - U_gt) on flat blocks."""
    nm = C.NoiseModelVST(L_noisy)
    diff = U_noisy - U_gt
    h, w = diff.shape
    bh, bw = h // 8, w // 8
    dc = diff[:bh * 8, :bw * 8].reshape(bh, 8, bw, 8).transpose(0, 2, 1, 3)
    fl = mk["flat"][:bh * 8, :bw * 8].reshape(bh, 8, bw, 8).transpose(0, 2, 1, 3).all(axis=(2, 3))
    n_flat = int(fl.sum())
    if n_flat < 20:
        return None
    blocks = dc[fl]  # (N, 8, 8)
    C_gt = np.einsum("ij,njk,lk->nil", C.DCT8, blocks, C.DCT8, optimize=True)
    psd_gt = np.sqrt(np.mean(C_gt * C_gt, axis=0)).astype(np.float32)
    psd_gt[0, 0] = 0.0
    psd_est = nm.psd8
    # Ratios across frequency bands: low (u+v in 1..3), mid (4..7), high (8..14), overall AC
    uu, vv = np.mgrid[0:8, 0:8]
    r = uu + vv
    res = dict(n_flat_8x8=n_flat)
    for tag, mask in [
        ("all_ac", r >= 1),
        ("low_1_3", (r >= 1) & (r <= 3)),
        ("mid_4_7", (r >= 4) & (r <= 7)),
        ("high_8_14", r >= 8),
    ]:
        gt_rms = float(np.sqrt(np.mean(psd_gt[mask] ** 2)))
        est_rms = float(np.sqrt(np.mean(psd_est[mask] ** 2)))
        res[f"gt_{tag}"] = round(gt_rms, 4)
        res[f"est_{tag}"] = round(est_rms, 4)
        res[f"ratio_{tag}"] = round(est_rms / max(gt_rms, 1e-6), 3)
    res["psd_gt_hi_over_lo"] = round(res["gt_high_8_14"] / max(res["gt_low_1_3"], 1e-6), 3)
    res["psd_est_hi_over_lo"] = round(res["est_high_8_14"] / max(res["est_low_1_3"], 1e-6), 3)
    return res


def main():
    t0 = time.time()
    tune = json.loads((S / "nind_frames.json").read_text())

    # 1. Render all tune RAWs + GTs with rawtonic-main in parallel (3 workers)
    render_jobs = []
    seen_gt = set()
    for f in tune:
        gid = M.gt_id(f["scene"])
        if gid not in seen_gt:
            seen_gt.add(gid)
            render_jobs.append((gid, str(S / "src/nind" / f["gt"]), "off", 0.0, False))
        ev = M.NIND_EV.get(f["id"], 0.0)
        for e in ("off", "l0", "sh0", "def", "s0l30", "s0l60", "cn0_sh0"):
            render_jobs.append((f["id"], str(S / "src/nind" / f["noisy"]), e, ev, False))

    # Protection controls
    stars_dng, stars_meta = prepare_synth_stars()
    for pid, src, edits, dis_lens in [
        ("c162", str(M.GATE_RAWS / "c162.raf"), ("off", "l0", "sh0", "def"), False),
        ("dz_19", str(M.GATE_RAWS / "dz_19.arw"), ("off", "l0", "sh0", "def"), False),
        ("c269", str(M.GATE_RAWS / "c269.raf"), ("off", "l0", "def"), False),
        ("stars_s1r2", str(S / "src/pixls/P1000454.RW2"), ("off", "l0", "def"), False),
        ("synth_stars", str(stars_dng), ("off", "l0", "def"), True),
    ]:
        for e in edits:
            render_jobs.append((pid, src, e, 0.0, dis_lens))

    print(f"Rendering {len(render_jobs)} tune/control TIFFs with rawtonic-main...", flush=True)
    with ThreadPoolExecutor(max_workers=3) as ex:
        list(ex.map(lambda a: render_cached(*a), render_jobs))
    print(f"Renders done in {time.time() - t0:.1f}s", flush=True)

    # 2. Score baseline (ours + Camera Raw 18.7) and run 8x8 noise PSD diagnostic
    rows = []
    psd_rows = []
    for f in tune:
        pid = f["id"]
        gid = M.gt_id(f["scene"])
        kind = "xtrans" if f["kind"] == "X-Trans" else "bayer"

        for prog, edits in [
            ("ours", ("off", "l0", "sh0", "def", "s0l30", "s0l60", "cn0_sh0")),
            ("cr", ("off", "sh0", "def", "ln30", "ln60", "s0l30", "s0l60", "s0l80", "cn0")),
        ]:
            if prog == "ours":
                gt_path = CACHE / f"{gid}__off.tif"
                sh0_path = CACHE / f"{pid}__sh0.tif"
                get_p = lambda e: CACHE / f"{pid}__{e}.tif"
            else:
                gt_path = S / "acr" / gid / "off.png"
                sh0_path = S / "acr" / pid / "sh0.png"
                get_p = lambda e: S / "acr" / pid / f"{e}.png"

            Goff = M.to_lin(M.load16(gt_path))
            Nl_ref, _ = M.gain_match(M.to_lin(M.load16(sh0_path)), Goff)
            sh = M.find_shift(M.oklab(Nl_ref)[..., 0], M.oklab(Goff)[..., 0])
            G = M.oklab(np.clip(M.shift_img(Goff, sh[0], sh[1]), 0.0, None))
            mk = M.nind_masks(G)
            gt_pts = M.detect_points(G, return_coords=True)
            gt_b = gt_pts["_b_coords"]

            if prog == "ours":
                # Save shift for step 2 reuse
                (CACHE / f"{pid}__shift.json").write_text(json.dumps(dict(dx=sh[0], dy=sh[1], resp=sh[2])))

            for e in edits:
                ep = get_p(e)
                if not ep.exists():
                    continue
                raw_lin = M.to_lin(M.load16(ep))
                raw_lab = M.oklab(raw_lin)
                N_lin, g_vec = M.gain_match(raw_lin, Goff)
                No = M.oklab(N_lin)
                m = M.nind_metrics(No, G, mk, gt_b_coords=gt_b, compute_pts=True, lab_raw_for_pts=raw_lab)
                m.update(prog=prog, frame=pid, kind=kind, iso=f["iso"], edit=e)
                rows.append(m)

                if prog == "ours" and e == "l0":
                    nm = C.NoiseModelVST(No[..., 0])
                    U_gt = nm.fwd(G[..., 0])
                    diag = eval_true_vs_blind_psd(nm.U, U_gt, No[..., 0], mk)
                    if diag:
                        diag.update(frame=pid, kind=kind, iso=f["iso"], sigma_eff=round(nm.sigma_eff, 4))
                        psd_rows.append(diag)

        print(f"Scored {pid}", flush=True)

    # 3. Single controls baseline
    ctrls = {}
    for pid in ("c162", "dz_19"):
        ctrls[pid] = {}
        for prog, edits in [("ours", ("off", "l0", "sh0", "def")), ("cr", ("off", "def", "ln60"))]:
            for e in edits:
                ep = (CACHE / f"{pid}__{e}.tif") if prog == "ours" else (S / "acr" / pid / f"{e}.png")
                if ep.exists():
                    lab = M.oklab(M.to_lin(M.load16(ep)))
                    p = M.detect_points(lab)
                    nL = float(np.sqrt(np.mean(M.band(lab[..., 0], 0.7, 8.0) ** 2)))
                    ctrls[pid][f"{prog}_{e}"] = dict(pts=round(p["pts"], 2), dpts=round(p["dpts"], 2), nL_all=round(nL, 3))

    c269_off = M.oklab(M.to_lin(M.load16(CACHE / "c269__off.tif")))
    c269_coords, c269_peaks = extract_c269_lights(c269_off)
    c269_def = M.oklab(M.to_lin(M.load16(CACHE / "c269__def.tif")))
    ctrls["c269"] = dict(def_main=eval_c269_lights(c269_def, c269_coords, c269_peaks))

    st_off = M.oklab(M.to_lin(M.load16(CACHE / "synth_stars__off.tif")))
    st_l0 = M.oklab(M.to_lin(M.load16(CACHE / "synth_stars__l0.tif")))
    st_def = M.oklab(M.to_lin(M.load16(CACHE / "synth_stars__def.tif")))
    ctrls["synth_stars"] = dict(
        off=eval_synth_stars_lab(st_off, stars_meta),
        l0=eval_synth_stars_lab(st_l0, stars_meta),
        def_main=eval_synth_stars_lab(st_def, stars_meta),
    )

    # Clean up unneeded TIFFs (keep GT off + noisy l0, cn0_sh0, sh0, def for tune; remove off/s0l30/s0l60)
    for f in tune:
        for e in ("off", "s0l30", "s0l60"):
            (CACHE / f"{f['id']}__{e}.tif").unlink(missing_ok=True)

    (RES / "baseline_tune.json").write_text(json.dumps(rows, indent=1))
    (RES / "noise_diag_tune.json").write_text(json.dumps(psd_rows, indent=1))
    (RES / "controls_tune_main.json").write_text(json.dumps(ctrls, indent=1))

    # Print compact summary
    print("\n=== STEP 1: TUNE BASELINE (n=9 medians, main vs Camera Raw 18.7) ===")
    for prog, edit in [("ours", "l0"), ("ours", "sh0"), ("ours", "def"), ("cr", "sh0"), ("cr", "s0l60"), ("cr", "def"), ("cr", "ln60")]:
        sub = [r for r in rows if r["prog"] == prog and r["edit"] == edit]
        if not sub:
            continue
        med = lambda k: float(np.nanmedian([r[k] for r in sub]))
        print(f"  {prog:4s} {edit:6s} | nL={med('nL'):.3f} ring={med('ring'):.3f} ringx={med('ringx'):.3f} "
              f"eL={med('eL'):.3f} sF={med('sF'):.3f} sFd={med('sFd'):.3f} mott={med('mottle'):.3f} "
              f"pts={med('pts'):5.1f} fpts={med('fpts'):5.1f} spk={med('spk'):.3f} "
              f"nC={med('nC'):.3f} sC={med('sC'):.3f}")

    # Kortlek 6400 specifically
    print("\n=== KORTLEK 6400 CHROMA BASELINE ===")
    for prog, edit in [("ours", "def"), ("ours", "sh0"), ("ours", "cn0_sh0"), ("cr", "def"), ("cr", "cn0")]:
        sub = [r for r in rows if r["prog"] == prog and r["edit"] == edit and r["frame"] == "Kortlek_6400"]
        if sub:
            r = sub[0]
            print(f"  {prog:4s} {edit:7s} | nC={r['nC']:.3f} nClo={r['nClo']:.3f} sC={r['sC']:.3f} fcN={r['fcN']:.3f} eC={r['eC']:.3f}")

    print("\n=== 8x8 DCT COLORED NOISE PSD DIAGNOSTIC (est / true GT noise on flat blocks) ===")
    for d in psd_rows:
        print(f"  {d['frame']:24s} ({d['kind']:6s}) | ratio all={d['ratio_all_ac']:.2f} "
              f"lo={d['ratio_low_1_3']:.2f} mid={d['ratio_mid_4_7']:.2f} hi={d['ratio_high_8_14']:.2f} | "
              f"hi/lo true={d['psd_gt_hi_over_lo']:.2f} est={d['psd_est_hi_over_lo']:.2f}")

    print("\n=== PROTECTION CONTROLS BASELINE ===")
    print("  c162:", ctrls["c162"])
    print("  dz_19:", ctrls["dz_19"])
    print("  c269:", ctrls["c269"])
    print("  synth_stars def:", {k: round(v, 2) if isinstance(v, float) else v for k, v in ctrls["synth_stars"]["def_main"].items()})
    print(f"STEP1_DONE in {time.time() - t0:.1f}s")


if __name__ == "__main__":
    main()
