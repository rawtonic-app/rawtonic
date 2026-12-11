"""Photo gate: the portrait family (MESS1, 2026-12-11). Shadows tools once drew a dark band along the edge of a dark
subject before a bright room and flattened the hair's coarse contrast on a high-ISO portrait (SHC1, PR #1487); the
window measure of the photo set does not see either. This module renders that portrait (a private photo of the user's,
kept only in the reference folder, never in git: `refs/portrait/<id>/raw.*` and Camera Raw's renders
`refs/portrait/<id>/<edit>.png`, 16-bit sRGB at half size) at Shadows 0, +50, +100 and Exposure +2 / Shadows +100, and
measures on our render and on Camera Raw's (SHC1's `metrics.py`, half size, regions as fractions of the frame):

  band        dark band beside the sleeve: L* dip between the edge and the brightest point 18-70 px inside the dark
              figure (full-resolution px); Camera Raw 0
  sleeve, face  mean L* of the black sweater's sleeve and of the face (how far the tool lifts the darkest tones)
  hair, head  coarse contrast: rms of L* band-passed 24-96 px in the hair / the whole head
  chest       mid contrast (6-24 px) on the sweater's chest

Budgets against the blessed numbers (`baseline.json` "portrait"): band +0.3 L*, hair or head coarse contrast -0.2,
sleeve or face L* 2 L* further from Camera Raw's. Numbers: notes benchmark-results/mess1-2026-12-11."""
import hashlib
import json
from pathlib import Path

import logic

MANIFEST = Path("refs") / "portrait" / "portrait.tsv"   # in the reference folder, never in git
SCALE = 0.5          # refs and measurement at half size (SHC1)
BAND_GROWTH = 0.3
COARSE_LOSS = 0.2
LEVEL_DRIFT = 2.0

REGIONS = {   # SHC1 metrics.py (fractions of the frame: x0, y0, x1, y1)
    "sleeve": (0.285, 0.50, 0.385, 0.70),
    "chest": (0.40, 0.52, 0.50, 0.62),
    "hair": (0.38, 0.03, 0.58, 0.27),
    "face": (0.44, 0.22, 0.54, 0.34),
    "head": (0.36, 0.02, 0.60, 0.36),
}
EDGE = (0.262, 0.40, 0.345, 0.60)


def load(refs):
    """{id: {"raw_sha256": ..., "edits": [{edit, ref_sha256, recipe}]}} from the reference folder's portrait.tsv
    (empty without it; references_missing() names that). The manifest holds SHA-256s of a private photo, so it lives
    beside the photo, never in git."""
    path = Path(refs) / MANIFEST
    out = {}
    if not path.exists():
        return out
    for r in logic.read_tsv(path):
        p = out.setdefault(r["id"], {"raw_sha256": None, "edits": []})
        if r["edit"] == "raw":
            p["raw_sha256"] = r["sha256"]
        else:
            p["edits"].append({"edit": r["edit"], "ref_sha256": r["sha256"], "recipe": json.loads(r["recipe_overrides"])})
    return out


def _crop(a, r):
    h, w = a.shape[:2]
    return a[int(r[1] * h):int(r[3] * h), int(r[0] * w):int(r[2] * w)]


def _bandpass_std(ls, s1, s2):
    import cv2
    a = cv2.GaussianBlur(ls, (0, 0), s1)
    b = cv2.GaussianBlur(ls, (0, 0), s2)
    m = int(3 * s2)
    return float((a - b)[m:-m, m:-m].std())


def _band(ls, scale):
    """SHC1's valley: median L* by signed distance from the sleeve edge (full-resolution px, positive inside the dark
    figure); the dip between 4 px and the brightest bin 18-70 px inside."""
    import cv2
    import numpy as np
    c = _crop(ls, EDGE)
    lo, hi = np.percentile(c, [10, 90])
    dark = (c < (lo + hi) / 2).astype(np.uint8)
    dark = cv2.morphologyEx(dark, cv2.MORPH_OPEN, np.ones((5, 5), np.uint8))
    dark = cv2.morphologyEx(dark, cv2.MORPH_CLOSE, np.ones((5, 5), np.uint8))
    d = (cv2.distanceTransform(dark, cv2.DIST_L2, 5) - cv2.distanceTransform(1 - dark, cv2.DIST_L2, 5)) / scale
    m = int(8 * scale)
    d, c = d[m:-m, m:-m], c[m:-m, m:-m]
    edges = np.arange(-80.0, 202.0, 4.0)
    cent, prof = [], []
    for a, b in zip(edges[:-1], edges[1:]):
        sel = (d >= a) & (d < b)
        if sel.sum() > 30:
            cent.append((a + b) / 2)
            prof.append(float(np.median(c[sel])))
    cent, prof = np.array(cent), np.array(prof)
    pk = (cent >= 18) & (cent <= 70)
    if not pk.any():
        return None
    i = int(np.argmax(prof[pk]))
    before = (cent >= 4) & (cent <= cent[pk][i])
    return float(prof[pk][i] - prof[before].min())


def metrics(rgb16, scale=SCALE):
    import measure
    ls = measure.to_lab(measure.f32(rgb16))[..., 0].astype("float32")
    reg = {k: _crop(ls, r) for k, r in REGIONS.items()}
    return {"band": _band(ls, scale),
            "sleeve": float(reg["sleeve"].mean()), "face": float(reg["face"].mean()),
            "hair": _bandpass_std(reg["hair"], 24 * scale, 96 * scale),
            "head": _bandpass_std(reg["head"], 24 * scale, 96 * scale),
            "chest": _bandpass_std(reg["chest"], 6 * scale, 24 * scale)}


def references_missing(refs):
    """Problems with the portrait's RAW and references (missing or changed), as for the photo set."""
    from gate import sha256_file
    bad = []
    if not (Path(refs) / MANIFEST).exists():
        return [f"portrait manifest {MANIFEST} missing (copy refs/portrait/ from the Mac mini's reference folder)"]
    manifest = load(refs)
    if not manifest:
        return [f"portrait manifest {MANIFEST} lists no portrait"]
    for pid, p in manifest.items():
        if not p["raw_sha256"] or not p["edits"]:
            bad.append(f"portrait {pid}: manifest lacks its raw row or its edits")
            continue
        d = refs / "refs" / "portrait" / pid
        raw = next(iter(sorted(d.glob("raw.*"))), None)
        if raw is None:
            bad.append(f"portrait {pid}: RAW missing (copy refs/portrait/ from the Mac mini's reference folder)")
        elif sha256_file(raw) != p["raw_sha256"]:
            bad.append(f"portrait {pid}: RAW has another SHA-256")
        for e in p["edits"]:
            f = d / f"{e['edit']}.png"
            if not f.exists():
                bad.append(f"portrait {pid}/{e['edit']}: reference missing")
            elif sha256_file(f) != e["ref_sha256"]:
                bad.append(f"portrait {pid}/{e['edit']}: reference changed (SHA-256)")
    return bad


def run(refs, cli, src, rdir):
    """Render (cached by inputs like the photo set) and measure every portrait edit; returns
    ({"<id>/<edit>": {"ours": metrics, "cr": metrics, "render_sha256": ...}}, {key: error})."""
    import subprocess
    import measure
    from gate import sha256_file, tree_sha256
    base = logic.gate_recipe(src)
    lensfun = src / "src-tauri/lensfun_db"
    lensfun_sha = tree_sha256(lensfun)
    results, errors = {}, {}
    for pid, p in sorted(load(refs).items()):
        d = refs / "refs" / "portrait" / pid
        raw = next(iter(sorted(d.glob("raw.*"))))
        for e in p["edits"]:
            key_name = f"{pid}/{e['edit']}"
            ref16 = measure.load16(d / f"{e['edit']}.png")
            out = rdir / "portrait" / pid / f"{e['edit']}.png"
            rec = dict(base)
            rec.update(e["recipe"])
            text = json.dumps(rec, sort_keys=True)
            key = hashlib.sha256("\n".join([hashlib.sha256(text.encode()).hexdigest(), lensfun_sha,
                                            p["raw_sha256"]]).encode()).hexdigest()
            key_p = out.with_suffix(".inputs")
            if not (out.exists() and key_p.exists() and key_p.read_text() == key):
                if out.exists():
                    errors[key_name] = f"{out} exists with other inputs (render set corrupted; move it away)"
                    continue
                out.parent.mkdir(parents=True, exist_ok=True)
                rp = refs / "work" / f"portrait.{pid}.{e['edit']}.recipe.json"
                tif = refs / "work" / f"portrait.{pid}.{e['edit']}.tif"
                rp.parent.mkdir(exist_ok=True)
                rp.write_text(text)
                tif.unlink(missing_ok=True)
                r = subprocess.run([str(cli), "export", str(raw), "--output", str(tif), "--format", "tiff",
                                    "--tiff-bit-depth", "16", "--adjustments", str(rp), "--lensfun-db", str(lensfun)],
                                   capture_output=True, text=True)
                rp.unlink(missing_ok=True)
                if r.returncode or not tif.exists():
                    errors[key_name] = "render failed: " + (r.stderr or r.stdout or "no output").strip()[-300:]
                    tif.unlink(missing_ok=True)
                    continue
                im = measure.load16(tif)
                tif.unlink(missing_ok=True)
                measure.save16(out, measure.reduce_to(im, max(ref16.shape[:2])))
                key_p.write_text(key)
            ours16 = measure.load16(out)
            results[key_name] = {"ours": metrics(ours16), "cr": metrics(ref16), "render_sha256": sha256_file(out)}
    return results, errors


def decide(now, base):
    """Failures and notes of the portrait family against the blessed numbers."""
    failures, notes = [], []
    if not base:
        if now:
            notes.append("portrait family: no blessed numbers yet (bless to start judging it)")
        return failures, notes
    # a blessed edit that was not measured (incomplete manifest, render error) must not drop the check silently
    for k in sorted(set(base) - set(now)):
        failures.append(f"portrait {k}: blessed but not measured (manifest refs/portrait/portrait.tsv incomplete, "
                        f"or its render failed)")
    for k, r in sorted(now.items()):
        b = base.get(k)
        if b is None:
            failures.append(f"portrait {k}: no blessed numbers (bless the set first)")
            continue
        o, ob, cr = r["ours"], b["ours"], r["cr"]
        if o["band"] is not None and ob["band"] is not None and o["band"] - ob["band"] > BAND_GROWTH:
            failures.append(f"portrait {k}: dark band beside the sleeve {ob['band']:.2f} -> {o['band']:.2f} L* "
                            f"(Camera Raw {cr['band']:.2f}; +{o['band'] - ob['band']:.2f} > {BAND_GROWTH})")
        for f, what in (("hair", "hair"), ("head", "head")):
            if ob[f] - o[f] > COARSE_LOSS:
                failures.append(f"portrait {k}: {what} coarse contrast {ob[f]:.2f} -> {o[f]:.2f} (Camera Raw "
                                f"{cr[f]:.2f}; -{ob[f] - o[f]:.2f} > {COARSE_LOSS})")
        for f in ("sleeve", "face"):
            dn, db = abs(o[f] - cr[f]), abs(ob[f] - cr[f])
            if dn - db > LEVEL_DRIFT:
                failures.append(f"portrait {k}: {f} L* {ob[f]:.1f} -> {o[f]:.1f}, Camera Raw {cr[f]:.1f} "
                                f"({dn - db:.1f} L* further, > {LEVEL_DRIFT})")
    return failures, notes


def report_lines(now, base):
    def cell(k, f, n=2):
        r, b = now[k], (base or {}).get(k)
        cur = r["ours"][f]
        fmt = (lambda v: "–" if v is None else f"{v:.{n}f}")
        return (f"{fmt(b['ours'][f])} → " if b else "") + f"{fmt(cur)} ({fmt(r['cr'][f])})"
    lines = ["", "## Portrait family (SHC1 portrait; ours baseline → now, Camera Raw in brackets)", "",
             "| edit | band L* | sleeve L* | face L* | hair coarse | head coarse | chest mid |", "|---|---|---|---|---|---|---|"]
    for k in sorted(now):
        lines.append(f"| {k} | {cell(k, 'band')} | {cell(k, 'sleeve', 1)} | {cell(k, 'face', 1)} | {cell(k, 'hair')} | "
                     f"{cell(k, 'head')} | {cell(k, 'chest')} |")
    return lines
