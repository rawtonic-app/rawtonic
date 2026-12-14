"""Series steadiness on fixed anchor pixels (notes: SERIES1A/B). No Camera Raw inputs."""
import hashlib
import json
import subprocess
import time

import logic

BASELINE = logic.HERE / "baseline-series.json"
# Private fixture directory, named as in notes scripts/reference/series1b/SHA256SUMS.
GROUPS = [
    ("car2.nef", "car1.nef", "car0.nef"),
    ("p580.NEF", "p58-1.NEF", "p581.NEF"),
    ("n00.dng", "n01.dng", "n02.dng"),
    ("d00.dng", "d01.dng", "d02.dng"),
    ("d10.dng", "d11.dng", "d12.dng"),
]
SET_SHA = "81ef308798ef5ca78dcafa8dc494e204344c8b7e91af532511693bbde288cc26"
EDITS = {"def": {}, "sh+100": {"shadows": 100}, "hl-100": {"highlights": -100},
         "exph": {"exposure": 2, "highlights": -100}, "dh-50": {"dehaze": -50},
         "nr": {"lumaNoiseReduction": 75, "sharpness": 0}}
PROBES = ["left", "right", "top", "bottom", "-1", "-0.3", "+0.3", "+1"]


def needed(src, base):
    # Compare the working tree (including uncommitted edits) with the last
    # series bless, not just HEAD's parent. Unknown history must not skip it.
    # Whole crates on the decode and render path (a decoder change such as
    # highlight reconstruction moves both the anchor pixels and the measures),
    # and the gate's own scoring code.
    files = ["crates/runtime", "crates/recipe", "crates/rawdecode", "crates/engine", "crates/gpu", "third_party/rawler",
             "crates/cli/src/decode_measures.rs", "Cargo.lock", "scripts/photo-gate/series.py",
             "scripts/photo-gate/measure.py", "scripts/photo-gate/logic.py", logic.NEW_EDIT_RECIPE]
    return subprocess.run(["git", "diff", "--quiet", base, "--", *files], cwd=src).returncode != 0


def check_inputs(root):
    sums = hashlib.sha256()
    for name in sorted(name for group in GROUPS for name in group):
        with (root / name).open("rb") as f:
            digest = hashlib.file_digest(f, "sha256").hexdigest()
        sums.update(f"{digest}  {name}\n".encode())
    if sums.hexdigest() != SET_SHA:
        raise ValueError("series RAW checksums differ from the frozen set")


def verify_own(key, direct, replay):
    if replay != direct:
        raise ValueError(f"{key}: own measures changed rendered bytes")


def tiles(frame, w, h):
    import measure
    import numpy as np
    rgb = np.frombuffer(frame, np.uint16).reshape(h, w, 4)[..., :3]
    lab = measure.to_lab(measure.f32(rgb))
    rows, cols = (8, 12) if w >= h else (12, 8)
    # Tile boundaries at round(i*h/rows) and round(i*w/cols), not fixed tile
    # sizes: the whole frame contributes, so a change confined to the bottom or
    # right edge still moves a tile (SERTILE1). Each tile is its own rectangle.
    yb = np.rint(np.linspace(0, h, rows + 1)).astype(int)
    xb = np.rint(np.linspace(0, w, cols + 1)).astype(int)
    return np.array([[lab[yb[i]:yb[i + 1], xb[j]:xb[j + 1]].mean(axis=(0, 1))
                      for j in range(cols)] for i in range(rows)])


def score(proc, group, recipe):
    import numpy as np
    anchor, *neighbours = group

    def send(**request):
        proc.stdin.write(json.dumps(request).encode() + b"\n")
        proc.stdin.flush()

    send(anchor=str(anchor), neighbours=list(map(str, neighbours)), recipe=recipe)
    w, h, measures = json.loads(proc.stdout.readline())
    labels = PROBES + [p.stem for p in neighbours]
    if len(measures) != 1 + len(labels):
        raise ValueError("incomplete series measures")
    send(measures=measures, edits=[recipe | edit for edit in EDITS.values()])

    def read():
        frame = proc.stdout.read(w*h*8)
        if len(frame) != w*h*8:
            raise ValueError(f"incomplete frame for {anchor.name}")
        return frame

    scores = {}
    for edit in EDITS:
        key = f"{anchor.stem}/{edit}"
        direct = read()
        verify_own(key, direct, read())
        own = tiles(direct, w, h)
        for label in labels:
            other = read()
            # Absolute L* shift of each tile mean. No registration, identical pixels.
            delta = np.abs(tiles(other, w, h)[..., 0] - own[..., 0]) if other != direct else np.zeros(1)
            scores[f"{key}/{label}"] = [round(float(v), 2) for v in (np.percentile(delta, 95), delta.max())]
    return scores


def budgets(scores):
    """One ratchet per pair, edit and statistic. Keep the absolute misses visible."""
    for key, (p95, peak) in scores.items():
        prefix, label = key.rsplit("/", 1)
        full = label in ("-1", "+1") or label.startswith(("car", "p58"))
        yield key + "/p95", p95, 2 if full else 1
        yield key + "/max", peak, 2
        if label in ("-0.3", "+0.3"):
            large = scores[prefix + "/" + label[0] + "1"][0]
            # As in SERIES1A, ignore ratios below one perceptible unit.
            yield key + "/step", max(0, round(p95 - 0.6 * large, 3)) if large >= 1 else 0, 0


def decide(scores, base):
    if scores.keys() != base.keys():
        raise ValueError("series baseline has a different set of comparisons")
    old = {key: v for key, v, _ in budgets(base)}
    failures, misses = [], 0
    for key, value, limit in budgets(scores):
        misses += value > limit
        if round(value - old[key], 3) > 0.10:
            failures.append(f"ser {key}: {old[key]} → {value} L* (target ≤ {limit})")
    return failures, misses


def run(refs, cli, src, commit, bless=False):
    start = time.monotonic()
    root = refs / "series"
    check_inputs(root)
    recipe = logic.gate_recipe(src)
    scores = {}
    with subprocess.Popen([cli, "--decode-measures"], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        for group in GROUPS:
            scores.update(score(proc, [root / name for name in group], recipe))
    if proc.returncode:
        raise ValueError(f"series CLI exited with {proc.returncode}")
    result = {"commit": commit, "scores": scores}
    payload = json.dumps(result, indent=1, allow_nan=False) + "\n"
    report = refs / "runs" / f"ser-{commit[:10]}-{time.time_ns()}.json"
    report.parent.mkdir(parents=True, exist_ok=True)
    report.write_text(payload)
    if BASELINE.exists():
        base = json.loads(BASELINE.read_text())["scores"]
    elif bless:
        base = scores
    else:
        raise ValueError("missing baseline-series.json, run --series --bless on the reference host")
    failures, misses = decide(scores, base)
    summary = (f"ser: {len(scores)} pairs × edits, {misses} limits exceeded, {len(failures)} regressions, "
               f"{time.monotonic()-start:.1f} s; {report}")
    lines = [summary, "", "| edit | worst pair by p95 | ser (L* p95, baseline → now) | max on that pair |",
             "|---|---|---|---|"]
    for edit in EDITS:
        worst = max((k for k in scores if k.split("/")[1] == edit), key=lambda k: scores[k][0])
        lines.append(f"| {edit} | {worst} | {base[worst][0]} → {scores[worst][0]} | {scores[worst][1]} |")
    summary = "\n".join(lines)
    print(summary, flush=True)
    if bless:
        tmp = BASELINE.with_name(BASELINE.name + ".tmp")
        tmp.write_text(payload)
        tmp.replace(BASELINE)
    return failures, summary
