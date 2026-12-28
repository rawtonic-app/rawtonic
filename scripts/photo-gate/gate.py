"""Photo gate driver: render the frozen set with this checkout's CLI, measure it against the frozen Camera Raw
references and the blessed baseline, write a report. Run through `scripts/photo-gate.sh` (docs/DEVELOPMENT.md)."""
import argparse
import atexit
import concurrent.futures as cf
import datetime as dt
import hashlib
import json
import multiprocessing as mp
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
from contextlib import nullcontext
from functools import cache
from pathlib import Path

import detail
import logic
import portrait
import reference_sources
import retention
import series

REPO = logic.HERE.parent.parent
RAW_BASE = "https://raw.pixls.us/data/"


def log(*a):
    print("photo-gate:", *a, flush=True)


def sha256_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def git(*a, cwd=REPO):
    return subprocess.run(["git", *a], cwd=cwd, capture_output=True, text=True, check=True).stdout.strip()


# ---------------------------------------------------------------- inputs

def verify_refs(refs, edits):
    """Missing or changed reference files (SHA-256, cached by size and mtime)."""
    cache_p = refs / ".verified.json"
    try:
        cache = json.loads(cache_p.read_text())
    except (OSError, ValueError):
        cache = {}
    bad = []
    for e in edits:
        p = refs / "refs" / e["id"] / f"{e['edit']}.png"
        if not p.exists():
            bad.append(f"{e['id']}/{e['edit']}: reference missing")
            continue
        st = p.stat()
        key = f"{e['id']}/{e['edit']}"
        stamp = [st.st_size, st.st_mtime_ns, e["ref_sha256"]]
        if cache.get(key) == stamp:
            continue
        if sha256_file(p) != e["ref_sha256"]:
            bad.append(f"{key}: reference changed (SHA-256)")
            continue
        cache[key] = stamp
    tmp = cache_p.with_suffix(".part")
    tmp.write_text(json.dumps(cache))
    os.replace(tmp, cache_p)
    return bad


def raw_path(refs, photo):
    return refs / "raws" / f"{photo['id']}.{photo['raw_path'].rsplit('.', 1)[1].lower()}"


def fetch_raws(refs, photos):
    """Download missing source RAWs from raw.pixls.us (CC0), checked by SHA-256, published without replacing
    any file already there (os.link fails on an existing name); every RAW used is checked by SHA-256 (cached
    by size and mtime)."""
    (refs / "raws").mkdir(parents=True, exist_ok=True)
    failed = []
    cache_p = refs / ".verified-raws.json"
    try:
        cache = json.loads(cache_p.read_text())
    except (OSError, ValueError):
        cache = {}
    for p in photos:
        out = raw_path(refs, p)
        if out.exists():
            st = out.stat()
            stamp = [st.st_size, st.st_mtime_ns, p["raw_sha256"]]
            if cache.get(p["id"]) != stamp:
                if sha256_file(out) != p["raw_sha256"]:
                    failed.append(f"{p['id']}: {out.name} has another SHA-256 than set.tsv (left as it is)")
                    continue
                cache[p["id"]] = stamp
            continue
        if p["split"] in logic.FRESH_SPLITS:
            failed.append(f"{p['id']}: missing private RAW (copy the fresh folder)")
            continue
        log(f"fetching {p['id']} from raw.pixls.us ({p['raw_path']})")
        try:
            data = urllib.request.urlopen(RAW_BASE + urllib.parse.quote(p["raw_path"]), timeout=600).read()
        except OSError as e:
            failed.append(f"{p['id']}: download failed ({e})")
            continue
        if hashlib.sha256(data).hexdigest() != p["raw_sha256"]:
            failed.append(f"{p['id']}: downloaded file has another SHA-256")
            continue
        tmp = out.with_name(f".{out.name}.{os.getpid()}.part")
        tmp.write_bytes(data)
        os.chmod(tmp, 0o444)
        try:
            os.link(tmp, out)
        except FileExistsError:
            if sha256_file(out) != p["raw_sha256"]:
                failed.append(f"{p['id']}: {out.name} appeared meanwhile with another SHA-256 (left as it is)")
        finally:
            tmp.unlink()
    tmp = cache_p.with_suffix(".part")
    tmp.write_text(json.dumps(cache))
    os.replace(tmp, cache_p)
    return failed


def build_cli(src, refs):
    """Release CLI of the checkout at `src` (cargo's target dir as configured)."""
    log(f"building the release CLI in {src} (cargo build --release -p rawtonic-cli)")
    with open(os.devnull, "w") as quiet:
        r = subprocess.run(["cargo", "build", "--release", "-p", "rawtonic-cli", "--locked", "--message-format", "json"],
                           cwd=src, stdout=subprocess.PIPE, stderr=quiet, text=True)
    exe = None
    for ln in r.stdout.splitlines():
        try:
            m = json.loads(ln)
        except ValueError:
            continue
        if m.get("reason") == "compiler-artifact" and m.get("target", {}).get("name") == "rawtonic" and m.get("executable"):
            exe = m["executable"]
    if r.returncode or not exe:
        sys.exit("photo-gate: FAIL: the CLI did not build (run cargo build --release -p rawtonic-cli to see why)")
    return snapshot_cli(Path(exe), refs)


def snapshot_cli(exe, refs):
    """A copy of the CLI under its own SHA-256 in the reference folder: building another checkout into the same
    target directory cannot swap the binary a run renders with."""
    sha = sha256_file(exe)
    d = refs / "cli" / sha[:16]
    dst = d / "rawtonic"
    if not dst.exists():
        d.mkdir(parents=True, exist_ok=True)
        tmp = d / f".rawtonic.{os.getpid()}.part"
        shutil.copy2(exe, tmp)
        if sha256_file(tmp) != sha:
            sys.exit(f"photo-gate: FAIL: {exe} changed while it was copied")
        os.replace(tmp, dst)
    return dst


def manifest_hashes(folder):
    return sha256_file(folder / "set.tsv"), sha256_file(folder / "edits.tsv")


def render_set(refs, cli_sha, src, manifest=logic.HERE):
    """The folder of one render set, named by everything an export of the set reads: the CLI binary, the
    checkout's Lensfun data and base recipe (`logic.gate_recipe`), and the frozen set (photos, edits). A blessed
    set is never written again; any changed input renders into a new folder."""
    h = hashlib.sha256()
    for part in (cli_sha, tree_sha256(src / "src-tauri/lensfun_db"),
                 hashlib.sha256(json.dumps(logic.gate_recipe(src), sort_keys=True).encode()).hexdigest(),
                 *manifest_hashes(manifest)):
        h.update(part.encode() + b"\n")
    return refs / "renders" / h.hexdigest()[:16]


def tree_sha256(root):
    """SHA-256 over every file below root (relative path and content), sorted."""
    h = hashlib.sha256()
    for f in sorted(x for x in Path(root).rglob("*") if x.is_file()):
        h.update(str(f.relative_to(root)).encode() + b"\0" + sha256_file(f).encode())
    return h.hexdigest()


# ---------------------------------------------------------------- rendering

def available_memory():
    """Reclaimable plus free memory in bytes, or zero if the host cannot tell us."""
    try:
        if sys.platform == "darwin":
            pressure = subprocess.check_output(["/usr/bin/memory_pressure", "-Q"], text=True, timeout=2)
            line = next(line for line in pressure.splitlines() if line.startswith("System-wide memory free percentage:"))
            return os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE") * int(line.split()[-1].rstrip("%")) // 100
        if sys.platform == "linux":
            line = next(line for line in Path("/proc/meminfo").read_text().splitlines()
                        if line.startswith("MemAvailable:"))
            return int(line.split()[1]) * 1024
    except (OSError, ValueError, StopIteration, subprocess.SubprocessError):
        pass
    return 0


def render_workers(requested):
    if requested == 1:
        return 1
    free_gib = available_memory() / (1 << 30)
    # GATEPAR1 (#1655, notes: benchmark-results/gatepar1-2026-12-28/REPORT.md):
    # process-tree peaks including measurement workers were 8.54 GB (one export)
    # and 17.47 GB (four). Linear interpolation gives 11.52 and 14.49 GB for
    # two and three. Convert decimal GB to GiB, add 0.5 GiB, and round up.
    return min(requested, 4 if free_gib >= 17 else 3 if free_gib >= 14 else 2 if free_gib >= 12 else 1)


def render_all(refs, cli, src, photos, edits, rdir, on_photo_done, workers=1):
    """Render missing edits; notify the caller in photo order, after all edits of a photo succeed."""
    import measure

    base = logic.gate_recipe(src)
    lensfun = src / "src-tauri/lensfun_db"
    lensfun_sha = tree_sha256(lensfun)
    work = refs / "work"
    work.mkdir(exist_ok=True)
    twins = same_cli_sets(refs, rdir)
    by_photo = {}
    for e in edits:
        by_photo.setdefault(e["id"], []).append(e)

    def render_one(e):
        pid, edit = e["id"], e["edit"]
        p = photos[pid]
        out = rdir / pid / f"{edit}.png"
        recipe_text = json.dumps({**base, **e["recipe"]}, sort_keys=True)
        # Every input besides the binary itself: recipe, Lensfun data and source RAW.
        key = hashlib.sha256("\n".join([hashlib.sha256(recipe_text.encode()).hexdigest(), lensfun_sha,
                                        p["raw_sha256"]]).encode()).hexdigest()
        key_p = out.with_suffix(".inputs")
        if out.exists():
            if key_p.exists() and key_p.read_text() == key:
                return "cached"
            raise RuntimeError(f"{out} exists with other inputs (render set corrupted; move it away)")
        out.parent.mkdir(parents=True, exist_ok=True)
        long_edge = max(p["ref_w"], p["ref_h"])
        if reuse_render(twins, pid, edit, key, out, long_edge):
            return "reused"
        with tempfile.TemporaryDirectory(dir=work) as tmp:
            rp = Path(tmp) / "recipe.json"
            rp.write_text(recipe_text)
            tif = Path(tmp) / "render.tif"
            r = subprocess.run([str(cli), "export", str(raw_path(refs, p)), "--output", str(tif), "--format", "tiff",
                                "--tiff-bit-depth", "16", "--adjustments", str(rp), "--lensfun-db", str(lensfun)],
                               capture_output=True, text=True)
            if r.returncode or not tif.exists():
                raise RuntimeError("render failed: " + (r.stderr or r.stdout or "no output").strip()[-300:])
            im = measure.load16(tif)
            # A key without a PNG can be retried even if interrupted during PNG publication.
            key_p.write_text(key)
            measure.save16(out, measure.reduce_to(im, long_edge))
        return "rendered"

    def outcome(e):
        try:
            return render_one(e), None
        except Exception as error:
            return None, f"{type(error).__name__}: {error}"

    errors = {}
    done = reused = 0
    t0 = time.time()
    with cf.ThreadPoolExecutor(max_workers=workers) if workers > 1 else nullcontext() as pool:
        ordered_map = pool.map if pool else map
        for pid, photo_edits in sorted(by_photo.items()):
            complete = True
            for e, (status, error) in zip(photo_edits, ordered_map(outcome, photo_edits), strict=True):
                if error is not None:
                    errors[(pid, e["edit"])] = error
                    complete = False
                done += status == "rendered"
                reused += status == "reused"
            if complete:
                on_photo_done(pid)
    if done or reused:
        log(f"rendered {done} photo x edits in {time.time() - t0:.0f} s; reused {reused} identical renders of the same CLI")
    return errors


def same_cli_sets(refs, rdir):
    """Other render sets made by the same CLI binary (about.json): a render there with the same inputs key is the
    same export (a set's folder also hashes set.tsv/edits.tsv, so adding a photo or an edit names a new folder)."""
    try:
        cli = json.loads((rdir / "about.json").read_text())["cli_sha256"]
    except (OSError, ValueError, KeyError):
        return []
    out = []
    for d in (refs / "renders").iterdir():
        if d == rdir or not d.is_dir():
            continue
        try:
            if json.loads((d / "about.json").read_text()).get("cli_sha256") == cli:
                out.append(d)
        except (OSError, ValueError):
            continue
    return out


def png_size(path):
    """(width, height) from a PNG's header."""
    with open(path, "rb") as f:
        head = f.read(24)
    return int.from_bytes(head[16:20], "big"), int.from_bytes(head[20:24], "big")


def reuse_render(twins, pid, edit, key, out, long_edge):
    """Hard-link a render with the same inputs key from a render set of the same CLI, reduced to the same long
    edge (the key does not hold the reference size); True when linked."""
    for d in twins:
        src, src_key = d / pid / f"{edit}.png", d / pid / f"{edit}.inputs"
        try:
            if src_key.read_text() != key or max(png_size(src)) != long_edge:
                continue
            os.link(src, out)
        except OSError:
            continue
        out.with_suffix(".inputs").write_text(key)
        return True
    return False


# ---------------------------------------------------------------- measuring one photo (worker process)

def ref_png(refs, pid, name):
    return refs / "refs" / pid / f"{name}.png"


def _metrics_cached(rdir, pid, reg_key, edits, refs, reg, bases, *, sources, aligned_sources, mask=None, store=True):
    """Window arrays and summaries of every edit of one rendered photo under registration `reg`; the cache is
    used only while every render and reference it was made from is unchanged. bases: edit -> the Camera Raw
    default render its change is measured from (`def`, or a default of the edit's own reference batch).
    mask: measure only these reference pixels too (`reg_key` must name it); store=False: no cache.
    sources supplies hashes for cache validation; aligned_sources loads pixels only when needed."""
    import numpy as np
    import measure

    def reference_hash(edit):
        return sources[edit].sha256 if edit in sources else sha256_file(ref_png(refs, pid, edit))

    def base_hash(edit):
        return (sources[edit].base_sha256 if edit in sources
                else sha256_file(ref_png(refs, pid, bases[edit])))

    if sources:
        reg_key += f"-source-reg{measure.REG_VERSION}"
    # a cache made without the optional FLIP package lacks its column: it is named apart, so installing FLIP fills it
    cache = rdir / pid / f"metrics-v{measure.METRIC_VERSION}-{reg_key}{'' if measure._flip else '-noflip'}.npz"
    meta = cache.with_suffix(".json")
    if store and cache.exists() and meta.exists():
        summ = json.loads(meta.read_text())
        if set(summ) == set(edits) and all(
                summ[e].get("render_sha256") == sha256_file(rdir / pid / f"{e}.png")
                and summ[e].get("ref_sha256") == reference_hash(e)
                and summ[e].get("base_sha256", "") == ("" if e == "def" else base_hash(e))
                for e in edits):
            for summary in summ.values():
                logic.normalize_distances(summary)
            d = np.load(cache)
            wins = {e: {k.split("__", 1)[1]: d[k] for k in d.files if k.split("__", 1)[0] == e} for e in summ}
            return summ, wins
    alternate = aligned_sources() if sources else {}
    mx, my, valid = measure.maps(reg)
    reg_valid = valid
    if mask is not None:
        valid = valid & mask
    names = (set(edits) - alternate.keys()) | {bases[e] for e in edits if e not in alternate}
    crs = {e: measure.Reference(measure.load16(ref_png(refs, pid, e))) for e in names}
    summ, wins = {}, {}
    def_lab = None
    for e in ["def"] + [x for x in edits if x != "def"]:
        ours16 = measure.load16(rdir / pid / f"{e}.png")
        ours = measure.warp(ours16, mx, my)
        if e == "def":
            s, w, def_lab = measure.measure(crs[e], ours, valid)
            # framing is the registration's own business, so it is measured on its whole coverage, not a shared mask
            s.update(measure.frame(ours16, crs[e].rgb16, mx, my, reg_valid))
        else:
            selected = alternate.get(e)
            ref, b, overlap = ((selected.edit, selected.base, valid & selected.valid) if selected
                               else (crs[e], crs[bases[e]], valid))
            if selected and not overlap.any():
                raise ValueError(f"{pid}/{e}: no common reference and render coverage")
            prof = measure.edge_profiles(b.lab[..., 0], overlap, measure.halo_seed(pid))
            s, w, _ = measure.measure(ref, ours, overlap, b, def_lab, prof)
            s["base_sha256"] = base_hash(e)
        s["render_sha256"] = sha256_file(rdir / pid / f"{e}.png")
        s["ref_sha256"] = reference_hash(e)
        summ[e], wins[e] = s, w
    if store:
        np.savez_compressed(cache.with_suffix(".part.npz"),
                            **{f"{e}__{k}": v for e, w in wins.items() for k, v in w.items()})
        os.replace(cache.with_suffix(".part.npz"), cache)
        meta.write_text(json.dumps(summ))
    return summ, wins


def registration(rdir, pid, refs):
    import measure
    p = rdir / pid / f"registration-v{measure.REG_VERSION}.json"
    inputs = [sha256_file(rdir / pid / "def.png"), sha256_file(refs / "refs" / pid / "def.png")]
    if p.exists():
        reg = json.loads(p.read_text())
        if reg.get("inputs") == inputs:
            return reg
    reg = measure.register(measure.load16(rdir / pid / "def.png"), measure.load16(refs / "refs" / pid / "def.png"))
    reg["inputs"] = inputs
    p.write_text(json.dumps(reg))
    return reg


def measure_photo(job):
    """One photo: new renders vs the references, on the baseline's registration; crops of its worst windows."""
    import cv2
    import measure
    pid, edits, bases, refs, new_dir, base_dir, crops_dir, own, photo, sources, source_root = job
    refs, new_dir = Path(refs), Path(new_dir)
    base_dir = Path(base_dir) if base_dir else None
    out = {"id": pid, "results": {}, "base": {}, "crops": []}

    @cache
    def aligned_sources():
        return reference_sources.align(source_root, photo, sources, measure.load16(ref_png(refs, pid, "def")))

    try:
        # a baseline from before an edit was added has no render of it: the edits it has are compared as usual,
        # the new ones are measured without a baseline (decide() fails an ordinary run on them, a bless records them)
        if base_dir is not None and not own and not (base_dir / pid / "def.png").exists():
            own = True
        if base_dir is None or own:
            new_reg = registration(new_dir, pid, refs)
            summ, wins = _metrics_cached(new_dir, pid, "own", edits, refs, new_reg, bases,
                                        sources=sources, aligned_sources=aligned_sources)
            out["results"] = {e: dict(s, worse_windows=[], **_unregistered(new_reg)) for e, s in summ.items()}
            return out
        known = [e for e in edits if (base_dir / pid / f"{e}.png").exists()]
        base_reg = registration(base_dir, pid, refs)
        bsum, bwin = _metrics_cached(base_dir, pid, "own", known, refs, base_reg, bases,
                                     sources=sources, aligned_sources=aligned_sources)
        out["base"] = bsum
        same = len(known) == len(edits) and all(
            sha256_file(new_dir / pid / f"{e}.png") == bsum[e]["render_sha256"] for e in edits)
        if same:
            out["results"] = {e: dict(s, worse_windows=[], unchanged=True, **_unregistered(base_reg))
                              for e, s in bsum.items()}
            return out
        old_def, new_def = measure.load16(base_dir / pid / "def.png"), measure.load16(new_dir / pid / "def.png")
        shift, structured = measure.geometry_shift(old_def, new_def)
        # None: too little structure to judge; keep the baseline's registration
        moved = shift is not None and shift > measure.GEOM_MOVED_PX
        reg, key, chain = base_reg, "base-" + bsum["def"]["render_sha256"][:12], None
        if moved:
            # the baseline's registration composed with the geometry between our two renders; a fresh registration
            # to Camera Raw only when that geometry is no framing change (GATEREG1)
            creg, chain = measure.chain_registration(base_reg, old_def, new_def,
                                                     measure.load16(refs / "refs" / pid / "def.png"))
            if creg is not None:
                reg, key = creg, f"chain{measure.CHAIN_VERSION}-" + bsum["def"]["render_sha256"][:12]
            else:
                reg, key = registration(new_dir, pid, refs), "own"
        bmx, bmy, bvalid = measure.maps(base_reg)
        nmx, nmy, nvalid = measure.maps(reg)
        valid = nvalid & bvalid   # where both renders were registered (without a move both masks are the same)
        nsum, nwin = _metrics_cached(new_dir, pid, key, edits, refs, reg, bases,
                                     sources=sources, aligned_sources=aligned_sources)
        standalone = None
        if moved:
            # the comparison measures both renders on the reference pixels both cover: a reframed render that covers
            # less (or more) of the frame would otherwise lose (or gain) border pixels in its windows and summaries
            # and read as worse there. The render's own numbers (its whole coverage) are what a bless records.
            standalone = nsum
            nsum, nwin = _metrics_cached(new_dir, pid, f"{key}-shared-" + bsum["def"]["render_sha256"][:12], edits,
                                         refs, reg, bases, mask=bvalid, sources=sources, aligned_sources=aligned_sources)
            bsum, bwin = _metrics_cached(base_dir, pid, "shared", known, refs, base_reg, bases, mask=nvalid,
                                         store=False, sources=sources, aligned_sources=aligned_sources)
            out["base"] = bsum
        win, ys, xs = measure.window_grid(base_reg["ref"][1], base_reg["ref"][0])
        def_unchanged = nsum["def"]["render_sha256"] == bsum["def"]["render_sha256"]
        ref_def = measure.Reference(measure.load16(refs / "refs" / pid / "def.png"))
        def_labs = None
        for e in edits:
            s = dict(nsum[e])
            if e not in bsum:   # no baseline render of this edit: nothing to compare against
                out["results"][e] = dict(s, worse_windows=[], **_unregistered(reg))
                continue
            s["unchanged"] = s["render_sha256"] == bsum[e]["render_sha256"]
            # the neutral render is judged absolutely, every edit on the change measure (its change from our
            # default against the reference editor's change from its default, GATED1); the absolute windows of an edit
            # are kept as information
            prefix = "" if e == "def" else "chg_"
            ww = measure.worse_windows(bwin[e], nwin[e], prefix=prefix)
            for w in ww:
                w["py"], w["px"] = ys[w["y"]], xs[w["x"]]
            s["worse_windows"] = ww
            s["better_windows"] = measure.better_windows(bwin[e], nwin[e], prefix=prefix)
            if prefix:
                aw = [w for w in measure.worse_windows(bwin[e], nwin[e], limit=logic.WINDOW_REGRESSION)
                      if not w["ref_clipped"]]
                for w in aw:
                    w["py"], w["px"] = ys[w["y"]], xs[w["x"]]
                s["abs_worse_windows"] = aw[:20]
                s["abs_worse_count"] = len(aw)
            if moved:
                s["geometry_moved"] = shift
                s["geometry_chain"] = chain
                s["standalone"] = {f: v for f, v in standalone[e].items() if f in BLESS_FIELDS}
            elif shift is None:
                s["geometry_unchecked"] = structured
            s.update(_unregistered(reg))
            out["results"][e] = s
            if s["unchanged"] and (def_unchanged or not prefix):
                continue
            selected = aligned_sources()[e] if e in sources else None
            ref = selected.edit if selected else (
                ref_def if e == "def" else measure.Reference(measure.load16(ref_png(refs, pid, e))))
            overlap = valid & selected.valid if selected else valid
            cr = measure.f32(ref.rgb16)
            nw = measure.warp(measure.load16(new_dir / pid / f"{e}.png"), nmx, nmy)
            bw = measure.warp(measure.load16(base_dir / pid / f"{e}.png"), bmx, bmy)
            change = None
            if prefix:
                if def_labs is None:
                    def_labs = (measure.to_lab(measure.warp(measure.load16(new_dir / pid / "def.png"), nmx, nmy)),
                                measure.to_lab(measure.warp(measure.load16(base_dir / pid / "def.png"), bmx, bmy)))
                base_ref = selected.base if selected else (ref_def if bases[e] == "def" else measure.Reference(
                    measure.load16(ref_png(refs, pid, bases[e]))))
                change = (base_ref, *def_labs)
                s["abs_worse_spots"] = sum(1 for x in measure.spots(ref, nw, bw, overlap)
                                           if x["kind"] == "worse" and x["area"] >= logic.SPOT_FAIL_PX
                                           and not x["ref_clipped"])
            sp = measure.spots(ref, nw, bw, overlap, change)
            # every worse spot is judged; better ones are counted and the largest 20 listed
            s["spots"] = [x for x in sp if x["kind"] == "worse"] + [x for x in sp if x["kind"] == "better"][:20]
            s["better_spots"] = sum(x["kind"] == "better" for x in sp)
            shots = [(w, w["py"], w["px"], win, f"{w['kind']}_{w['y']}_{w['x']}", w["new"], w["base"])
                     for w in ww if logic.grew(w) > logic.WINDOW_REGRESSION][:3]
            shots += [(sp, sp["py"] + sp["h"] // 2 - win // 2, sp["px"] + sp["w"] // 2 - win // 2, win,
                       f"spot_{sp['py']}_{sp['px']}", None, None)
                      for sp in s["spots"] if sp["kind"] == "worse"][:2]
            for item, y0, x0, size, tag, vn, vb in shots:
                name = f"{pid}_{e}_{tag}.png"
                tag = " (change measure)" if prefix else ""
                labels = ([f"this change {vn:.1f}{tag}", f"baseline {vb:.1f}"] if vn is not None
                          else [f"this change (spot {item['area']} px, +{item['peak']:.0f})", "baseline"])
                source_label = f"{selected.source.source} {selected.source.version}" if selected else "Camera Raw"
                strip = measure.crop_strip([nw, bw, cr], labels + [source_label], max(0, y0), max(0, x0), size)
                cv2.imwrite(str(Path(crops_dir) / name), strip)
                item["crop"] = name
    except Exception as ex:  # one photo's failure is reported, the run goes on
        out["error"] = f"measurement failed: {type(ex).__name__}: {ex}"
    return out


def _unregistered(reg):
    """{"unregistered": score} when the registration to Camera Raw failed (its windows then only warn and the
    photo does not count as scored), else {}."""
    import measure
    q = reg.get("quality", 1.0)
    return {"unregistered": round(q, 3)} if q < measure.REG_QUALITY_MIN else {}


# ---------------------------------------------------------------- report

def fmt(v, n=2):
    return "–" if v is None or v != v else f"{v:.{n}f}"


def write_report(path, head, verdict, failures, warnings, notes, results, base, photos, ids, extra=()):
    import logic as L
    lines = [f"# Photo gate: {verdict}", ""]
    lines += [f"- {k}: {v}" for k, v in head.items()]
    lines += ["", f"## Failures ({len(failures)})", ""] + [f"- {f}" for f in failures[:80]] + \
             (["- …"] if len(failures) > 80 else [])
    lines += ["", f"## Warnings ({len(warnings)})", ""] + [f"- {w}" for w in warnings]
    if notes:
        lines += ["", "## Notes", ""] + [f"- {n}" for n in notes]
    rows = []
    for k, r in results.items():
        for w in r.get("worse_windows", []):
            rows.append((L.grew(w), k, w))
    rows.sort(key=lambda t: -t[0])
    lines += ["", "## Worst windows (this change minus baseline, dE00; edits on the change measure)", "",
              "| Δ | photo / edit | kind | window (row, col px) | baseline | now | ref. clipped | crop |",
              "|---|---|---|---|---|---|---|---|"]
    for d, k, w in rows[:40]:
        crop = f"[crop](crops/{w['crop']})" if w.get("crop") else ""
        kind = w["kind"] + (" (change)" if w.get("measure") == "change" else "")
        lines.append(f"| +{d:.2f} | {k[0]} / {k[1]} | {kind} | {w.get('py')}, {w.get('px')} | {w['base']:.2f} | "
                     f"{w['new']:.2f} | {'yes' if w['ref_clipped'] else ''} | {crop} |")
    sp = [(k, x) for k, r in results.items() for x in r.get("spots", [])]
    lines += ["", "## Spots (connected areas >= 25 px whose dE00 to the reference, smoothed 1.5 px, moved >= 5 from the baseline's)", "",
              f"Worse: {sum(x['kind'] == 'worse' for _, x in sp)}, better: {sum(r.get('better_spots', 0) for r in results.values())}.", "",
              "| kind | photo / edit | area px | peak dE00 | at (row, col px) | ref. clipped | crop |", "|---|---|---|---|---|---|---|"]
    for k, x in sorted(sp, key=lambda t: (t[1]["kind"] != "worse", -t[1]["area"]))[:40]:
        crop = f"[crop](crops/{x['crop']})" if x.get("crop") else ""
        lines.append(f"| {x['kind']} | {k[0]} / {k[1]} | {x['area']} | {x['peak']:.1f} | {x['py']}, {x['px']} | "
                     f"{'yes' if x['ref_clipped'] else ''} | {crop} |")
    lines += ["", "## Per edit (medians over the photos; baseline → now)", "",
              "Change measure (edits are judged on it): dE00 between our edit's change from our default render, put on "
              "the reference editor's default, and the reference editor's edit. Absolute: our edit against the reference editor's edit.", "",
              "| edit | photos | changed | change median | change worst window | median dE00 | worst window | "
              "highlights | shadows | clip pp | parity | effect |",
              "|---|---|---|---|---|---|---|---|---|---|---|---|"]
    for edit in sorted({k[1] for k in results}, key=lambda e: (e != "def", e)):
        ks = [k for k in results if k[1] == edit and not results[k].get("error")]

        def med(src, f):
            return L.median([src[k][f] for k in ks if k in src and src[k].get(f) is not None])

        def pair(f, n=2):
            return f"{fmt(med(base, f), n)} → {fmt(med(results, f), n)}" if base else fmt(med(results, f), n)
        par_n = sum(L.parity(results[k]) for k in ks)
        par_b = sum(L.parity(base[k]) for k in ks if k in base)
        changed = sum(not results[k].get("unchanged") for k in ks)
        chg = (f"{pair('chg_median')} | {pair('chg_worst_window')}" if edit != "def" else "– | –")
        lines.append(f"| {edit} | {len(ks)} | {changed} | {chg} | {pair('median')} | {pair('worst_window')} | {pair('mean_hi')} | "
                     f"{pair('mean_sh')} | {pair('clip_pp')} | {par_b if base else ''}{' → ' if base else ''}{par_n} | "
                     f"{pair('effect', 3) if edit != 'def' else ''} |")
    lines += ["", "## Highlight clipping by kind (MESS1; medians over the photos, percent of pixels, baseline → now)", "",
              "Neutral: all three channels clipped (white). Partial: one or two (the colour shifts). \"more\": ours of "
              "that kind where the reference is not of that kind; photos: how many have more than "
              f"{L.CLIP_KIND_PP} pp of it.", "",
              "| edit | neutral ours | neutral ref. | partial ours | partial ref. | neutral more | partial more | "
              "photos neutral more | photos partial more |", "|---|---|---|---|---|---|---|---|---|"]
    for edit in sorted({k[1] for k in results if "clipn_ours" in results[k]}, key=lambda e: (e != "def", e)):
        ks = [k for k in results if k[1] == edit and "clipn_ours" in results[k]]

        def mc(f, src=results):
            return L.median([src[k][f] for k in ks if k in src and src[k].get(f) is not None])

        def pc(f):
            return f"{fmt(mc(f, base), 2)} → {fmt(mc(f), 2)}" if base and any(f in base.get(k, {}) for k in ks) \
                else fmt(mc(f), 2)
        nn = sum(results[k]["clipn_more"] > L.CLIP_KIND_PP for k in ks)
        np_ = sum(results[k]["clipp_more"] > L.CLIP_KIND_PP for k in ks)
        lines.append(f"| {edit} | {pc('clipn_ours')} | {fmt(mc('clipn_cr'))} | {pc('clipp_ours')} | {fmt(mc('clipp_cr'))} | "
                     f"{pc('clipn_more')} | {pc('clipp_more')} | {nn} | {np_} |")
    lines += ["", "## Halo90 (MESS1; L* band along strong edges, medians over the photos)", "",
              "Ours: our edit's L* change from our default; reference: its own. Excess = ours - reference. Photos above: "
              f"ours more than {L.HALO_SLACK} L* above the reference editor's.", "",
              "| edit | photos | Halo90 ours | Halo90 ref. | excess (baseline → now) | photos above |", "|---|---|---|---|---|---|"]
    for edit in sorted({k[1] for k in results if results[k].get("halo") is not None}):
        ks = [k for k in results if k[1] == edit and L.halo_excess(results[k]) is not None]
        ex_b = L.median([L.halo_excess(base[k]) for k in ks if k in base and L.halo_excess(base[k]) is not None])
        above = sum(results[k]["halo"] > results[k]["halo_cr"] + L.HALO_SLACK for k in ks)
        lines.append(f"| {edit} | {len(ks)} | {fmt(L.median([results[k]['halo'] for k in ks]))} | "
                     f"{fmt(L.median([results[k]['halo_cr'] for k in ks]))} | "
                     f"{(fmt(ex_b) + ' → ') if ex_b is not None else ''}{fmt(L.median([L.halo_excess(results[k]) for k in ks]))} | "
                     f"{above} |")
    lines += directed_lines(results, base)
    lines += list(extra)
    absw =[(w["new"] - w["base"], k, w) for k, r in results.items() for w in r.get("abs_worse_windows", [])]
    absw.sort(key=lambda t: -t[0])
    n_abs = sum(r.get("abs_worse_count", 0) for r in results.values())
    n_abs_spots = sum(r.get("abs_worse_spots", 0) for r in results.values())
    lines += ["", "## Absolute measure of edits (information, not judged)", "",
              "The gate before GATED1 judged edits on these numbers: our edit against the reference editor's edit, so a "
              "base-image error of our default render counts too.", "",
              f"Windows more than {L.WINDOW_REGRESSION} dE00 further from the reference than in the baseline (not reference "
              f"clipped): {n_abs} in {sum(1 for r in results.values() if r.get('abs_worse_count'))} photo x edits; "
              f"spots >= {L.SPOT_FAIL_PX} px: {n_abs_spots}.", "",
              "| Δ | photo / edit | kind | window (row, col px) | baseline | now |", "|---|---|---|---|---|---|"]
    for d, k, w in absw[:20]:
        lines.append(f"| +{d:.2f} | {k[0]} / {k[1]} | {w['kind']} | {w.get('py')}, {w.get('px')} | {w['base']:.2f} | "
                     f"{w['new']:.2f} |")
    lines += ["", "## Signed L* difference to the reference per 10-L* band (median over the photos, now)", "",
              "| edit | " + " | ".join(f"{10 * b}–{10 * b + 10}" for b in range(10)) + " |", "|---" * 11 + "|"]
    for edit in sorted({k[1] for k in results}, key=lambda e: (e != "def", e)):
        ks = [k for k in results if k[1] == edit and not results[k].get("error")]
        cells = []
        for b in range(10):
            m = L.median([results[k]["dL_bands"][b] for k in ks if results[k]["dL_bands"][b] is not None])
            cells.append(fmt(m, 1))
        lines.append(f"| {edit} | " + " | ".join(cells) + " |")
    usable = L.usable(ids, results)
    lines += ["", "## Strata (usable photos: rendered, registered, with valid windows)", "", "| stratum | photos |",
              "|---|---|"]
    for name, members in sorted(L.strata(photos, ids).items()):
        n = sum(1 for m in members if m in usable)
        lines.append(f"| {name} | {n} |")
    lines += ["", "Not covered: masks and local adjustments, crops and geometry tools, AI tools, export formats other "
              "than 16-bit sRGB TIFF, colours beyond sRGB (the references are sRGB; such windows are marked "
              "reference clipped and only warned about), other GPUs than the baseline's host."]
    path.write_text("\n".join(lines) + "\n")


def directed_lines(results, base):
    """Report sections of the directed columns (MESSBAU1): colour, tone and highlights per edit, framing per photo."""
    import logic as L
    edits = sorted({k[1] for k in results if "flip" in results[k]}, key=lambda e: (e != "def", e))   # measured v5
    if not edits:
        return []

    def med(src, ks, f):
        return L.median([src[k][f] for k in ks if k in src and src[k].get(f) is not None])

    def pair(ks, f, n=3):
        new = fmt(med(results, ks, f), n)
        if base and any(base.get(k, {}).get(f) is not None for k in ks):
            return f"{fmt(med(base, ks, f), n)} → {new}"
        return new
    out = ["", "## Directed columns (MESSBAU1; medians over the photos, baseline → now)", "",
           "Against the selected reference, with a direction: ratios ours / reference (1 = reference, < 1 paler or flatter), L* "
           "differences ours − reference. Chroma C* > 30: our mean C* over the reference's on its saturated colours; top "
           "tenth: on its most colourful tenth; paler: photos below 0.95. Highlight detail: gradient of L* in the reference editor's "
           "L* ≥ 80. FLIP: LDR-FLIP mean (information). Fails (against the baseline): a photo's shortfall below the reference "
           f"on C* > 30 (1 − ratio, 0 when as colourful or more) grows by more than {L.CHROMA_DROP} and ends above "
           f"{L.CHROMA_SLACK}, an edit's median growth over its registered photos exceeds {L.CHROMA_MEDIAN_DROP} "
           "(edits: the smaller growth on the absolute and change measure).", "",
           "| edit | photos | chroma C* > 30 | paler (< 0.95) | chroma top tenth | highlight detail | FLIP |",
           "|---|---|---|---|---|---|---|"]
    for e in edits:
        ks = [k for k in results if k[1] == e and not results[k].get("error")]
        paler = sum(1 for k in ks if results[k].get("chroma_sat") is not None and results[k]["chroma_sat"] < 0.95)
        out.append(f"| {e} | {len(ks)} | {pair(ks, 'chroma_sat')} | {paler} | {pair(ks, 'chroma_top')} | "
                   f"{pair(ks, 'hi_detail')} | {pair(ks, 'flip')} |")
    out += ["", "Tone per band of reference L* (shadows < 20, mid 20–70, highlights ≥ 70; medians, now). `def`: signed "
            "L* error ours − reference. Edits: the edit's mean L* lift from its default render, ours / the reference editor's "
            "(too strong, too weak or the wrong way).", "",
            "| edit | shadows | mid tones | highlights |", "|---|---|---|---|"]
    for e in edits:
        ks = [k for k in results if k[1] == e and not results[k].get("error")]
        if e == "def":
            cells = [fmt(med(results, ks, f"tone_{b}"), 2) for b in ("sh", "mid", "hi")]
        else:
            cells = [f"{fmt(med(results, ks, f'lift_{b}'), 1)} / {fmt(med(results, ks, f'lift_{b}_cr'), 1)}"
                     for b in ("sh", "mid", "hi")]
        out.append(f"| {e} | " + " | ".join(cells) + " |")
    defs = [k for k in results if k[1] == "def" and results[k].get("chroma_sat") is not None]
    palest = sorted(defs, key=lambda k: results[k]["chroma_sat"])[:10]
    if palest:
        out += ["", "Palest saturated colours of the default render (C* > 30 ratio, baseline → now): " + ", ".join(
            f"{k[0]} {fmt(base[k]['chroma_sat']) + ' → ' if base.get(k, {}).get('chroma_sat') is not None else ''}"
            f"{fmt(results[k]['chroma_sat'])}" for k in palest) + "."]
    fr = [k for k in results if k[1] == "def" and results[k].get("frame_scale") is not None]
    if fr:
        def off(s):
            return (abs(s["frame_scale"] - 1) > 0.02 or s["black_edge"] > s["black_edge_cr"] + L.BLACK_EDGE_SLACK
                    or abs(s["corner"] - s["corner_cr"]) > 2)
        flagged = sorted((k for k in fr if off(results[k])),
                         key=lambda k: -(abs(results[k]["frame_scale"] - 1) * 100
                                         + max(0, results[k]["black_edge"] - results[k]["black_edge_cr"])
                                         + abs(results[k]["corner"] - results[k]["corner_cr"]) / 2))
        out += ["", "## Framing before the registration (MESSBAU1; default render, per photo)", "",
                "The registration maps Camera Raw's frame into ours and the comparison keeps only the overlap, so a "
                "missing lens crop or black corners vanish from every other measure. Field-of-view scale: Camera Raw's "
                "field over ours along the frame's centre lines (< 1: ours shows more). Cover: percent of Camera Raw's "
                "frame our render covers. Pure black border (L* ≤ 0.5, connected to the frame's edge) and corner − "
                "centre L* on each image's own frame. Fails: our black border grows by more than "
                f"{L.BLACK_EDGE_GROWTH} pp against the baseline and exceeds Camera Raw's by more than {L.BLACK_EDGE_SLACK}. "
                f"Listed: scale off by > 2 %, black border above Camera Raw's, or corner − centre off by > 2 L* "
                f"({len(flagged)} of {len(fr)} photos).", "",
                "| photo | FOV scale | cover % | black border ours (baseline → now) / CR % | corner − centre ours / CR L* |",
                "|---|---|---|---|---|"]
        for k in flagged[:30]:
            s, b = results[k], base.get(k, {})
            bb = f"{fmt(b['black_edge'])} → " if b.get("black_edge") is not None else ""
            out.append(f"| {k[0]} | {fmt(s['frame_scale'], 3)} | {fmt(s['frame_cover'], 1)} | {bb}{fmt(s['black_edge'])} / "
                       f"{fmt(s['black_edge_cr'])} | {fmt(s['corner'], 1)} / {fmt(s['corner_cr'], 1)} |")
    return out


# ---------------------------------------------------------------- main

def main():
    ap = argparse.ArgumentParser(prog="scripts/photo-gate.sh", description=__doc__)
    ap.add_argument("--refs", default=os.environ.get("RAWTONIC_PHOTO_GATE_REFS"))
    ap.add_argument("--cli", help="use this rawtonic CLI instead of building the checkout's")
    ap.add_argument("--src", help="measure another checkout (its CLI, new-edit recipe and Lensfun data) "
                                  "against this checkout's set and baseline, e.g. a branch merged onto main")
    ap.add_argument("--strict", action="store_true", help="also enforce legacy per-photo dE00 budgets")
    ap.add_argument("--detail", action="store_true", help="run just the full-resolution detail suite")
    ap.add_argument("--series", action="store_true", help="run just the series column, without Camera Raw")
    ap.add_argument("--photos", help="comma-separated photo ids (a partial run: never a pass)")
    ap.add_argument("--bless", action="store_true", help="make this clean checkout's renders the baseline")
    ap.add_argument("--rebuild-baseline", action="store_true", help="render the baseline commit on this host")
    ap.add_argument("--holdout", action="store_true", help="score the active holdout batch once (needs --release)")
    ap.add_argument("--release", help="the release the holdout is scored for")
    ap.add_argument("--against", help="compare with this checkout's renders instead of the blessed baseline "
                                      "(e.g. a branch's fork point); a comparison only, never a gate pass")
    ap.add_argument("--against-cli", help="the CLI of --against (else it is built there)")
    ap.add_argument("--jobs", type=int, default=2, help="measurement processes")
    ap.add_argument("--render-jobs", type=int, choices=range(1, 5), default=4,
                    help="maximum concurrent CLI exports (default: %(default)s, reduced when available memory is low)")
    ap.add_argument("--check-set", action="store_true", help="only check the frozen set's integrity")
    ap.add_argument("--split", default="val", choices=(*logic.GATED_SPLITS, *logic.FRESH_SPLITS),
                    help="val (default) or fresh for development, chk or fresh-check only for a final "
                         "candidate (logged)")
    ap.add_argument("--no-prune", action="store_true", help="keep every old render set after this run")
    ap.add_argument("--prune-dry-run", action="store_true",
                    help="only list the render sets a passed run would remove or keep now; renders and deletes nothing")
    a = ap.parse_args()
    if a.prune_dry_run:
        if not a.refs:
            ap.error("--prune-dry-run needs --refs")
        return int(not clean_up(Path(a.refs).resolve(), dry_run=True))
    fresh = a.split in logic.FRESH_SPLITS
    manifest = logic.HERE
    if fresh:
        if a.holdout or a.detail or a.series or (a.split == "fresh-check" and (a.photos or a.against)):
            ap.error("fresh splits run separately and fresh-check requires a full candidate")
        if not a.refs:
            sys.exit("photo-gate: missing reference folder for fresh set")
        manifest = Path(a.refs).resolve() / "fresh"
        try:
            if manifest_hashes(manifest) != logic.FRESH_HASHES:
                sys.exit("photo-gate: FAIL: fresh manifest checksum mismatch")
        except OSError as e:
            sys.exit(f"photo-gate: FAIL: copy the private fresh folder: {e}")
    photos, edits = logic.load_set(manifest / "set.tsv", manifest / "edits.tsv")
    problems = logic.check_set(photos, edits, bases=[] if fresh else None)
    if fresh:
        counts = {name: sum(p["split"] == name for p in photos.values()) for name in logic.FRESH_SPLITS}
        if counts != logic.FRESH_SPLITS or len(photos) != sum(counts.values()):
            problems.append("expected 16 fresh and 8 fresh-check photos")
        public, public_edits = logic.load_set()
        expected = {e["edit"] for e in public_edits if public[e["id"]]["split"] == "val"}
        if any({e["edit"] for e in edits if e["id"] == pid} != expected for pid in photos):
            problems.append("each fresh photo needs every validation edit")
        known = {p["raw_sha256"] for p in public.values()}
        if known.intersection(p["raw_sha256"] for p in photos.values()):
            problems.append("fresh RAW overlaps the existing set")
    if problems:
        sys.exit("photo-gate: FAIL: set.tsv/edits.tsv broken:\n  " + "\n  ".join(problems))
    if a.check_set:
        log(f"set OK: {len(photos)} photos, {len(edits)} photo x edits")
        return 0
    src = Path(a.src).resolve() if a.src else REPO
    commit = git("rev-parse", "HEAD", cwd=src)
    dirty = bool(git("status", "--porcelain", "--untracked-files=no", cwd=src))
    if a.series and a.detail:
        ap.error("choose one standalone suite")
    if a.series or a.detail:
        name, suite = ("detail", detail) if a.detail else ("series", series)
        if not a.refs or a.photos or a.against or a.holdout or a.rebuild_baseline or a.split != "val":
            ap.error(f"--{name} needs --refs and runs separately from other photo sets")
        if a.bless and (dirty or a.src or a.cli):
            ap.error(f"--{name} --bless needs a clean checkout and its own CLI build (no --src or --cli)")
        refs = Path(a.refs).resolve()
        cli = snapshot_cli(Path(a.cli), refs) if a.cli else build_cli(src, refs)
        try:
            failures, _ = suite.run(refs, cli, src, commit, a.bless)
        except (ValueError, OSError, subprocess.CalledProcessError) as e:
            sys.exit(f"photo-gate: FAIL: {name}: {e}")
        for failure in failures[:15]:
            log(failure)
        log(f"{name} only: " + ("BLESSED" if a.bless else "FAIL" if failures else "PASS"))
        return int(bool(failures) and not a.bless)
    refs = manifest if fresh else Path(a.refs).resolve() if a.refs else None
    if not refs or not (refs / "refs").is_dir():
        print("photo-gate: SKIP: no references (set RAWTONIC_PHOTO_GATE_REFS to the reference folder, "
              "docs/DEVELOPMENT.md \"Photo gate\"). This is not a pass.")
        return logic.EXIT[logic.SKIP]
    if a.holdout:
        split = logic.active_holdout(photos)
        if not a.release:
            sys.exit("photo-gate: --holdout scores a batch once and retires it: give --release VERSION")
        if split is None:
            sys.exit("photo-gate: every holdout batch is used; freeze a new batch first")
    else:
        split = a.split
    ids = sorted(i for i, p in photos.items() if p["split"] == split)
    partial = False
    if a.photos:
        want = set(a.photos.split(","))
        unknown = want - set(ids)
        if unknown:
            sys.exit(f"photo-gate: not in the {split} set: {sorted(unknown)}")
        ids, partial = sorted(want), True
    source_root = Path(a.refs).resolve()
    try:
        if a.holdout and (source_root / f"{split}-reference-sources.tsv").exists():
            raise ValueError(f"{split}-reference-sources.tsv is forbidden for holdouts (Camera Raw only)")
        sources, source_hash = reference_sources.load_sources(
            source_root, split, {(e["id"], e["edit"]) for e in edits if photos[e["id"]]["split"] == split})
        for (pid, edit), source in sources.items():
            if pid not in ids:
                continue
            target, neutral = source.paths(source_root, pid, edit)
            for path, digest in ((target, source.sha256), (neutral, source.base_sha256)):
                if sha256_file(path) != digest:
                    raise ValueError(f"{pid}/{edit}: {source.source} {path.name} SHA-256 mismatch")
                reference_sources.check_srgb(path)
    except (OSError, ValueError) as error:
        sys.exit(f"photo-gate: FAIL: reference sources: {error}")
    run_edits = [e for e in edits if e["id"] in ids]
    camera_raw_edits = [e for e in run_edits if (e["id"], e["edit"]) not in sources]
    used_bases = {(e["id"], e["cr_base"]) for e in camera_raw_edits if e["cr_base"] != "def"}
    bad = verify_refs(refs, camera_raw_edits + [dict(b, edit=b["name"]) for b in logic.load_bases()
                                         if (b["id"], b["name"]) in used_bases])
    if bad:
        print("photo-gate: FAIL: references incomplete:\n  " + "\n  ".join(bad[:20]))
        return logic.EXIT[logic.FAIL]
    with_portrait = split == "val" and not partial and not a.holdout and not a.against and not a.rebuild_baseline
    if with_portrait:
        bad = portrait.references_missing(refs)
        if bad:
            print("photo-gate: FAIL: portrait references incomplete:\n  " + "\n  ".join(bad[:20]))
            return logic.EXIT[logic.FAIL]
    bad = fetch_raws(refs, [photos[i] for i in ids])
    if bad:
        print("photo-gate: FAIL: source RAWs missing:\n  " + "\n  ".join(bad))
        return logic.EXIT[logic.FAIL]
    baseline_p = logic.baseline_path(split)
    baseline = json.loads(baseline_p.read_text()) if baseline_p.exists() and not a.holdout else None
    if a.holdout:
        baseline = json.loads(logic.BASELINE.read_text()) if logic.BASELINE.exists() else None
    if (baseline and not a.bless and not a.against and not a.holdout
            and baseline.get("reference_sources_sha256") != source_hash):
        sys.exit(f"photo-gate: FAIL: {split}-reference-sources.tsv differs from the blessed baseline")
    if a.rebuild_baseline:
        if not baseline:
            sys.exit(f"photo-gate: no {baseline_p.name} to rebuild")
        if (baseline.get("set_sha256"), baseline.get("edits_sha256")) != manifest_hashes(manifest):
            sys.exit("photo-gate: set.tsv/edits.tsv differ from the ones the baseline was blessed with; "
                     "bless again instead of rebuilding")
        if a.cli or partial or a.src or a.against or a.holdout or a.bless:
            sys.exit("photo-gate: --rebuild-baseline builds the blessed commit itself and renders the whole "
                     "validation set; it takes no other mode")
        commit, dirty = baseline["commit"], False
        # a fresh detached worktree of the recorded commit, removed again by this run only
        src = refs / "work" / f"base-{commit[:12]}-{os.getpid()}-{int(time.time())}"
        subprocess.run(["git", "worktree", "add", "--detach", str(src), commit], cwd=REPO, check=True,
                       capture_output=True)
        atexit.register(remove_worktree, src)
    if a.against:
        partial = True
    if (a.bless or a.holdout) and (dirty or partial or a.src):
        sys.exit("photo-gate: --bless and --holdout need a clean checkout and the whole set")
    cli = snapshot_cli(Path(a.cli), refs) if a.cli else build_cli(src, refs)
    cli_sha = sha256_file(cli)
    rdir = render_set(refs, cli_sha, src, manifest)
    hold(rdir)
    rdir.mkdir(parents=True, exist_ok=True)
    (rdir / "about.json").write_text(json.dumps({"commit": commit, "dirty": dirty, "cli_sha256": cli_sha}))
    base_dir = None
    if baseline and not a.holdout and not a.rebuild_baseline and not a.against:
        ptr = refs / "baselines" / f"{baseline['commit']}.json"
        if ptr.exists():
            base_dir = refs / "renders" / json.loads(ptr.read_text())["renders"]
            hold(base_dir)
        if base_dir is None or not base_dir.is_dir():
            print(f"photo-gate: FAIL: no renders of baseline {baseline['commit'][:12]} on this host; "
                  "run scripts/photo-gate.sh --rebuild-baseline once")
            return logic.EXIT[logic.FAIL]
    workers = render_workers(a.render_jobs)
    log(f"render jobs: {workers} of {a.render_jobs} requested")
    if a.against:
        asrc = Path(a.against).resolve()
        acli = snapshot_cli(Path(a.against_cli), refs) if a.against_cli else build_cli(asrc, refs)
        acommit = git("rev-parse", "HEAD", cwd=asrc)
        base_dir = render_set(refs, sha256_file(acli), asrc, manifest)
        hold(base_dir)
        base_dir.mkdir(parents=True, exist_ok=True)
        (base_dir / "about.json").write_text(json.dumps({"commit": acommit, "cli_sha256": sha256_file(acli)}))
        log(f"rendering the comparison checkout {asrc} ({acommit[:10]})")
        aerr = render_all(refs, acli, asrc, photos, run_edits, base_dir, lambda pid: None, workers)
        if aerr:
            print("photo-gate: FAIL: the comparison checkout did not render:\n  " +
                  "\n  ".join(f"{k[0]}/{k[1]}: {v}" for k, v in sorted(aerr.items())[:10]))
            return logic.EXIT[logic.FAIL]
        baseline = {"commit": acommit + " (--against)"}
    stamp = dt.datetime.now().strftime("%Y%m%d-%H%M%S")
    run = refs / "runs" / f"{stamp}-{split}-{commit[:10]}{'-dirty' if dirty else ''}"
    (run / "crops").mkdir(parents=True)
    (run / retention.RUN_MARKER).write_text(json.dumps({"renders": rdir.name, "baseline": base_dir and base_dir.name}))
    log(f"{split}: {len(ids)} photos, {len(run_edits)} photo x edits; CLI {cli_sha[:12]} ({commit[:10]}"
        f"{', uncommitted changes' if dirty else ''}); baseline {baseline['commit'][:10] if baseline else 'none'}")
    t0 = time.time()
    outs = {}
    edits_of, bases_of, sources_of = {}, {}, {}
    for (pid, edit), source in sources.items():
        sources_of.setdefault(pid, {})[edit] = source
    for e in run_edits:
        edits_of.setdefault(e["id"], []).append(e["edit"])
        bases_of.setdefault(e["id"], {})[e["edit"]] = e["cr_base"]
    own = a.holdout or a.rebuild_baseline or base_dir is None
    # The pool starts lazily from the callback. Forking while render threads exist is unsafe.
    pool_options = {"mp_context": mp.get_context("spawn")} if workers > 1 else {}
    with cf.ProcessPoolExecutor(max_workers=max(1, a.jobs), **pool_options) as pool:
        futs = {}

        def submit(pid):
            futs[pid] = pool.submit(measure_photo, (pid, edits_of[pid], bases_of[pid], str(refs), str(rdir),
                                                    str(base_dir) if base_dir else None, str(run / "crops"), own,
                                                    photos[pid], sources_of.get(pid, {}), source_root))
        errors = render_all(refs, cli, src, photos, run_edits, rdir, submit, workers)
        for pid, f in futs.items():
            outs[pid] = f.result()
    results, base = {}, {}
    for k, err in errors.items():
        results[k] = {"error": err}
    for pid, o in outs.items():
        if o.get("error"):
            for e in edits_of[pid]:
                results.setdefault((pid, e), {"error": o["error"]})
            continue
        for e, s in o["results"].items():
            results.setdefault((pid, e), s)
        for e, s in o["base"].items():
            base[(pid, e)] = s
    elapsed = time.time() - t0
    head = {"mode": "strict" if a.strict else "directed", "split": split, "commit": commit + (" (uncommitted changes)" if dirty else ""), "CLI SHA-256": cli_sha,
            "baseline": baseline["commit"] if baseline else "none", "hardware": hardware(),
            "date": dt.datetime.now().isoformat(timespec="seconds"), "photos": len(ids),
            "photo x edits": len(results), "time": f"{elapsed / 60:.1f} min",
            "renders changed": sum(1 for r in results.values() if not r.get("unchanged") and not r.get("error"))}
    if a.rebuild_baseline:
        mism = [f"{k[0]}/{k[1]}" for k, r in results.items() if not r.get("error")
                and baseline["renders"].get(f"{k[0]}/{k[1]}", {}).get("render_sha256") != r["render_sha256"]]
        failed = sorted(f"{k[0]}/{k[1]}: {r['error']}" for k, r in results.items() if r.get("error"))
        if failed or {f"{k[0]}/{k[1]}" for k in results} != set(baseline["renders"]):
            print("photo-gate: FAIL: baseline not published, renders or measurements failed:\n  " + "\n  ".join(failed[:20]))
            return logic.EXIT[logic.FAIL]
        retention.write_pointer(refs / "baselines" / f"{commit}.json", rdir.name, baseline["date"])
        log(f"baseline {commit[:12]} rendered here; {len(mism)} of {len(results)} renders differ from the "
            "blessing host's (other GPU or driver rounding; windows compare against these renders)")
        if not a.no_prune:
            clean_up(source_root, rdir)
        return 0
    suite_failures, suite_notes = [], []
    if with_portrait:
        since = json.loads(series.BASELINE.read_text())["commit"] if series.BASELINE.exists() else "origin/main"
        if series.needed(src, since):
            try:
                suite_failures, summary = series.run(refs, cli, src, commit)
                suite_notes.append(summary)
            except (ValueError, OSError) as e:
                suite_failures.append(f"ser: {e}")
        else:
            suite_notes.append("ser skipped: no change to per-photo rules")
        try:
            failed, summary = detail.run(refs, cli, src, commit)
            suite_failures.extend(failed)
            suite_notes.append(summary)
        except (ValueError, OSError, subprocess.CalledProcessError) as e:
            suite_failures.append(f"detail: {e}")
    pres, pbase = {}, (baseline or {}).get("portrait")
    if with_portrait:
        pres, perr = portrait.run(refs, cli, src, rdir)
        for k, err in sorted(perr.items()):
            results[(f"portrait:{k.split('/')[0]}", k.split("/")[1])] = {"error": err}
    if a.holdout:
        verdict, failures, warnings, notes = holdout_verdict(photos, ids, results, baseline, a.release, split, commit)
    else:
        verdict, failures, warnings, notes = logic.decide(photos, ids, results, base, partial=partial,
                                                          compared=base_dir is not None and not own, strict=a.strict)
        pf, pn = portrait.decide(pres, pbase if with_portrait else None)   # a partial run skips the portrait
        failures += pf
        notes += pn
        if pf and verdict != logic.FAIL:
            verdict = logic.FAIL
        if baseline is None or a.bless:
            verdict = logic.PARTIAL if not a.bless else verdict
            notes.append("no baseline compared: absolute numbers only" if not a.bless else "blessed as the new baseline")
    notes += [f"{pid}/{edit}: reference {source.source} {source.version}"
              for (pid, edit), source in sorted(sources.items()) if pid in ids]
    warnings += logic.missing_distance_warnings(results, base)
    notes += suite_notes
    if suite_failures:
        failures += suite_failures
        verdict = logic.FAIL
    write_report(run / "report.md", head, verdict, failures, warnings, notes, results, base, photos, ids,
                 portrait.report_lines(pres, pbase) if pres else [])
    (run / "metrics.json").write_text(json.dumps({"head": head, "verdict": verdict,
                                                  "results": {f"{k[0]}/{k[1]}": v for k, v in results.items()}}))
    if a.bless and not suite_failures and not any(r.get("error") for r in results.values()):
        bless(refs, rdir, commit, cli_sha, results, baseline_p, pres, manifest, source_hash)
        log(f"against the previous baseline this run was {verdict}; say in the PR what moved (report below)")
        verdict, shown = logic.PASS, "BLESSED"
    elif a.bless:
        log("not blessed: series, detail, renders or measurements failed")
        verdict, shown = logic.FAIL, None
    else:
        shown = None
    for f in failures[:15]:
        log("  FAIL " + f)
    for w in warnings[:5]:
        log("  warn " + w)
    if not a.bless and not a.holdout and base and head["renders changed"] and verdict == logic.PASS:
        log("renders changed: once the change is final, bless it (scripts/photo-gate.sh --bless on the clean "
            f"branch) and commit scripts/photo-gate/{baseline_p.name} with it")
    if split in ("chk", "fresh-check") and not partial:
        path = logic.FRESH_LOG if fresh else logic.CHECK_LOG
        check_log(commit, baseline, shown or verdict, failures, results, path)   # BLESSED only once the baseline is written
        log(f"{split} run logged in scripts/photo-gate/{path.name}: commit it with the branch")
    log(f"{shown or verdict}: {len(failures)} failures, {len(warnings)} warnings; report {run / 'report.md'}")
    if verdict == logic.PASS and not a.no_prune:
        clean_up(source_root, rdir, base_dir)
    return logic.EXIT[verdict]


def holdout_verdict(photos, ids, results, baseline, release, split, commit):
    """A holdout batch is scored once: its default renders must be about as close to Camera Raw as the
    validation set's (baseline numbers), else the gate's set does not generalise."""
    failures, warnings, notes = [], [], []
    for k, r in sorted(results.items()):
        if r.get("error"):
            failures.append(f"{k[0]}/{k[1]}: {r['error']}")
    ok = logic.usable(ids, results)
    for name, members in sorted(logic.strata(photos, ids).items()):
        n = sum(1 for m in members if m in ok)
        if n < logic.MIN_STRATUM:
            failures.append(f"inconclusive: stratum {name} has {n} usable photos")
    hd = [r for k, r in results.items() if k[1] == "def" and k[0] in ok]
    validation = {tuple(k.split("/", 1)): dict(s) for k, s in (baseline or {}).get("renders", {}).items()
                  if k.endswith("/def")}
    for s in validation.values():
        logic.normalize_distances(s)
    warnings += logic.missing_distance_warnings({}, validation)
    h_med = logic.median([r["median"] for r in hd if r.get("median") is not None])
    v_med = logic.median([s["median"] for s in validation.values() if s.get("median") is not None])
    h_par = sum(logic.parity(r) for r in hd) / max(1, len(hd))
    v_par = sum(logic.parity(s) for s in validation.values()) / max(1, len(validation))
    notes.append(f"default edit: median dE00 holdout {fmt(h_med)} vs validation {fmt(v_med)}; parity share "
                 f"{h_par:.0%} vs {v_par:.0%}. The verdict covers default renders; the edits of the CORP1 photos "
                 "are reported in the tables, without a budget (no baseline exists for a photo scored once)")
    if h_med is None or v_med is None:
        failures.append("inconclusive: no default median dE00 for the holdout or validation set")
    elif h_med > v_med + 0.5 or h_par < v_par - 0.10:
        failures.append("the holdout is further from Camera Raw than the validation set (median +0.5 dE00 or "
                        "parity share −10 pp): the gate's set does not generalise; find out why before releasing")
    verdict = logic.FAIL if failures else logic.PASS
    new = not logic.HOLDOUT_LOG.exists()
    with logic.HOLDOUT_LOG.open("a") as f:
        if new:
            f.write("date\trelease\tbatch\tcommit\tphotos\tdef_median\tval_def_median\tparity\tval_parity\tverdict\n")
        f.write(f"{dt.date.today()}\t{release}\t{split}\t{commit}\t{len(hd)}\t{fmt(h_med)}\t{fmt(v_med)}\t"
                f"{h_par:.3f}\t{v_par:.3f}\t{verdict}\n")
    notes.append(f"{split} is now retired (holdout-log.tsv); commit the log")
    return verdict, failures, warnings, notes


def check_log(commit, baseline, verdict, failures, results, path):
    """One line per scored check run (MESS1 fit guard): who looked at the check split, when, and what it said."""
    new = not path.exists()
    meds = []
    for edit in sorted({k[1] for k in results if k[1] != "def"}):
        m = logic.median([r["chg_median"] for k, r in results.items() if k[1] == edit and r.get("chg_median") is not None])
        meds.append(f"{edit}={fmt(m)}")
    dm = logic.median([r["median"] for k, r in results.items() if k[1] == "def" and r.get("median") is not None])
    with path.open("a") as f:
        if new:
            f.write("date\tcommit\tbaseline\tverdict\tfailures\tdef_median\tchange_medians\n")
        f.write(f"{dt.date.today()}\t{commit}\t{(baseline or {}).get('commit', 'none')}\t{verdict}\t{len(failures)}\t"
                f"{fmt(dm)}\t{' '.join(meds)}\n")


BLESS_FIELDS = ("median", "p95", "mean_hi", "mean_sh", "worst_window", "clip_pp", "refclip_pct", "effect",
                "effect_err", "chg_median", "chg_p95", "chg_worst_window", "render_sha256",
                "clipn_ours", "clipp_ours", "clipn_cr", "clipp_cr", "clipn_more", "clipp_more", "halo", "halo_cr",
                # MESSBAU1
                "chroma_sat", "chroma_top", "chg_chroma_sat", "chg_chroma_top", "tone_sh", "tone_mid", "tone_hi",
                "lift_sh", "lift_mid", "lift_hi", "lift_sh_cr", "lift_mid_cr", "lift_hi_cr", "hi_detail", "flip",
                "frame_scale", "frame_cover", "black_edge", "black_edge_cr", "corner", "corner_cr")


def bless(refs, rdir, commit, cli_sha, results, path, portrait_results=None, manifest=logic.HERE, source_hash=None):
    # a geometry-moved render was compared on the pixels it shares with the old baseline; the baseline records its
    # own numbers over its whole coverage (`standalone`), as every other render's
    set_sha, edits_sha = manifest_hashes(manifest)
    data = {"commit": commit, "cli_sha256": cli_sha, "hardware": hardware(),
            "set_sha256": set_sha, "edits_sha256": edits_sha,
            "date": dt.date.today().isoformat(),
            "renders": {f"{k[0]}/{k[1]}": {f: (round(v[f], 4) if isinstance(v.get(f), float) else v.get(f))
                                           for f in BLESS_FIELDS if f in v}
                        for k, r in sorted(results.items()) for v in [r.get("standalone", r)]}}
    if source_hash:
        data["reference_sources_sha256"] = source_hash
    if portrait_results:
        data["portrait"] = portrait_results
    tmp = path.with_suffix(".part")
    tmp.write_text(json.dumps(data, indent=1, sort_keys=True) + "\n")
    os.replace(tmp, path)
    retention.write_pointer(refs / "baselines" / f"{commit}.json", rdir.name)
    log(f"blessed {commit[:12]}: commit scripts/photo-gate/{path.name}")


def hardware():
    """CPU/GPU model and OS for provenance, nothing that names a person or machine."""
    model = platform.processor() or platform.machine()
    if sys.platform == "darwin":
        r = subprocess.run(["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True, text=True)
        model = r.stdout.strip() or model
    return f"{model}, {platform.system()} {platform.release()}"


def remove_worktree(path):
    """Remove the rebuild's own worktree, never with --force: if someone changed files in it, keep it and say so."""
    r = subprocess.run(["git", "worktree", "remove", str(path)], cwd=REPO, capture_output=True, text=True)
    if r.returncode:
        print(f"photo-gate: kept the rebuild worktree {path} (it has changes; remove it with git worktree remove)")


def hold(rdir):
    """Protect a render set of this run from the cleanup of other runs; trouble with the lock never stops a run."""
    try:
        retention.hold(rdir)
    except OSError as e:
        log(f"warn: {rdir.name} is not locked against another run's cleanup: {e}")


def clean_up(refs, *current, dry_run=False):
    """Remove old render sets (retention.py). The run's verdict stands whatever happens here; returns success."""
    try:
        commits = {json.loads(p.read_text())["commit"]
                   for p in map(logic.baseline_path, (*logic.GATED_SPLITS, *logic.FRESH_SPLITS)) if p.exists()}
        return retention.clean(refs, [d for d in current if d], commits, log, dry_run)
    except Exception as e:
        log(f"cleanup stopped, the run's result stands: {type(e).__name__}: {e}")
        return False


if __name__ == "__main__":
    sys.exit(main())
