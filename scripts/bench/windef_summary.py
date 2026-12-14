"""Study-only diagnostics for uncompressed, uncropped RGB16 exports.
Use from checkout root. See --help. No intermediate photo data is written.
"""

from argparse import ArgumentParser

import numpy as np
import tifffile
from output_precision import cpu, excess, lab
from windef_warp import parse, warp


def de(a, b):
    return np.linalg.norm(lab(a) - lab(b), axis=1)


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("local")
    parser.add_argument("remote")
    parser.add_argument("variants", nargs="*")
    parser.add_argument("--source", help="raw f32 RGB from WINDEF_DUMP")
    parser.add_argument("--log", help="--stage display log of the local render")
    parser.add_argument("--count", type=int, default=200)
    args = parser.parse_args()

    def read(name):
        t = tifffile.memmap(name, mode="r")
        assert t.dtype == np.uint16 and t.ndim == 3 and t.shape[2] == 3
        return t

    a, b = read(args.local), read(args.remote)
    assert a.shape == b.shape
    peak = abs(a.astype(np.int32) - b).max(2)
    k = args.count
    assert 0 < k <= peak.size
    indices = np.argpartition(peak.ravel(), -k)[-k:]
    y, x = np.unravel_index(indices, peak.shape)
    if not args.log:
        print(" ".join(f"{i},{j}" for i, j in zip(x, y)))
        return
    p, table, trace = parse(args.log)
    assert (p.height, p.width) == a.shape[:2]
    m = np.memmap(args.source, mode="r", dtype="f", shape=a.shape)
    pts = list(zip(x.tolist(), y.tolist()))
    g = np.array(
        [abs(warp(m, p, table, *point)[0] - trace[point]["0"]) for point in pts]
    )
    print("absolute warp error max/median", g.max(axis=0), np.median(g, axis=0))
    f = cpu(np.array([trace[point]["out"] for point in pts]))
    print(
        "eased",
        np.any(f[:, 1] != f[:, 0], axis=1).sum(),
        "outside after easing",
        sum(excess(f[:, 1]) > 0),
    )
    for name, image in ((args.local, a), (args.remote, b)):
        pixels = image[y, x] / 65535.0
        v = de(pixels, f[:, 2])
        print(
            name,
            "dE76 against local f64 output: max",
            v.max(),
            "mean",
            v.mean(),
            "max abs codes",
            abs(pixels - f[:, 2]).max() * 65535,
        )
    for threshold in (8192, 4096, 256):
        y, x = np.where(peak > threshold)
        if len(y) == 0:
            continue
        remote = b[y, x] / 65535.0
        v = de(a[y, x] / 65535.0, remote)
        best = v.copy()
        print(
            ">",
            threshold,
            len(y),
            "mean signed codes",
            np.mean(a[y, x].astype(float) - b[y, x], axis=0),
        )
        for name in args.variants:
            other = read(name)
            assert a.shape == other.shape
            e = de(other[y, x] / 65535.0, remote)
            print(
                name,
                "residual under 10%, 50%",
                (e < v * 0.1).sum(),
                (e < v * 0.5).sum(),
            )
            best = np.minimum(best, e)
        print(
            "per-pixel best, diagnostic only",
            (best < v * 0.1).sum(),
            (best < v * 0.5).sum(),
        )


if __name__ == "__main__":
    main()
