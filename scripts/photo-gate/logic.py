"""Photo gate decisions (standard library only, so `scripts/check.sh` can test them without the references).

The measurement (`measure.py`) turns each photo x edit into a summary and a list of windows that got worse;
this module reads the frozen set, applies the budgets and writes the verdict. Budgets follow RAWmakase's photo
gate (notes: reference/rawmakase-testing-2026-11-29.md), our own numbers: a window may not get more than
2 dE00 further from Camera Raw than in the baseline, clipping disagreement may not grow by more than
0.5 percentage points, and an edit must keep at least 80 % of Camera Raw's effect. Clipping counts one way
only: a photo x edit fails where it clips MORE than Camera Raw (pixels clipped in ours and not in Camera Raw's);
clipping less where Camera Raw clips is a note (a change that brings an out-of-gamut orange back inside sRGB
is not a regression, PGTRI1 2026-11-29).

The neutral render (`def`) is judged on its absolute distance to Camera Raw. Every slider edit is judged on its
effect (GATED1, 2026-12-11): a window, spot or photo median of an edit counts as worse only where it got worse
on the change measure (our edit's change from our default render against Camera Raw's change from its default)
AND on the absolute measure. A per-camera base-image error alone (absolute worse, effect right: C162D) does not
turn an edit red, nor does a changed default render under an edit that compresses tones (change measure worse,
photo unchanged or closer: SONYWB1, SHC2). The measurement marks those windows `measure: change`; the absolute
windows of edits are reported as information. Clipping and the effect ratio are judged as before (an edit's
extra clipping is a defect whatever the default render does). Budgets: notes benchmark-results/gated1-2026-12-11.
"""
import csv
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
SET_TSV = HERE / "set.tsv"
EDITS_TSV = HERE / "edits.tsv"
BASELINE = HERE / "baseline.json"
HOLDOUT_LOG = HERE / "holdout-log.tsv"

# Regression budgets (the gate fails beyond them); for edits on the change measure, for `def` absolute.
WINDOW_REGRESSION = 2.0      # dE00 a window (all pixels, highlights or shadows) may get worse
CLIP_REGRESSION_PP = 0.5     # percentage points of extra clipping (we clip, Camera Raw does not) a photo x edit may gain
EFFECT_MIN = 0.8             # an edit must keep this share of Camera Raw's effect (median over the photos)
EFFECT_RATCHET = 0.05        # an edit already below EFFECT_MIN may not lose more than this
SPOT_FAIL_PX = 100           # a connected area (reference px) this large moving >= 5 dE00 further from Camera Raw fails
SPOT_WARN_PX = 25            # from this size it is listed (measure.SPOT_MIN_PX)
MEDIAN_REGRESSION = 1.0      # dE00 an edit's photo median may get worse on both the change and the absolute measure
                             # (a broad drift no window shows: TONEC1 v29's c193 +1.7/+1.9; accepted changes <= 0.52)
MIN_STRATUM = 3              # fewer scored photos in a stratum = inconclusive = fail

NEW_EDIT_RECIPE = Path("crates/engine/tests/fixtures/new-edit-recipe.raw.json")
# The recipe key whose absence marks a never-edited photo (`lensCorrectionMode`, src/utils/neverEdited.ts).
LENS_MODE_KEY = "lensCorrectionMode"


def gate_recipe(src):
    """The base recipe of every render of the checkout `src`: the editor's new-edit recipe without a lens mode,
    as the app saves a never-edited photo, so the export gives it the lens correction a never-edited RAW's
    export, import and thumbnails get (`exif_processing::prepare_recipe_lens` →
    `embedded_lens::apply_default_checked`: the camera's own lens data, else a Lensfun profile only for a
    Canon EOS R CR3/DNG whose EXIF lens name matches one Lensfun lens exactly, or for the fixed lens of a
    compact Camera Raw corrects by default (Nikon COOLPIX, PowerShot CR2s from lens-data layout 3 on) via its
    camera mount; `embedded_lens::lensfun_default`). The export reads this recipe as a saved one without a lens
    mode (it is not `is_new_recipe`); the compacts' default holds for it through the fixture's
    `cameraGeometryVersion` 12 (older recipes keep five listed PowerShots, `KEYLESS_EDIT_COMPACTS`). The Develop editor differs on that
    Lensfun fallback: it reads only the camera's data (`get_camera_lens_profile`), so those photos show no
    correction there (GATELENS1, a gap of the editor, not of the gate). With the fixture's `"manual"` mode and
    no lens data the gate rendered without any lens correction while Camera Raw's references correct
    vignetting: corners up to −1.4 EV (CAMB1, notes benchmark-results/camb1-2026-12-11)."""
    rec = json.loads((Path(src) / NEW_EDIT_RECIPE).read_text())
    rec.pop(LENS_MODE_KEY, None)
    return rec


# Parity budgets (reported, not gated): RAWmakase's "matches Camera Raw" bar.
PARITY_MEDIAN = 2.0
PARITY_REGION = 5.0
PARITY_CLIP_PCT = 0.5

KIND = {"all": "whole", "hi": "highlight", "sh": "shadow"}
PASS, FAIL, PARTIAL, SKIP = "PASS", "FAIL", "PARTIAL", "SKIP"
EXIT = {PASS: 0, FAIL: 1, PARTIAL: 2, SKIP: 2}


def read_tsv(path):
    rows = [ln for ln in Path(path).read_text().splitlines() if ln and not ln.startswith("#")]
    return list(csv.DictReader(rows, delimiter="\t"))


def load_set():
    """Photos (dict by id) and their edits (list of dicts with parsed recipe overrides)."""
    photos = {r["id"]: r for r in read_tsv(SET_TSV)}
    for p in photos.values():
        p["tags"] = [] if p["tags"] == "-" else p["tags"].split(",")
        p["ref_w"], p["ref_h"] = int(p["ref_w"]), int(p["ref_h"])
    edits = []
    for r in read_tsv(EDITS_TSV):
        r["recipe"] = json.loads(r.pop("recipe_overrides"))
        edits.append(r)
    return photos, edits


def check_set(photos, edits):
    """Integrity rules of the frozen set; a list of problems (empty = fine)."""
    problems = []
    cams = {}
    for p in photos.values():
        if p["camera"] in cams:
            problems.append(f"camera {p['camera']} twice ({cams[p['camera']]}, {p['id']}): one photo per camera model")
        cams[p["camera"]] = p["id"]
        if len(p["raw_sha256"]) != 64:
            problems.append(f"{p['id']}: raw SHA-256 malformed")
    keys = set()
    for e in edits:
        k = (e["id"], e["edit"])
        if k in keys:
            problems.append(f"{k} listed twice")
        keys.add(k)
        if e["id"] not in photos:
            problems.append(f"{e['id']}: edit for a photo not in the set")
        if len(e["ref_sha256"]) != 64:
            problems.append(f"{k}: reference SHA-256 malformed")
    for p in photos.values():
        if (p["id"], "def") not in keys:
            problems.append(f"{p['id']}: no default edit (effects and registration need it)")
    for split in sorted({p["split"] for p in photos.values()}):
        ids = [i for i, p in photos.items() if p["split"] == split]
        for name, members in strata(photos, ids).items():
            if len(members) < MIN_STRATUM:
                problems.append(f"{split}: stratum {name} has {len(members)} photos (< {MIN_STRATUM})")
    return problems


def strata(photos, ids):
    """Stratum -> photo ids: the Camera Raw L* p90 band of every photo and each scene tag the split holds
    at least MIN_STRATUM times when frozen (thinner tags are listed in the report, not gated)."""
    out = {}
    for i in ids:
        out.setdefault("key:" + photos[i]["key"], []).append(i)
    tag_count = {}
    for i in ids:
        for t in photos[i]["tags"]:
            tag_count[t] = tag_count.get(t, 0) + 1
    for i in ids:
        for t in photos[i]["tags"]:
            if tag_count[t] >= MIN_STRATUM:
                out.setdefault("tag:" + t, []).append(i)
    return out


def median(v):
    v = sorted(v)
    if not v:
        return None
    n = len(v)
    return v[n // 2] if n % 2 else 0.5 * (v[n // 2 - 1] + v[n // 2])


def decide(photos, ids, results, base, partial=False):
    """Verdict of a validation run.

    results / base: {(id, edit): summary} where a summary holds at least `clip_pp`, optional `effect`
    and, in results, `worse_windows` (windows whose dE00 grew: dicts with kind, y, x, base, new,
    ref_clipped) and `error` for a failed render or measurement.
    Returns (verdict, failures, warnings, notes)."""
    failures, warnings, notes = [], [], []
    less, unchecked = [], set()
    scored = usable(ids, results)
    for k, r in sorted(results.items()):
        if r.get("error"):
            failures.append(f"{k[0]}/{k[1]}: {r['error']}")
    missing = [k for k in results if k not in base]
    if missing and base:
        failures.append(f"{len(missing)} photo x edits have no baseline (bless the set first): {sorted(missing)[:5]}")
    for name, members in sorted(strata(photos, ids).items()) if not partial else []:
        n = sum(1 for m in members if m in scored)
        if n < MIN_STRATUM:
            failures.append(f"inconclusive: stratum {name} has {n} usable photos (< {MIN_STRATUM})")
    for k, r in sorted(results.items()):
        if r.get("error") or k not in base:
            continue
        b = base[k]
        groups = {}
        for w in r.get("worse_windows", []):
            if grew(w) > WINDOW_REGRESSION:
                groups.setdefault((w["kind"], bool(w.get("ref_clipped"))), []).append(w)
        for (kind, clipped), ws in sorted(groups.items()):
            w = max(ws, key=grew)
            chg = w.get("measure") == "change"
            msg = (f"{k[0]}/{k[1]}: {len(ws)} {KIND[kind]}{' change-measure' if chg else ''} "
                   f"window{'s' if len(ws) > 1 else ''} more than {WINDOW_REGRESSION} dE00 further from Camera Raw"
                   f"{' on both measures' if chg else ''}, worst ({w.get('py', w['y'])},{w.get('px', w['x'])}) "
                   f"{w['base']:.2f} -> {w['new']:.2f} (+{grew(w):.2f}"
                   + (" counted: the smaller of the change and absolute growth" if chg else "") + ")")
            soft = clipped or r.get("unregistered") is not None
            (warnings if soft else failures).append(msg + (" [reference clipped]" if clipped else "") + _unreg(r))
        for sp in r.get("spots", []):
            if sp["kind"] != "worse" or sp["area"] < SPOT_WARN_PX:
                continue
            msg = (f"{k[0]}/{k[1]} spot of {sp['area']} px at ({sp['py']},{sp['px']}) up to +{sp['peak']:.1f} dE00 "
                   "further from Camera Raw" + ("'s change (change measure)" if k[1] != "def" else ""))
            if sp["area"] >= SPOT_FAIL_PX and not sp["ref_clipped"] and r.get("unregistered") is None:
                failures.append(msg)
            else:
                warnings.append(msg + (" [reference clipped]" if sp["ref_clipped"] else "") + _unreg(r))
        if k[1] != "def" and r.get("chg_median") is not None and b.get("chg_median") is not None:
            dm, da = r["chg_median"] - b["chg_median"], r["median"] - b["median"]
            if min(dm, da) > MEDIAN_REGRESSION:
                msg = (f"{k[0]}/{k[1]}: median {b['chg_median']:.2f} -> {r['chg_median']:.2f} dE00 on the change measure "
                       f"(+{dm:.2f}), {b['median']:.2f} -> {r['median']:.2f} absolute (+{da:.2f}): more than "
                       f"{MEDIAN_REGRESSION} further from Camera Raw on both")
                (warnings if r.get("unregistered") is not None else failures).append(msg + _unreg(r))
        dc = clip_more(r) - clip_more(b)
        if dc > CLIP_REGRESSION_PP:
            msg = (f"{k[0]}/{k[1]} clips where Camera Raw does not: {clip_more(b):.2f} -> {clip_more(r):.2f} pp "
                   f"(+{dc:.2f})")
            (warnings if r.get("unregistered") is not None else failures).append(msg + _unreg(r))
        dl = clip_less(r) - clip_less(b)
        if dl > CLIP_REGRESSION_PP:
            less.append((dl, f"{k[0]}/{k[1]} {clip_less(b):.2f} -> {clip_less(r):.2f} pp"))
        if r.get("geometry_moved"):
            warnings.append(f"{k[0]}/{k[1]} geometry moved by {r['geometry_moved']:.2f} px against the baseline")
        if r.get("geometry_unchecked") is not None and k[0] not in unchecked:
            unchecked.add(k[0])
            warnings.append(f"{k[0]} geometry not checked: only {100 * r['geometry_unchecked']:.1f} % of the frame has "
                            "structure, the baseline's registration is kept")
    if less:
        less.sort(reverse=True)
        notes.append(f"{len(less)} photo x edits clip less where Camera Raw clips by more than {CLIP_REGRESSION_PP} pp "
                     f"(not a failure); most: " + "; ".join(m for _, m in less[:5]))
    for edit in sorted({k[1] for k in results if k[1] != "def"}):
        new = [r["effect"] for k, r in results.items() if k[1] == edit and r.get("effect") is not None]
        old = [b["effect"] for k, b in base.items() if k[1] == edit and k in results and b.get("effect") is not None]
        mn, mo = median(new), median(old)
        if mn is None or mo is None:   # no baseline to fall from (an unblessed edit fails above)
            continue
        if mn < EFFECT_MIN and (mo >= EFFECT_MIN or mn < mo - EFFECT_RATCHET):
            failures.append(f"edit {edit}: effect ratio {mo:.3f} -> {mn:.3f} (< {EFFECT_MIN})")
        elif mn < EFFECT_MIN:
            notes.append(f"edit {edit}: effect ratio {mn:.3f} below {EFFECT_MIN} as in the baseline ({mo:.3f}; known)")
    if failures:
        verdict = FAIL
    elif partial:
        verdict = PARTIAL
    else:
        verdict = PASS
    return verdict, failures, warnings, notes


def grew(w):
    """How much a worse window counts: for an edit the smaller of its growth on the change and the absolute
    measure (`measure.worse_windows`), else its growth."""
    return w.get("grew", w["new"] - w["base"])


def clip_more(s):
    """Percent of pixels our render clips and Camera Raw's does not."""
    return s["clip_hi_more"] + s["clip_lo_more"]


def clip_less(s):
    """Percent of pixels Camera Raw's render clips and ours does not."""
    return s["clip_hi_less"] + s["clip_lo_less"]


def _unreg(r):
    """Windows and spots of a photo whose registration to Camera Raw failed only warn: their distances
    compare misaligned pixels."""
    q = r.get("unregistered")
    return "" if q is None else f" [registration failed: structure match {q}]"


def usable(ids, results):
    """Photos that count as scored: every edit rendered and measured, registration to Camera Raw sound, at
    least one valid window."""
    out = set()
    for i in ids:
        rs = [r for k, r in results.items() if k[0] == i]
        if rs and not any(r.get("error") or r.get("unregistered") is not None or r.get("windows", 1) < 1 for r in rs):
            out.add(i)
    return out


def parity(summary):
    """RAWmakase's parity bar for one photo x edit (report only)."""
    return (summary["median"] <= PARITY_MEDIAN and summary["worst_window"] <= PARITY_REGION
            and summary["clip_pp"] <= PARITY_CLIP_PCT)


def active_holdout(photos):
    """The first holdout batch not yet scored (holdout-log.tsv), or None when every batch is used."""
    used = {r["batch"] for r in read_tsv(HOLDOUT_LOG)} if HOLDOUT_LOG.exists() else set()
    batches = sorted({p["split"] for p in photos.values() if p["split"].startswith("hold")},
                     key=lambda s: int(s[4:]))
    return next((b for b in batches if b not in used), None)
