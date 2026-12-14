"""Step 4: Strictly-once BLIND evaluation of frozen LUMANR1N rule(s).

Reads frozen configurations from results/freeze.json (frozen BEFORE any blind image
is ever rendered) and evaluates ONCE with zero retuning on:
  1. 10 NR100A blind RawNIND frames (4 X-Trans + 6 Bayer) vs main & Camera Raw 18.7
     (both sh0 and def, plus CR s0l30/s0l60/ln30/ln60 for equal-nL comparison!)
  2. 8 extra blind X-Trans ISO 6400 RawNIND pairs (total 12 blind X-Trans ISO 6400 pairs)
  3. Real star trails stars_s1r2 (P1000454.RW2, S1R II ISO 6400): bright point & trail retention
  4. Real lights c269 (9,177 lights), c162, dz_19, synth_stars
"""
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
BCACHE = S / "blind_cache"
BCACHE.mkdir(parents=True, exist_ok=True)
WORK = S / "blind_work"
WORK.mkdir(parents=True, exist_ok=True)
RES = S / "results"


def prepare_gt_and_shift(f: dict, cli_ref: Path):
    pid = f["id"]
    gid = M.gt_id(f["scene"])
    gt_tif = BCACHE / f"{gid}__off.tif"
    sh_json = BCACHE / f"{pid}__shift.json"
    if not gt_tif.exists():
        M.render_cli(cli_ref, str(S / "src/nind" / f["gt"]), gt_tif, M.EDITS["off"])
    Goff = M.to_lin(M.load16(gt_tif))
    if not sh_json.exists():
        tmp = WORK / f"reg_{pid}__off.tif"
        M.render_cli(cli_ref, str(S / "src/nind" / f["noisy"]), tmp, M.EDITS["off"])
        Noff = M.to_lin(M.load16(tmp))
        tmp.unlink(missing_ok=True)
        Noff_m, _ = M.gain_match(Noff, Goff)
        dx, dy, resp = M.find_shift(M.oklab(Noff_m)[..., 0], M.oklab(Goff)[..., 0])
        sh_json.write_text(json.dumps(dict(dx=dx, dy=dy, resp=resp)))
    sh = json.loads(sh_json.read_text())
    G = M.oklab(np.clip(M.shift_img(Goff, sh["dx"], sh["dy"]), 0.0, None))
    return Goff, G, sh


def eval_cr_blind(blind_frames: list):
    """Score Camera Raw 18.7 full-res references on the 10 NR100A blind frames."""
    cr_out = []
    for f in blind_frames:
        pid = f["id"]
        gid = M.gt_id(f["scene"])
        cr_gt_path = S / "acr" / gid / "off.png"
        if not cr_gt_path.exists():
            # Try matching GT folder prefix
            cands = list((S / "acr").glob(f"GT_{f['scene'][:12]}*"))
            cr_gt_path = cands[0] / "off.png"
        Goff = M.to_lin(M.load16(cr_gt_path))
        cr_off = M.to_lin(M.load16(S / "acr" / pid / "off.png"))
        Noff_m, _ = M.gain_match(cr_off, Goff)
        dx, dy, _ = M.find_shift(M.oklab(Noff_m)[..., 0], M.oklab(Goff)[..., 0])
        G = M.oklab(np.clip(M.shift_img(Goff, dx, dy), 0.0, None))
        mk = M.nind_masks(G)
        mk["bG_f"] = M.band(G[..., 0], 0.7, 2.0)
        mk["bG_m"] = M.band(G[..., 0], 2.0, 4.0)
        gt_b = M.detect_points(G, return_coords=True)["_b_coords"]

        rec = dict(frame=pid, kind="xtrans" if f["kind"] == "X-Trans" else "bayer", edits={})
        for e in ("off", "sh0", "def", "s0l30", "s0l60", "ln30", "ln60"):
            p = S / "acr" / pid / f"{e}.png"
            if not p.exists():
                continue
            raw_lin = M.to_lin(M.load16(p))
            raw_lab = M.oklab(raw_lin)
            N_lin, _ = M.gain_match(raw_lin, Goff)
            No = M.oklab(N_lin)
            rec["edits"][e] = M.nind_metrics(No, G, mk, gt_b_coords=gt_b, compute_pts=True, lab_raw_for_pts=raw_lab)
        cr_out.append(rec)
    return cr_out


def eval_stars_s1r2(cli: Path, extra_env: dict, off_lab: np.ndarray, off_coords: np.ndarray, off_peaks: np.ndarray):
    tif = WORK / f"stars_s1r2_{time.time_ns()}.tif"
    M.render_cli(cli, str(S / "src/pixls/P1000454.RW2"), tif, M.EDITS["def"], extra_env=extra_env)
    lab = M.oklab(M.to_lin(M.load16(tif)))
    tif.unlink(missing_ok=True)
    L = lab[..., 0]
    r, s = M.residual_points(L)
    p = M.detect_points(lab, return_coords=True)
    # Check retention of real bright star/trail features detected on off (where r_off >= 10 L*)
    kept_ratios = []
    lost_gt2 = 0
    for (x, y), pk0 in zip(off_coords, off_peaks):
        ix, iy = int(round(x)), int(round(y))
        pk = float(L[max(0, iy - 2):iy + 3, max(0, ix - 2):ix + 3].max())
        kept_ratios.append(pk / max(pk0, 1e-3))
        if pk0 - pk > 2.0:
            lost_gt2 += 1
    # Background sky noise (darkest 50% of image)
    sky = off_lab[..., 0] < np.percentile(off_lab[..., 0], 50)
    sky_nL = float(np.sqrt(np.mean(M.band(L, 0.7, 8.0)[sky] ** 2)))
    return dict(
        n_ref_stars=len(off_peaks),
        med_peak_ratio=round(float(np.median(kept_ratios)), 4) if kept_ratios else 1.0,
        p10_peak_ratio=round(float(np.percentile(kept_ratios, 10)), 4) if kept_ratios else 1.0,
        lost_gt2=int(lost_gt2),
        sky_nL=round(sky_nL, 3),
        pts=round(p["pts"], 2),
        dpts=round(p["dpts"], 2),
    )


def eval_model_on_blind(label: str, env_str: str, blind_frames: list, extra_xtrans: list,
                        c269_coords, c269_peaks, stars_meta, stars_dng: Path,
                        s1r2_off_lab, s1r2_coords, s1r2_peaks):
    t0 = time.time()
    extra_env = {"RAWTONIC_LUMANR1N": env_str} if env_str else None
    cli = CLI_STUDY if env_str else CLI_MAIN

    # 1. 10 NR100A blind frames (sh0 & def)
    def run_blind_frame(f):
        pid = f["id"]
        Goff, G, _ = prepare_gt_and_shift(f, CLI_MAIN)
        mk = M.nind_masks(G)
        mk["bG_f"] = M.band(G[..., 0], 0.7, 2.0)
        mk["bG_m"] = M.band(G[..., 0], 2.0, 4.0)
        gt_b = M.detect_points(G, return_coords=True)["_b_coords"]
        out_f = {}
        for e in ("sh0", "def"):
            tif = WORK / f"{label}__{pid}__{e}.tif"
            M.render_cli(cli, str(S / "src/nind" / f["noisy"]), tif, M.EDITS[e], extra_env=extra_env)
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
        blind_res = list(ex.map(run_blind_frame, blind_frames))

    # 2. 8 extra blind X-Trans ISO 6400 pairs (def & sh0, focus on fpts/pts/spk/ring/sF/nL)
    def run_extra_xt(f):
        pid = f["id"]
        Goff, G, _ = prepare_gt_and_shift(f, CLI_MAIN)
        mk = M.nind_masks(G)
        mk["bG_f"] = M.band(G[..., 0], 0.7, 2.0)
        mk["bG_m"] = M.band(G[..., 0], 2.0, 4.0)
        gt_b = M.detect_points(G, return_coords=True)["_b_coords"]
        out_f = {}
        for e in ("sh0", "def"):
            tif = WORK / f"{label}__{pid}__{e}.tif"
            M.render_cli(cli, str(S / "src/nind" / f["noisy"]), tif, M.EDITS[e], extra_env=extra_env)
            raw_lin = M.to_lin(M.load16(tif))
            tif.unlink(missing_ok=True)
            raw_lab = M.oklab(raw_lin)
            N_lin, _ = M.gain_match(raw_lin, Goff)
            No = M.oklab(N_lin)
            m = M.nind_metrics(No, G, mk, gt_b_coords=gt_b, compute_pts=True, lab_raw_for_pts=raw_lab)
            m.update(frame=pid, kind="xtrans", edit=e)
            out_f[e] = m
        return out_f

    with ThreadPoolExecutor(max_workers=3) as ex:
        extra_xt_res = list(ex.map(run_extra_xt, extra_xtrans))

    # 3. Protection controls: stars_s1r2, c269, c162, dz_19, synth_stars
    s1r2 = eval_stars_s1r2(cli, extra_env, s1r2_off_lab, s1r2_coords, s1r2_peaks)

    def render_lab(pid, src, edit, dis_lens=False):
        tif = WORK / f"{label}__{pid}__{edit}.tif"
        M.render_cli(cli, src, tif, M.EDITS[edit], disable_lens=dis_lens, extra_env=extra_env)
        lab = M.oklab(M.to_lin(M.load16(tif)))
        tif.unlink(missing_ok=True)
        return lab

    c162_p = M.detect_points(render_lab("c162", str(M.GATE_RAWS / "c162.raf"), "def"))
    dz19_p = M.detect_points(render_lab("dz_19", str(M.GATE_RAWS / "dz_19.arw"), "def"))
    c269_r = S1.eval_c269_lights(render_lab("c269", str(M.GATE_RAWS / "c269.raf"), "def"), c269_coords, c269_peaks)
    st_r = S1.eval_synth_stars_lab(render_lab("synth_stars", str(stars_dng), "def", dis_lens=True), stars_meta)

    dt = time.time() - t0
    rec = dict(
        label=label, env=env_str, sec=round(dt, 1),
        blind_10=blind_res,
        extra_xtrans_8=extra_xt_res,
        stars_s1r2=s1r2,
        c162=dict(pts=round(c162_p["pts"], 2), dpts=round(c162_p["dpts"], 2)),
        dz_19=dict(pts=round(dz19_p["pts"], 2), dpts=round(dz19_p["dpts"], 2)),
        c269=c269_r,
        synth_stars=st_r,
    )

    # Print crisp blind summary
    for e in ("sh0", "def"):
        sub = [x[e] for x in blind_res]
        med = lambda k, arr=sub: float(np.nanmedian([r[k] for r in arr]))
        all_xt12 = [x[e] for x in blind_res if x[e]["kind"] == "xtrans"] + [x[e] for x in extra_xt_res]
        bayer6 = [x[e] for x in blind_res if x[e]["kind"] == "bayer"]
        print(
            f"  BLIND10 {label:20s} [{e:3s}] ({dt:4.0f}s) | "
            f"nL={med('nL'):.3f} ring={med('ring'):.3f} ringx={med('ringx'):.3f} eL={med('eL'):.3f} "
            f"sF={med('sF'):.3f} sFd={med('sFd'):.3f} sFw={med('sFw'):.3f} mott={med('mottle'):.3f} | "
            f"nC={med('nC'):.3f} sC={med('sC'):.3f} | "
            f"XT12 fpts={med('fpts', all_xt12):4.1f} BY6 fpts={med('fpts', bayer6):4.1f} spk={med('spk'):.3f}",
            flush=True,
        )
    print(
        f"    CONTROLS {label:18s}: c162={c162_p['pts']:4.1f} dz19={dz19_p['pts']:4.1f} "
        f"c269={c269_r['lights_lost_gt2']}({c269_r['lights_min_dL']:+.2f}) "
        f"s1r2_rat={s1r2['med_peak_ratio']:.3f}(lost={s1r2['lost_gt2']}/{s1r2['n_ref_stars']},sky={s1r2['sky_nL']:.2f}) "
        f"st1.8={st_r['fwhm_1.8_med']:.1f} tr={st_r['trail_dL']:.1f}",
        flush=True,
    )
    return rec


def main():
    freeze_path = RES / "freeze.json"
    if not freeze_path.exists():
        raise FileNotFoundError(f"Missing {freeze_path}! Freeze rule before running blind evaluation.")
    frozen = json.loads(freeze_path.read_text())

    blind_frames = json.loads((S / "blind_frames.json").read_text())
    extra_xtrans = json.loads((S / "extra_xtrans_blind.json").read_text())

    # Prepare protection control references
    c269_off = M.oklab(M.to_lin(M.load16(S / "tune_cache/c269__off.tif")))
    c269_coords, c269_peaks = S1.extract_c269_lights(c269_off)
    stars_dng, stars_meta = S1.prepare_synth_stars()

    # Prepare S1R II stars_s1r2 off reference
    s1r2_off_tif = BCACHE / "stars_s1r2__off.tif"
    if not s1r2_off_tif.exists():
        M.render_cli(CLI_MAIN, str(S / "src/pixls/P1000454.RW2"), s1r2_off_tif, M.EDITS["off"])
    s1r2_off_lab = M.oklab(M.to_lin(M.load16(s1r2_off_tif)))
    p_s1 = M.detect_points(s1r2_off_lab, return_coords=True)
    r_s1, _ = M.residual_points(s1r2_off_lab[..., 0])
    L_s1 = s1r2_off_lab[..., 0]
    s1r2_coords, s1r2_peaks = [], []
    for x, y in p_s1["_b_coords"]:
        ix, iy = int(round(x)), int(round(y))
        if r_s1[iy, ix] >= 12.0:
            s1r2_coords.append((x, y))
            s1r2_peaks.append(float(L_s1[max(0, iy - 2):iy + 3, max(0, ix - 2):ix + 3].max()))
    print(f"Prepared S1R II stars_s1r2 ref: {len(s1r2_peaks)} strong star/trail peaks (r_off >= 12 L*)", flush=True)

    print("=== STEP 4A: CAMERA RAW 18.7 BLIND REFERENCES (n=10) ===", flush=True)
    cr_blind = eval_cr_blind(blind_frames)
    for e in ("sh0", "def", "s0l30", "s0l60", "ln30", "ln60"):
        sub = [x["edits"][e] for x in cr_blind if e in x["edits"]]
        if not sub:
            continue
        med = lambda k: float(np.nanmedian([r[k] for r in sub]))
        print(
            f"  CR18.7 BLIND10 [{e:5s}] | "
            f"nL={med('nL'):.3f} ring={med('ring'):.3f} ringx={med('ringx'):.3f} eL={med('eL'):.3f} "
            f"sF={med('sF'):.3f} sFd={med('sFd'):.3f} sFw={med('sFw'):.3f} mott={med('mottle'):.3f} | "
            f"nC={med('nC'):.3f} sC={med('sC'):.3f} fpts={med('fpts'):4.1f} spk={med('spk'):.3f}",
            flush=True,
        )

    print("=== STEP 4B: FROZEN BLIND EVALUATION (main + frozen candidates) ===", flush=True)
    runs = [("main_today", "")] + [(c["label"], c["env"]) for c in frozen["candidates"]]
    out_models = []
    for label, env_str in runs:
        out_models.append(
            eval_model_on_blind(
                label, env_str, blind_frames, extra_xtrans,
                c269_coords, c269_peaks, stars_meta, stars_dng,
                s1r2_off_lab, s1r2_coords, s1r2_peaks,
            )
        )

    payload = dict(frozen=frozen, cr_blind_10=cr_blind, models=out_models)
    (RES / "blind_eval.json").write_text(json.dumps(payload, indent=1))
    print("STEP4_BLIND_DONE", flush=True)


if __name__ == "__main__":
    main()
