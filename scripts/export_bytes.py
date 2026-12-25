#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Export the same photos with the base commit's CLI and with this checkout's
and compare the files byte for byte (part of `check.sh --selected`).

Usage: scripts/export_bytes.py [--base REF] [--photos ID,...]
  --base REF     the commit to compare with (default: merge base with origin/main)
  --photos LIST  ids of scripts/photo-gate/set.tsv (default: PHOTOS below)

Photos: $RAWTONIC_PHOTO_GATE_REFS/raws/<id>.*, only read. Both CLIs are release
builds in this checkout's target directory; the base one is kept in
target/export-bytes/cli/<commit>. Each side exports with its own new-edit
recipe as the photo gate takes it (`logic.gate_recipe`: luminance noise
reduction 15), so any other changed default shows too.

Exit 0: identical, or the branch blesses an intended pixel change
(scripts/photo-gate/baseline*.json differs from the base; the photo gate then
judges it). Exit 1: files differ or an export failed. Exit 2: no photos on this
host, which is not a pass.
"""
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts/photo-gate"))
import logic  # noqa: E402

# Bayer and X-Trans, five makers, 12 to 24 MP.
PHOTOS = ("c017", "c024", "c043", "c045", "c097", "c016")
EDITS = {
    "default": {},
    "tone": {"exposure": 0.7, "highlights": -60, "shadows": 50, "whites": 20, "blacks": -15, "contrast": 15},
    "detail": {"clarity": 30, "structure": 25, "dehaze": 20, "sharpness": 70, "lumaNoiseReduction": 30,
               "vibrance": 25},
}


def git(*args):
    return subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout.strip()


def target_dir():
    return Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))


def build(src):
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "rawtonic-cli"], cwd=src, check=True,
                   env={**os.environ, "CARGO_TARGET_DIR": str(target_dir())})
    return target_dir() / "release/rawtonic"


def base_cli(base, work):
    """The base commit's CLI and a checkout of its data, built once per commit."""
    kept = work / "cli" / base
    if (kept / "done").exists():
        return kept
    src = work / "base-src"
    if src.exists():
        git("worktree", "remove", str(src))   # refuses when someone changed it
    git("worktree", "add", "--detach", str(src), base)
    try:
        cli = build(src)
        shutil.rmtree(kept, ignore_errors=True)
        kept.mkdir(parents=True)
        shutil.copy2(cli, kept / "rawtonic")
        shutil.copytree(src / "src-tauri/lensfun_db", kept / "src-tauri/lensfun_db")
        recipe = kept / logic.NEW_EDIT_RECIPE
        recipe.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src / logic.NEW_EDIT_RECIPE, recipe)
        (kept / "done").touch()
    finally:
        git("worktree", "remove", "--force", str(src))
    return kept


def export(cli, data, raw, edit, out):
    """SHA-256 of the 16-bit export, or the error text."""
    recipe = out.with_suffix(".json")
    recipe.write_text(json.dumps({**logic.gate_recipe(data), **EDITS[edit]}, sort_keys=True))
    run = subprocess.run([str(cli), "export", str(raw), "--output", str(out), "--format", "tiff",
                          "--tiff-bit-depth", "16", "--adjustments", str(recipe),
                          "--lensfun-db", str(Path(data) / "src-tauri/lensfun_db")], capture_output=True, text=True)
    if run.returncode or not out.exists():
        return "failed: " + (run.stderr or run.stdout or "no output").strip()[-300:]
    digest = hashlib.sha256(out.read_bytes()).hexdigest()
    out.unlink()
    return digest


def judge(pairs):
    """Lines for the exports that failed or differ; `pairs`: {name: (base, head)}."""
    bad = []
    for name, (base, head) in sorted(pairs.items()):
        if head.startswith("failed"):
            bad.append(f"{name}: this checkout {head}")
        elif base.startswith("failed"):
            bad.append(f"{name}: the base {base}")
        elif base != head:
            bad.append(f"{name}: differs")
    return bad


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="origin/main")
    ap.add_argument("--photos", default=",".join(PHOTOS))
    a = ap.parse_args()
    base = git("merge-base", a.base, "HEAD")
    if git("diff", "--name-only", base, "--", "scripts/photo-gate/baseline*.json"):
        print("export-bytes: this branch blesses an intended pixel change; the photo gate judges it")
        return 0
    refs = os.environ.get("RAWTONIC_PHOTO_GATE_REFS", "")
    raws = {i: next(iter(sorted(Path(refs, "raws").glob(f"{i}.*"))), None) for i in a.photos.split(",")} if refs else {}
    missing = [i for i, p in raws.items() if p is None]
    if not raws or missing:
        print(f"export-bytes: SKIP: no photos {' '.join(missing)}(set RAWTONIC_PHOTO_GATE_REFS). This is not a pass.")
        return 2
    work = target_dir() / "export-bytes"
    work.mkdir(parents=True, exist_ok=True)
    kept = base_cli(base, work)
    head = work / "head-rawtonic"
    shutil.copy2(build(ROOT), head)
    jobs = [(i, e, side) for i in raws for e in EDITS for side in ("base", "head")]
    with tempfile.TemporaryDirectory(dir=work) as tmp, ThreadPoolExecutor(2) as pool:
        def one(job):
            i, e, side = job
            cli, data = (kept / "rawtonic", kept) if side == "base" else (head, ROOT)
            return export(cli, data, raws[i], e, Path(tmp, f"{i}.{e}.{side}.tif"))
        done = dict(zip(jobs, pool.map(one, jobs)))
    bad = judge({f"{i}/{e}": (done[i, e, "base"], done[i, e, "head"]) for i in raws for e in EDITS})
    if bad:
        print("export-bytes: FAIL against " + base[:9] + "\n  " + "\n  ".join(bad))
        print("An intended pixel change passes the photo gate and is blessed (AGENTS.md \"Rendering\").")
        return 1
    print(f"export-bytes: {len(jobs) // 2} exports identical to {base[:9]}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
