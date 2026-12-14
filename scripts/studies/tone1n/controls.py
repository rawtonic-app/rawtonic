"""Targeted ceiling controls: f01 skin ceiling and ablation on the 8 val spot/halo photos.

Separates:
1. Shoulder vs local pull (b1_dense_t1a vs b1_nosh on exph)
2. Dense spatial base vs point-wise ramp (b1_dense_t1a vs b1_pointwise)
3. Tighter bilateral edge stop (sr=0.40)
4. Deeper pull headroom up to 4.0 EV (pmax=4.0) on dark-key problem photos & f01 skin.
"""
import json
import shutil
import sys
from pathlib import Path
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import study

HARD_VAL = ("hi02", "c043", "h2_nex5n", "dz_19", "c097", "c162", "c210", "c253")
BASE_SH = "sh=8;knee=0.93;white=0.9905;beta=2.0;lam=1.096745"
CONTROLS = {
    "b1_dense": f"{BASE_SH};hl=1;xlo=-4.5;xhi=0.75;sr=0.70;exp=0;rmult=1.0;pmax=2.0",
    "b1_nosh": "sh=0;hl=1;xlo=-4.5;xhi=0.75;sr=0.70;exp=0;rmult=1.0;pmax=2.0",
    "b1_pointwise": f"{BASE_SH};hl=4;xlo=-4.5;xhi=0.75;sr=0.70;exp=0;rmult=1.0;pmax=2.0",
    "b1_tight": f"{BASE_SH};hl=1;xlo=-4.5;xhi=0.75;sr=0.40;exp=0;rmult=1.0;pmax=2.0",
    "b1_deep4": f"{BASE_SH};hl=1;xlo=-4.5;xhi=0.75;sr=0.70;exp=0;rmult=1.0;pmax=4.0",
}


def run_f01_skin_ceiling():
    refs, cache, photos, items, baseline = study.inputs("fresh")
    pid = "f01"
    photo = photos[pid]
    raw = study.copy_raw_checked(refs, photo, study.S / "raws" / "fresh")
    rec = study.logic.gate_recipe(study.ROOT)
    rl = max(photo["ref_w"], photo["ref_h"])
    reg = json.loads((cache / pid / "registration-v2.json").read_text())
    mx, my, valid = study.m.maps(reg)
    x, y, u, v = study.skin_box(refs, pid, photo)
    vm = valid[y:v, x:u]
    out = {}
    for cname in ("b1_dense", "b1_deep4"):
        spec = CONTROLS[cname]
        work = study.S / "controls" / "f01" / cname
        study.ensure_spec_dir(work, spec, study.split_input_fingerprint(refs, "fresh", baseline))
        out[cname] = {}
        for ename in ("exph", "hl-100"):
            e = items[pid][ename]
            target = study.m.Reference(study.m.load16(study.gate.ref_png(refs, pid, ename)))
            main_lab = study.m.to_lab(study.read_warped(cache / pid / f"{ename}.png", mx, my))
            main_de = float(np.median(study.m.de2000(main_lab[y:v, x:u], target.lab[y:v, x:u])[vm]))
            rows = {"main": {"skin_de": round(main_de, 3), "skin_L": round(float(main_lab[y:v, x:u, 0][vm].mean()), 2)}}
            for amt in (0, 25, 50, 75, 100):
                params = rec | e["recipe"]
                params["highlights"] = -amt
                png = work / f"{ename}_{amt}.png"
                study.export_one(raw, png, params, rl, spec, work)
                lab = study.m.to_lab(study.read_warped(png, mx, my))
                de = float(np.median(study.m.de2000(lab[y:v, x:u], target.lab[y:v, x:u])[vm]))
                rows[str(amt)] = {"skin_de": round(de, 3), "skin_L": round(float(lab[y:v, x:u, 0][vm].mean()), 2)}
            out[cname][ename] = rows
    return out


def run_hard_val_ablations():
    refs, cache, photos, items, baseline = study.inputs("val")
    rec = study.logic.gate_recipe(study.ROOT)
    results = {}
    for cname, spec in CONTROLS.items():
        folder = study.S / "controls" / "hard_val" / cname
        study.ensure_spec_dir(folder, spec, study.split_input_fingerprint(refs, "val", baseline))
        new_dir, old_dir, crops_dir = folder / "new", folder / "old", folder / "crops"
        crops_dir.mkdir(parents=True, exist_ok=True)
        base_tbl, now_tbl = {}, {}
        per_photo = {}
        for pid in HARD_VAL:
            photo = photos[pid]
            raw = study.copy_raw_checked(refs, photo, study.S / "raws" / "val")
            work = folder / "exports" / pid
            work.mkdir(parents=True, exist_ok=True)
            rl = max(photo["ref_w"], photo["ref_h"])
            reg = json.loads((cache / pid / "registration-v2.json").read_text())
            mx, my, valid = study.m.maps(reg)
            default_lab = study.m.to_lab(study.read_warped(cache / pid / "def.png", mx, my))
            # Pick per-photo oracle level for exph and hl-100
            chosen = {}
            for ename in ("exph", "hl-100"):
                e = items[pid][ename]
                base_ref = study.m.Reference(study.m.load16(study.gate.ref_png(refs, pid, e["cr_base"])))
                target = study.m.Reference(study.m.load16(study.gate.ref_png(refs, pid, ename)))
                profile = study.m.edge_profiles(base_ref.lab[..., 0], valid, study.m.halo_seed(pid))
                best_obj, best_amt, best_s = 1e9, 0, None
                for amt in (0, 25, 50, 75, 100):
                    params = rec | e["recipe"]
                    params["highlights"] = -amt
                    png = work / f"{ename}_{amt}.png"
                    study.export_one(raw, png, params, rl, spec, work)
                    s, _, _ = study.m.measure(target, study.read_warped(png, mx, my), valid, base_ref, default_lab, profile)
                    obj = study.objective(s)
                    if obj < best_obj:
                        best_obj, best_amt, best_s = obj, amt, s
                chosen[ename] = (best_amt, best_s)
            per_photo[pid] = {e: {"amt": a, "chg": round(s["chg_median"], 3), "halo": round(s["halo"], 3), "halo_cr": round(s["halo_cr"], 3)}
                              for e, (a, s) in chosen.items()}
            # Score with full gate (spots + Halo90)
            edits = items[pid]
            bases = {e: row["cr_base"] for e, row in edits.items()}
            for root in (old_dir, new_dir):
                (root / pid).mkdir(exist_ok=True, parents=True)
            shutil.copyfile(cache / pid / "registration-v2.json", old_dir / pid / "registration-v2.json")
            for ename in ("def", "exp+2", "exph", "hl-100"):
                shutil.copyfile(cache / pid / f"{ename}.png", old_dir / pid / f"{ename}.png")
                if ename == "def":
                    shutil.copyfile(cache / pid / "def.png", new_dir / pid / "def.png")
                elif ename == "exp+2":
                    shutil.copyfile(work / "exph_0.png", new_dir / pid / "exp+2.png")
                else:
                    shutil.copyfile(work / f"{ename}_{chosen[ename][0]}.png", new_dir / pid / f"{ename}.png")
            data = study.gate.measure_photo((pid, ["def", "exp+2", "exph", "hl-100"], bases, refs, new_dir, old_dir, crops_dir, False))
            for ename in data["results"]:
                base_tbl[pid, ename] = data["base"][ename]
                now_tbl[pid, ename] = data["results"][ename]
        _, fails, _, _ = study.logic.decide(photos, list(HARD_VAL), now_tbl, base_tbl, partial=True, compared=True)
        exph_spots = sum(" spot of " in f for f in fails if "/exph " in f)
        hl_spots = sum(" spot of " in f for f in fails if "/hl-100 " in f)
        exph_halo_fail = sum("Halo90" in f for f in fails if "/exph " in f)
        exph_halos = [now_tbl[pid, "exph"]["halo"] for pid in HARD_VAL]
        cr_halos = [now_tbl[pid, "exph"]["halo_cr"] for pid in HARD_VAL]
        results[cname] = {
            "spec": spec,
            "exph_spots": exph_spots,
            "hl_spots": hl_spots,
            "exph_halo_fail": exph_halo_fail,
            "exph_halo_med": round(float(np.median(exph_halos)), 3),
            "exph_halo_cr_med": round(float(np.median(cr_halos)), 3),
            "total_fails": len(fails),
            "per_photo": per_photo,
        }
        print(f"CONTROL {cname:<14}: exph_spots={exph_spots:2d} hl_spots={hl_spots:2d} "
              f"exph_halo_fail={exph_halo_fail} halo_med={results[cname]['exph_halo_med']}/{results[cname]['exph_halo_cr_med']} "
              f"total_fails={len(fails)}", flush=True)
    return results


if __name__ == "__main__":
    skin = run_f01_skin_ceiling()
    print("\n=== f01 SKIN CEILING (fresh portrait) ===")
    print(json.dumps(skin, indent=2))
    abl = run_hard_val_ablations()
    out = study.S / "controls" / "controls_report.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps({"f01_skin": skin, "hard_val": abl}, indent=2))
    print("Saved", out)
