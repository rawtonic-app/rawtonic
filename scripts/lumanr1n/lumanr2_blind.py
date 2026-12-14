"""LUMANR2 Step 2: Strictly-once BLIND evaluation of frozen BM3D_s4 rules (with and without Chroma6).
Reads results/freeze.json and evaluates ONCE with zero retuning on:
  - 10 NR100A blind frames (4 X-Trans + 6 Bayer)
  - 8 extra blind X-Trans ISO 6400 pairs (total XT12)
  - real star trails stars_s1r2 (P1000454.RW2)
  - real lights c269, c162, dz_19, synth_stars (full FWHM 1.0..3.5 + trail + sky_pts)
"""
import json
import os
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np

os.environ.setdefault("LUMANR1N_SCRATCH", str(Path.home() / "rawtonic-scratch/lumanr2"))
REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "scripts/lumanr1n"))
import lumanr2_tune as T2  # noqa: E402
import metrics as M  # noqa: E402

S = M.S
CLI = S / "bin/rawtonic-lumanr2"
BCACHE = S / "blind_cache"
WORK = S / "blind_work"
RES = S / "results"


def prepare_gt_and_shift(f: dict):
    pid = f["id"]
    gid = M.gt_id(f["scene"])
    gt_tif = BCACHE / f"{gid}__off.tif"
    sh_json = BCACHE / f"{pid}__shift.json"
    if not gt_tif.exists():
        M.render_cli(CLI, str(S / "src/nind" / f["gt"]), gt_tif, M.EDITS["off"])
    Goff = M.to_lin(M.load16(gt_tif))
    if not sh_json.exists():
        tmp = WORK / f"reg_{pid}__off.tif"
        M.render_cli(CLI, str(S / "src/nind" / f["noisy"]), tmp, M.EDITS["off"])
        Noff = M.to_lin(M.load16(tmp))
        tmp.unlink(missing_ok=True)
        Nm, _ = M.gain_match(Noff, Goff)
        dx, dy, resp = M.find_shift(M.oklab(Nm)[..., 0], M.oklab(Goff)[..., 0])
        sh_json.write_text(json.dumps(dict(dx=dx, dy=dy, resp=resp)))
    sh = json.loads(sh_json.read_text())
    G = M.oklab(np.clip(M.shift_img(Goff, sh["dx"], sh["dy"]), 0.0, None))
    return Goff, G


def eval_stars_s1r2(extra_env, off_lab, off_coords, off_peaks):
    tif = WORK / f"s1r2_{time.time_ns()}.tif"
    M.render_cli(CLI, str(S / "src/pixls/P1000454.RW2"), tif, M.EDITS["def"], extra_env=extra_env)
    lab = M.oklab(M.to_lin(M.load16(tif)))
    tif.unlink(missing_ok=True)
    L = lab[..., 0]
    p = M.detect_points(lab)
    ratios, lost_gt2 = [], 0
    for (x, y), pk0 in zip(off_coords, off_peaks):
        ix, iy = int(round(x)), int(round(y))
        pk = float(L[max(0, iy - 2):iy + 3, max(0, ix - 2):ix + 3].max())
        ratios.append(pk / max(pk0, 1e-3))
        if pk0 - pk > 2.0:
            lost_gt2 += 1
    sky = off_lab[..., 0] < np.percentile(off_lab[..., 0], 50)
    sky_nL = float(np.sqrt(np.mean(M.band(L, 0.7, 8.0)[sky] ** 2)))
    return dict(n_ref_stars=len(off_peaks), med_peak_ratio=round(float(np.median(ratios)), 4),
                p10_peak_ratio=round(float(np.percentile(ratios, 10)), 4), lost_gt2=int(lost_gt2),
                sky_nL=round(sky_nL, 3), pts=round(p["pts"], 2), dpts=round(p["dpts"], 2))


def eval_one(label: str, env_str: str, blind_10: list, extra_xt8: list,
             c269_coords, c269_peaks, stars_meta, stars_dng: Path, s1r2_off, s1r2_coords, s1r2_peaks):
    t0 = time.time()
    extra_env = {"RAWTONIC_LUMANR1N": env_str} if env_str else None

    def run_frame(f):
        pid = f["id"]
        Goff, G = prepare_gt_and_shift(f)
        mk = M.nind_masks(G)
        mk["bG_f"] = M.band(G[..., 0], 0.7, 2.0)
        mk["bG_m"] = M.band(G[..., 0], 2.0, 4.0)
        gt_b = M.detect_points(G, return_coords=True)["_b_coords"]
        out_f = {}
        for e in ("sh0", "def"):
            tif = WORK / f"{label}__{pid}__{e}.tif"
            M.render_cli(CLI, str(S / "src/nind" / f["noisy"]), tif, M.EDITS[e], extra_env=extra_env)
            rl = M.to_lin(M.load16(tif))
            tif.unlink(missing_ok=True)
            rlab = M.oklab(rl)
            Nl, _ = M.gain_match(rl, Goff)
            m = M.nind_metrics(M.oklab(Nl), G, mk, gt_b_coords=gt_b, compute_pts=True, lab_raw_for_pts=rlab)
            m.update(frame=pid, kind="xtrans" if f["kind"] == "X-Trans" else "bayer", edit=e)
            out_f[e] = m
        return out_f

    with ThreadPoolExecutor(max_workers=3) as ex:
        b10_res = list(ex.map(run_frame, blind_10))
    with ThreadPoolExecutor(max_workers=3) as ex:
        xt8_res = list(ex.map(run_frame, extra_xt8))

    s1r2 = eval_stars_s1r2(extra_env, s1r2_off, s1r2_coords, s1r2_peaks)

    def rlab(pid, src, dis_lens=False):
        tif = WORK / f"{label}__{pid}__def.tif"
        M.render_cli(CLI, src, tif, M.EDITS["def"], disable_lens=dis_lens, extra_env=extra_env)
        lab = M.oklab(M.to_lin(M.load16(tif)))
        tif.unlink(missing_ok=True)
        return lab

    c162_p = M.detect_points(rlab("c162", str(M.GATE_RAWS / "c162.raf")))
    dz19_p = M.detect_points(rlab("dz19", str(M.GATE_RAWS / "dz_19.arw")))
    c269_r = T2.eval_c269_lights(rlab("c269", str(M.GATE_RAWS / "c269.raf")), c269_coords, c269_peaks)
    st_r = T2.eval_synth_stars_lab(rlab("stars", str(stars_dng), dis_lens=True), stars_meta)

    dt = time.time() - t0
    for e in ("sh0", "def"):
        sub = [x[e] for x in b10_res]
        med = lambda k, arr=sub: float(np.nanmedian([r[k] for r in arr]))
        xt12 = [x[e] for x in b10_res if x[e]["kind"] == "xtrans"] + [x[e] for x in xt8_res]
        by6 = [x[e] for x in b10_res if x[e]["kind"] == "bayer"]
        print(
            f"  BLIND10 {label:18s} [{e}] ({dt:3.0f}s) | nL={med('nL'):.3f} ring={med('ring'):.3f} ringx={med('ringx'):.3f} "
            f"eL={med('eL'):.3f} sF={med('sF'):.3f} sFd={med('sFd'):.3f} sFw={med('sFw'):.3f} "
            f"mott={med('mottle'):.3f} (mf={med('mottle_fine'):.2f} mc={med('mottle_coarse'):.2f}) | "
            f"nC={med('nC'):.3f} nClo={med('nClo'):.3f} sC={med('sC'):.3f} fcN={med('fcN'):.3f} eC={med('eC'):.3f} | "
            f"XT12 fpts={med('fpts', xt12):4.1f} BY6 fpts={med('fpts', by6):4.1f} spk={med('spk'):.3f}",
            flush=True,
        )
    print(
        f"    CONTROLS {label:16s}: c162={c162_p['pts']:4.1f} dz19={dz19_p['pts']:4.1f} "
        f"c269={c269_r['lights_lost_gt2']}({c269_r['lights_min_dL']:+.2f}) "
        f"s1r2={s1r2['med_peak_ratio']:.3f}(lost={s1r2['lost_gt2']}/{s1r2['n_ref_stars']},sky={s1r2['sky_nL']:.2f}) | "
        f"st 1.0={st_r['fwhm_1.0_med']:.2f} 1.3={st_r['fwhm_1.3_med']:.2f} 1.8={st_r['fwhm_1.8_med']:.2f} "
        f"2.5={st_r['fwhm_2.5_med']:.2f} 3.5={st_r['fwhm_3.5_med']:.2f} tr={st_r['trail_dL']:.2f} sky={st_r['sky_nL']:.2f}/{st_r['sky_pts']:.2f}",
        flush=True,
    )
    return dict(label=label, env=env_str, sec=round(dt, 1), blind_10=b10_res, extra_xtrans_8=xt8_res,
                stars_s1r2=s1r2, c162=dict(pts=round(c162_p["pts"], 2), dpts=round(c162_p["dpts"], 2)),
                dz_19=dict(pts=round(dz19_p["pts"], 2), dpts=round(dz19_p["dpts"], 2)),
                c269=c269_r, synth_stars=st_r)


def main():
    frozen = json.loads((RES / "freeze.json").read_text())
    blind_10 = json.loads((S / "blind_frames.json").read_text())
    extra_xt8 = json.loads((S / "extra_xtrans_blind.json").read_text())

    c269_off = M.oklab(M.to_lin(M.load16(S / "tune_cache/c269__off.tif")))
    c269_coords, c269_peaks = T2.extract_c269_lights(c269_off)
    stars_dng, stars_meta = T2.prepare_synth_stars()

    s1r2_off_tif = BCACHE / "stars_s1r2__off.tif"
    if not s1r2_off_tif.exists():
        M.render_cli(CLI, str(S / "src/pixls/P1000454.RW2"), s1r2_off_tif, M.EDITS["off"])
    s1r2_off = M.oklab(M.to_lin(M.load16(s1r2_off_tif)))
    p_s1 = M.detect_points(s1r2_off, return_coords=True)
    r_s1, _ = M.residual_points(s1r2_off[..., 0])
    L_s1 = s1r2_off[..., 0]
    s1r2_coords, s1r2_peaks = [], []
    for x, y in p_s1["_b_coords"]:
        ix, iy = int(round(x)), int(round(y))
        if r_s1[iy, ix] >= 12.0:
            s1r2_coords.append((x, y))
            s1r2_peaks.append(float(L_s1[max(0, iy - 2):iy + 3, max(0, ix - 2):ix + 3].max()))

    print("=== LUMANR2 STRICTLY BLIND EVALUATION (main + frozen BM3D_s4) ===", flush=True)
    runs = [("main_today", "")] + [(c["label"], c["env"]) for c in frozen["candidates"]]
    models = [eval_one(lbl, env, blind_10, extra_xt8, c269_coords, c269_peaks, stars_meta, stars_dng,
                       s1r2_off, s1r2_coords, s1r2_peaks) for lbl, env in runs]
    (RES / "lumanr2_blind.json").write_text(json.dumps(dict(frozen=frozen, models=models), indent=1))
    print("LUMANR2_BLIND_DONE", flush=True)


if __name__ == "__main__":
    main()
