"""Measure GPU exports in a fresh scratch directory. See README."""

import json
import os
import sys
import time
from pathlib import Path

import cv2
import numpy as np
import shader

s = Path(os.environ["XTDOT1N"])
sys.path.insert(
    0, str(Path(os.environ["RAWTONIC_NOTES"]) / "scripts/reference/xtrans1a")
)
import bench
import ceiling
from bench import c

bench.ns["CLI"] = s / "cli"
c.EDITS["sh0"] = {"sharpness": 0}
cv2.setNumThreads(2)


def render(raw, edit, name, ev=0, synthetic=False):
    out = s / f"{raw.stem}.{edit}.{name}.tif"
    if not out.exists():
        temp = s / f"temp{os.getpid()}.tif"
        wgsl = s / f"{os.getpid()}.wgsl"
        wgsl.write_text(shader.generate(name))
        os.environ["STUDY_WGSL"] = str(wgsl)
        bench.ns["render_tif"](str(raw), temp, edit, ev, disable_lens=synthetic)
        temp.rename(out)
    return c.to_lin(c.load16(out))


def paired(f, names, edits):
    pid = f["id"]
    raw = s / "raws" / f["noisy"]
    ev = c.NIND_EV.get(pid, 0)
    clean = render(s / "raws" / f["gt"], "off", "base")
    anchor = c.gain_match(render(raw, "sh0", "base", ev), clean)[0]
    dx, dy, resp = c.find_shift(c.oklab(anchor)[..., 0], c.oklab(clean)[..., 0])
    del anchor
    g = c.oklab(np.clip(c.shift_img(clean, dx, dy), 0, None))
    masks = c.nind_masks(g)
    xy = bench.coordinates(g)[0]
    r, _ = c.residual_points(g[..., 0])
    peaks = (r > np.maximum(6, 5 * cv2.boxFilter(np.abs(r), -1, (21, 21)))) & masks[
        "lit"
    ]
    for name in names:
        for edit in edits:
            path = s / "results" / f"{pid}.{name}.{edit}.json"
            if path.exists():
                continue
            t = time.monotonic()
            a = render(raw, edit, name, ev)
            lab = c.oklab(c.gain_match(a, clean)[0])
            if edit in ("sh0", "def"):
                d = lab[..., 0] - g[..., 0]
                mid = c.blur(d, 2)
                m = {"nL": c.rms(c.band(d, 0.7, 8), masks["flat"])}
                for key, mask, lo, hi in [
                    ("sF", "tex", 0.7, 2),
                    ("sM", "tex", 2, 4),
                    ("sFd", "dtex", 0.7, 2),
                ]:
                    m[key] = c.slope(
                        c.band(lab[..., 0], lo, hi),
                        c.band(g[..., 0], lo, hi),
                        masks[mask],
                    )
                chroma = masks["cedge"]

                def edges(img, chroma=chroma):
                    return np.concatenate(
                        [c.band(img[..., k], 1, 4)[chroma] for k in (1, 2)]
                    )

                u, v = edges(lab), edges(g)
                m["sC"] = float(u @ v / (v @ v))
                m["nC"] = float(
                    np.hypot(
                        *[
                            c.rms(
                                c.band(lab[..., k] - g[..., k], 0.7, 32), masks["flat"]
                            )
                            for k in (1, 2)
                        ]
                    )
                )
                m["ring"] = c.rms(c.band(d, 0.7, 8), masks["ring"])
                m["mottle"] = c.rms(mid - c.blur(d, 8), masks["flat"]) / c.rms(
                    d - mid, masks["flat"]
                )
            if edit == "def":
                stats, _ = bench.stats(c.oklab(a), xy)
                m.update(stats)
                rp, _ = c.residual_points(lab[..., 0])
                m["spk"] = c.slope(rp, r, peaks) if peaks.any() else None
            del a, lab
            row = dict(
                pid=pid,
                kind=f["kind"],
                name=name,
                edit=edit,
                dx=dx,
                dy=dy,
                resp=resp,
                **m,
            )
            path.write_text(json.dumps(row, default=float))
            print(
                pid,
                name,
                edit,
                round(time.monotonic() - t, 1),
                {
                    k: round(v, 3)
                    for k, v in m.items()
                    if k in ("ring", "sF", "sC", "nC", "nL", "mottle", "fpts", "spk")
                    and v is not None
                },
                flush=True,
            )


def controls(names):
    raw = s / "raws/gate/c269.raf"
    lights = ceiling.lights(c.oklab(render(raw, "off", "base"))[..., 0])
    for name in ["base"] + names:

        def synth(chart, name=name):
            return c.oklab(
                render(
                    s / "raws/synth" / f"synth_{chart}.dng", "def", name, synthetic=True
                )
            )[..., 0]

        stars, p = ceiling.stars(synth("stars_iso6400"))
        chart = synth("moire_iso1600")
        # Contrast transfer of 1 px horizontal lines against adjacent flat rows.
        rows = np.arange(550, 970, 24)
        line = np.mean(chart[rows, 40:470] - chart[rows + 5, 40:470])
        L = c.oklab(render(raw, "def", name))[..., 0]
        a = np.array([L[sl].max() for sl in lights])
        if name == "base":
            ref, peaks = a, p
        row = dict(
            name=name,
            **stars,
            line=float(line),
            lights=len(a),
            drop=int(sum(a < ref - 2)),
            dim=int(sum(p < peaks - 2)),
            wide=int(sum(p[100:] < peaks[100:] - 2)),
            worst=float((a - ref).min()),
        )
        print(row, flush=True)
        (s / "results" / f"{name}.guard.json").write_text(
            json.dumps(row, default=float)
        )


if __name__ == "__main__":
    split, edits, *names = sys.argv[1:]
    if split not in ("nind", "blind", "guard") or edits != "def":
        raise ValueError("Expected nind, blind or guard with def")
    if not names or any(
        not name.replace("_", "").replace(".", "").isalnum() or not name[0].isalpha()
        for name in names
    ):
        raise ValueError("Invalid shader variants")
    if split == "guard":
        controls(names)
    else:
        for f in json.loads((s / f"{split}_frames.json").read_text()):
            if not os.getenv("ONLY") or f["id"] in os.environ["ONLY"].split(","):
                paired(f, names, edits.split(","))
