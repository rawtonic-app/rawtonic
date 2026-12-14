"""DET100 and XTRANS1 measurements on native pixels, Oklab × 100."""
import cv2
import numpy as np

cv2.setNumThreads(3)


def load(path):
    im = cv2.imread(str(path), cv2.IMREAD_UNCHANGED)
    if im is None or im.dtype != np.uint16 or im.ndim != 3 or im.shape[2] < 3:
        raise ValueError(f"expected 16-bit RGB: {path}")
    return to_lin(im[..., 2::-1].astype(np.float32) / 65535)


def to_lin(x):
    return np.where(x <= 0.04045, x / 12.92, ((x + 0.055) / 1.055) ** 2.4).astype(np.float32)


def oklab(lin):
    """Linear sRGB -> Oklab x100 (L 0..100)."""
    M1 = np.array([[0.4122214708, 0.5363325363, 0.0514459929],
                   [0.2119034982, 0.6806995451, 0.1073969566],
                   [0.0883024619, 0.2817188376, 0.6299787005]], np.float32)
    M2 = np.array([[0.2104542553, 0.7936177850, -0.0040720468],
                   [1.9779984951, -2.4285922050, 0.4505937099],
                   [0.0259040371, 0.7827717662, -0.8086757660]], np.float32)
    l, m, s = (lin[..., 0] * M1[i, 0] + lin[..., 1] * M1[i, 1] + lin[..., 2] * M1[i, 2] for i in range(3))
    l, m, s = (np.cbrt(np.maximum(v, 0)) for v in (l, m, s))
    return np.stack([(l * M2[i, 0] + m * M2[i, 1] + s * M2[i, 2]) * 100.0 for i in range(3)], -1).astype(np.float32)


def blur(x, s):
    return cv2.GaussianBlur(x, (0, 0), s) if s > 0 else x


def band(x, lo, hi):
    return blur(x, lo) - blur(x, hi)


def gain_match(N, G):
    nb, gb = blur(N, 8), blur(G, 8)
    y = gb.mean(axis=2)
    m = (y > 0.02) & (y < 0.7) & (nb.max(axis=2) < 0.95)
    g = np.array([(nb[..., k][m] * gb[..., k][m]).sum() / max((gb[..., k][m] ** 2).sum(), 1e-9) for k in range(3)],
                 np.float32)
    return N / g, g


def shift_img(img, dx, dy):
    m = np.float32([[1, 0, dx], [0, 1, dy]])
    return cv2.warpAffine(img, m, (img.shape[1], img.shape[0]), flags=cv2.INTER_LANCZOS4, borderMode=cv2.BORDER_REFLECT)


def dilate(edge, radius):
    width = radius * 2 + 1
    return cv2.dilate(edge, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (width, width))) > 0


def masks(G):
    L = G[..., 0]
    h, w = L.shape
    b = np.zeros_like(L, bool)
    mm = max(h, w) // 20
    b[mm:-mm, mm:-mm] = True
    lit = b & (L > 5) & (L < 97)
    e = cv2.boxFilter(band(L, 0.7, 4) ** 2, -1, (15, 15))
    flat = lit & (L > 20) & (L < 90) & (e <= np.percentile(e[lit], 25))
    tex = lit & (e >= np.percentile(e[lit], 90))
    g = np.hypot(cv2.Sobel(blur(L, 1.5), cv2.CV_32F, 1, 0), cv2.Sobel(blur(L, 1.5), cv2.CV_32F, 0, 1))
    edge = (lit & (g >= np.percentile(g[lit], 98))).astype(np.uint8)
    ring = lit & dilate(edge, 4) & ~dilate(edge, 1)
    ca, cb = blur(G[..., 1], 1.5), blur(G[..., 2], 1.5)
    cg = np.hypot(cv2.Sobel(ca, cv2.CV_32F, 1, 0), cv2.Sobel(ca, cv2.CV_32F, 0, 1)) + \
        np.hypot(cv2.Sobel(cb, cv2.CV_32F, 1, 0), cv2.Sobel(cb, cv2.CV_32F, 0, 1))
    cedge = lit & (cg >= np.percentile(cg[lit], 98))
    # fine dark detail: dark pixels of the clean frame with the top 25 % texture energy among dark pixels.
    dk = b & (L > 5) & (L < 35)
    dtex = dk & (e >= np.percentile(e[dk], 75)) if dk.sum() > 1000 else np.zeros_like(dk)
    return dict(flat=flat, tex=tex, ring=ring, cedge=cedge, dtex=dtex)


def rms(x, m):
    return float(np.sqrt(np.mean(x[m] ** 2))) if m.any() else float("nan")


def slope(n, g, m):
    return float((n[m] * g[m]).sum() / max((g[m] ** 2).sum(), 1e-9))


def metrics(N, G, mk):
    D = N - G
    o = {"nL": rms(band(D[..., 0], 0.7, 8), mk["flat"])}
    dab = [band(D[..., k], 0.7, 32) for k in (1, 2)]
    o["nC"] = float(np.hypot(rms(dab[0], mk["flat"]), rms(dab[1], mk["flat"])))
    dab = [band(D[..., k], 4, 32) for k in (1, 2)]
    o["nClo"] = float(np.hypot(rms(dab[0], mk["flat"]), rms(dab[1], mk["flat"])))
    o["sF"] = slope(band(N[..., 0], 0.7, 2), band(G[..., 0], 0.7, 2), mk["tex"])
    nb = np.concatenate([band(N[..., k], 1, 4)[mk["cedge"]] for k in (1, 2)])
    gb = np.concatenate([band(G[..., k], 1, 4)[mk["cedge"]] for k in (1, 2)])
    o["sC"] = float((nb * gb).sum() / max((gb ** 2).sum(), 1e-9))
    o["ring"] = rms(band(D[..., 0], 0.7, 8), mk["ring"])
    o["sFd"] = slope(band(N[..., 0], 0.7, 2), band(G[..., 0], 0.7, 2), mk["dtex"]) if mk["dtex"].any() else float("nan")
    return o


def residual(L):
    q = np.clip(L / 100 * 65535, 0, 65535).astype(np.uint16)
    med = cv2.medianBlur(q, 5).astype(np.float32) / 65535 * 100
    med = cv2.medianBlur(np.clip(med / 100 * 65535, 0, 65535).astype(np.uint16), 5).astype(np.float32) / 65535 * 100
    r = L - med
    s = 1.4826 * cv2.boxFilter(np.abs(r), -1, (31, 31))
    return r, s


def points(L):
    r, s = residual(L)
    _, _, stats, centers = cv2.connectedComponentsWithStats((r > np.maximum(6*s, 6)).astype(np.uint8))
    return centers[1:][(stats[1:, 4] <= 9) & (stats[1:, 2] <= 4) & (stats[1:, 3] <= 4)]


def false_mp(L, clean):
    # Same Chebyshev radius as XTRANS1. Keep subpixel centroids, avoid a scipy dependency.
    cells = {}
    for x, y in points(clean):
        cells.setdefault((int(x//4), int(y//4)), []).append((x, y))
    false = 0
    for x, y in points(L):
        i, j = int(x//4), int(y//4)
        if not any(abs(x-u) <= 3 and abs(y-v) <= 3
                   for a in range(i-1, i+2) for b in range(j-1, j+2)
                   for u, v in cells.get((a, b), ())):
            false += 1
    return false * 1e6 / L.size


def pair(frame, clean, shift):
    if frame.shape != clean.shape:
        raise ValueError("detail pair geometry changed")
    G = oklab(np.maximum(shift_img(clean, *shift), 0))
    dots = false_mp(oklab(frame)[..., 0], G[..., 0])
    matched, gains = gain_match(frame, clean)
    if not np.all(gains > 0):
        raise ValueError("invalid gain match")
    return dict(metrics(oklab(matched), G, masks(G)), false_mp=dots)


def lights(frame, root, label):
    L = oklab(load(root / "c269-off.tif"))[..., 0]
    r, _ = residual(L)
    _, _, stats, _ = cv2.connectedComponentsWithStats(((L > 75) & (r > 20)).astype(np.uint8))
    base = L if label == "off" else oklab(load(root / "c269-def.tif"))[..., 0]
    now = oklab(frame)[..., 0]
    if now.shape != L.shape or base.shape != L.shape:
        raise ValueError("lights geometry changed")
    boxes = stats[1:][stats[1:, 4] <= 16]
    if not len(boxes):
        raise ValueError("no light peaks")
    lost = sum(now[y:y+h, x:x+w].max() < base[y:y+h, x:x+w].max() - 2 for x, y, w, h, _ in boxes)
    return dict(lost=int(lost))


def background_delta(L):
    bg = cv2.medianBlur(np.clip(L * 2.5, 0, 255).astype(np.uint8), 15)
    return L - bg.astype(np.float32) / 2.5


def stars(frame, ref):
    if frame.shape != ref.shape:
        raise ValueError("star geometry changed")
    L = oklab(ref)[..., 0]
    r, s = residual(L)
    _, labels, stats, _ = cv2.connectedComponentsWithStats((r > np.maximum(6*s, 4)).astype(np.uint8))
    trail = (labels > 0) & (stats[labels, 4] >= 12)
    h, w = np.array(L.shape) // 20
    trail[:h] = trail[-h:] = False
    trail[:, :w] = trail[:, -w:] = False
    bright = (trail & (background_delta(L) > 15)).astype(np.uint8)
    rim = dilate(bright, 4) & ~dilate(bright, 1) & ~trail
    if not rim.any():
        raise ValueError("no bright trails")
    lab = oklab(frame)
    y = lab[..., 0]
    return dict(trail=float(residual(y)[0][trail].mean()),
                fringe=float((np.hypot(lab[..., 1][trail], lab[..., 2][trail]) > 8).mean()),
                rim_p2=float(np.percentile(background_delta(y)[rim], 2)))
