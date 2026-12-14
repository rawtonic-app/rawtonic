"""Full-size detail checks. No candidate render supplies a reference mask."""
import hashlib
import json
import math
import subprocess
import tempfile
import time
from pathlib import Path

import logic

BASELINE = logic.HERE / "baseline-detail.json"
# RawNIND (DOI 10.14428/DVN/DEQCIM), noisy frame ID, clean frame ID, EV.
PAIRS = {
    "bayer/Kortlek1600": (29183, 29004, 0),
    "bayer/Kortlek6400": (29254, 29004, 0),
    "bayer/Kortlek25600": (29333, 29004, 0),
    "bayer/Blombukett": (28809, 29101, 0),
    "bayer/Birds": (28639, 28375, 0),
    "bayer/Coral": (30279, 30110, 0),
    "bayer/Leslie": (28473, 28651, 0),
    "xtrans/Louve1600": (30071, 29879, 0),
    "xtrans/Louve6400": (30318, 29879, 2.38),
}
OFF = dict(sharpness=0, lumaNoiseReduction=0, colorNoiseReduction=0)
# Sign indicates direction of a regression. Scores are per frame and edit.
LIMITS = dict(ring=.01, nL=.01, nC=.01, nClo=.01, sC=-.001, sF=-.001, sFd=-.001,
              false_mp=.1, trail=-.01, rim_p2=-.01, fringe=.001, lost=0)


def decide(scores, base):
    if not scores or scores.keys() != base.keys():
        raise ValueError("different or empty detail set")
    failures = []
    for key, row in scores.items():
        if not row or row.keys() != base[key].keys():
            raise ValueError(f"{key}: incomplete detail measurements")
        for name, value in row.items():
            old = base[key][name]
            limit = LIMITS[name]
            if not math.isfinite(value) or not math.isfinite(old):
                raise ValueError(f"{key}/{name}: invalid detail score")
            growth = old - value if limit < 0 else value - old
            if growth > abs(limit) + 1e-9:
                failures.append(f"detail {key}/{name}: {old:.5f} → {value:.5f} (budget {limit:+g})")
    return failures


def export(cli, src, raw, work, changes):
    recipe = work / "edit.json"
    recipe.write_text(json.dumps(logic.gate_recipe(src) | changes))
    tif = work / "export.tif"
    subprocess.run([cli, "export", raw, "--output", tif, "--format", "tiff", "--tiff-bit-depth", "16",
                    "--adjustments", recipe, "--lensfun-db", src / "src-tauri/lensfun_db"], check=True,
                   stdout=subprocess.DEVNULL)
    return tif


def inputs(root):
    paths = ["stars.rw2", "stars.tif", "c269.raf", "c269-off.tif", "c269-def.tif", "shifts.json"]
    paths.extend(f"{gt}.tif" for gt in sorted({p[1] for p in PAIRS.values()}))
    paths.extend(raw(root, fid).name for fid, _, _ in PAIRS.values())
    h = hashlib.sha256()
    for name in sorted(paths):
        with (root / name).open("rb") as f:
            h.update(f"{name} {hashlib.file_digest(f, 'sha256').hexdigest()}\n".encode())
    return h.hexdigest()


def raw(root, fid):
    path, = root.glob(f"{fid}.*")
    return path


def measure(root, cli, src, work):
    import detail_metrics as m
    shifts = json.loads((root / "shifts.json").read_text())

    def render(path, edit):
        tif = export(cli, src, path, work, edit)
        image = m.load(tif)
        tif.unlink()
        return image

    scores = {}
    for name, (fid, gt, ev) in PAIRS.items():
        print(f"detail: {name}", flush=True)
        clean = m.load(root / f"{gt}.tif")
        frame = render(raw(root, fid), {"exposure": ev})
        scores[name] = m.pair(frame, clean, shifts[name])
        del frame, clean
    for label, edit in (("off", OFF), ("def", {})):
        print(f"detail: c269 and star trails {label}", flush=True)
        scores["c269/" + label] = m.lights(render(root / "c269.raf", edit), root, label)
        scores["stars/" + label] = m.stars(render(root / "stars.rw2", edit), m.load(root / "stars.tif"))
    return scores


def run(refs, cli, src, commit, bless=False):
    root = refs / "detail"
    baseline = json.loads(BASELINE.read_text())
    if inputs(root) != baseline["inputs"]:
        raise ValueError("detail inputs differ from the frozen set")
    start = time.monotonic()
    runs = refs / "runs"
    runs.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=runs) as tmp:
        scores = measure(root, cli, src, Path(tmp))
    failures = decide(scores, baseline["scores"])
    payload = json.dumps(dict(commit=commit, inputs=baseline["inputs"], scores=scores),
                         indent=2, allow_nan=False) + "\n"
    report = runs / f"detail-{commit[:10]}-{time.time_ns()}.json"
    report.write_text(payload)
    summary = (f"detail: {len(scores)} frame/edits, {len(failures)} regressions, "
               f"{time.monotonic()-start:.1f} s, {report}")
    print(summary, flush=True)
    if bless:
        tmp = BASELINE.with_suffix(".tmp")
        tmp.write_text(payload)
        tmp.replace(BASELINE)
    return failures, summary
