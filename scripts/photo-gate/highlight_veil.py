"""Study only. Replay gate PNGs in L*, without changing a recipe or a baseline.

Pass the directory with Camera Raw <id>/*.png and the matching RT cache.
Optional --series takes the CRSER1 cr directory. Redirect stdout to a TSV.
--fresh measures existing def/hl-100 pairs only, including available C1
sRGB TIFFs. Pass fresh/refs, the RT renders and --fresh C1_DIRECTORY.
"""
import argparse
import csv
import hashlib
from pathlib import Path
import sys

import cv2
import numpy as np

import logic
import measure as m


def contrast(x, mask):
    """GATEC2A K and a finer scale, always sampled at the original mask."""
    values = {}
    for name, sigma, size in [('K', 1.5, 11), ('micro', .8, 5)]:
        y = cv2.GaussianBlur(x, (0, 0), sigma).astype(float)
        k = (size, size)
        var = cv2.blur(y*y, k) - cv2.blur(y, k)**2
        values[name] = np.sqrt(np.maximum(0, np.median(var[mask])))
    return values


def removal(x, radius, eps):
    """Self-guided filter. Keep the entire residual x - base unchanged."""
    size = (2*radius+1,)*2
    mean = cv2.blur(x, size)
    var = np.maximum(0, cv2.blur(x*x, size) - mean*mean)
    a = var / (var + eps**2)
    base = cv2.blur(a, size)*x + cv2.blur((1-a)*mean, size)
    t = np.clip((base - 40)/60, 0, 1)
    return t*t*(3-2*t)


def oracle(x, mask, drop, radius, eps):
    w = removal(x, radius, eps)
    # Exact solution for mean L* change. No clipping or detail attenuation
    # allowed to hide an impossible strength.
    scale = w[mask].mean()
    if scale <= 0 or drop < 0:
        raise ValueError('cannot match reference with a subtraction')
    return drop / scale, w


def checked(path, sha):
    if hashlib.sha256(path.read_bytes()).hexdigest() != sha:
        raise ValueError(f'checksum mismatch: {path.name}')
    return m.load16(path)


def lstar(im):
    return m.to_lab(m.f32(im))[..., 0].copy()


def score(pid, cr, target, rt, edit, valid, quality):
    mask = valid & (cr > 70)
    common = dict(id=pid, quality=quality, pixels=mask.sum())
    if mask.sum() < 64:
        yield dict(**common, app='insufficient')
        return
    prof = m.edge_profiles(cr, valid, m.halo_seed(pid))
    if prof is not None and not prof[0].size:
        prof = None
    drop = (cr-target)[mask].mean()
    for app, before, after in [('CR', cr, target), ('RT', rt, edit)]:
        initial = contrast(before, mask)
        yield dict(**common, app=app, drop=(before-after)[mask].mean(),
                   halo=m.halo90(prof, cr, after-before),
                   K0=initial['K'], micro0=initial['micro'],
                   **contrast(after, mask))
    if drop < 0:
        yield dict(**common, app='needs_lift', drop=drop)
        return
    for radius, eps in [(48, 10), (24, 10), (96, 10), (48, 5), (48, 20)]:
        amp, w = oracle(rt, mask, drop, radius, eps)
        out = rt - amp*w
        yield dict(**common, app=f'r{radius}e{eps}', amp=amp, negative=(valid & (out < 0)).sum(),
                   drop=(rt-out)[mask].mean(), halo=m.halo90(prof, cr, out-rt),
                   bright_error=(out-target)[mask].mean(), **contrast(out, mask))


def val(refs, renders):
    photos, edits = logic.load_set()
    bases = {(r['id'], r['name']): r['ref_sha256'] for r in logic.load_bases()}
    for e in edits:
        pid = e['id']
        if photos[pid]['split'] != 'val' or e['edit'] != 'hl-100':
            continue
        base = e['cr_base']
        cr = checked(refs/pid/(base+'.png'), bases[pid, base])
        target = checked(refs/pid/'hl-100.png', e['ref_sha256'])
        rt = m.load16(renders/pid/'def.png')
        edit = m.load16(renders/pid/'hl-100.png')
        reg = m.register(rt, cr)
        if reg['quality'] < m.REG_QUALITY_MIN:
            raise ValueError(f'poor registration: {pid}')
        u, v, valid = m.maps(reg)
        yield from score(pid, lstar(cr), lstar(target), m.to_lab(m.warp(rt, u, v))[..., 0],
                         m.to_lab(m.warp(edit, u, v))[..., 0], valid, reg['quality'])


def fresh(refs, renders, c1):
    """Descriptive measurements only. No trial operators on the holdout."""
    paths = [refs.parent/name for name in ('set.tsv', 'edits.tsv')]
    if tuple(hashlib.sha256(p.read_bytes()).hexdigest() for p in paths) != logic.FRESH_HASHES:
        raise ValueError('fresh manifest mismatch')
    photos, edits = logic.load_set(*paths)
    hashes = {(e['id'], e['edit']): e['ref_sha256'] for e in edits}
    for pid in photos:
        names = ('def', 'hl-100')
        cr = [checked(refs/pid/(n+'.png'), hashes[pid, n]) for n in names]
        ref = lstar(cr[0])
        valid = np.ones_like(ref, dtype=bool)
        pairs = [('CR', 1., ref, lstar(cr[1]))]
        for app, root, ext in [('RT', renders, '.png'), ('C1', c1, '.tif')]:
            files = [root/pid/(n+ext) for n in names]
            if app == 'C1' and not any(p.exists() for p in files):
                continue
            before, after = map(m.load16, files)
            reg = m.register(before, cr[0])
            if reg['quality'] < m.REG_QUALITY_MIN:
                raise ValueError(f'poor registration: {pid}/{app}')
            u, v, ok = m.maps(reg)
            valid &= ok
            pairs.append((app, reg['quality'], *(m.to_lab(m.warp(x, u, v))[..., 0]
                                                 for x in (before, after))))
        mask = valid & (ref > 70)
        for app, quality, before, after in pairs:
            row = dict(id=pid, app=app, quality=quality, pixels=mask.sum())
            if mask.sum() >= 64:
                initial = contrast(before, mask)
                row.update(drop=(before-after)[mask].mean(), K0=initial['K'],
                           micro0=initial['micro'], **contrast(after, mask))
            yield row


def series(root):
    """Proxy only. Swap the oracle gain on fixed anchor pixels of matched brackets."""
    sums = {root/path: sha for sha, path in
            (line.split() for line in (root/'MANIFEST.sha256').read_text().splitlines())}
    for group in sorted(p for p in root.iterdir() if p.is_dir()):
        frames = sorted(group.glob('*/def__same.png'))
        anchor, = [p.parent for p in frames if not (p.parent/'def__match.png').exists()]
        for p in frames:
            variant = 'same' if p.parent == anchor else 'match'
            def load(name):
                path = p.parent/f'{name}__{variant}.png'
                return lstar(checked(path, sums[path]))
            x, y = load('def'), load('hl100')
            mask = x > 70
            if mask.sum() < 64:
                raise ValueError('insufficient series highlights')
            amp, _ = oracle(x, mask, (x-y)[mask].mean(), 48, 10)
            if variant == 'same':
                continue
            a = lstar(checked(anchor/'def__same.png', sums[anchor/'def__same.png']))
            b = lstar(checked(anchor/'hl100__same.png', sums[anchor/'hl100__same.png']))
            own, w = oracle(a, a > 70, (a-b)[a > 70].mean(), 48, 10)
            rows, cols = (8, 12) if a.shape[1] >= a.shape[0] else (12, 8)
            ys, xs = [np.rint(np.linspace(0, n, k+1)).astype(int)
                      for n, k in zip(a.shape, (rows, cols))]
            peak = max(w[i:j, l:r].mean() for i, j in zip(ys, ys[1:])
                       for l, r in zip(xs, xs[1:]))
            yield dict(id=p.parent.name, app='series', amp=amp, anchor_amp=own,
                       max_tile=abs(amp-own)*peak)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('refs', type=Path)
    parser.add_argument('renders', type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--series', type=Path)
    mode.add_argument('--fresh', type=Path)
    args = parser.parse_args()
    cv2.setNumThreads(1)
    fields = 'id app quality pixels drop K0 K micro0 micro halo amp negative bright_error anchor_amp max_tile'
    writer = csv.DictWriter(sys.stdout, fields.split(), delimiter='\t', lineterminator='\n')
    writer.writeheader()
    if args.fresh:
        writer.writerows(fresh(args.refs, args.renders, args.fresh))
        sys.exit()
    if args.series:
        writer.writerows(series(args.series))
    writer.writerows(val(args.refs, args.renders))
