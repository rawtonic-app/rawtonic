# SPDX-License-Identifier: AGPL-3.0-or-later
"""Measure the same flat patches in stock, signed and Camera Raw renders."""
import argparse
import json
from pathlib import Path
import sys

import cv2
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / 'scripts/photo-gate'))
from measure import de2000, f32, maps, register, to_lab, warp

TILE = 24
BANDS = [(0, 2), (2, 5), (5, 10), (10, 20)]


def read(path):
    image = cv2.imread(str(path), cv2.IMREAD_UNCHANGED)
    if image is None or image.dtype != np.uint16 or image.shape[-1] < 3:
        raise ValueError(f'Expected a 16-bit RGB image at {path}')
    return image[..., 2::-1].copy()


def small(image):
    h, w = image.shape[:2]
    ratio = min(1, 1200 / max(h, w))
    return cv2.resize(image, (round(w * ratio), round(h * ratio)), interpolation=cv2.INTER_AREA)


def color(test, ref):
    a, b = test.mean(axis=(0, 1)), ref.mean(axis=(0, 1))
    return {'Lab': a.tolist(), 'cr_Lab': b.tolist(),
            'dE': float(de2000(a, b)),
            'chromatic_dE': float(de2000(a, np.array([a[0], *b[1:]])))}


def noise(lab):
    light = lab[..., 0]
    kernel = np.ones((3, 3), np.uint8)
    kernel[1, 1] = 0
    residual = lab - cv2.GaussianBlur(lab, (0, 0), 2)
    points = (light - cv2.dilate(light, kernel))[3:-3, 3:-3] > 1.5
    return {'nL': float(residual[3:-3, 3:-3, 0].std()),
            'nC': float(np.sqrt((residual[3:-3, 3:-3, 1:] ** 2).sum(axis=-1).mean())),
            'dots_Mpx': float(points.mean() * 1e6)}


def flat_patches(ref, valid):
    h, w = ref.shape[:2]
    smooth = cv2.GaussianBlur(ref[..., 0], (0, 0), 2)
    for y in range(TILE, h - TILE, TILE):
        for x in range(TILE, w - TILE, TILE):
            ys, xs = slice(y, y + TILE), slice(x, x + TILE)
            if not valid[ys, xs].all():
                continue
            l = smooth[ys, xs]
            lo, hi = np.percentile(l, [10, 90])
            a, b = ref[ys, xs, 1:].mean(axis=(0, 1))
            if hi - lo <= 2 and np.hypot(a, b) <= 5:
                for index, (low, high) in enumerate(BANDS):
                    if low <= l.mean() < high:
                        yield index, ys, xs
                        break


def metrics(stock_path, signed_path, ref_path):
    stock, signed = read(stock_path), read(signed_path)
    if stock.shape != signed.shape:
        raise ValueError(f'Different render dimensions for {stock_path.stem}')
    stock_small, ref_small = small(stock), small(read(ref_path))
    registration = register(stock_small, ref_small)
    if registration['quality'] < 0.65:
        return {'registration': registration['quality'], 'patches': []}
    mx, my, valid = maps(registration)
    ref = to_lab(f32(ref_small))
    stock_w = to_lab(warp(stock_small, mx, my))
    signed_w = to_lab(warp(small(signed), mx, my))
    sy, sx = np.array(stock.shape[:2]) / stock_small.shape[:2]
    patches = []
    for band, ys, xs in flat_patches(ref, valid):
        cy, cx = ys.start + TILE // 2, xs.start + TILE // 2
        y = round(my[cy, cx] * sy)
        x = round(mx[cy, cx] * sx)
        a = stock[y-24:y+24, x-24:x+24]
        b = signed[y-24:y+24, x-24:x+24]
        if min(a.shape[:2]) < 48:
            continue
        patches.append({'band': band, 'x': xs.start, 'y': ys.start,
                        'stock': color(stock_w[ys, xs], ref[ys, xs]) | noise(to_lab(f32(a))),
                        'signed': color(signed_w[ys, xs], ref[ys, xs]) | noise(to_lab(f32(b)))})
    return {'registration': registration['quality'], 'patches': patches}


def synthetic(stock_dir, signed_dir):
    result = []
    clean = to_lab(f32(read(stock_dir / 'synth-clean.tif')))
    stock = to_lab(f32(read(stock_dir / 'synth-noisy.tif')))
    signed = to_lab(f32(read(signed_dir / 'synth-noisy.tif')))
    if stock.shape != signed.shape or stock.shape != clean.shape:
        raise ValueError('Synthetic chart changed size')
    step = clean.shape[0] // 8
    for band in range(8):
        select = np.s_[band * step + 24:(band + 1) * step - 24, 48:-48]
        result.append({'band': band,
                       'stock': color(stock[select], clean[select]) | noise(stock[select]),
                       'signed': color(signed[select], clean[select]) | noise(signed[select])})
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('scratch', type=Path)
    args = parser.parse_args()
    stock_dir, signed_dir = args.scratch / 'stock', args.scratch / 'signed'
    cv2.setNumThreads(2)
    for ref_path in sorted((args.scratch / 'refs').glob('*.png')):
        stock_path, signed_path = [d / (ref_path.stem + '.tif') for d in (stock_dir, signed_dir)]
        print(json.dumps({'id': ref_path.stem} | metrics(stock_path, signed_path, ref_path)), flush=True)
    print(json.dumps({'id': 'synthetic', 'patches': synthetic(stock_dir, signed_dir)}))
