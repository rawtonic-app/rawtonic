"""Compare entire 16-bit sRGB TIFFs, with the WINDEF1 subsample for context.
Use: python scripts/bench/compare_output_precision.py a.tif b.tif
"""

import sys

import numpy as np
import tifffile
from output_precision import lab


def compare(path_a, path_b):
    a, b = (tifffile.imread(path)[..., :3] for path in (path_a, path_b))
    assert a.shape == b.shape and a.dtype == b.dtype == np.uint16
    print(path_a, path_b, a.shape)
    delta = np.empty(a.shape[:2], dtype=np.float32)
    peak = np.empty_like(delta, dtype=np.uint16)
    for start in range(0, len(a), 64):
        band = slice(start, start + 64)
        u, v = a[band], b[band]
        peak[band] = abs(u.astype(np.int32) - v).max(2)
        lab_a, lab_b = (lab(x.reshape(-1, 3) / 65535.0) for x in (u, v))
        delta[band] = np.linalg.norm(lab_a - lab_b, axis=1).reshape(u.shape[:2])
    print("max codes", peak.max())
    for limit in (0, 1, 16, 256, 1024, 4096, 8192):
        n = np.count_nonzero(peak > limit)
        print(">", limit, n, n * 100 / peak.size, "%")
    for part in (delta, delta[::4, ::4]):
        print(
            "dE76",
            part.size,
            "mean",
            part.mean(dtype=float),
            "p99",
            np.percentile(part, 99),
            "max",
            part.max(),
            ">1",
            np.count_nonzero(part > 1),
            ">5",
            np.count_nonzero(part > 5),
        )
    ys, xs = np.nonzero((peak > 8192) | (delta > 5))
    worst = np.argsort(-delta[ys, xs])[:40]
    print("top points", len(worst), "of", len(xs))
    for x, y in zip(xs[worst], ys[worst]):
        print(x, y, a[y, x], b[y, x], delta[y, x], peak[y, x])
    for k in (delta, peak):
        y, x = np.unravel_index(k.argmax(), k.shape)
        print("max at", x, y, a[y, x], b[y, x], delta[y, x], peak[y, x])
    return peak, delta


if __name__ == "__main__":
    compare(*sys.argv[1:])
