"""Step 3: End-to-end GPU WGSL evaluation on TUNE split + protection controls
(STRICTLY TUNE ONLY — blind split remains untouched until freeze!).

Tests real linear-RGB GPU implementations of DCT2W and BM3D-lite (stride 2 & 4)
+ optional WGSL À-Trous Luminance-Guided Chroma NR, through the full Rawtonic
pipeline (including real Sharpening 40, Color NR, tone curve, XTDOT2).
"""
import hashlib
import json
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import metrics as M  # noqa: E402
import step1_baseline_and_noise as S1  # noqa: E402

S = M.S
CLI_MAIN = S / "bin/rawtonic-main"
CLI_STUDY = S / "bin/rawtonic-study"
CACHE = S / "tune_cache"
WORK = S / "gpu_work"
WORK.mkdir(parents=True, exist_ok=True)
RES = S / "results"


def eval_gpu_config(label: str, env_str: str, tune_frames: list,
                    c269_coords, c269_peaks, stars_meta, stars_dng: Path,
                    edits=("sh0", "def")):
    t0 = time.time()
    extra_env = {"RAWTONIC_LUMANR1N": env_str} if env_str else None
    cli = CLI_STUDY if env_str else CLI_MAIN

    # 1. Render all tune frames (parallel 2 workers so Metal GPU isn't over-subscribed)
    def run_frame(f):
        pid = f["id"]
        gid = M.gt_id(f["scene"])
        ev = M.NIND_EV.get(pid, 0.0)
        Goff = M.to_lin(M.load16(CACHE / f"{gid}__off.tif"))
        sh = json.loads((CACHE / f"{pid}__shift.json").read_text())
        G = M.oklab(np.clip(M.shift_img(Goff, sh["dx"], sh["dy"]), 0.0, None))
        mk = M.nind_masks(G)
        mk["bG_f"] = M.band(G[..., 0], 0.7, 2.0)
        mk["bG_m"] = M.band(G[..., 0], 2.0, 4.0)
        gt_b = M.detect_points(G, return_coords=True)["_b_coords"]

        out_f = {}
        for e in edits:
            tif = WORK / f"{label}__{pid}__{e}.tif"
            M.render_cli(cli, str(S / "src/nind" / f["noisy"]), tif, M.EDITS[e], ev=ev, extra_env=extra_env)
            raw_lin = M.to_lin(M.load16(tif))
            tif.unlink(missing_ok=True)
            raw_lab = M.oklab(raw_lin)
            N_lin, _ = M.gain_match(raw_lin, Goff)
            No = M.oklab(N_lin)
            m = M.nind_metrics(No, G, mk, gt_b_coords=gt_b, compute_pts=True, lab_raw_for_pts=raw_lab)
            m.update(frame=pid, kind="xtrans" if f["kind"] == "X-Trans" else "bayer", edit=e)
            out_f[e] = m
        return out_f

    with ThreadPoolExecutor(max_workers=3) as ex:
        per_frame = list(ex.map(run_frame, tune_frames))

    # 2. Protection controls: c162, dz_19, c269, synth_stars (def!)
    def render_lab(pid, src, edit, dis_lens=False):
        tif = WORK / f"{label}__{pid}__{edit}.tif"
        M.render_cli(cli, src, tif, M.EDITS[edit], disable_lens=dis_lens, extra_env=extra_env)
        lab = M.oklab(M.to_lin(M.load16(tif)))
        tif.unlink(missing_ok=True)
        return lab

    c162_lab = render_lab("c162", str(M.GATE_RAWS / "c162.raf"), "def")
    c162_p = M.detect_points(c162_lab)
    c162_nL = float(np.sqrt(np.mean(M.band(c162_lab[..., 0], 0.7, 8.0) ** 2)))

    dz19_lab = render_lab("dz_19", str(M.GATE_RAWS / "dz_19.arw"), "def")
    dz19_p = M.detect_points(dz19_lab)

    c269_lab = render_lab("c269", str(M.GATE_RAWS / "c269.raf"), "def")
    c269_r = S1.eval_c269_lights(c269_lab, c269_coords, c269_peaks)

    st_lab = render_lab("synth_stars", str(stars_dng), "def", dis_lens=True)
    st_r = S1.eval_synth_stars_lab(st_lab, stars_meta)

    dt = time.time() - t0
    rec = dict(
        label=label, env=env_str, sec=round(dt, 1),
        per_frame=per_frame,
        c162=dict(pts=round(c162_p["pts"], 2), dpts=round(c162_p["dpts"], 2), nL_all=round(c162_nL, 3)),
        dz_19=dict(pts=round(dz19_p["pts"], 2), dpts=round(dz19_p["dpts"], 2)),
        c269=c269_r,
        synth_stars=st_r,
    )

    # Compact summary line
    for e in edits:
        sub = [x[e] for x in per_frame]
        med = lambda k: float(np.nanmedian([r[k] for r in sub]))
        k64 = [r for r in sub if r["frame"] == "Kortlek_6400"][0]
        print(
            f"  {label:24s} [{e:3s}] ({dt:4.0f}s) | "
            f"nL={med('nL'):.3f} ring={med('ring'):.3f} eL={med('eL'):.3f} "
            f"sF={med('sF'):.3f} sFd={med('sFd'):.3f} sFw={med('sFw'):.3f} mott={med('mottle'):.3f} | "
            f"pts={med('pts'):4.1f} fpts={med('fpts'):4.1f} spk={med('spk'):.3f} | "
            f"K64 nC={k64['nC']:.3f} sC={k64['sC']:.3f} | "
            f"c162={c162_p['pts']:4.1f} dz19={dz19_p['pts']:3.1f} c269={c269_r['lights_lost_gt2']}({c269_r['lights_min_dL']:+.2f}) "
            f"st1.8={st_r['fwhm_1.8_med']:.1f} tr={st_r['trail_dL']:.1f}",
            flush=True,
        )
    return rec


def main():
    # Quick byte-identity check when RAWTONIC_LUMANR1N is unset!
    t_a = WORK / "id_main.tif"
    t_b = WORK / "id_study_unset.tif"
    M.render_cli(CLI_MAIN, str(M.GATE_RAWS / "c162.raf"), t_a, M.EDITS["def"])
    M.render_cli(CLI_STUDY, str(M.GATE_RAWS / "c162.raf"), t_b, M.EDITS["def"])
    ha = hashlib.sha256(t_a.read_bytes()).hexdigest()
    hb = hashlib.sha256(t_b.read_bytes()).hexdigest()
    t_a.unlink(missing_ok=True)
    t_b.unlink(missing_ok=True)
    print(f"Unset env byte-identity check (c162 def): {'PASS (identical)' if ha == hb else 'FAIL!'}", flush=True)
    assert ha == hb

    tune = json.loads((S / "nind_frames.json").read_text())
    c269_off = M.oklab(M.to_lin(M.load16(CACHE / "c269__off.tif")))
    c269_coords, c269_peaks = S1.extract_c269_lights(c269_off)
    stars_dng, stars_meta = S1.prepare_synth_stars()

    # Screen 8 clean general GPU configurations on TUNE split (matching nL ~ 0.60, testing stride 2 vs 4,
    # DCT2W vs BM3D, S2 star guard, and À-Trous luminance-guided chroma!)
    configs = [
        ("DCT2W_s4_t38_r0",  "mode=dct2w,stride=4,shrink=0,tau1=3.8,tau2=1.55,rho=0.0,pfloor=0.55,glo=6.5,ghi=9.0,gbl=0.7"),
        ("DCT2W_s2_t38_r0",  "mode=dct2w,stride=2,shrink=0,tau1=3.8,tau2=1.55,rho=0.0,pfloor=0.55,glo=6.5,ghi=9.0,gbl=0.7"),
        ("DCT2W_s2_t38_r20", "mode=dct2w,stride=2,shrink=0,tau1=3.8,tau2=1.55,rho=0.20,pfloor=0.55,glo=6.5,ghi=9.0,gbl=0.7"),
        ("BM3D_s4_t36_r0",   "mode=bm3d,stride=4,shrink=0,tau1=3.6,tau2=1.45,rho=0.0,pfloor=0.55,glo=6.5,ghi=9.0,gbl=0.7"),
        ("BM3D_s4_t38_r0",   "mode=bm3d,stride=4,shrink=0,tau1=3.8,tau2=1.55,rho=0.0,pfloor=0.55,glo=6.5,ghi=9.0,gbl=0.7"),
        ("BM3D_s4_t38_r20",  "mode=bm3d,stride=4,shrink=0,tau1=3.8,tau2=1.55,rho=0.20,pfloor=0.55,glo=6.5,ghi=9.0,gbl=0.7"),
        ("BM3D_s4_t38_noG",  "mode=bm3d,stride=4,shrink=0,tau1=3.8,tau2=1.55,rho=0.0,pfloor=0.55,glo=0,ghi=0,gbl=0"),
        ("BM3D_s4+Chroma5",  "mode=bm3d,stride=4,shrink=0,tau1=3.8,tau2=1.55,rho=0.0,pfloor=0.55,glo=6.5,ghi=9.0,gbl=0.7,chroma=1,csigl=0.025,csigc=3.2,cscales=5"),
        ("DCT2W_s2+Chroma5", "mode=dct2w,stride=2,shrink=0,tau1=3.8,tau2=1.55,rho=0.0,pfloor=0.55,glo=6.5,ghi=9.0,gbl=0.7,chroma=1,csigl=0.025,csigc=3.2,cscales=5"),
    ]

    print("=== STEP 3: END-TO-END GPU WGSL TUNE EVALUATION (n=9 + controls) ===", flush=True)
    all_res = []
    for label, env_str in configs:
        r = eval_gpu_config(label, env_str, tune, c269_coords, c269_peaks, stars_meta, stars_dng)
        all_res.append(r)

    (RES / "gpu_tune_results.json").write_text(json.dumps(all_res, indent=1))
    print("STEP3_GPU_TUNE_DONE", flush=True)


if __name__ == "__main__":
    main()
