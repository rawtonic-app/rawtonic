"""LUMANR2 Step 1: Tune-only evaluation of BM3D_s4 + NRDOT1 + half-res coarse pass + mf3/2x2 guard.
Strictly TUNE split (9 DET100 frames) + controls (c162, dz_19, c269, synth_stars).
Blind split remains strictly untouched until freeze.json is written.
"""
import json
import os
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import cv2
import numpy as np

os.environ.setdefault("LUMANR1N_SCRATCH", str(Path.home() / "rawtonic-scratch/lumanr2"))
REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "scripts/lumanr1n"))
import metrics as M  # noqa: E402

S = M.S
CLI = S / "bin/rawtonic-lumanr2"
CACHE = S / "tune_cache"
WORK = S / "gpu_work"
RES = S / "results"


def prepare_synth_stars():
    sdir = S / "src/synth"
    sdir.mkdir(parents=True, exist_ok=True)
    if not (sdir / "synth_stars_iso6400.dng").exists():
        notes = Path(os.environ.get("RAWTONIC_NOTES", str(Path.home() / "coding/rawtonic-notes")))
        sys.path.insert(0, str(notes / "scripts/reference/xtdot1n"))
        import synth_dng  # noqa: E402
        synth_dng.make_starfield(sdir)
    return sdir / "synth_stars_iso6400.dng", json.loads((sdir / "synth_stars_meta.json").read_text())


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
        lights_med_dL=round(float(np.median(diffs)), 4),
        lights_min_dL=round(float(np.min(diffs)), 4),
        lights_lost_gt2=int((diffs < -2.0).sum()),
    )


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
        sky_pts=round(float(sky_pts["pts"]), 2),
        sky_dpts=round(float(sky_pts["dpts"]), 2),
        sky_nL=round(sky_nL, 3),
        trail_dL=round(float(np.mean(trail_dLs)), 2),
    )
    for fw, pks in sorted(by_fwhm.items()):
        out[f"fwhm_{fw}_med"] = round(float(np.median(pks)), 2)
        out[f"fwhm_{fw}_p10"] = round(float(np.percentile(pks, 10)), 2)
        out[f"fwhm_{fw}_det"] = int(sum(p > max(5.0 * sky_std, 6.0) for p in pks))
    return out


def ensure_tune_cache(tune_frames: list):
    c269_tif = CACHE / "c269__off.tif"
    if not c269_tif.exists():
        M.render_cli(CLI, str(M.GATE_RAWS / "c269.raf"), c269_tif, M.EDITS["off"])
    for f in tune_frames:
        pid = f["id"]
        gid = M.gt_id(f["scene"])
        ev = M.NIND_EV.get(pid, 0.0)
        gt_tif = CACHE / f"{gid}__off.tif"
        if not gt_tif.exists():
            M.render_cli(CLI, str(S / "src/nind" / f["gt"]), gt_tif, M.EDITS["off"], ev=ev)
        sh_p = CACHE / f"{pid}__shift.json"
        if not sh_p.exists():
            Goff = M.to_lin(M.load16(gt_tif))
            tmp = WORK / f"reg_{pid}.tif"
            M.render_cli(CLI, str(S / "src/nind" / f["noisy"]), tmp, M.EDITS["off"], ev=ev)
            Noff = M.to_lin(M.load16(tmp))
            tmp.unlink(missing_ok=True)
            Nm, _ = M.gain_match(Noff, Goff)
            dx, dy, resp = M.find_shift(M.oklab(Nm)[..., 0], M.oklab(Goff)[..., 0])
            sh_p.write_text(json.dumps(dict(dx=dx, dy=dy, resp=resp)))


def eval_config(label: str, env_str: str, tune_frames: list, c269_coords, c269_peaks, stars_meta, stars_dng: Path):
    t0 = time.time()
    extra_env = {"RAWTONIC_LUMANR1N": env_str} if env_str else None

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
        for e in ("sh0", "def"):
            tif = WORK / f"{label}__{pid}__{e}.tif"
            M.render_cli(CLI, str(S / "src/nind" / f["noisy"]), tif, M.EDITS[e], ev=ev, extra_env=extra_env)
            raw_lin = M.to_lin(M.load16(tif))
            tif.unlink(missing_ok=True)
            raw_lab = M.oklab(raw_lin)
            Nl, _ = M.gain_match(raw_lin, Goff)
            m = M.nind_metrics(M.oklab(Nl), G, mk, gt_b_coords=gt_b, compute_pts=True, lab_raw_for_pts=raw_lab)
            m.update(frame=pid, kind="xtrans" if f["kind"] == "X-Trans" else "bayer", edit=e)
            out_f[e] = m
        return out_f

    with ThreadPoolExecutor(max_workers=3) as ex:
        per_frame = list(ex.map(run_frame, tune_frames))

    def rlab(pid, src, dis_lens=False):
        tif = WORK / f"{label}__{pid}__def.tif"
        M.render_cli(CLI, src, tif, M.EDITS["def"], disable_lens=dis_lens, extra_env=extra_env)
        lab = M.oklab(M.to_lin(M.load16(tif)))
        tif.unlink(missing_ok=True)
        return lab

    c162_p = M.detect_points(rlab("c162", str(M.GATE_RAWS / "c162.raf")))
    dz19_p = M.detect_points(rlab("dz19", str(M.GATE_RAWS / "dz_19.arw")))
    c269_r = eval_c269_lights(rlab("c269", str(M.GATE_RAWS / "c269.raf")), c269_coords, c269_peaks)
    st_r = eval_synth_stars_lab(rlab("stars", str(stars_dng), dis_lens=True), stars_meta)

    dt = time.time() - t0
    for e in ("sh0", "def"):
        sub = [x[e] for x in per_frame]
        med = lambda k: float(np.nanmedian([r[k] for r in sub]))
        print(
            f"  {label:20s} [{e}] ({dt:3.0f}s) | nL={med('nL'):.3f} ring={med('ring'):.3f} ringx={med('ringx'):.3f} "
            f"sF={med('sF'):.3f} sFd={med('sFd'):.3f} mott={med('mottle'):.3f} (mf={med('mottle_fine'):.2f} mc={med('mottle_coarse'):.2f}) | "
            f"fpts={med('fpts'):4.1f} spk={med('spk'):.3f} | c162={c162_p['pts']:4.1f} dz19={dz19_p['pts']:4.1f} c269={c269_r['lights_lost_gt2']} | "
            f"st 1.0={st_r['fwhm_1.0_med']:.1f} 1.3={st_r['fwhm_1.3_med']:.1f} 1.8={st_r['fwhm_1.8_med']:.1f} tr={st_r['trail_dL']:.1f} sky={st_r['sky_nL']:.2f}/{st_r['sky_pts']:.1f}",
            flush=True,
        )
    return dict(label=label, env=env_str, sec=round(dt, 1), per_frame=per_frame,
                c162=dict(pts=round(c162_p["pts"], 2), dpts=round(c162_p["dpts"], 2)),
                dz_19=dict(pts=round(dz19_p["pts"], 2), dpts=round(dz19_p["dpts"], 2)),
                c269=c269_r, synth_stars=st_r)


def main():
    tune = json.loads((S / "nind_frames.json").read_text())
    ensure_tune_cache(tune)
    c269_off = M.oklab(M.to_lin(M.load16(CACHE / "c269__off.tif")))
    c269_coords, c269_peaks = extract_c269_lights(c269_off)
    stars_dng, stars_meta = prepare_synth_stars()

    configs = [
        ("main_baseline", ""),
        ("L2_mf50_c42",   "mode=bm3d,stride=4,tau1=3.5,tau2=1.10,rho=0.36,pfloor=0.50,cmode=1,cmix=1.0,ctau1=3.5,ctau2=1.65,shgate=1,softhi=0.30,glo=5.0,ghi=6.8,gbl=1.00,cohlo=4.2,cohhi=6.2,dot=1.0,dotm=0.80"),
        ("L2_mf54_c44",   "mode=bm3d,stride=4,tau1=3.5,tau2=1.10,rho=0.36,pfloor=0.50,cmode=1,cmix=1.0,ctau1=3.5,ctau2=1.65,shgate=1,softhi=0.30,glo=5.4,ghi=7.4,gbl=1.00,cohlo=4.4,cohhi=6.4,dot=1.0,dotm=0.80"),
    ]

    print("=== LUMANR2 FINAL TUNE CHECK (BM3D_s4 + NRDOT1 + half-res coarse + mf3/2x2 guard) ===", flush=True)
    out = [eval_config(lbl, env, tune, c269_coords, c269_peaks, stars_meta, stars_dng) for lbl, env in configs]
    (RES / "lumanr2_tune_final.json").write_text(json.dumps(out, indent=1))
    print("LUMANR2_TUNE_FINAL_DONE", flush=True)


if __name__ == "__main__":
    main()
