"""Step 2b: Fast diagnostic for:
  1. Why DCT1/DCT2W/BM3D_LITE attenuated synth_stars fwhm=1.8 (and exact fix!).
  2. Effect of DCT1_hard pilot on DCT2W / BM3D_LITE / fixed-DA3D on tune subset.
  3. Luminance-guided chroma NR (high-pass luma-guided + coarse blotch removal + DCT chroma)
     targeting Kortlek 6400 sC >= 0.70 AND nC <= 0.38, nClo <= 0.20.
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


def diag_stars():
    print("=== 1. DIAGNOSE SYNTH_STARS ATTENUATION ===", flush=True)
    _, meta = S1.prepare_synth_stars()
    st_l0 = M.oklab(M.to_lin(M.load16(CACHE / "synth_stars__l0.tif")))
    st_def = M.oklab(M.to_lin(M.load16(CACHE / "synth_stars__def.tif")))
    L0 = st_l0[..., 0]
    nm = C.NoiseModelVST(L0)
    print(f"  VST cen={np.round(nm.cen, 2)}")
    print(f"  VST val={np.round(nm.val, 3)}")
    print(f"  VST u(bg~8)={nm.fwd(np.array([8.0]))[0]:.2f}, u(55)={nm.fwd(np.array([55.0]))[0]:.2f}")
    print(f"  psd8 min={nm.psd8[nm.psd8>0].min():.3f} med={np.median(nm.psd8.ravel()[1:]):.3f} max={nm.psd8.max():.3f} sigma_eff={nm.sigma_eff:.3f}")

    # Check actual star peak in L vs U
    f18 = [s for s in meta["stars"] if s["fwhm"] == 1.8][0]
    cy, cx = int(round(f18["cy"])), int(round(f18["cx"]))
    pL = L0[cy - 4:cy + 5, cx - 4:cx + 5]
    pU = nm.U[cy - 4:cy + 5, cx - 4:cx + 5]
    print(f"  Star fwhm=1.8: L peak={pL.max():.1f} bg={np.median(pL):.1f} | U peak={pU.max():.1f} bg={np.median(pU):.1f} dU={pU.max()-np.median(pU):.1f}")

    # Compare unweighted vs sparsity-weighted DCT1_hard, and sqrt-VST (linear space) vs Oklab VST!
    def test_star(label, L_out):
        V = st_l0.copy()
        V[..., 0] = L_out
        r = S1.eval_synth_stars_lab(V, meta)
        print(f"  {label:32s} | f1.0={r['fwhm_1.0_med']:4.1f} f1.3={r['fwhm_1.3_med']:4.1f} "
              f"f1.8={r['fwhm_1.8_med']:4.1f} (p10={r['fwhm_1.8_p10']:4.1f}) f2.5={r['fwhm_2.5_med']:4.1f} "
              f"tr={r['trail_dL']:4.1f} sky_nL={r['sky_nL']:.2f} sky_pts={r['sky_pts']:4.1f}", flush=True)

    test_star("main def", st_def[..., 0])
    test_star("main l0", L0)
    test_star("DCT1_garrote tau=2.8", nm.inv(C.dct1_vst(nm.U, nm.psd8, tau=2.8, mode="garrote")))
    test_star("DCT1_hard tau=2.8", nm.inv(C.dct1_vst(nm.U, nm.psd8, tau=2.8, mode="hard")))

    # Test A: Uniform aggregation weight (no 1/var_kept) in DCT1_hard!
    H, W = nm.U.shape
    pad = 8
    Up = C._pad_reflect(nm.U, pad)
    blk = C._extract_blocks_strip(np.ascontiguousarray(Up), 2)
    C_blk = C._dct8_forward(blk)
    T2 = (2.8 * nm.psd8) ** 2
    T2[0, 0] = 0.0
    keep = (C_blk * C_blk >= T2).astype(np.float32)
    keep[:, :, 0, 0] = 1.0
    rec = C._dct8_inverse(C_blk * keep)
    acc, wacc = C._overlap_add_strip(rec, np.ones(blk.shape[:2], np.float32), Up.shape, 2)
    u_unif = (acc / wacc)[pad:pad + H, pad:pad + W]
    test_star("DCT1_hard UNIFORM w_blk", nm.inv(u_unif))

    # Test B: Capped sparsity weight w_blk = 1 / sqrt(var_kept) or 1 / (1 + 0.1 * var_kept)
    var_k = keep.sum(axis=(2, 3))
    for cap_label, w_b in [
        ("DCT1_hard w=1/sqrt(k)", 1.0 / np.sqrt(np.maximum(var_k, 1.0))),
        ("DCT1_hard w=1/(1+0.15k)", 1.0 / (1.0 + 0.15 * np.maximum(var_k - 1.0, 0.0))),
        ("DCT1_hard w=1/min(k,4)", 1.0 / np.minimum(np.maximum(var_k, 1.0), 4.0)),
    ]:
        acc, wacc = C._overlap_add_strip(rec, w_b, Up.shape, 2)
        u_cap = (acc / wacc)[pad:pad + H, pad:pad + W]
        test_star(cap_label, nm.inv(u_cap))

    # Test C: What about constant-sigma (plain Oklab L, NO VST compression of bright stars on dark sky!)?
    # THINK! On synth_stars, ALL pixels in the sky have L~8, so nm.val has NO bins above L=15!
    # Wait: let's check linear-space sqrt VST (y = sqrt(Y)) too!
    lin_l0 = M.to_lin(M.load16(CACHE / "synth_stars__l0.tif"))
    Y0 = 0.2126 * lin_l0[..., 0] + 0.7152 * lin_l0[..., 1] + 0.0722 * lin_l0[..., 2]
    # Standard Anscombe / sqrt(max(Y,0) + c)
    # Wait: in Oklab L, L is already cbrt(Y)*100! Why did nm.cen only go up to ~11 on synth_stars?!
    print("  Checking if VST compressed bright stars (nm.val extrapolated flat):", nm.cen[-1], nm.val[-1])

    # Test D: Plain DCT1_hard directly on Oklab L (single sigma from sky) with uniform vs capped w_blk!
    nm_flat_psd = C.NoiseModelVST._estimate_psd8(L0, L0)
    print(f"  Direct-L psd8 med={np.median(nm_flat_psd.ravel()[1:]):.3f}")
    test_star("Direct-L DCT1_hard tau=2.8", C.dct1_vst(L0, nm_flat_psd, tau=2.8, mode="hard"))
    Lp = C._pad_reflect(L0, pad)
    blkl = C._extract_blocks_strip(np.ascontiguousarray(Lp), 2)
    Cl = C._dct8_forward(blkl)
    Tl2 = (2.8 * nm_flat_psd) ** 2
    Tl2[0, 0] = 0.0
    kl = (Cl * Cl >= Tl2).astype(np.float32)
    kl[:, :, 0, 0] = 1.0
    recl = C._dct8_inverse(Cl * kl)
    acc, wacc = C._overlap_add_strip(recl, np.ones(blkl.shape[:2], np.float32), Lp.shape, 2)
    test_star("Direct-L DCT1_hard UNIFORM", (acc / wacc)[pad:pad + H, pad:pad + W])

    # Test E: Stage-2 DCT2W with DCT1_hard pilot (and capped/uniform weights)!
    p_hard = C.dct1_vst(nm.U, nm.psd8, tau=2.8, mode="hard")
    test_star("DCT2W(hard pilot, t2=1.2)", nm.inv(C.dct2w_vst(nm.U, nm.psd8, pilot=p_hard, tau2=1.2)))
    p_unif = u_unif
    test_star("DCT2W(unif pilot, t2=1.2)", nm.inv(C.dct2w_vst(nm.U, nm.psd8, pilot=p_unif, tau2=1.2)))


def diag_chroma():
    print("\n=== 2. LUMINANCE-GUIDED CHROMA NR ON KORTLEK 6400 + 3 TUNE FRAMES ===", flush=True)
    tune = json.loads((S / "nind_frames.json").read_text())
    pick = ["Kortlek_6400", "Kortlek_1600", "Kortlek_25600", "Blombukett_6400", "birdsandfac_12800", "MVB-LouveFire_6400"]
    fs = [f for f in tune if f["id"] in pick]

    # Helper: DCT chroma denoising + high-pass luma-guided chroma!
    def chroma_dct_luma_guided(a0, b0, L_dn, tau_c=3.2, r_guide=6, eps_l=2.0, blend_hp=1.0):
        # 1. Estimate 8x8 colored PSD on a0 and b0 directly (captures 4-16 px color blotches!)
        # Wait: 8x8 DCT kills up to 8 px; for 8-32 px color blotches (nClo), do 2-level:
        # Level 1 (half-res 8x8 DCT = 16x16 px equivalent!) -> kills 4-32 px blotches cleanly!
        # Level 0 (full-res 8x8 DCT or luma-guided fine detail) -> keeps sharp color edges!
        def denoise_ch_2scale(ch, t_lo, t_hi):
            h, w = ch.shape
            # Downsample 2x, 8x8 DCT denoise (16px blocks!), upsample residual
            ch_d = cv2.resize(ch, (w // 2, h // 2), interpolation=cv2.INTER_AREA)
            L_d = cv2.resize(L_dn, (w // 2, h // 2), interpolation=cv2.INTER_AREA)
            psd_d = C.NoiseModelVST._estimate_psd8(L_d, ch_d)
            ch_d_dn = C.dct1_vst(ch_d, psd_d, tau=t_lo, stride=2, mode="hard")
            # Second 2x downsample (32px blocks!) to crush 16-32 px nClo blotches
            ch_d2 = cv2.resize(ch_d_dn, (w // 4, h // 4), interpolation=cv2.INTER_AREA)
            L_d2 = cv2.resize(L_dn, (w // 4, h // 4), interpolation=cv2.INTER_AREA)
            psd_d2 = C.NoiseModelVST._estimate_psd8(L_d2, ch_d2)
            ch_d2_dn = C.dct1_vst(ch_d2, psd_d2, tau=t_lo * 0.9, stride=2, mode="hard")
            # Reconstruct coarse
            up2 = cv2.resize(ch_d2_dn - cv2.resize(ch_d_dn, (w // 4, h // 4), interpolation=cv2.INTER_AREA),
                             (w // 2, h // 2), interpolation=cv2.INTER_LINEAR)
            ch_d_clean = ch_d_dn + up2
            up1 = cv2.resize(ch_d_clean - ch_d, (w, h), interpolation=cv2.INTER_LINEAR)
            ch_coarse_fixed = ch + up1
            # Full-res 8x8 DCT on fine residual
            psd_f = C.NoiseModelVST._estimate_psd8(L_dn, ch_coarse_fixed)
            return C.dct1_vst(ch_coarse_fixed, psd_f, tau=t_hi, stride=2, mode="hard")

        ad = denoise_ch_2scale(a0, tau_c, tau_c)
        bd = denoise_ch_2scale(b0, tau_c, tau_c)
        if blend_hp > 0:
            # High-pass luminance-guided refinement: recover fine chroma correlated with L_dn!
            L_hp = L_dn - C._gauss(L_dn, 3.0)
            a_hp = a0 - C._gauss(a0, 3.0)
            b_hp = b0 - C._gauss(b0, 3.0)
            # Guided filter on high-pass: a_hp ~ alpha * L_hp (zero-mean!)
            vL = C._box(L_hp * L_hp, r_guide)
            cov_a = C._box(L_hp * a_hp, r_guide)
            cov_b = C._box(L_hp * b_hp, r_guide)
            aa = C._box(cov_a / (vL + eps_l), r_guide)
            ab = C._box(cov_b / (vL + eps_l), r_guide)
            # Add ONLY the missing high-pass correlated detail beyond what DCT already kept
            ad_hp = ad - C._gauss(ad, 3.0)
            bd_hp = bd - C._gauss(bd, 3.0)
            ad = ad + blend_hp * (aa * L_hp - ad_hp) * (vL / (vL + eps_l))
            bd = bd + blend_hp * (ab * L_hp - bd_hp) * (vL / (vL + eps_l))
        return ad, bd

    # Also test: 3-scale DCT2W on chroma + Luma-guided high-pass!
    def chroma_3scale_dct2w(a0, b0, L_dn, t1=3.0, t2=1.5, r_g=5, eps_l=3.0):
        def dn(ch):
            h, w = ch.shape
            # 3-level Laplacian-like pyramid DCT2W (handles 1-32 px!)
            c1 = cv2.resize(ch, (w // 2, h // 2), interpolation=cv2.INTER_AREA)
            L1 = cv2.resize(L_dn, (w // 2, h // 2), interpolation=cv2.INTER_AREA)
            c2 = cv2.resize(c1, (w // 4, h // 4), interpolation=cv2.INTER_AREA)
            L2 = cv2.resize(L_dn, (w // 4, h // 4), interpolation=cv2.INTER_AREA)
            # Denoise level 2 (32px blocks)
            p2 = C.NoiseModelVST._estimate_psd8(L2, c2)
            pil2 = C.dct1_vst(c2, p2, tau=t1, stride=2, mode="hard")
            c2_dn = C.dct2w_vst(c2, p2, pilot=pil2, tau2=t2, stride=2)
            # Pull coarse change into level 1, then denoise level 1 (16px blocks)
            c1_in = c1 + cv2.resize(c2_dn - c2, (w // 2, h // 2), interpolation=cv2.INTER_LINEAR)
            p1 = C.NoiseModelVST._estimate_psd8(L1, c1_in)
            pil1 = C.dct1_vst(c1_in, p1, tau=t1, stride=2, mode="hard")
            c1_dn = C.dct2w_vst(c1_in, p1, pilot=pil1, tau2=t2, stride=2)
            # Pull into full res, denoise level 0 (8px blocks)
            c0_in = ch + cv2.resize(c1_dn - c1, (w, h), interpolation=cv2.INTER_LINEAR)
            p0 = C.NoiseModelVST._estimate_psd8(L_dn, c0_in)
            pil0 = C.dct1_vst(c0_in, p0, tau=t1, stride=2, mode="hard")
            c0_dn = C.dct2w_vst(c0_in, p0, pilot=pil0, tau2=t2, stride=2)
            return c0_dn
        ad, bd = dn(a0), dn(b0)
        if r_g > 0:
            # Joint luminance-guided refinement on 0-4 px band
            L_hp = L_dn - C._gauss(L_dn, 3.0)
            a_hp = a0 - C._gauss(a0, 3.0)
            b_hp = b0 - C._gauss(b0, 3.0)
            vL = C._box(L_hp * L_hp, r_g)
            aa = C._box(C._box(L_hp * a_hp, r_g) / (vL + eps_l), r_g)
            ab = C._box(C._box(L_hp * b_hp, r_g) / (vL + eps_l), r_g)
            ad_hp = ad - C._gauss(ad, 3.0)
            bd_hp = bd - C._gauss(bd, 3.0)
            w_l = vL / (vL + eps_l)
            ad = ad + w_l * (aa * L_hp - ad_hp)
            bd = bd + w_l * (ab * L_hp - bd_hp)
        return ad, bd

    # Load baseline CR and ours for comparison
    base = json.loads((S / "results/baseline_tune.json").read_text())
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

        rt_b = [r for r in base if r["prog"] == "ours" and r["frame"] == pid and r["edit"] == "def"][0]
        cr_b = [r for r in base if r["prog"] == "cr" and r["frame"] == pid and r["edit"] == "def"][0]
        print(f"\n  [{pid}] RT main: nC={rt_b['nC']:.3f} nClo={rt_b['nClo']:.3f} sC={rt_b['sC']:.3f} fcN={rt_b['fcN']:.3f} eC={rt_b['eC']:.3f} | "
              f"CR def: nC={cr_b['nC']:.3f} nClo={cr_b['nClo']:.3f} sC={cr_b['sC']:.3f} fcN={cr_b['fcN']:.3f} eC={cr_b['eC']:.3f}", flush=True)

        V = No_cn0.copy()
        V[..., 0] = L_dn
        for tag, (ac, bc) in [
            ("DCT3_only(3.0)", chroma_dct_luma_guided(a0, b0, L_dn, tau_c=3.0, blend_hp=0.0)),
            ("DCT3+LG(3.0,e3)", chroma_dct_luma_guided(a0, b0, L_dn, tau_c=3.0, r_guide=5, eps_l=3.0, blend_hp=1.0)),
            ("DCT2W3_only(3,1.5)", chroma_3scale_dct2w(a0, b0, L_dn, t1=3.0, t2=1.5, r_g=0)),
            ("DCT2W3+LG(3,1.5,e3)", chroma_3scale_dct2w(a0, b0, L_dn, t1=3.0, t2=1.5, r_g=5, eps_l=3.0)),
            ("DCT2W3+LG(3.5,2,e3)", chroma_3scale_dct2w(a0, b0, L_dn, t1=3.5, t2=2.0, r_g=5, eps_l=3.0)),
        ]:
            V[..., 1] = ac
            V[..., 2] = bc
            m = M.nind_metrics(V, G, mk, compute_pts=False)
            print(f"    {tag:22s} | nC={m['nC']:.3f} nClo={m['nClo']:.3f} sC={m['sC']:.3f} fcN={m['fcN']:.3f} eC={m['eC']:.3f}", flush=True)


if __name__ == "__main__":
    diag_stars()
    diag_chroma()
