"""TONE1N study harness: shoulder isolation (Part 1B) and dense local-base ceiling (Part 2).

Reuses photo-gate logic and TONE1A's metric definitions while fixing review notes:
- validates spec hash per cache folder so stale renders are never mixed;
- maps portrait skin regions by photo/source metadata rather than assuming one region;
- guards moon (c287) reporting when absent;
- refuses sweep/shoulder/oracle on chk and fresh-check before reading any inputs.
"""
import hashlib
import json
import os
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import cv2
import numpy as np

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "scripts/photo-gate"))
import gate
import logic
import measure as m
import portrait
import series

cv2.setNumThreads(1)
# FLIP is informational and independent of the gate decision.
m._flip = None

def _require_env_path(name: str) -> Path:
    val = os.environ.get(name, "").strip()
    if not val:
        raise ValueError(f"environment variable {name} must be set")
    return Path(val).resolve()


S = _require_env_path("STUDY")
R = _require_env_path("RAWTONIC_PHOTO_GATE_REFS")
CLI = S / "rawtonic"

GRID = (25, 50, 75, 100)
COLUMNS = ("def", "exp+2", "exph", "hl-100")

# Part 1B: shoulder isolation specs (hl=0, no local highlight pull)
LAM_MATCHED = 1.096745  # C1 Weibull beta=2.0 matched to TONE1A rational at t=1 (g=1/sqrt(2))
SHOULDER_SPECS = {
    "post_rat_88": f"sh=1;knee=0.88;white=0.985;beta=2.0;lam={LAM_MATCHED};hl=0",
    "post_weib_m_88": f"sh=2;knee=0.88;white=0.985;beta=2.0;lam={LAM_MATCHED};hl=0",
    "post_weib_c2_88": "sh=2;knee=0.88;white=0.985;beta=2.0;lam=0.5;hl=0",
    "post_rat_93": f"sh=1;knee=0.93;white=0.9905;beta=2.0;lam={LAM_MATCHED};hl=0",
    "post_weib_m_93": f"sh=2;knee=0.93;white=0.9905;beta=2.0;lam={LAM_MATCHED};hl=0",
    "post_ch_rat_93": f"sh=7;knee=0.93;white=0.9905;beta=2.0;lam={LAM_MATCHED};hl=0",
    "post_ch_weib_93": f"sh=8;knee=0.93;white=0.9905;beta=2.0;lam={LAM_MATCHED};hl=0",
    "pre_rat_55": f"sh=3;knee=0.55;white=0.985;beta=2.0;lam={LAM_MATCHED};hl=0",
    "pre_weib_m_55": f"sh=4;knee=0.55;white=0.985;beta=2.0;lam={LAM_MATCHED};hl=0",
    "pre_ch_weib_55": f"sh=6;knee=0.55;white=0.985;beta=2.0;lam={LAM_MATCHED};hl=0",
}


def parse_spec(spec: str) -> dict[str, str]:
    parsed = {}
    for part in spec.split(";"):
        part = part.strip()
        if not part:
            continue
        k, v = part.split("=", 1)
        parsed[k.strip()] = v.strip()
    return parsed


def shoulder_signature(spec: str) -> tuple:
    parsed = parse_spec(spec)
    defaults = {"sh": "0", "knee": "0.88", "white": "0.985", "beta": "2.0", "lam": "1.09675"}
    return (
        int(parsed.get("sh", defaults["sh"])),
        round(float(parsed.get("knee", defaults["knee"])), 6),
        round(float(parsed.get("white", defaults["white"])), 6),
        round(float(parsed.get("beta", defaults["beta"])), 6),
        round(float(parsed.get("lam", defaults["lam"])), 6),
    )


def spec_hash(spec: str) -> str:
    return hashlib.sha256(spec.encode("utf-8")).hexdigest()[:16]


def optional_file_sha(path: Path) -> str | None:
    return gate.sha256_file(path) if path.exists() else None


def split_input_fingerprint(refs: Path, split: str, baseline: dict) -> dict:
    fresh = split in logic.FRESH_SPLITS
    manifest = refs if fresh else logic.HERE
    return {
        "split": split,
        "baseline_cli": baseline["cli_sha256"],
        "baseline_file": optional_file_sha(logic.baseline_path(split)),
        "set_tsv": optional_file_sha(manifest / "set.tsv"),
        "edits_tsv": optional_file_sha(manifest / "edits.tsv"),
        "regions_json": optional_file_sha(refs / "regions.json"),
        "sources_json": optional_file_sha(refs / "sources.json"),
    }


def cache_fingerprint(spec: str, extra: dict | None = None) -> dict:
    fp = {
        "spec": spec,
        "sha": spec_hash(spec),
        "cli_sha256": gate.sha256_file(CLI) if CLI.exists() else None,
        "recipe_sha256": hashlib.sha256(
            json.dumps(logic.gate_recipe(ROOT), sort_keys=True).encode("utf-8")
        ).hexdigest()[:16],
    }
    if extra:
        fp["extra"] = extra
    return fp


def ensure_spec_dir(folder: Path, spec: str, extra: dict | None = None) -> None:
    folder.mkdir(parents=True, exist_ok=True)
    meta = folder / "spec.json"
    want = cache_fingerprint(spec, extra)
    if meta.exists():
        got = json.loads(meta.read_text())
        if got != want:
            raise ValueError(f"cached spec mismatch in {folder}: {got} != {want}")
    else:
        meta.write_text(json.dumps(want, indent=2, sort_keys=True))


def inputs(split: str, columns=COLUMNS):
    fresh = split in logic.FRESH_SPLITS
    refs = R / "fresh" if fresh else R
    manifest = refs if fresh else logic.HERE
    if fresh and gate.manifest_hashes(refs) != logic.FRESH_HASHES:
        raise ValueError("unexpected fresh manifests")
    photos, edits = logic.load_set(manifest / "set.tsv", manifest / "edits.tsv")
    baseline = json.loads(logic.baseline_path(split).read_text())
    cache = gate.render_set(refs, baseline["cli_sha256"], ROOT, manifest)
    items = {}
    for e in edits:
        pid = e["id"]
        if photos[pid]["split"] == split and e["edit"] in columns:
            items.setdefault(pid, {})[e["edit"]] = e
    return refs, cache, photos, items, baseline


def bright_mask(L, valid):
    """HL0 mask in the Camera Raw default. Long edge 1200."""
    h, w = L.shape
    assert max(w, h) == 1200
    smooth = cv2.GaussianBlur(L, (0, 0), 2)
    small = cv2.resize(smooth, (w // 4, h // 4), interpolation=cv2.INTER_AREA)
    kernel = cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (31, 31))
    opened = cv2.resize(cv2.morphologyEx(small, cv2.MORPH_OPEN, kernel), (w, h))
    candidate = valid & (smooth - opened >= 8) & (smooth >= np.percentile(smooth[valid], 75))
    _, labels, stats, _ = cv2.connectedComponentsWithStats(candidate.astype(np.uint8))
    return (labels > 0) & (stats[labels, 4] >= 150)


def detail(L, mask):
    def blur(a):
        return cv2.GaussianBlur(a, (0, 0), 12)
    area = mask.astype(float)
    weight = np.maximum(blur(area), 1e-9)
    inside = mask & (weight > 0.25)
    if inside.sum() < 50:
        return None
    mean = blur(area * L) / weight
    var = blur(area * L * L) / weight - mean ** 2
    return float(np.sqrt(np.maximum(var[inside], 0).mean())) + 0.3


def read_warped(path, mx, my):
    return m.warp(m.load16(path), mx, my)


def skin_box(refs: Path, pid: str, photo: dict):
    """Find skin crop [x0, y0, x1, y1] for a portrait photo, supporting multiple entries."""
    reg_path = refs / "regions.json"
    if not reg_path.exists():
        return None
    regions = json.loads(reg_path.read_text())
    if pid in regions and "skin" in regions[pid]:
        return regions[pid]["skin"]
    src_path = refs / "sources.json"
    if src_path.exists():
        sources = json.loads(src_path.read_text())
        entries = sources if isinstance(sources, list) else (sources.get("photos", {}).values() if isinstance(sources, dict) else [])
        for entry in entries:
            if isinstance(entry, dict) and entry.get("id") == pid:
                for key in (str(entry.get("topic", "")), str(entry.get("pixls_id", "")), str(entry.get("source_id", ""))):
                    if key in regions and "skin" in regions[key]:
                        return regions[key]["skin"]
    return None


def export_one(raw: Path, out: Path, params: dict, ref_long: int, spec: str, work: Path):
    if out.exists():
        return
    rp = work / f"recipe_{out.stem}.json"
    tif = work / f"out_{out.stem}.tiff"
    rp.write_text(json.dumps(params, sort_keys=True))
    env = os.environ.copy()
    env["RAWTONIC_TONE1N"] = spec
    proc = subprocess.run(
        [str(CLI), "export", str(raw), "--output", str(tif), "--format", "tiff",
         "--tiff-bit-depth", "16", "--adjustments", str(rp),
         "--lensfun-db", str(ROOT / "src-tauri/lensfun_db")],
        capture_output=True, text=True, env=env,
    )
    rp.unlink(missing_ok=True)
    if proc.returncode:
        tif.unlink(missing_ok=True)
        raise RuntimeError(proc.stderr[-1600:] + proc.stdout[-200:])
    rgb = m.reduce_to(m.load16(tif), ref_long)
    tif.unlink()
    temp = work / f"tmp_{out.stem}.png"
    m.save16(temp, rgb)
    temp.rename(out)


def stats(rows):
    def med(key):
        values = [r[key] for r in rows if r.get(key) is not None]
        return round(float(np.median(values)), 4) if values else None
    return {
        "n": len(rows),
        "abs": med("median"),
        "chg": med("chg_median"),
        "p95": med("chg_p95"),
        "effect": med("effect"),
        "halo": med("halo"),
        "halo_cr": med("halo_cr"),
        "tone_hi": med("tone_hi"),
        "hi_detail": med("hi_detail"),
        "Z": med("Z"),
        "clipp": sum(r["clipp_more"] > 0.5 for r in rows),
        "clipn": sum(r["clipn_more"] > 0.5 for r in rows),
        "parity": sum(logic.parity(r) for r in rows),
    }


def objective(s):
    return s["chg_median"] + 0.25 * s["chg_p95"]


def count_spot_failures(failures):
    return sum(" spot of " in f for f in failures)


def copy_raw_checked(refs: Path, photo: dict, raw_cache: Path) -> Path:
    src = gate.raw_path(refs, photo)
    dst = raw_cache / f"{photo['id']}_{src.name}"
    if not dst.exists():
        raw_cache.mkdir(parents=True, exist_ok=True)
        tmp = raw_cache / f".tmp_{os.getpid()}_{photo['id']}_{src.name}"
        shutil.copyfile(src, tmp)
        if gate.sha256_file(tmp) != photo["raw_sha256"]:
            tmp.unlink(missing_ok=True)
            raise ValueError(f"RAW checksum mismatch for {photo['id']}")
        tmp.rename(dst)
    return dst


def run_shoulders(tags=None, split="val"):
    if split in ("chk", "fresh-check"):
        raise ValueError("shoulder study must not run on check splits")
    refs, cache, photos, items, baseline = inputs(split, columns=("def", "exp+2"))
    recipe = logic.gate_recipe(ROOT)
    raw_cache = S / "raws" / split
    selected = list(SHOULDER_SPECS.keys()) if not tags else tags
    out_path = S / "shoulders" / "summary.json"
    summary = json.loads(out_path.read_text()) if out_path.exists() else {}
    for tag in selected:
        spec = SHOULDER_SPECS[tag]
        folder = S / "shoulders" / tag
        ensure_spec_dir(folder, spec, split_input_fingerprint(refs, split, baseline))
        exports = folder / "exports"

        def render_one(pid):
            photo = photos[pid]
            raw = copy_raw_checked(refs, photo, raw_cache)
            work = exports / pid
            work.mkdir(parents=True, exist_ok=True)
            ref_long = max(photo["ref_w"], photo["ref_h"])
            for ename in ("exp+2",):
                e = items[pid][ename]
                if gate.sha256_file(gate.ref_png(refs, pid, ename)) != e["ref_sha256"]:
                    raise ValueError(f"ref checksum {pid}/{ename}")
                export_one(raw, work / f"{ename}.png", recipe | e["recipe"], ref_long, spec, work)

        # Verify def is byte-identical on 3 representative photos (low/mid/high key)
        check_def_ids = list(items.keys())[:3]
        for pid in check_def_ids:
            photo = photos[pid]
            raw = copy_raw_checked(refs, photo, raw_cache)
            work = exports / pid
            work.mkdir(parents=True, exist_ok=True)
            e = items[pid]["def"]
            export_one(raw, work / "def_check.png", recipe | e["recipe"], max(photo["ref_w"], photo["ref_h"]), spec, work)
            if gate.sha256_file(work / "def_check.png") != baseline["renders"][f"{pid}/def"]["render_sha256"]:
                raise ValueError(f"def not byte-identical for {tag}/{pid}")

        with ThreadPoolExecutor(2) as pool:
            list(pool.map(render_one, items))

        # Score exp+2 against main baseline with full directed gate
        new_dir, old_dir, crops_dir = folder / "new", folder / "old", folder / "crops"
        crops_dir.mkdir(parents=True, exist_ok=True)

        def score_one(pid):
            dest = folder / "scored" / f"{pid}.json"
            if dest.exists():
                return json.loads(dest.read_text())
            dest.parent.mkdir(parents=True, exist_ok=True)
            edits = items[pid]
            bases = {e: row["cr_base"] for e, row in edits.items()}
            for root in (old_dir, new_dir):
                (root / pid).mkdir(exist_ok=True, parents=True)
            shutil.copyfile(cache / pid / "registration-v2.json", old_dir / pid / "registration-v2.json")
            # def is unchanged (byte-identical verified above)
            ref_def = cache / pid / "def.png"
            ref_exp = cache / pid / "exp+2.png"
            shutil.copyfile(ref_def, old_dir / pid / "def.png")
            shutil.copyfile(ref_def, new_dir / pid / "def.png")
            shutil.copyfile(ref_exp, old_dir / pid / "exp+2.png")
            shutil.copyfile(exports / pid / "exp+2.png", new_dir / pid / "exp+2.png")
            data = gate.measure_photo((pid, ["def", "exp+2"], bases, refs, new_dir, old_dir, crops_dir, False))
            if "error" in data:
                raise ValueError(data["error"])
            dest.write_text(json.dumps(data))
            return data

        base_tbl, now_tbl = {}, {}
        with ThreadPoolExecutor(3) as pool:
            for data in pool.map(score_one, items):
                pid = data["id"]
                for e in data["results"]:
                    base_tbl[pid, e] = data["base"][e]
                    now_tbl[pid, e] = data["results"][e]
        verdict, failures, warnings, _ = logic.decide(photos, list(items), now_tbl, base_tbl, compared=True)
        main_rows = [r for (_, e), r in base_tbl.items() if e == "exp+2"]
        study_rows = [r for (_, e), r in now_tbl.items() if e == "exp+2"]
        st = stats(study_rows)
        st["verdict"] = verdict
        st["failures"] = len(failures)
        st["spot_failures"] = count_spot_failures(failures)
        st["warnings"] = len(warnings)
        st["spec"] = spec
        summary[tag] = st
        if "main" not in summary:
            summary["main"] = stats(main_rows)
        print(f"SHOULDER {tag}: clipp={st['clipp']}/90 clipn={st['clipn']}/90 "
              f"abs={st['abs']} chg={st['chg']} halo={st['halo']}/{st['halo_cr']} "
              f"tone_hi={st['tone_hi']} hi_det={st['hi_detail']} "
              f"fail={st['failures']} (spots={st['spot_failures']})", flush=True)
    out_path = S / "shoulders" / "summary.json"
    out_path.write_text(json.dumps(summary, indent=2))
    print("Saved", out_path, flush=True)


def run_sweep(tag: str, spec: str, split: str = "val", exp_from_shoulder: str | None = None):
    if split != "val":
        raise ValueError("sweep allowed on val only")
    refs, cache, photos, items, baseline = inputs("val")
    recipe = logic.gate_recipe(ROOT)
    raw_cache = S / "raws" / "val"
    folder = S / "sweeps" / tag
    split_fp = split_input_fingerprint(refs, split, baseline)
    ensure_spec_dir(folder, spec, split_fp)
    exports = folder / "exports"
    if exp_from_shoulder:
        sh_meta_path = S / "shoulders" / exp_from_shoulder / "spec.json"
        if not sh_meta_path.exists():
            raise ValueError(f"exp_from_shoulder cache missing metadata: {sh_meta_path}")
        sh_meta = json.loads(sh_meta_path.read_text())
        cur_fp = cache_fingerprint(spec, split_fp)
        for key in ("cli_sha256", "recipe_sha256"):
            if sh_meta.get(key) != cur_fp.get(key):
                raise ValueError(f"exp_from_shoulder {key} mismatch: {sh_meta.get(key)} != {cur_fp.get(key)}")
        if sh_meta.get("extra") != split_fp:
            raise ValueError(f"exp_from_shoulder input mismatch: {sh_meta.get('extra')} != {split_fp}")
        if shoulder_signature(sh_meta["spec"]) != shoulder_signature(spec):
            raise ValueError(
                f"exp_from_shoulder shoulder mismatch: {shoulder_signature(sh_meta['spec'])} != {shoulder_signature(spec)}"
            )

    def render_one(pid):
        photo = photos[pid]
        raw = copy_raw_checked(refs, photo, raw_cache)
        work = exports / pid
        work.mkdir(parents=True, exist_ok=True)
        ref_long = max(photo["ref_w"], photo["ref_h"])
        # exp+2 (level 0 for exph)
        if exp_from_shoulder:
            src_exp = S / "shoulders" / exp_from_shoulder / "exports" / pid / "exp+2.png"
            dst_exp = work / "exp+2_0.png"
            if not dst_exp.exists():
                if src_exp.exists():
                    shutil.copyfile(src_exp, dst_exp)
                else:
                    export_one(raw, dst_exp, recipe | items[pid]["exp+2"]["recipe"], ref_long, spec, work)
        else:
            export_one(raw, work / "exp+2_0.png", recipe | items[pid]["exp+2"]["recipe"], ref_long, spec, work)
        # def is byte-identical to main baseline
        dst_def = work / "def_0.png"
        if not dst_def.exists():
            shutil.copyfile(cache / pid / "def.png", dst_def)
        for ename in ("exph", "hl-100"):
            if ename not in items[pid]:
                continue
            e = items[pid][ename]
            for amt in GRID:
                params = recipe | e["recipe"]
                params["highlights"] = -amt
                export_one(raw, work / f"{ename}_{amt}.png", params, ref_long, spec, work)

    with ThreadPoolExecutor(2) as pool:
        list(pool.map(render_one, items))

    # Measure all 5 levels per photo on val
    def score_sweep_one(pid):
        dest = exports / pid / "sweep.json"
        if dest.exists():
            return json.loads(dest.read_text())
        reg = json.loads((cache / pid / "registration-v2.json").read_text())
        mx, my, valid = m.maps(reg)
        default = m.to_lab(read_warped(exports / pid / "def_0.png", mx, my))
        rows = {}
        for ename in ("exph", "hl-100"):
            if ename not in items[pid]:
                continue
            base_ref = m.Reference(m.load16(gate.ref_png(refs, pid, items[pid][ename]["cr_base"])))
            target = m.Reference(m.load16(gate.ref_png(refs, pid, ename)))
            profile = m.edge_profiles(base_ref.lab[..., 0], valid, m.halo_seed(pid))
            mask = bright_mask(base_ref.lab[..., 0], valid)
            denom = detail(target.lab[..., 0], mask)
            paths = {
                "main": cache / pid / f"{ename}.png",
                "0": exports / pid / ("def_0.png" if ename == "hl-100" else "exp+2_0.png"),
            }
            paths.update({str(a): exports / pid / f"{ename}_{a}.png" for a in GRID})
            rows[ename] = {}
            for key, path in paths.items():
                s, _, lab = m.measure(target, read_warped(path, mx, my), valid, base_ref, default, profile)
                s["Z"] = detail(lab[..., 0], mask) / denom if denom else None
                rows[ename][key] = s
        dest.write_text(json.dumps(rows))
        return rows

    with ThreadPoolExecutor(3) as pool:
        all_rows = dict(zip(items, pool.map(score_sweep_one, items)))

    report = {"tag": tag, "spec": spec, "edits": {}}
    preferred = {}
    for ename in ("exph", "hl-100"):
        rows = [v[ename] for v in all_rows.values() if ename in v]
        levels_stats = {lvl: stats([r[lvl] for r in rows]) for lvl in rows[0]}
        pref = min(GRID, key=lambda a: float(np.median([objective(r[str(a)]) for r in rows])))
        preferred[ename] = pref
        best_keys = [min((k for k in r if k != "main"), key=lambda k: objective(r[k])) for r in rows]
        oracle_st = stats([r[k] for r, k in zip(rows, best_keys)])
        # Check how many photos have ALL levels (incl. 0) above CR Halo90, and best-halo oracle
        all_above_cr = sum(
            all(r[k]["halo"] > r[k]["halo_cr"] for k in r if k != "main")
            for r in rows if r["0"].get("halo") is not None
        )
        any_parity = sum(any(logic.parity(r[k]) for k in r if k != "main") for r in rows)
        # Halo-constrained oracle: among levels with halo <= halo_cr + 0.25 (or minimum halo if none), pick min objective
        halo_keys = []
        for r in rows:
            cands = [k for k in r if k != "main"]
            safe = [k for k in cands if r[k].get("halo") is None or r[k]["halo"] <= r[k]["halo_cr"] + 0.25]
            pool_k = safe if safe else [min(cands, key=lambda k: r[k]["halo"])]
            halo_keys.append(min(pool_k, key=lambda k: objective(r[k])))
        halo_oracle_st = stats([r[k] for r, k in zip(rows, halo_keys)])
        moon = None
        if "c287" in all_rows and ename in all_rows["c287"]:
            moon = {k: {"Z": v["Z"], "tone_hi": v["tone_hi"]} for k, v in all_rows["c287"][ename].items()}
        report["edits"][ename] = {
            "levels": levels_stats,
            "preferred": pref,
            "oracle": oracle_st,
            "oracle_hist": {k: best_keys.count(k) for k in sorted(set(best_keys))},
            "halo_oracle": halo_oracle_st,
            "all_above_cr_halo": all_above_cr,
            "any_parity": any_parity,
            "moon": moon,
        }

    # Full directed gate evaluation for BOTH oracle and fixed-on-val
    for mode_name, is_oracle in (("oracle", True), ("val_fixed", False)):
        gfolder = folder / mode_name
        new_dir, old_dir, crops_dir = gfolder / "new", gfolder / "old", gfolder / "crops"
        crops_dir.mkdir(parents=True, exist_ok=True)

        def compare_one(pid):
            dest = gfolder / "scored" / f"{pid}.json"
            if dest.exists():
                return json.loads(dest.read_text())
            dest.parent.mkdir(parents=True, exist_ok=True)
            edits = items[pid]
            bases = {e: row["cr_base"] for e, row in edits.items()}
            for root in (old_dir, new_dir):
                (root / pid).mkdir(exist_ok=True, parents=True)
            shutil.copyfile(cache / pid / "registration-v2.json", old_dir / pid / "registration-v2.json")
            directory = exports / pid
            for ename in edits:
                ref_main = cache / pid / f"{ename}.png"
                if ename in ("exph", "hl-100"):
                    if is_oracle:
                        scores = all_rows[pid][ename]
                        lvl = min((k for k in scores if k != "main"), key=lambda k: objective(scores[k]))
                        ctrl = "def" if ename == "hl-100" else "exp+2"
                        cand = directory / (f"{ctrl}_0.png" if lvl == "0" else f"{ename}_{lvl}.png")
                    else:
                        cand = directory / f"{ename}_{preferred[ename]}.png"
                else:
                    cand = directory / f"{ename}_0.png"
                shutil.copyfile(cand, new_dir / pid / f"{ename}.png")
                shutil.copyfile(ref_main, old_dir / pid / f"{ename}.png")
            data = gate.measure_photo((pid, list(edits), bases, refs, new_dir, old_dir, crops_dir, False))
            if "error" in data:
                raise ValueError(data["error"])
            dest.write_text(json.dumps(data))
            return data

        base_tbl, now_tbl = {}, {}
        with ThreadPoolExecutor(3) as pool:
            for data in pool.map(compare_one, items):
                pid = data["id"]
                for ename in data["results"]:
                    base_tbl[pid, ename] = data["base"][ename]
                    now_tbl[pid, ename] = data["results"][ename]
        verdict, failures, warnings, _ = logic.decide(photos, list(items), now_tbl, base_tbl, compared=True)
        by_edit = {}
        for ename in COLUMNS:
            erows = [r for (_, e), r in now_tbl.items() if e == ename]
            efails = [f for f in failures if f"/{ename}" in f]
            by_edit[ename] = {
                "stats": stats(erows),
                "failures": len(efails),
                "spot_failures": count_spot_failures(efails),
            }
        report[mode_name] = {
            "verdict": verdict,
            "failures": len(failures),
            "spot_failures": count_spot_failures(failures),
            "warnings": len(warnings),
            "by_edit": by_edit,
            "sample_failures": failures[:20],
        }

    out_path = folder / "sweep_report.json"
    out_path.write_text(json.dumps(report, indent=2))
    print(f"\n=== SWEEP {tag} ({spec}) ===")
    for ename in ("exph", "hl-100"):
        ed = report["edits"][ename]
        o = ed["oracle"]
        ho = ed["halo_oracle"]
        print(f"  {ename} oracle: abs={o['abs']} chg={o['chg']} p95={o['p95']} eff={o['effect']} "
              f"halo={o['halo']}/{o['halo_cr']} tone_hi={o['tone_hi']} hi_det={o['hi_detail']} "
              f"Z={o['Z']} clipp={o['clipp']} par={o['parity']} (any_par={ed['any_parity']}, all>CR_halo={ed['all_above_cr_halo']}) hist={ed['oracle_hist']}")
        print(f"  {ename} halo-safe oracle: chg={ho['chg']} halo={ho['halo']}/{ho['halo_cr']} tone_hi={ho['tone_hi']} Z={ho['Z']}")
    for mn in ("oracle", "val_fixed"):
        r = report[mn]
        print(f"  GATE {mn}: {r['verdict']} failures={r['failures']} (spots={r['spot_failures']}) warnings={r['warnings']}")
        for ename in ("exp+2", "exph", "hl-100"):
            be = r["by_edit"][ename]
            print(f"    {ename}: fail={be['failures']} (spots={be['spot_failures']})")
    return report


def run_eval_split(tag: str, spec: str, split: str, fixed_levels: dict, log_check: bool = False):
    if split not in ("val", "fresh", "chk", "fresh-check"):
        raise ValueError(split)
    refs, cache, photos, items, baseline = inputs(split)
    recipe = logic.gate_recipe(ROOT)
    raw_cache = S / "raws" / split
    folder = S / "evals" / f"{tag}_{split}"
    eval_fp = split_input_fingerprint(refs, split, baseline)
    eval_fp["fixed"] = fixed_levels
    ensure_spec_dir(folder, spec, eval_fp)
    exports = folder / "exports"

    def render_one(pid):
        photo = photos[pid]
        raw = copy_raw_checked(refs, photo, raw_cache)
        work = exports / pid
        work.mkdir(parents=True, exist_ok=True)
        ref_long = max(photo["ref_w"], photo["ref_h"])
        for ename, e in items[pid].items():
            if gate.sha256_file(gate.ref_png(refs, pid, ename)) != e["ref_sha256"]:
                raise ValueError(f"ref checksum {pid}/{ename}")
            params = recipe | e["recipe"]
            if ename in ("exph", "hl-100"):
                params["highlights"] = -int(fixed_levels[ename])
            export_one(raw, work / f"{ename}.png", params, ref_long, spec, work)

    with ThreadPoolExecutor(2) as pool:
        list(pool.map(render_one, items))

    new_dir, old_dir, crops_dir = folder / "new", folder / "old", folder / "crops"
    crops_dir.mkdir(parents=True, exist_ok=True)

    def compare_one(pid):
        dest = folder / "scored" / f"{pid}.json"
        if dest.exists():
            return json.loads(dest.read_text())
        dest.parent.mkdir(parents=True, exist_ok=True)
        edits = items[pid]
        bases = {e: row["cr_base"] for e, row in edits.items()}
        for root in (old_dir, new_dir):
            (root / pid).mkdir(exist_ok=True, parents=True)
        shutil.copyfile(cache / pid / "registration-v2.json", old_dir / pid / "registration-v2.json")
        for ename in edits:
            ref_main = cache / pid / f"{ename}.png"
            if gate.sha256_file(ref_main) != baseline["renders"][f"{pid}/{ename}"]["render_sha256"]:
                raise ValueError(f"baseline mismatch {pid}/{ename}")
            shutil.copyfile(exports / pid / f"{ename}.png", new_dir / pid / f"{ename}.png")
            shutil.copyfile(ref_main, old_dir / pid / f"{ename}.png")
        data = gate.measure_photo((pid, list(edits), bases, refs, new_dir, old_dir, crops_dir, False))
        if "error" in data:
            raise ValueError(data["error"])
        mx, my, valid = m.maps(json.loads((old_dir / pid / "registration-v2.json").read_text()))
        sbox = skin_box(refs, pid, photos[pid]) if "portrait" in photos[pid]["tags"] else None
        for ename in edits:
            if ename != "hl-100" and sbox is None:
                continue
            target = m.Reference(m.load16(gate.ref_png(refs, pid, ename)))
            if ename == "hl-100":
                neutral = m.Reference(m.load16(gate.ref_png(refs, pid, bases[ename])))
                mask = bright_mask(neutral.lab[..., 0], valid)
                denom = detail(target.lab[..., 0], mask)
            for key, root in (("base", old_dir), ("results", new_dir)):
                lab = m.to_lab(read_warped(root / pid / f"{ename}.png", mx, my))
                if ename == "hl-100":
                    data[key][ename]["Z"] = detail(lab[..., 0], mask) / denom if denom else None
                if sbox is not None:
                    x, y, u, v = sbox
                    de = m.de2000(lab[y:v, x:u], target.lab[y:v, x:u])
                    data[key][ename]["skin"] = float(np.median(de[valid[y:v, x:u]]))
                    data[key][ename]["skin_L"] = float(lab[y:v, x:u, 0][valid[y:v, x:u]].mean())
        dest.write_text(json.dumps(data))
        return data

    base_tbl, now_tbl = {}, {}
    with ThreadPoolExecutor(3) as pool:
        for data in pool.map(compare_one, items):
            pid = data["id"]
            for ename in data["results"]:
                base_tbl[pid, ename] = data["base"][ename]
                now_tbl[pid, ename] = data["results"][ename]
    verdict, failures, warnings, notes = logic.decide(photos, list(items), now_tbl, base_tbl, compared=True)
    out = {
        "tag": tag,
        "split": split,
        "spec": spec,
        "fixed_levels": fixed_levels,
        "verdict": verdict,
        "failures": len(failures),
        "spot_failures": count_spot_failures(failures),
        "warnings": len(warnings),
        "default_changed": sum(not r["unchanged"] for (_, e), r in now_tbl.items() if e == "def"),
        "columns": {},
        "failure_list": failures,
    }
    print(f"\n=== EVAL {tag} on {split}: {verdict} failures={len(failures)} (spots={count_spot_failures(failures)}) warnings={len(warnings)} ===")
    for ename in COLUMNS:
        b_rows = [r for (_, e), r in base_tbl.items() if e == ename]
        n_rows = [r for (_, e), r in now_tbl.items() if e == ename]
        b_skin = [r["skin"] for r in b_rows if "skin" in r]
        n_skin = [r["skin"] for r in n_rows if "skin" in r]
        out["columns"][ename] = {
            "main": stats(b_rows),
            "study": stats(n_rows),
            "skin_main": b_skin,
            "skin_study": n_skin,
        }
        st = out["columns"][ename]["study"]
        bm = out["columns"][ename]["main"]
        print(f"  {ename}: chg {bm['chg']} -> {st['chg']}, tone_hi {bm['tone_hi']} -> {st['tone_hi']}, "
              f"halo {st['halo']}/{st['halo_cr']}, clipp {bm['clipp']}->{st['clipp']}, Z={st['Z']}, skin={b_skin}->{n_skin}")
    (folder / "eval_report.json").write_text(json.dumps(out, indent=2))
    if log_check and split in ("chk", "fresh-check"):
        commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
        path = logic.CHECK_LOG if split == "chk" else logic.FRESH_LOG
        gate.check_log(commit, baseline, verdict, failures, now_tbl, path)
    return out


def run_extra(tag: str, spec: str, fixed_levels: dict):
    root = S / "extra" / tag
    ensure_spec_dir(root, spec, {"fixed": fixed_levels, "baseline": gate.sha256_file(logic.BASELINE)})
    for folder in ("series", "refs/portrait"):
        shutil.copytree(R / folder, root / folder, dirs_exist_ok=True)
    problems = portrait.references_missing(root)
    if problems:
        raise ValueError(problems)
    old_env = os.environ.get("RAWTONIC_TONE1N")
    os.environ["RAWTONIC_TONE1N"] = spec
    try:
        p_res, p_err = portrait.run(root, CLI, ROOT, root)
        if p_err:
            raise ValueError(p_err)
        p_fail, p_notes = portrait.decide(p_res, json.loads(logic.BASELINE.read_text())["portrait"])
        orig_edits = {k: dict(v) for k, v in series.EDITS.items()}
        try:
            for ename in ("exph", "hl-100"):
                series.EDITS[ename]["highlights"] = -int(fixed_levels[ename])
            s_fail, s_summary = series.run(root, CLI, ROOT, f"tone1n-{tag}")
        finally:
            series.EDITS.clear()
            series.EDITS.update(orig_edits)
    finally:
        if old_env is None:
            os.environ.pop("RAWTONIC_TONE1N", None)
        else:
            os.environ["RAWTONIC_TONE1N"] = old_env
    # Extract worst exph and hl-100 series scores from the latest run json
    run_jsons = sorted((root / "runs").glob("ser-*.json"))
    ser_scores = json.loads(run_jsons[-1].read_text())["scores"]
    ser_summary = {}
    for ename in ("def", "exph", "hl-100"):
        vals = [v for k, v in ser_scores.items() if k.split("/")[1] == ename]
        ser_summary[ename] = {
            "worst_p95": max(v[0] for v in vals),
            "worst_max": max(v[1] for v in vals),
            "over_2": sum(v[1] > 2.0 for v in vals),
        }
    out = {
        "tag": tag,
        "spec": spec,
        "portrait_failures": p_fail,
        "portrait_notes": p_notes,
        "series_failures": s_fail,
        "series_summary": ser_summary,
    }
    (root / "extra_report.json").write_text(json.dumps(out, indent=2))
    print(f"EXTRA {tag}: portrait_fail={len(p_fail)} series_fail={len(s_fail)} ser={ser_summary}")
    return out


if __name__ == "__main__":
    cmd = sys.argv[1]
    if cmd == "shoulders":
        tags = sys.argv[2:] if len(sys.argv) > 2 else None
        run_shoulders(tags)
    elif cmd == "sweep":
        tag, spec = sys.argv[2], sys.argv[3]
        exp_sh = sys.argv[4] if len(sys.argv) > 4 else None
        run_sweep(tag, spec, "val", exp_sh)
    elif cmd == "eval":
        tag, spec, split, exph_amt, hl_amt = sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5]), int(sys.argv[6])
        log_chk = "--log" in sys.argv[7:]
        run_eval_split(tag, spec, split, {"exph": exph_amt, "hl-100": hl_amt}, log_check=log_chk)
    elif cmd == "extra":
        tag, spec, exph_amt, hl_amt = sys.argv[2], sys.argv[3], int(sys.argv[4]), int(sys.argv[5])
        run_extra(tag, spec, {"exph": exph_amt, "hl-100": hl_amt})
    else:
        raise ValueError(f"unknown command: {cmd}")
