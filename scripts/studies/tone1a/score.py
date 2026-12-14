"""Per-photo ceiling on val and directed checks of the frozen rule."""
import json
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

import cv2
import numpy as np

from run import S, R, CLI, ROOT, GRID, COLUMNS, inputs, levels, gate, m, logic
import series
import portrait

# FLIP is informational and independent of the gate decision.
m._flip = None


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
    inside = mask & (weight > .25)
    if inside.sum() < 50:
        return None
    mean = blur(area * L) / weight
    var = blur(area * L * L) / weight - mean**2
    return float(np.sqrt(np.maximum(var[inside], 0).mean())) + .3


def read(path, mx, my):
    return m.warp(m.load16(path), mx, my)


def ceiling(pid, refs, cache, edits):
    out = S / "exports" / pid
    dest = out / "sweep.json"
    if dest.exists():
        return json.loads(dest.read_text())
    reg = json.loads((cache / pid / "registration-v2.json").read_text())
    mx, my, valid = m.maps(reg)
    default = m.to_lab(read(out / "def_0.png", mx, my))
    rows = {}
    for name in ("exph", "hl-100"):
        if name not in edits:
            continue
        base = m.Reference(m.load16(gate.ref_png(refs, pid, edits[name]["cr_base"])))
        target = m.Reference(m.load16(gate.ref_png(refs, pid, name)))
        profile = m.edge_profiles(base.lab[..., 0], valid, m.halo_seed(pid))
        mask = bright_mask(base.lab[..., 0], valid)
        denom = detail(target.lab[..., 0], mask)
        paths = {"main": cache / pid / f"{name}.png", "0": out / ("def_0.png" if name == "hl-100" else "exp+2_0.png")}
        paths.update({str(a): out / f"{name}_{a}.png" for a in GRID})
        rows[name] = {}
        for key, path in paths.items():
            s, _, lab = m.measure(target, read(path, mx, my), valid, base, default, profile)
            s["Z"] = detail(lab[..., 0], mask) / denom if denom else None
            rows[name][key] = s
    dest.write_text(json.dumps(rows))
    print(pid, "sweep", flush=True)
    return rows


def stats(rows):
    def med(key):
        values = [r[key] for r in rows if r.get(key) is not None]
        return round(float(np.median(values)), 4) if values else None
    return [len(rows), med("median"), med("chg_median"), med("chg_p95"), med("effect"),
            med("halo"), med("halo_cr"), med("tone_hi"), med("Z"),
            sum(r["clipp_more"] > .5 for r in rows), sum(logic.parity(r) for r in rows)]


def objective(s):
    return s["chg_median"] + .25 * s["chg_p95"]


def sweep():
    refs, cache, _, items = inputs("val")
    def one(pid):
        return ceiling(pid, refs, cache, items[pid])
    with ThreadPoolExecutor(3) as pool:
        all_rows = dict(zip(items, pool.map(one, items)))
    for name in ("exph", "hl-100"):
        rows = [v[name] for v in all_rows.values() if name in v]
        for level in rows[0]:
            print(name, level, stats([r[level] for r in rows]))
        # Only nonzero settings can be the frozen slider. Select on val.
        preferred = min(GRID, key=lambda a: np.median([objective(r[str(a)]) for r in rows]))
        print(name, "preferred", preferred)
        best = [min((k for k in r if k != "main"), key=lambda k: objective(r[k])) for r in rows]
        print(name, "oracle", stats([r[k] for r, k in zip(rows, best)]), {k: best.count(k) for k in sorted(set(best))})
        print(name, "moon", [(k, v["Z"], v["tone_hi"]) for k, v in all_rows["c287"][name].items()])


def fixed(split, oracle=False):
    if split not in ("val", "fresh", "chk", "fresh-check"):
        raise ValueError(split)
    if oracle and split != "val":
        raise ValueError("oracle is val only")
    refs, cache, photos, items = inputs(split)
    baseline = json.loads(logic.baseline_path(split).read_text())
    folder = S / ("oracle" if oracle else split)
    new, old, crops = (folder / d for d in ("new", "old", "crops"))
    crops.mkdir(parents=True, exist_ok=True)

    def compare(pid):
        edits = items[pid]
        dest = folder / pid
        if dest.exists():
            return json.loads(dest.read_text())
        bases = {e: row["cr_base"] for e, row in edits.items()}
        for root in (old, new):
            (root / pid).mkdir(exist_ok=True, parents=True)
        shutil.copyfile(cache / pid / "registration-v2.json", old / pid / "registration-v2.json")
        for e in edits:
            ref = cache / pid / f"{e}.png"
            if gate.sha256_file(ref) != baseline["renders"][f"{pid}/{e}"]["render_sha256"]:
                raise ValueError(f"wrong baseline for {pid}/{e}")
            directory = S / "exports" / pid
            if oracle and e in ("exph", "hl-100"):
                scores = json.loads((directory / "sweep.json").read_text())[e]
                level = min((k for k in scores if k != "main"), key=lambda k: objective(scores[k]))
                control = "def" if e == "hl-100" else "exp+2"
                candidate = directory / (f"{control}_0.png" if level == "0" else f"{e}_{level}.png")
            else:
                amount, = levels(e, False)
                candidate = directory / f"{e}_{amount}.png"
            shutil.copyfile(candidate, new / pid / f"{e}.png")
            shutil.copyfile(ref, old / pid / ref.name)
        data = gate.measure_photo((pid, list(edits), bases, refs, new, old, crops, False))
        if "error" in data:
            raise ValueError(data["error"])
        mx, my, valid = m.maps(json.loads((old / pid / "registration-v2.json").read_text()))
        for e in edits:
            if e != "hl-100" and "portrait" not in photos[pid]["tags"]:
                continue
            target = m.Reference(m.load16(gate.ref_png(refs, pid, e)))
            if e == "hl-100":
                neutral = m.Reference(m.load16(gate.ref_png(refs, pid, bases[e])))
                mask = bright_mask(neutral.lab[..., 0], valid)
                denom = detail(target.lab[..., 0], mask)
            for key, root in (("base", old), ("results", new)):
                lab = m.to_lab(read(root / pid / f"{e}.png", mx, my))
                if e == "hl-100":
                    data[key][e]["Z"] = detail(lab[..., 0], mask) / denom if denom else None
                if split == "fresh" and "portrait" in photos[pid]["tags"]:
                    region, = json.loads((refs / "regions.json").read_text()).values()
                    x, y, u, v = region["skin"]
                    de = m.de2000(lab[y:v, x:u], target.lab[y:v, x:u])
                    data[key][e]["skin"] = float(np.median(de[valid[y:v, x:u]]))
        dest.write_text(json.dumps(data))
        print(pid, "scored", flush=True)
        return data

    base, now = {}, {}
    with ThreadPoolExecutor(3) as pool:
        for data in pool.map(compare, items):
            pid = data["id"]
            for e in data["results"]:
                base[pid, e] = data["base"][e]
                now[pid, e] = data["results"][e]
    verdict, failures, warnings, notes = logic.decide(photos, list(items), now, base, compared=True)
    print(split, verdict, len(failures), len(warnings))
    for e in COLUMNS:
        for label, table in (("main", base), ("study", now)):
            rows = [r for (_, edit), r in table.items() if edit == e]
            print(e, label, stats(rows), [r["skin"] for r in rows if "skin" in r])
    print("default changed", sum(not r["unchanged"] for (_, e), r in now.items() if e == "def"))
    print(*failures, sep="\n")
    record = {key: {"/".join(k): v for k, v in table.items()} for key, table in (("base", base), ("study", now))}
    record.update(failures=failures, warnings=warnings, notes=notes)
    (folder / "results.json").write_text(json.dumps(record))
    if split in ("chk", "fresh-check"):
        commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
        path = logic.CHECK_LOG if split == "chk" else logic.FRESH_LOG
        gate.check_log(commit, baseline, verdict, failures, now, path)


def extra():
    root = S / "extra"
    root.mkdir(exist_ok=True)
    for folder in ("series", "refs/portrait"):
        shutil.copytree(R / folder, root / folder, dirs_exist_ok=True)
    problems = portrait.references_missing(root)
    if problems:
        raise ValueError(problems)
    result, errors = portrait.run(root, CLI, ROOT, root)
    if errors:
        raise ValueError(errors)
    print("portrait", portrait.decide(result, json.loads(logic.BASELINE.read_text())["portrait"]))
    (root / "portrait.json").write_text(json.dumps(result))
    for name in ("exph", "hl-100"):
        amount, = levels(name, False)
        series.EDITS[name]["highlights"] = -amount
    failures, _ = series.run(root, CLI, ROOT, "study")
    print(*failures, sep="\n")


if __name__ == "__main__":
    if sys.argv[1] == "sweep":
        sweep()
    elif sys.argv[1] == "oracle":
        fixed("val", oracle=True)
    elif sys.argv[1] == "extra":
        extra()
    else:
        fixed(sys.argv[1])
