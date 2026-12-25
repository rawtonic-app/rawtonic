"""Photo gate decisions (standard library only, so `scripts/check.sh` can test them without the references).

The measurement (`measure.py`) turns each photo x edit into a summary and a list of windows that got worse;
this module applies directed quality budgets. The optional strict mode also enforces the original
per-photo distance budgets. See docs/DEVELOPMENT.md, Photo gate.
"""
import csv
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
SET_TSV = HERE / "set.tsv"
EDITS_TSV = HERE / "edits.tsv"
BASES_TSV = HERE / "bases.tsv"
BASELINE = HERE / "baseline.json"
HOLDOUT_LOG = HERE / "holdout-log.tsv"
CHECK_LOG = HERE / "check-log.tsv"
# Splits a gate run scores with its own blessed baseline: `val` (every run) and the check split `chk` (MESS1 fit
# guard: photos no study fits on, scored with `--split chk` once for a final candidate, logged in check-log.tsv).
GATED_SPLITS = ("val", "chk")
# Independent private manifests and caches. Never publish sources or fetch these RAWs by name.
FRESH_SPLITS = {"fresh": 16, "fresh-check": 8}
FRESH_HASHES = (
    "892c70a7782cfbedae31c77f4ea18b93ba900cc2770bd5bd708ae40c041fb118",
    "2cd2197fe983c2ee3b406d506f67388101166e60a915e1614fd4d781f6b11571",
)
FRESH_LOG = HERE / "fresh-check-log.tsv"


def baseline_path(split):
    return BASELINE if split == "val" else HERE / f"baseline-{split}.json"

# Regression budgets (the gate fails beyond them); for edits on the change measure, for `def` absolute.
COLUMN_TOLERANCE = 0.01     # one displayed dE00 step
WINDOW_REGRESSION = 2.0      # dE00 a window (all pixels, highlights or shadows) may get worse
CLIP_REGRESSION_PP = 0.5     # percentage points of extra clipping (we clip, Camera Raw does not) a photo x edit may gain
EFFECT_MIN = 0.8             # an edit must keep this share of Camera Raw's effect (median over the photos)
EFFECT_RATCHET = 0.05        # an edit already below EFFECT_MIN may not lose more than this
SPOT_FAIL_PX = 100           # a connected area (reference px) this large moving >= 5 dE00 further from Camera Raw fails
SPOT_WARN_PX = 25            # from this size it is listed (measure.SPOT_MIN_PX)
MEDIAN_REGRESSION = 1.0      # dE00 an edit's photo median may get worse on both the change and the absolute measure
                             # (a broad drift no window shows: TONEC1 v29's c193 +1.7/+1.9; accepted changes <= 0.52)
MIN_STRATUM = 3              # fewer scored photos in a stratum = inconclusive = fail
# MESS1 (2026-12-11), notes benchmark-results/mess1-2026-12-11:
CLIP_KIND_PP = 0.5           # percentage points a photo x edit's neutral or partial highlight clipping where Camera Raw
                             # has not that kind may grow (each kind on its own: a shift from white to a colour cast
                             # keeps the total)
HALO_GROWTH = 0.5            # L* a photo x edit's Halo90 may grow where it ends above Camera Raw's Halo90 + HALO_SLACK
HALO_SLACK = 0.25
HALO_MEDIAN_GROWTH = 0.15    # L* an edit's median Halo90 excess over Camera Raw (over the photos) may grow
# MESSBAU1 (2026-12-12), notes benchmark-results/messbau1-2026-12-12: growth budgets against the baseline only where
# both perception studies (MESS2A, MESS2B) and BLIND2 point at a visible loss; never an absolute bar against Camera Raw.
BLACK_EDGE_GROWTH = 1.5      # percentage points of the frame the default render's pure black border may grow ...
                             # (near-black shadows of dark scenes cross L* 0.5 easily: a 1 % colour change moved it up
                             # to 1.35 pp on c043 and hi02; c043's missing lens crop is +2.2 pp, lens corners +2.6 pp)
BLACK_EDGE_SLACK = 0.5       # ... failing only where it then exceeds Camera Raw's by more than this (black lens corners)
CHROMA_DROP = 0.03           # a photo x edit's shortfall of saturated-colour chroma below Camera Raw's (1 - ours / Camera
                             # Raw on C* > 30, 0 where ours is as colourful or more) may grow ...
CHROMA_SLACK = 0.03          # ... failing only where it then exceeds this (ratio < 0.97)
CHROMA_MEDIAN_DROP = 0.01    # an edit's median growth of that shortfall over its registered photos

NEW_EDIT_RECIPE = Path("crates/engine/tests/fixtures/new-edit-recipe.raw.json")
# The recipe key whose absence marks a never-edited photo (`lensCorrectionMode`, src/utils/neverEdited.ts).
LENS_MODE_KEY = "lensCorrectionMode"
# The amount the references, the baselines and the slider calibration were measured at. New edits may start with
# another one (NRDEF5); the gate keeps this, so it goes on measuring the same thing.
GATE_LUMA_NOISE_REDUCTION = 15


def gate_recipe(src):
    """The base recipe of every render of the checkout `src`: the editor's new-edit recipe without a lens mode,
    as the app saves a never-edited photo, so the export gives it the lens correction a never-edited RAW's
    export, import and thumbnails get (`exif_processing::prepare_recipe_lens` →
    `embedded_lens::apply_default_checked`: the camera's own lens data, else a Lensfun profile only for a
    Canon EOS R CR3/DNG whose EXIF lens name matches one Lensfun lens exactly, or for the fixed lens of a
    compact Camera Raw corrects by default (Nikon COOLPIX unless Auto distortion control was Off, PowerShot CR2s
    from lens-data layout 3 on) via its camera mount; `embedded_lens::lensfun_default`). The Develop editor starts
    a never-edited RAW with the same default, Lensfun fallback included (`get_camera_lens_profile` with
    `never_edited`: `embedded_lens::never_edited_lens`, DEVLENS1). With the fixture's `"manual"` mode and
    no lens data the gate rendered without any lens correction while Camera Raw's references correct
    vignetting: corners up to −1.4 EV (CAMB1, notes benchmark-results/camb1-2026-12-11). The luminance noise reduction is the gate's own (`GATE_LUMA_NOISE_REDUCTION`)."""
    rec = json.loads((Path(src) / NEW_EDIT_RECIPE).read_text())
    rec.pop(LENS_MODE_KEY, None)
    rec["lumaNoiseReduction"] = GATE_LUMA_NOISE_REDUCTION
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


def load_set(set_path=SET_TSV, edits_path=EDITS_TSV):
    """Photos (dict by id) and their edits (list of dicts with parsed recipe overrides)."""
    photos = {r["id"]: r for r in read_tsv(set_path)}
    for p in photos.values():
        p["tags"] = [] if p["tags"] == "-" else p["tags"].split(",")
        p["ref_w"], p["ref_h"] = int(p["ref_w"]), int(p["ref_h"])
    edits = []
    for r in read_tsv(edits_path):
        r["recipe"] = json.loads(r.pop("recipe_overrides"))
        # the Camera Raw default the edit's change is measured from: `def`, or a default render of the edit's own
        # reference batch (bases.tsv), so an edit is never measured against another Camera Raw version's default
        r["cr_base"] = r.get("cr_base") or "def"
        edits.append(r)
    return photos, edits


def load_bases():
    """Camera Raw default renders other than `def` that edits are measured from: list of {id, name, ref_sha256}."""
    return read_tsv(BASES_TSV) if BASES_TSV.exists() else []


def check_set(photos, edits, bases=None):
    """Integrity rules of the frozen set; a list of problems (empty = fine)."""
    problems = []
    cams = {}
    fresh_cams = {}
    hashes = set()
    for p in photos.values():
        if p["raw_sha256"] in hashes:
            problems.append(f"{p['id']}: duplicate RAW")
        hashes.add(p["raw_sha256"])
        if p["split"] in FRESH_SPLITS:
            group = fresh_cams.setdefault(p["camera"], [])
            if len(group) >= 2 or (group and group[0] != p["split"]):
                problems.append(f"{p['camera']}: at most two fresh photos, both in the same split")
            group.append(p["split"])
        elif p["camera"] in cams:
            problems.append(f"camera {p['camera']} twice ({cams[p['camera']]}, {p['id']}): one photo per camera model")
        else:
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
    bases = {(b["id"], b["name"]) for b in (load_bases() if bases is None else bases)}
    for b in bases:
        if b[1] in {e["edit"] for e in edits if e["id"] == b[0]} or b[1] == "def":
            problems.append(f"{b}: a base reference may not share an edit's name")
    for e in edits:
        if e.get("cr_base", "def") != "def" and (e["id"], e["cr_base"]) not in bases:
            problems.append(f"{(e['id'], e['edit'])}: Camera Raw base {e['cr_base']} not in bases.tsv")
    for split in sorted({p["split"] for p in photos.values()}):
        ids = [i for i, p in photos.items() if p["split"] == split]
        for name, members in strata(photos, ids).items():
            if len(members) < minimum(photos, members):
                problems.append(f"{split}: stratum {name} has {len(members)} photos (< {minimum(photos, members)})")
    return problems


def minimum(photos, members):
    # Eight check photos cannot fill three bands of three. Require both in the band of two.
    if photos[members[0]]["split"] == "fresh-check" and len(members) == 2:
        return 2
    return MIN_STRATUM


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


def decide(photos, ids, results, base, partial=False, compared=False, strict=False):
    """Verdict of a validation run. compared: the run had a baseline to compare against, so every photo x edit
    needs its baseline numbers (an empty `base` then means none were found, not that there is no baseline).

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
    if missing and (base or compared):
        failures.append(f"{len(missing)} photo x edits have no baseline (bless the set first): {sorted(missing)[:5]}")
    for name, members in sorted(strata(photos, ids).items()) if not partial else []:
        n = sum(1 for m in members if m in scored)
        if n < minimum(photos, members):
            failures.append(f"inconclusive: stratum {name} has {n} usable photos (< {minimum(photos, members)})")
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
            soft = not strict or clipped or r.get("unregistered") is not None
            (warnings if soft else failures).append(msg + (" [reference clipped]" if clipped else "") + _unreg(r))
        for sp in r.get("spots", []):
            if sp["kind"] != "worse" or sp["area"] < SPOT_WARN_PX:
                continue
            msg = (f"{k[0]}/{k[1]} spot of {sp['area']} px at ({sp['py']},{sp['px']}) up to +{sp['peak']:.1f} dE00 "
                   "further from Camera Raw" + ("'s change (change measure)" if k[1] != "def" else ""))
            excess = sp.get("excess", 0)
            msg += f", extra local contrast {excess:+.2f} Lab"
            if (sp["area"] >= SPOT_FAIL_PX and (strict or excess >= 5)
                    and not sp["ref_clipped"] and r.get("unregistered") is None):
                failures.append(msg)
            else:
                warnings.append(msg + (" [reference clipped]" if sp["ref_clipped"] else "") + _unreg(r))
        # Keep a warning even if only one distance grew. In strict mode retain
        # the historical hard limit for edits that drift on both measures.
        fields = ("median",) if k[1] == "def" else ("median", "chg_median")
        deltas = {f: r[f] - b[f] for f in fields if r.get(f) is not None and b.get(f) is not None}
        if any(d > COLUMN_TOLERANCE + 1e-9 for d in deltas.values()):
            hard = (strict and len(deltas) == 2 and min(deltas.values()) > MEDIAN_REGRESSION
                    and r.get("unregistered") is None)
            msg = ", ".join(f"{f} {d:+.3f}" for f, d in deltas.items())
            (failures if hard else warnings).append(f"{k[0]}/{k[1]}: {msg} dE00" + _unreg(r))
        dc = clip_more(r) - clip_more(b)
        if dc > CLIP_REGRESSION_PP:
            msg = (f"{k[0]}/{k[1]} clips where Camera Raw does not: {clip_more(b):.2f} -> {clip_more(r):.2f} pp "
                   f"(+{dc:.2f})")
            (warnings if r.get("unregistered") is not None else failures).append(msg + _unreg(r))
        dl = clip_less(r) - clip_less(b)
        if dl > CLIP_REGRESSION_PP:
            less.append((dl, f"{k[0]}/{k[1]} {clip_less(b):.2f} -> {clip_less(r):.2f} pp"))
        for f, what in (("clipp_more", "partial (one or two channels: a colour cast) highlight clipping where Camera "
                                       "Raw has none of that kind"),
                        ("clipn_more", "neutral (white) highlight clipping where Camera Raw has none of that kind")):
            if r.get(f) is not None and b.get(f) is not None and r[f] - b[f] > CLIP_KIND_PP:
                msg = f"{k[0]}/{k[1]} {what}: {b[f]:.2f} -> {r[f]:.2f} pp (+{r[f] - b[f]:.2f})"
                (warnings if r.get("unregistered") is not None else failures).append(msg + _unreg(r))
        if halo_worse(r, b):
            msg = (f"{k[0]}/{k[1]} Halo90 {b['halo']:.2f} -> {r['halo']:.2f} L* (Camera Raw {r['halo_cr']:.2f}): a band "
                   f"along edges grew by more than {HALO_GROWTH} L* above Camera Raw's")
            (warnings if r.get("unregistered") is not None else failures).append(msg + _unreg(r))
        cd = chroma_drop(r, b, k[1] != "def")
        if cd is not None and cd > CHROMA_DROP and r["chroma_sat"] < 1 - CHROMA_SLACK:
            msg = (f"{k[0]}/{k[1]} saturated colours paler: chroma ratio to Camera Raw (C* > 30) {b['chroma_sat']:.3f} -> "
                   f"{r['chroma_sat']:.3f} (shortfall below Camera Raw grew {cd:.3f}"
                   + (", the smaller growth on the change and absolute measures" if k[1] != "def" else "") + ")")
            (warnings if r.get("unregistered") is not None else failures).append(msg + _unreg(r))
        if black_edge_worse(r, b):
            # framing is measured on each image's own frame, without the registration: an unregistered photo fails too
            failures.append(f"{k[0]}/{k[1]} pure black border {b['black_edge']:.2f} -> {r['black_edge']:.2f} % of the frame "
                            f"(Camera Raw {r['black_edge_cr']:.2f} %): pure black at the frame's edge (lens corners, crushed shadows) grew by more than "
                            f"{BLACK_EDGE_GROWTH} pp")
        if r.get("geometry_moved"):
            warnings.append(f"{k[0]}/{k[1]} geometry moved by {r['geometry_moved']:.2f} px against the baseline"
                            + _chain_note(r.get("geometry_chain")))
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
    for edit in sorted({k[1] for k in results if k[1] != "def"}):
        ks = [k for k in results if k[1] == edit and k in base and halo_excess(results[k]) is not None
              and halo_excess(base[k]) is not None and not results[k].get("error")]
        # only a halo above Camera Raw's counts, per photo: a weaker band than Camera Raw's (Clarity) closing on it
        # is a gain, and a missing effect is the effect rule's
        hn = median([max(0.0, halo_excess(results[k])) for k in ks])
        ho = median([max(0.0, halo_excess(base[k])) for k in ks])
        if hn is not None and ho is not None and hn - ho > HALO_MEDIAN_GROWTH:
            failures.append(f"edit {edit}: median Halo90 excess over Camera Raw {ho:+.2f} -> {hn:+.2f} L* "
                            f"(+{hn - ho:.2f} > {HALO_MEDIAN_GROWTH})")
    for edit in sorted({k[1] for k in results}):
        # registered photos only (a failed registration compares misaligned pixels; its own rules only warn)
        ks = [k for k in results if k[1] == edit and k in base and not results[k].get("error")
              and results[k].get("unregistered") is None]
        for field in (("median",) if edit == "def" else ("median", "chg_median")):
            pairs = [(base[k][field], results[k][field]) for k in ks
                     if base[k].get(field) is not None and results[k].get(field) is not None]
            if not pairs:
                continue
            old, new = (median(values) for values in zip(*pairs))
            # A single rank crossing can move even a large set's median.
            if new > old + COLUMN_TOLERANCE + 1e-9:
                repeated = sum(y > x + COLUMN_TOLERANCE + 1e-9 for x, y in pairs) >= 2
                (failures if repeated else warnings).append(
                    f"edit {edit}: column {field} {old:.4f} → {new:.4f} dE00 over {len(pairs)} registered photos")
        drops = [d for d in (chroma_drop(results[k], base[k], edit != "def") for k in ks) if d is not None]
        md = median(drops)
        if md is not None and md > CHROMA_MEDIAN_DROP:
            mr = median([results[k]["chroma_sat"] for k in ks if chroma_drop(results[k], base[k], edit != "def") is not None])
            failures.append(f"edit {edit}: saturated colours paler on most photos: median growth of the chroma shortfall "
                            f"below Camera Raw {md:.3f} > {CHROMA_MEDIAN_DROP} over {len(drops)} photos (median ratio now "
                            f"{mr:.3f})")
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


def halo_excess(s):
    """Our Halo90 minus Camera Raw's for one photo x edit (L*), or None."""
    if s.get("halo") is None or s.get("halo_cr") is None:
        return None
    return s["halo"] - s["halo_cr"]


def halo_worse(r, b):
    """A photo x edit's Halo90 grew by more than HALO_GROWTH against the baseline and now lies more than HALO_SLACK
    above Camera Raw's (a halo Camera Raw draws too is not ours to remove)."""
    if r.get("halo") is None or b.get("halo") is None or r.get("halo_cr") is None:
        return False
    return r["halo"] - b["halo"] > HALO_GROWTH and r["halo"] > r["halo_cr"] + HALO_SLACK


def shortfall(ratio):
    """How much paler than Camera Raw a chroma ratio is (0 where ours is as colourful or more)."""
    return max(0.0, 1.0 - ratio)


def chroma_drop(r, b, edit):
    """How much a photo x edit's saturated-colour chroma shortfall below Camera Raw grew against the baseline
    (MESSBAU1), or None without both numbers. Only the part below Camera Raw counts: an oversaturated photo moving
    towards Camera Raw's colour is no loss. An edit counts by the smaller growth on the absolute and the change measure
    (GATED1): a paler default render alone does not turn every edit red, nor does an edit that only follows it."""
    if r.get("chroma_sat") is None or b.get("chroma_sat") is None:
        return None
    d = shortfall(r["chroma_sat"]) - shortfall(b["chroma_sat"])
    if not edit:
        return d
    if r.get("chg_chroma_sat") is None or b.get("chg_chroma_sat") is None:
        return None
    return min(d, shortfall(r["chg_chroma_sat"]) - shortfall(b["chg_chroma_sat"]))


def black_edge_worse(r, b):
    """The default render's pure black border grew by more than BLACK_EDGE_GROWTH against the baseline and now exceeds
    Camera Raw's by more than BLACK_EDGE_SLACK (MESSBAU1: c043's black lens corners)."""
    if r.get("black_edge") is None or b.get("black_edge") is None or r.get("black_edge_cr") is None:
        return False
    return r["black_edge"] - b["black_edge"] > BLACK_EDGE_GROWTH and r["black_edge"] > r["black_edge_cr"] + BLACK_EDGE_SLACK


def clip_more(s):
    """Percent of pixels our render clips and Camera Raw's does not."""
    return s["clip_hi_more"] + s["clip_lo_more"]


def clip_less(s):
    """Percent of pixels Camera Raw's render clips and ours does not."""
    return s["clip_hi_less"] + s["clip_lo_less"]


def _chain_note(c):
    """How a geometry-moved render was registered (measure.chain_registration's info)."""
    if not c:
        return ""
    sim = (f"scale {c['scale']:.4f}, rotation {c['rotation']:.3f} deg, shift ({c['shift'][0]:.1f}, {c['shift'][1]:.1f}) px"
           if c.get("scale") is not None else "")
    if c.get("used"):
        return (f"; registered through the baseline's registration and the measured geometry ({sim}, "
                f"residual {c['residual_px']:.2f} px)")
    return f"; registered to Camera Raw on its own ({c.get('reason', '')}{'; ' + sim if sim else ''})"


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


PIXEL_DISTANCES = ("median", "p95", "chg_median", "chg_p95")
WINDOW_MAXIMA = ("worst_window", "chg_worst_window")


def normalize_distances(summary):
    """Read older caches and baselines that stored missing distances as NaN."""
    for field in PIXEL_DISTANCES + WINDOW_MAXIMA:
        value = summary.get(field)
        if value != value:
            summary[field] = None


def missing_distance_warnings(results, base):
    """Report missing distances once per photo and edit, with the affected sources."""
    warnings = []
    for pid, edit in sorted(results.keys() | base.keys()):
        key = (pid, edit)
        current, baseline = results.get(key, {}), base.get(key, {})
        for fields, reason in ((PIXEL_DISTANCES, "no valid pixels"),
                               (WINDOW_MAXIMA, "no valid unclipped windows")):
            groups = {}
            for field in fields:
                sources = [name for name, row in (("current", current), ("baseline", baseline))
                           if field in row and row[field] is None]
                if sources:
                    groups.setdefault(" and ".join(sources), []).append(field)
            for sources, missing in groups.items():
                warnings.append(f"{pid}/{edit} ({sources}): missing {', '.join(missing)} ({reason})")
    return warnings


def parity(summary):
    """RAWmakase's parity bar for one photo x edit (report only)."""
    worst, med = summary.get("worst_window"), summary.get("median")
    return (worst is not None and worst <= PARITY_REGION and med is not None and med <= PARITY_MEDIAN
            and summary["clip_pp"] <= PARITY_CLIP_PCT)


def active_holdout(photos):
    """The first holdout batch not yet scored (holdout-log.tsv), or None when every batch is used."""
    used = {r["batch"] for r in read_tsv(HOLDOUT_LOG)} if HOLDOUT_LOG.exists() else set()
    batches = sorted({p["split"] for p in photos.values() if p["split"].startswith("hold")},
                     key=lambda s: int(s[4:]))
    return next((b for b in batches if b not in used), None)
