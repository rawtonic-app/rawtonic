"""Offline study only. See README for the order and the frozen strengths."""
import json
import os
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import cv2

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "scripts/photo-gate"))
import gate
import logic
import measure as m

cv2.setNumThreads(1)
S = Path(os.environ["STUDY"]).resolve()
R = Path(os.environ["RAWTONIC_PHOTO_GATE_REFS"]).resolve()
CLI = S / "rawtonic"
FIXED = {"exph": 25, "hl-100": 50}  # frozen on val
GRID = (25, 50, 75, 100)
COLUMNS = ("def", "exp+2", "exph", "hl-100")


def inputs(split):
    fresh = split in logic.FRESH_SPLITS
    refs = R / "fresh" if fresh else R
    manifest = refs if fresh else logic.HERE
    if fresh and gate.manifest_hashes(refs) != logic.FRESH_HASHES:
        raise ValueError("unexpected manifests")
    photos, edits = logic.load_set(manifest / "set.tsv", manifest / "edits.tsv")
    cache = gate.render_set(refs, json.loads(logic.baseline_path(split).read_text())["cli_sha256"], ROOT, manifest)
    items = {}
    for e in edits:
        pid = e["id"]
        if photos[pid]["split"] == split and e["edit"] in COLUMNS:
            items.setdefault(pid, {})[e["edit"]] = e
    return refs, cache, photos, items


def render(split, sweep):
    if split not in ("val", "chk", "fresh", "fresh-check"):
        raise ValueError(split)
    if sweep and split != "val":
        raise ValueError("sweep on val only")
    refs, cache, photos, items = inputs(split)
    recipe = logic.gate_recipe(ROOT)

    def one(pid):
        photo = photos[pid]
        src = gate.raw_path(refs, photo)
        work = S / "exports" / pid
        work.mkdir(exist_ok=True, parents=True)
        raw = work / src.name
        if not raw.exists():
            shutil.copyfile(src, raw)
        if gate.sha256_file(raw) != photo["raw_sha256"]:
            raise ValueError("RAW checksum")
        for name, e in items[pid].items():
            if gate.sha256_file(gate.ref_png(refs, pid, name)) != e["ref_sha256"]:
                raise ValueError("reference checksum")
            for amount in levels(name, sweep):
                out = work / f"{name}_{amount}.png"
                if out.exists():
                    continue
                params = recipe | e["recipe"]
                if name in ("exph", "hl-100"):
                    params["highlights"] = -amount
                rp, tif = work / "recipe.json", work / "out.tiff"
                rp.write_text(json.dumps(params, sort_keys=True))
                proc = subprocess.run([CLI, "export", raw, "--output", tif, "--format", "tiff",
                                       "--tiff-bit-depth", "16", "--adjustments", rp,
                                       "--lensfun-db", ROOT / "src-tauri/lensfun_db"],
                                      capture_output=True, text=True)
                if proc.returncode:
                    raise RuntimeError(proc.stderr[-1600:] + proc.stdout[-200:])
                rgb = m.reduce_to(m.load16(tif), max(photo["ref_w"], photo["ref_h"]))
                tif.unlink()
                temp = work / "reduced.png"
                m.save16(temp, rgb)
                temp.rename(out)
        print(pid, "rendered", flush=True)

    print(split, len(items), cache, flush=True)
    if not cache.is_dir():
        raise FileNotFoundError(cache)
    with ThreadPoolExecutor(2) as pool:
        list(pool.map(one, items))


def levels(name, sweep):
    if name in ("exph", "hl-100"):
        return GRID if sweep else (FIXED[name],)
    return (0,)


if __name__ == "__main__":
    if sys.argv[2] not in ("sweep", "fixed"):
        raise ValueError("expected sweep or fixed")
    render(sys.argv[1], sys.argv[2] == "sweep")
