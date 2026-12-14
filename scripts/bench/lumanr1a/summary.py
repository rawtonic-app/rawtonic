"""Export tabular results and per-file ceilings. Run after run.py."""

import json
import os
from pathlib import Path

import numpy as np
import pandas as pd
from run import c

s = Path(os.environ["XTDOT1N"])
files = s / "results"
tune = [r["id"] for r in json.loads((s / "nind_frames.json").read_text())]
variants = [
    "base",
    "d_3_0.2_0",
    "d_5_0.2_0.8",
    "d_7_0.1_0.8",
    "p_1.5_0.2_0",
    "p_2.5_0.2_0.8",
]


def transfer(name):
    # Recover modulation at the known chirp phase. Same crop for all.
    path = s / f"synth_moire_iso1600.def.{name}.tif"
    y = c.oklab(c.to_lin(c.load16(path)))[:510, :510, 0]
    r = np.hypot(*np.mgrid[-255:255, -255:255])
    k = 0.45 / 240
    phase = np.pi * k * r * r
    result = {}
    for f in (0.05, 0.15, 0.25, 0.35):
        window = abs(k * r - f) < 0.02
        x = np.stack([np.ones_like(r), np.cos(phase), np.sin(phase)], axis=-1)
        a = np.linalg.lstsq(x[window], y[window], rcond=None)[0]
        result[f"m{f}"] = float(np.hypot(*a[1:]))
    return result


def table(rows, name):
    data = pd.DataFrame(rows)
    data.to_csv(s / (name + ".tsv"), sep="\t", index=False, float_format="%.7g")
    return data


if __name__ == "__main__":
    guards = table(
        [
            dict(
                **json.loads((files / f"{name}.guard.json").read_text()),
                **transfer(name),
            )
            for name in variants
        ],
        "controls",
    )
    print(
        guards[
            ["name", "dim", "wide", "drop", "line", "m0.05", "m0.15", "m0.25", "m0.35"]
        ]
        .round(3)
        .to_string(index=False)
    )
    rows = []
    for file in sorted(files.glob("*.def.json")):
        row = json.loads(file.read_text())
        row["set"] = "tune" if row["pid"] in tune else "blind"
        row["ringa"] = max(row["ring"], row["nL"])
        rows.append(row)
    blind = [r["id"] for r in json.loads((s / "blind_frames.json").read_text())]
    expected = {(pid, v) for pid in tune for v in variants}
    expected.update(
        (pid, v) for pid in blind for v in ("base", "d_5_0.2_0.8", "p_2.5_0.2_0.8")
    )
    actual = {(r["pid"], r["name"]) for r in rows}
    if actual != expected or len(rows) != len(expected):
        raise ValueError(f"Missing or unexpected measurements: {expected ^ actual}")
    data = table(rows, "scores")
    keys = ["ringa", "nL", "sF", "sFd", "mottle", "sC", "nC", "spk", "pts", "fpts"]
    print(data.groupby(["set", "name"])[keys].median().round(3).to_string())
    print(
        data.groupby(["set", "kind", "name"])[["pts", "fpts"]]
        .median()
        .round(2)
        .to_string()
    )
    t = data[data.set == "tune"]
    for prefix in ["d", "p", ("d", "p")]:
        choices = t[t.name.str.startswith(prefix)]
        for key in ["ringa", "fpts"]:
            opt = choices.loc[choices.groupby("pid")[key].idxmin()]
            print(prefix, key, len(opt), opt[keys].median().round(3).to_dict())
        base = t[t.name == "base"].set_index("pid")
        candidates = choices.join(
            base[["nL", "mottle", "sF", "fpts"]], on="pid", rsuffix="_base"
        )
        distance = np.hypot(
            np.log(candidates.nL / candidates.nL_base),
            np.log(candidates.mottle / candidates.mottle_base),
        )
        close = candidates.loc[distance.groupby(candidates.pid).idxmin()]
        print(prefix, "nearest grain", close[keys].median().round(3).to_dict())
        constrained = candidates[
            ((candidates.nL - candidates.nL_base).abs() <= 0.1)
            & (candidates.sF >= 0.99 * candidates.sF_base)
            & (candidates.fpts <= candidates.fpts_base)
        ]
        print(
            prefix,
            "within 0.1 nL and 1% sF with no extra false dots",
            constrained.pid.nunique(),
            "of",
            len(base),
        )
