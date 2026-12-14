"""Step 2: Ceiling-first ("Obergrenze zuerst") evaluation of 5 fundamental Luma-NR
replacement families + Luminance-Guided Chroma NR on the TUNE split ONLY.

Blind split is strictly untouched.
Candidates:
  A. DCT1      - Sliding 8x8 2D-DCT smooth/hard thresholding + sparsity aggregation (colored PSD, VST)
  B. DCT2W     - Two-stage 8x8 DCT (DCT1 pilot -> empirical Wiener DCT + inv-variance agg)
  C. NLM_VST   - Variance-stabilized patch NLM with zero self-bias w(p,p) = max_{q!=p} w(p,q)
  D. DA3D      - Data-Adaptive Dual-Domain Denoising guided by DCT1 pilot
  E. BM3D_LITE - GPU-amenable gather-only Light BM3D (top-K=4 2D-DCT + 1D-WHT Wiener, zero atomics)
  + CHROMA_GF  - Luminance-guided chroma NR (1D Guided Filter, 3D Guided Filter, Multi-Scale Guided)
"""
import json
import sys
import time
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import metrics as M  # noqa: E402
import candidates as C  # noqa: E402
import step1_baseline_and_noise as S1  # noqa: E402

S = M.S
CACHE = S / "tune_cache"
RES = S / "results"

# Parameter grids per candidate (tuned to span under-denoised to over-denoised around main sh0 nL)
GRIDS = {
    "DCT1": [dict(tau=t, mode="garrote") for t in (1.8, 2.3, 2.8, 3.4, 4.2)],
    "DCT1_hard": [dict(tau=t, mode="hard") for t in (2.0, 2.6, 3.2, 3.8)],
    "DCT2W": [dict(tau1=2.8, tau2=t2) for t2 in (0.7, 1.0, 1.35, 1.8, 2.4)],
    "NLM_VST": [dict(h_mul=h, patch_r=1, search_r=5) for h in (0.55, 0.80, 1.10, 1.50, 2.00)],
    "DA3D": [dict(tau1=2.8, gamma_r=gr, gamma_f=gf)
             for gr, gf in [(1.5, 0.9), (2.0, 1.1), (2.2, 1.4), (2.6, 1.8), (3.2, 2.3)]],
    "BM3D_LITE": [dict(tau1=2.8, tau_w=tw) for tw in (0.7, 1.0, 1.35, 1.8, 2.4)],
}
RHOS = (0.0, 0.15, 0.30, 0.45, 0.60)


def run_candidate(nm: C.NoiseModelVST, name: str, params: dict, pilot_cache: dict) -> np.ndarray:
    U = nm.U
    psd = nm.psd8
    if name in ("DCT1", "DCT1_hard"):
        U_out = C.dct1_vst(U, psd, tau=params["tau"], stride=2, mode=params["mode"])
    elif name == "DCT2W":
        t1 = params["tau1"]
        if t1 not in pilot_cache:
            pilot_cache[t1] = C.dct1_vst(U, psd, tau=t1, stride=2, mode="garrote")
        U_out = C.dct2w_vst(U, psd, pilot=pilot_cache[t1], tau2=params["tau2"], stride=2)
    elif name == "NLM_VST":
        U_out = C.nlm_vst(U, nm.sigma_eff, h_mul=params["h_mul"],
                          patch_r=params["patch_r"], search_r=params["search_r"])
    elif name == "DA3D":
        t1 = params["tau1"]
        if t1 not in pilot_cache:
            pilot_cache[t1] = C.dct1_vst(U, psd, tau=t1, stride=2, mode="garrote")
        U_out = C.da3d_vst(U, psd, pilot=pilot_cache[t1], sigma_eff=nm.sigma_eff,
                           gamma_r=params["gamma_r"], gamma_s=3.0, gamma_f=params["gamma_f"], stride=2)
    elif name == "BM3D_LITE":
        t1 = params["tau1"]
        if t1 not in pilot_cache:
            pilot_cache[t1] = C.dct1_vst(U, psd, tau=t1, stride=2, mode="garrote")
        U_out = C.bm3d_gather_vst(U, psd, pilot=pilot_cache[t1], tau_w=params["tau_w"],
                                  stride=2, search_r=6, search_step=2)
    else:
        raise ValueError(name)
    return nm.inv(U_out)


def eval_one_tune_frame(f: dict) -> dict:
    t0 = time.time()
    pid = f["id"]
    gid = M.gt_id(f["scene"])
    kind = "xtrans" if f["kind"] == "X-Trans" else "bayer"

    Goff = M.to_lin(M.load16(CACHE / f"{gid}__off.tif"))
    sh_info = json.loads((CACHE / f"{pid}__shift.json").read_text())
    G = M.oklab(np.clip(M.shift_img(Goff, sh_info["dx"], sh_info["dy"]), 0.0, None))
    mk = M.nind_masks(G)
    mk["bG_f"] = M.band(G[..., 0], 0.7, 2.0)
    mk["bG_m"] = M.band(G[..., 0], 2.0, 4.0)
    gt_b = M.detect_points(G, return_coords=True)["_b_coords"]

    # Load sh0 target (main) and l0 input
    raw_sh0_lin = M.to_lin(M.load16(CACHE / f"{pid}__sh0.tif"))
    raw_sh0_lab = M.oklab(raw_sh0_lin)
    N_sh0, _ = M.gain_match(raw_sh0_lin, Goff)
    No_sh0 = M.oklab(N_sh0)
    tgt = M.nind_metrics(No_sh0, G, mk, gt_b_coords=gt_b, compute_pts=True, lab_raw_for_pts=raw_sh0_lab)

    raw_l0_lin = M.to_lin(M.load16(CACHE / f"{pid}__l0.tif"))
    raw_l0_lab = M.oklab(raw_l0_lin)
    N_l0, _ = M.gain_match(raw_l0_lin, Goff)
    No_l0 = M.oklab(N_l0)
    L0 = No_l0[..., 0].copy()

    # Build blind VST + 8x8 colored PSD on L0
    nm = C.NoiseModelVST(L0)
    pilot_cache = {}
    # Also compute noise model on un-gain-matched raw_l0_lab for exact dot counting on raw export scale
    scale_L = float(np.median(L0[mk["flat"]]) / max(np.median(raw_l0_lab[..., 0][mk["flat"]]), 1e-3))

    frame_out = dict(
        frame=pid, kind=kind, iso=f["iso"],
        tgt_sh0=tgt,
        candidates={},
        best_nL={},
        best_grain={},
    )

    V = No_l0.copy()
    V_raw = raw_l0_lab.copy()
    best_L_for_chroma = None
    best_ring_seen = 1e9

    for cname, grid in GRIDS.items():
        all_pts = []
        best_nl = None
        best_gr = None
        for params in grid:
            X = run_candidate(nm, cname, params, pilot_cache)
            R = L0 - X
            fine = R - M.blur(R, 2.0)
            for rho in RHOS:
                L_cand = X + rho * fine
                V[..., 0] = L_cand
                # Approximate raw_lab L by scaling back (for exact dot count on same L scale)
                V_raw[..., 0] = np.clip(L_cand / max(scale_L, 1e-3), 0.0, 100.0)
                # Only compute full connected-component dots when close to target or rho==0 (speed!)
                m = M.nind_metrics(V, G, mk, gt_b_coords=None, compute_pts=False, luma_only=True)
                d_nl = abs(np.log(max(m["nL"], 1e-4) / max(tgt["nL"], 1e-4)))
                d_gr = d_nl / 0.05 + abs(m["mottle"] - tgt["mottle"]) / 0.05
                entry = dict(params=params, rho=rho, d_nl=float(d_nl), d_gr=float(d_gr), **m)
                if rho == 0.0:
                    all_pts.append(entry)
                if best_nl is None or d_nl < best_nl["d_nl"]:
                    best_nl = entry
                    best_nl_L = L_cand.copy()
                if best_gr is None or d_gr < best_gr["d_gr"]:
                    best_gr = entry
                    best_gr_L = L_cand.copy()

        # Compute exact dots/fpts/spk for the winning nL and grain-matched points!
        for tag, rec, L_win in [("best_nL", best_nl, best_nl_L), ("best_grain", best_gr, best_gr_L)]:
            V_raw[..., 0] = np.clip(L_win / max(scale_L, 1e-3), 0.0, 100.0)
            p = M.detect_points(V_raw, return_coords=True)
            hit = M.match_point_coords(p["_b_coords"], gt_b, tol=3.0)
            mp = (V_raw.shape[0] * V_raw.shape[1]) / 1e6
            rec["pts"] = p["pts"]
            rec["dpts"] = p["dpts"]
            rec["fpts"] = (len(p["_b_coords"]) - hit) / mp
            r_n, _ = M.residual_points(L_win)
            rec["spk"] = M.slope(r_n, mk["r_gt"], mk["peaks"])
            frame_out[tag][cname] = rec

        if best_nl["ring"] < best_ring_seen and cname in ("DCT2W", "BM3D_LITE", "DA3D"):
            best_ring_seen = best_nl["ring"]
            best_L_for_chroma = best_nl_L.copy()

        frame_out["candidates"][cname] = all_pts

    # Luminance-Guided Chroma NR ceiling on cn0_sh0 guided by best denoised luminance!
    raw_cn0_lin = M.to_lin(M.load16(CACHE / f"{pid}__cn0_sh0.tif"))
    N_cn0, _ = M.gain_match(raw_cn0_lin, Goff)
    No_cn0 = M.oklab(N_cn0)
    a0, b0 = No_cn0[..., 1].copy(), No_cn0[..., 2].copy()
    L_gd = best_L_for_chroma if best_L_for_chroma is not None else No_sh0[..., 0]
    chroma_res = {}
    Vc = No_sh0.copy()
    Vc[..., 0] = L_gd
    for tag, fn in [
        ("GF1_r8_e2", lambda: C.guided_chroma_1d(a0, b0, L_gd, r=8, eps=2.0)),
        ("GF1_r12_e4", lambda: C.guided_chroma_1d(a0, b0, L_gd, r=12, eps=4.0)),
        ("GF1_r16_e4", lambda: C.guided_chroma_1d(a0, b0, L_gd, r=16, eps=4.0)),
        ("MSGF_r16_r6_e2", lambda: C.multiscale_guided_chroma(a0, b0, L_gd, r_coarse=16, r_fine=6, eps_L=2.0, eps_C=10.0)),
        ("MSGF_r16_r6_e4", lambda: C.multiscale_guided_chroma(a0, b0, L_gd, r_coarse=16, r_fine=6, eps_L=4.0, eps_C=16.0)),
        ("MSGF_r20_r6_e3", lambda: C.multiscale_guided_chroma(a0, b0, L_gd, r_coarse=20, r_fine=6, eps_L=3.0, eps_C=14.0)),
        ("MSGF_r24_r8_e4", lambda: C.multiscale_guided_chroma(a0, b0, L_gd, r_coarse=24, r_fine=8, eps_L=4.0, eps_C=20.0)),
    ]:
        ac, bc = fn()
        Vc[..., 1] = ac
        Vc[..., 2] = bc
        mc = M.nind_metrics(Vc, G, mk, compute_pts=False)
        chroma_res[tag] = {k: mc[k] for k in ("nC", "nClo", "sC", "fcN", "eC")}
    frame_out["chroma"] = chroma_res

    print(f"  {pid:24s} ({time.time() - t0:.1f}s) | tgt ring={tgt['ring']:.2f} | "
          + " ".join(f"{cn}={frame_out['best_nL'][cn]['ring']:.2f}" for cn in GRIDS), flush=True)
    return frame_out


def eval_controls_ceiling():
    """Test representative mid-strength operating point of each family on c162, dz_19, c269, synth_stars."""
    reps = {
        "DCT1": dict(tau=2.8, mode="garrote"),
        "DCT2W": dict(tau1=2.8, tau2=1.35),
        "NLM_VST": dict(h_mul=1.10, patch_r=1, search_r=5),
        "DA3D": dict(tau1=2.8, gamma_r=2.2, gamma_f=1.4),
        "BM3D_LITE": dict(tau1=2.8, tau_w=1.35),
    }
    out = {}

    # 1. c162 (X70 6400) & dz_19 (FX3 20000)
    for pid in ("c162", "dz_19"):
        lab = M.oklab(M.to_lin(M.load16(CACHE / f"{pid}__l0.tif")))
        nm = C.NoiseModelVST(lab[..., 0])
        pc = {}
        out[pid] = {}
        V = lab.copy()
        for cn, params in reps.items():
            V[..., 0] = run_candidate(nm, cn, params, pc)
            p = M.detect_points(V)
            nL = float(np.sqrt(np.mean(M.band(V[..., 0], 0.7, 8.0) ** 2)))
            out[pid][cn] = dict(pts=round(p["pts"], 2), dpts=round(p["dpts"], 2), nL_all=round(nL, 3))

    # 2. c269 (9,178 real lights at ISO 200)
    c269_off = M.oklab(M.to_lin(M.load16(CACHE / "c269__off.tif")))
    coords, peaks = S1.extract_c269_lights(c269_off)
    c269_l0 = M.oklab(M.to_lin(M.load16(CACHE / "c269__l0.tif")))
    nm = C.NoiseModelVST(c269_l0[..., 0])
    pc = {}
    out["c269"] = {}
    V = c269_l0.copy()
    for cn, params in reps.items():
        V[..., 0] = run_candidate(nm, cn, params, pc)
        out["c269"][cn] = S1.eval_c269_lights(V, coords, peaks)

    # 3. Synthetic X-Trans stars ISO 6400
    _, stars_meta = S1.prepare_synth_stars()
    st_l0 = M.oklab(M.to_lin(M.load16(CACHE / "synth_stars__l0.tif")))
    nm = C.NoiseModelVST(st_l0[..., 0])
    pc = {}
    out["synth_stars"] = {}
    V = st_l0.copy()
    for cn, params in reps.items():
        V[..., 0] = run_candidate(nm, cn, params, pc)
        out["synth_stars"][cn] = S1.eval_synth_stars_lab(V, stars_meta)

    return out


def main():
    t0 = time.time()
    tune = json.loads((S / "nind_frames.json").read_text())
    base_rows = json.loads((RES / "baseline_tune.json").read_text())

    print("=== STEP 2: CEILING SWEEP ON 9 TUNE FRAMES (5 FAMILIES + CHROMA) ===", flush=True)
    with ProcessPoolExecutor(max_workers=3) as ex:
        results = list(ex.map(eval_one_tune_frame, tune))

    print("Running protection controls (c162, dz_19, c269, synth_stars)...", flush=True)
    ctrls = eval_controls_ceiling()

    (RES / "ceiling_tune.json").write_text(json.dumps(results, indent=1))
    (RES / "ceiling_controls.json").write_text(json.dumps(ctrls, indent=1))

    # Build Camera Raw equal-nL reference on tune
    cr_eq = []
    for r in results:
        pid = r["frame"]
        tgt_nl = r["tgt_sh0"]["nL"]
        cr_pts = [x for x in base_rows if x["prog"] == "cr" and x["frame"] == pid
                  and x["edit"] in ("sh0", "s0l30", "s0l60", "s0l80")]
        cr_best = min(cr_pts, key=lambda x: abs(np.log(max(x["nL"], 1e-4) / max(tgt_nl, 1e-4))))
        cr_eq.append(cr_best)

    def med(vals):
        return float(np.nanmedian(vals))

    print("\n=== TUNE CEILING SUMMARY (n=9 medians, equal nL) ===")
    print(f"{'Method':12s} | {'nL':>5s} {'ring':>5s} {'ringx':>5s} {'eL':>5s} {'sF':>5s} {'sFd':>5s} {'sFw':>5s} {'mott':>5s} {'pts':>5s} {'fpts':>5s} {'spk':>5s} | {'<RT':>3s} {'<=CR':>4s}")
    rt_list = [r["tgt_sh0"] for r in results]
    for label, lst in [("CR eq-nL", cr_eq), ("RT main sh0", rt_list)]:
        print(f"{label:12s} | {med([x['nL'] for x in lst]):5.3f} {med([x['ring'] for x in lst]):5.3f} "
              f"{med([x['ringx'] for x in lst]):5.3f} {med([x['eL'] for x in lst]):5.3f} "
              f"{med([x['sF'] for x in lst]):5.3f} {med([x['sFd'] for x in lst]):5.3f} "
              f"{med([x['sFw'] for x in lst]):5.3f} {med([x['mottle'] for x in lst]):5.3f} "
              f"{med([x['pts'] for x in lst]):5.1f} {med([x['fpts'] for x in lst]):5.1f} "
              f"{med([x['spk'] for x in lst]):5.3f} |")

    for mode_key, title in [("best_nL", "EQUAL nL CEILING"), ("best_grain", "EQUAL nL + GRAIN SPECTRUM CEILING")]:
        print(f"\n--- {title} ---")
        for cn in GRIDS:
            lst = [r[mode_key][cn] for r in results]
            lt_rt = sum(r[mode_key][cn]["ring"] < r["tgt_sh0"]["ring"] for r in results)
            le_cr = sum(r[mode_key][cn]["ring"] <= c["ring"] for r, c in zip(results, cr_eq))
            print(f"{cn:12s} | {med([x['nL'] for x in lst]):5.3f} {med([x['ring'] for x in lst]):5.3f} "
                  f"{med([x['ringx'] for x in lst]):5.3f} {med([x['eL'] for x in lst]):5.3f} "
                  f"{med([x['sF'] for x in lst]):5.3f} {med([x['sFd'] for x in lst]):5.3f} "
                  f"{med([x['sFw'] for x in lst]):5.3f} {med([x['mottle'] for x in lst]):5.3f} "
                  f"{med([x['pts'] for x in lst]):5.1f} {med([x['fpts'] for x in lst]):5.1f} "
                  f"{med([x['spk'] for x in lst]):5.3f} | {lt_rt:2d}/9 {le_cr:2d}/9")

    print("\n=== CHROMA GUIDED CEILING (Kortlek 6400 & n=9 medians) ===")
    k64 = [r for r in results if r["frame"] == "Kortlek_6400"][0]
    for tag in k64["chroma"]:
        rk = k64["chroma"][tag]
        med_nC = med([r["chroma"][tag]["nC"] for r in results])
        med_nClo = med([r["chroma"][tag]["nClo"] for r in results])
        med_sC = med([r["chroma"][tag]["sC"] for r in results])
        med_fcN = med([r["chroma"][tag]["fcN"] for r in results])
        print(f"  {tag:16s} | Kortlek6400: nC={rk['nC']:.3f} nClo={rk['nClo']:.3f} sC={rk['sC']:.3f} | "
              f"med9: nC={med_nC:.3f} nClo={med_nClo:.3f} sC={med_sC:.3f} fcN={med_fcN:.3f}")

    print("\n=== PROTECTION CONTROLS (REPRESENTATIVE MID-STRENGTH) ===")
    for cn in ("DCT1", "DCT2W", "NLM_VST", "DA3D", "BM3D_LITE"):
        c2 = ctrls["c269"][cn]
        st = ctrls["synth_stars"][cn]
        print(f"  {cn:10s} | c162={ctrls['c162'][cn]['pts']:5.1f} dz19={ctrls['dz_19'][cn]['pts']:4.1f} | "
              f"c269 lost>2={c2['lights_lost_gt2']:4d} min={c2['lights_min_dL']:+5.2f} | "
              f"stars f1.0={st['fwhm_1.0_med']:.1f} f1.3={st['fwhm_1.3_med']:.1f} f1.8={st['fwhm_1.8_med']:.1f} "
              f"tr={st['trail_dL']:.1f} sky_pts={st['sky_pts']:.1f}")

    print(f"STEP2_DONE in {time.time() - t0:.1f}s")


if __name__ == "__main__":
    main()
