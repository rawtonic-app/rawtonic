"""Replay an embedded-lens warp in f64 at the interior points from windef_trace.
Arguments: linear source dump, instrumented CLI log. NumPy, no ICC conversion.
"""

import json
import re
import sys
from pathlib import Path
from types import SimpleNamespace

import numpy as np


def parse(log):
    text = Path(log).read_text(encoding="utf-8")
    info, table = re.search(r"PARAM Params (\{.*?\}) (\[.*?\])", text).groups()
    p = SimpleNamespace(**json.loads(re.sub(r"(\w+):", r'"\1":', info)))
    traces = {}
    for x, y, stage, rgb in re.findall(r"TRACE (\d+) (\d+) (\w+) (\[.*?\])", text):
        traces.setdefault((int(x), int(y)), {})[stage] = np.array(
            json.loads(rgb), dtype="f"
        ).astype(float)
    return p, np.array(json.loads(table)), traces


def cubic(t):
    return (
        np.array(
            [
                -(t**3) + 2 * t * t - t,
                3 * t**3 - 5 * t * t + 2,
                -3 * t**3 + 4 * t * t + t,
                t**3 - t * t,
            ]
        )
        / 2
    )


def sample(image, xy, channel, negative):
    x, y = xy
    ix, iy = int(x), int(y)
    assert 1 <= x < image.shape[1] - 2 and 1 <= y < image.shape[0] - 2
    cells = image[iy - 1 : iy + 3, ix - 1 : ix + 3, channel]
    result = cubic(y - iy) @ cells @ cubic(x - ix)
    return max(result, min(0, cells.min()) if negative else 0)


def warp(image, p, table, x, y):
    # Parse Rust's shortest round-tripping decimal f32s, then compute in f64.
    p = SimpleNamespace(
        **{
            k: np.float32(v).astype(float) if isinstance(v, (float, list)) else v
            for k, v in vars(p).items()
        }
    )
    table = table.astype("f").astype(float)
    flags = p.flags
    assert flags & ~(1 | 2 | 4 | 32 | 64 | 128 | 2048 | 8192) == 0, flags
    center = np.array([p.cx, p.cy])
    lens = np.array([p.lcx, p.lcy]) if flags & 2048 else center
    pos = p.origin + p.step_x * x + p.step_y * y
    s = pos[:2] / pos[2]
    if p.auto_crop_scale > 1:
        s = lens + (s - lens) / p.auto_crop_scale
    r = np.linalg.norm(s - lens) / p.hd
    if flags & 1 and r * p.hd > 1e-6:
        if flags & 4:
            n = p.table_len
            u = r / p.table_step
            i = int(u)
            if i >= n - 1:
                factor = table[n - 1] + p.table_end_slope * (r - (n - 1) * p.table_step)
            else:
                t = u - i
                factor = (
                    (2 * t**3 - 3 * t**2 + 1) * table[i]
                    + (t**3 - 2 * t**2 + t) * table[i + n]
                    + (-2 * t**3 + 3 * t**2) * table[i + 1]
                    + (t**3 - t**2) * table[i + n + 1]
                )
        elif flags & 2:
            factor = 1 + p.k1 * (r**3 - 1) + p.k2 * (r**2 - 1) + p.k3 * (r - 1)
        else:
            factor = 1 + p.k1 * r**2 + p.k2 * r**4 + p.k3 * r**6
        s = lens + (s - lens) * (1 + (factor - 1) * p.lens_dist_amt)
    positions = np.tile(s, (3, 1))
    if flags & 32:
        radius = np.linalg.norm(s - center) * np.sqrt(p.inv_hd2)
        for c, v, a, b in [(0, p.vr, p.vr1, p.vr2), (2, p.vb, p.vb1, p.vb2)]:
            positions[c] = center + (s - center) * (v + a * radius + b * radius**2)
    result = np.array([sample(image, positions[k], k, flags & 128) for k in range(3)])
    if flags & 64:
        r = np.linalg.norm(s - center) / p.hd
        den = 1 + p.vk1 * r**2 + p.vk2 * r**4 + p.vk3 * r**6
        if den > 1e-6:
            result *= 1 + (1 / den - 1) * p.lens_vig_amt
    return result, positions


if __name__ == "__main__":
    p, table, traces = parse(sys.argv[2])
    image = np.memmap(sys.argv[1], mode="r", dtype="f", shape=(p.height, p.width, 3))
    for (x, y), trace in traces.items():
        rgb, pos = warp(image, p, table, x, y)
        print(
            x,
            y,
            "decoded",
            image[y, x],
            "source B xy",
            pos[2],
            "warp64",
            rgb,
            "GPU",
            trace["0"],
            "diff",
            rgb - trace["0"],
        )
