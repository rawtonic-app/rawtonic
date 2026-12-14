"""Step 2c: Fast verification of:
  1. Matched-filter 2-px SNR pilot protection (S2 guard) for stars/2x2 lights in DCT2W_hard & BM3D_LITE_hard
     + fixed center-only DA3D (eliminating c269 div-by-0).
  2. Multi-scale À-Trous Luminance-Guided Joint Bilateral Chroma NR targeting
     Kortlek 6400 sC >= 0.70 AND nC <= 0.38, nClo <= 0.20 without hurting other scenes.
"""
import json
import sys
import time
from pathlib import Path

import cv2
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import metrics as M  # noqa: E402
import candidates as C  # noqa: E402
import step1_baseline_and_noise as S1  # noqa: E402

S = M.S
CACHE = S / "tune_cache"


def smoothstep(lo: float, hi: float, x: np.ndarray) -> np.ndarray:
    t = np.clip((x - lo) / max(hi - lo, 1e-6), 0.0, 1.0)
    return (t * t * (3.0 - 2.0 * t)).astype(np.float32)


def compute_s2_guard(U: np.ndarray, L_ref: np.ndarray, lo: float = 4.5, hi: float = 6.5) -> np.ndarray:
    """2-px matched-filter SNR guard in VST space.

    1-px lone noise spikes drop ~3.5x under G(0.85), staying near S2 ~ 2.
    Real stars (fwhm >= 1.8 px) and 2x2 scene lights keep ~80% amplitude -> S2 ~ 7-15.
    Noise sigma_s of (G(0.85) - G(4.0)) is estimated blindly from the flattest blocks.
    """
    bp = C._gauss(U, 0.85) - C._gauss(U, 4.0)
    # Blind robust sigma of bp on flattest blocks (same L-gradient ranking as psd8)
    h, w = U.shape
    bh, bw = h // 8, w // 8
    L_sm = C._gauss(L_ref, 1.5)
    gx = cv2.Sobel(L_sm, cv2.CV_32F, 1, 0)
    gy = cv2.Sobel(L_sm, cv2.CV_32F, 0, 1)
    g2 = cv2.boxFilter(gx * gx + gy * gy, -1, (15, 15))
    g_blk = g2[:bh * 8, :bw * 8].reshape(bh, 8, bw, 8).mean(axis=(1, 3))
    Lc = L_ref[:bh * 8, :bw * 8].reshape(bh, 8, bw, 8)
    mm_y, mm_x = max(bh // 20, 1), max(bw // 20, 1)
    valid = np.zeros((bh, bw), dtype=bool)
    valid[mm_y:bh - mm_y, mm_x:bw - mm_x] = True
    valid &= (Lc.min(axis=(1, 3)) > 3.0) & (Lc.max(axis=(1, 3)) < 95.0)
    v_idx = np.flatnonzero(valid)
    g_v = g_blk.ravel()[v_idx]
    n_keep = max(min(len(v_idx), 128), int(len(v_idx) * 0.12))
    sel = v_idx[np.argpartition(g_v, n_keep - 1)[:n_keep]]
    bp_blk = bp[:bh * 8, :bw * 8].reshape(bh, 8, bw, 8).transpose(0, 2, 1, 3).reshape(-1, 64)[sel]
    sig_s = max(float(1.4826 * np.median(np.abs(bp_blk))), 0.15)
    snr2 = np.abs(bp) / sig_s
    # Dilate slightly (3x3 max) so the 2x2/3x3 star footprint is uniformly protected
    snr2_d = cv2.dilate(snr2, np.ones((3, 3), np.uint8))
    return smoothstep(lo, hi, snr2_d)


def dct2w_hard_protected(nm: C.NoiseModelVST, L0: np.ndarray, tau1: float = 2.8, tau2: float = 1.2,
                         guard_lo: float = 4.5, guard_hi: float = 6.5, use_bm3d: bool = False):
    pil = C.dct1_vst(nm.U, nm.psd8, tau=tau1, stride=2, mode="hard")
    if guard_lo > 0:
        g_star = compute_s2_guard(nm.U, L0, lo=guard_lo, hi=guard_hi)
        # Protect multi-pixel high-SNR features in the pilot (and final blend at very high SNR)
        pil_p = pil + g_star * (nm.U - pil)
    else:
        g_star = None
        pil_p = pil
    if use_bm3d:
        u2 = C.bm3d_gather_vst(nm.U, nm.psd8, pilot=pil_p, tau_w=tau2, stride=2, search_r=6, search_step=2)
    else:
        u2 = C.dct2w_vst(nm.U, nm.psd8, pilot=pil_p, tau2=tau2, stride=2)
    if g_star is not None:
        # At very high multi-pixel SNR (stars/lights > hi), keep clean pilot/input share smoothly
        # Note: in Stage 2 Wiener, pil_p already gives g ~ Cp^2/(Cp^2 + N2) ~ 0.90+, plus gentle lift:
        u2 = u2 + 0.5 * (g_star * g_star) * (nm.U - u2)
    return nm.inv(u2)


def atrous_luma_guided_chroma(a0: np.ndarray, b0: np.ndarray, L_dn: np.ndarray,
                              sig_L: float = 3.0, sig_C: float = 4.0,
                              scales=(1, 2, 4, 8, 16), passes_per_scale=1):
    """Multi-scale À-Trous (5x5 dilated) Joint Bilateral on chroma (a, b),
    guided by denoised luminance L_dn AND current filtered chroma (a, b).

    GPU cost: 5 passes x 25 taps (or separable 5+5 taps!) -> < 5 ms for 24 MP!
    """
    a = a0.astype(np.float32).copy()
    b = b0.astype(np.float32).copy()
    L = L_dn.astype(np.float32)

    # 3x3 or 5x5 offsets (using 3x3 = 9 taps per scale -> 45 taps total across 5 scales = ultra-fast on GPU!)
    inv_2sL2 = 1.0 / (2.0 * sig_L * sig_L)
    inv_2sC2 = 1.0 / (2.0 * sig_C * sig_C)
    # Spatial weights for 3x3: 1, 0.5, 0.25
    offs = [
        (-1, -1, 0.25), (0, -1, 0.5), (1, -1, 0.25),
        (-1,  0, 0.50), (0,  0, 1.0), (1,  0, 0.50),
        (-1,  1, 0.25), (0,  1, 0.5), (1,  1, 0.25),
    ]
    H, W = a.shape
    for sc in scales:
        # Adaptive chroma range shrinks as noise decreases across scales
        sC_sc = sig_C / np.sqrt(max(sc, 1))
        inv_sC = 1.0 / (2.0 * sC_sc * sC_sc)
        # Smooth L slightly at coarser scales so 1-px texture doesn't block 16-px blotch smoothing,
        # while sharp edges still stop bleeding!
        L_sc = C._gauss(L, 0.4 * sc) if sc >= 4 else L
        for _ in range(passes_per_scale):
            pad = sc
            Lp = C._pad_reflect(L_sc, pad)
            ap = C._pad_reflect(a, pad)
            bp = C._pad_reflect(b, pad)
            # Guide chroma smoothed slightly to avoid noisy center pixel isolating itself!
            ag = C._gauss(a, max(0.8 * sc, 1.0))
            bg = C._gauss(b, max(0.8 * sc, 1.0))
            agp = C._pad_reflect(ag, pad)
            bgp = C._pad_reflect(bg, pad)

            acc_a = np.zeros((H, W), np.float32)
            acc_b = np.zeros((H, W), np.float32)
            wsum = np.zeros((H, W), np.float32)
            for dx, dy, ws in offs:
                oy = pad + dy * sc
                ox = pad + dx * sc
                dL = Lp[oy:oy + H, ox:ox + W] - L_sc
                da = agp[oy:oy + H, ox:ox + W] - ag
                db = bgp[oy:oy + H, ox:ox + W] - bg
                w = ws * np.exp(-(dL * dL) * inv_2sL2 - (da * da + db * db) * inv_sC)
                acc_a += w * ap[oy:oy + H, ox:ox + W]
                acc_b += w * bp[oy:oy + H, ox:ox + W]
                wsum += w
            a = acc_a / np.maximum(wsum, 1e-8)
            b = acc_b / np.maximum(wsum, 1e-8)
    return a, b


def main():
    t0 = time.time()
    print("=== 1. TEST S2 STAR/LIGHT GUARD ON SYNTH_STARS, C269, C162, DZ_19 ===", flush=True)
    _, meta = S1.prepare_synth_stars()
    st_l0 = M.oklab(M.to_lin(M.load16(CACHE / "synth_stars__l0.tif")))
    nm_st = C.NoiseModelVST(st_l0[..., 0])

    c269_off = M.oklab(M.to_lin(M.load16(CACHE / "c269__off.tif")))
    c269_coords, c269_peaks = S1.extract_c269_lights(c269_off)
    c269_l0 = M.oklab(M.to_lin(M.load16(CACHE / "c269__l0.tif")))
    nm_269 = C.NoiseModelVST(c269_l0[..., 0])

    c162_l0 = M.oklab(M.to_lin(M.load16(CACHE / "c162__l0.tif")))
    nm_162 = C.NoiseModelVST(c162_l0[..., 0])

    for label, kwargs in [
        ("DCT2W_hard(no guard) t2=1.2", dict(tau1=2.8, tau2=1.2, guard_lo=0, use_bm3d=False)),
        ("DCT2W_hard(S2 4.5-6.5) t2=1.2", dict(tau1=2.8, tau2=1.2, guard_lo=4.5, guard_hi=6.5, use_bm3d=False)),
        ("DCT2W_hard(S2 4.0-6.0) t2=1.2", dict(tau1=2.8, tau2=1.2, guard_lo=4.0, guard_hi=6.0, use_bm3d=False)),
        ("BM3D_hard(no guard) t2=1.2", dict(tau1=2.8, tau2=1.2, guard_lo=0, use_bm3d=True)),
        ("BM3D_hard(S2 4.5-6.5) t2=1.2", dict(tau1=2.8, tau2=1.2, guard_lo=4.5, guard_hi=6.5, use_bm3d=True)),
        ("BM3D_hard(S2 4.0-6.0) t2=1.2", dict(tau1=2.8, tau2=1.2, guard_lo=4.0, guard_hi=6.0, use_bm3d=True)),
    ]:
        V_st = st_l0.copy()
        V_st[..., 0] = dct2w_hard_protected(nm_st, st_l0[..., 0], **kwargs)
        rs = S1.eval_synth_stars_lab(V_st, meta)

        V_269 = c269_l0.copy()
        V_269[..., 0] = dct2w_hard_protected(nm_269, c269_l0[..., 0], **kwargs)
        r2 = S1.eval_c269_lights(V_269, c269_coords, c269_peaks)

        V_162 = c162_l0.copy()
        V_162[..., 0] = dct2w_hard_protected(nm_162, c162_l0[..., 0], **kwargs)
        p162 = M.detect_points(V_162)
        nL162 = float(np.sqrt(np.mean(M.band(V_162[..., 0], 0.7, 8.0) ** 2)))

        print(f"  {label:30s} | f1.0={rs['fwhm_1.0_med']:4.1f} f1.3={rs['fwhm_1.3_med']:4.1f} "
              f"f1.8={rs['fwhm_1.8_med']:4.1f} f2.5={rs['fwhm_2.5_med']:4.1f} tr={rs['trail_dL']:4.1f} "
              f"sky={rs['sky_pts']:4.1f} | c269={r2['lights_lost_gt2']:2d}({r2['lights_min_dL']:+.2f}) | "
              f"c162={p162['pts']:5.1f} (nL={nL162:.2f})", flush=True)

    print("\n=== 2. TEST ATROUS LUMA-GUIDED CHROMA ON 6 TUNE FRAMES ===", flush=True)
    tune = json.loads((S / "nind_frames.json").read_text())
    base = json.loads((S / "results/baseline_tune.json").read_text())
    pick = ["Kortlek_1600", "Kortlek_6400", "Kortlek_25600", "Blombukett_6400", "birdsandfac_12800", "MVB-LouveFire_6400"]
    fs = [f for f in tune if f["id"] in pick]

    # Measure noise scale of a0/b0 blindly so sig_C adapts automatically to ISO!
    for f in fs:
        pid = f["id"]
        gid = M.gt_id(f["scene"])
        Goff = M.to_lin(M.load16(CACHE / f"{gid}__off.tif"))
        sh = json.loads((CACHE / f"{pid}__shift.json").read_text())
        G = M.oklab(np.clip(M.shift_img(Goff, sh["dx"], sh["dy"]), 0.0, None))
        mk = M.nind_masks(G)
        No_cn0 = M.oklab(M.gain_match(M.to_lin(M.load16(CACHE / f"{pid}__cn0_sh0.tif")), Goff)[0])
        No_l0 = M.oklab(M.gain_match(M.to_lin(M.load16(CACHE / f"{pid}__l0.tif")), Goff)[0])
        nm = C.NoiseModelVST(No_l0[..., 0])
        L_dn = nm.inv(C.dct1_vst(nm.U, nm.psd8, tau=2.8, mode="hard"))
        a0, b0 = No_cn0[..., 1], No_cn0[..., 2]

        # Blind chroma noise sigma estimate on flattest L blocks (band 0.7-8 px)
        sig_c_a = float(np.median(C.NoiseModelVST._estimate_psd8(L_dn, a0).ravel()[1:]))
        sig_c_b = float(np.median(C.NoiseModelVST._estimate_psd8(L_dn, b0).ravel()[1:]))
        sig_c = float(np.hypot(sig_c_a, sig_c_b))

        rt_b = [r for r in base if r["prog"] == "ours" and r["frame"] == pid and r["edit"] == "def"][0]
        cr_b = [r for r in base if r["prog"] == "cr" and r["frame"] == pid and r["edit"] == "def"][0]
        print(f"\n  [{pid}] (sig_c={sig_c:.2f}) RT: nC={rt_b['nC']:.3f} nClo={rt_b['nClo']:.3f} sC={rt_b['sC']:.3f} fcN={rt_b['fcN']:.3f} | "
              f"CR: nC={cr_b['nC']:.3f} nClo={cr_b['nClo']:.3f} sC={cr_b['sC']:.3f} fcN={cr_b['fcN']:.3f}", flush=True)

        V = No_cn0.copy()
        V[..., 0] = L_dn
        for tag, sL, c_mul, scales in [
            ("AT_L2.5_C2.5", 2.5, 2.5, (1, 2, 4, 8, 16)),
            ("AT_L3.5_C3.0", 3.5, 3.0, (1, 2, 4, 8, 16)),
            ("AT_L4.5_C3.5", 4.5, 3.5, (1, 2, 4, 8, 16)),
            ("AT_L3.5_C4.0_2p", 3.5, 4.0, (1, 2, 4, 8, 16)),
            ("AT_L2.0_C3.5_32", 2.0, 3.5, (1, 2, 4, 8, 16, 24)),
        ]:
            p_sc = 2 if "2p" in tag else 1
            ac, bc = atrous_luma_guided_chroma(a0, b0, L_dn, sig_L=sL, sig_C=c_mul * sig_c,
                                               scales=scales, passes_per_scale=p_sc)
            V[..., 1] = ac
            V[..., 2] = bc
            m = M.nind_metrics(V, G, mk, compute_pts=False)
            print(f"    {tag:18s} | nC={m['nC']:.3f} nClo={m['nClo']:.3f} sC={m['sC']:.3f} fcN={m['fcN']:.3f} eC={m['eC']:.3f}", flush=True)

    print(f"\nSTEP2C_DONE in {time.time() - t0:.1f}s")


if __name__ == "__main__":
    main()
