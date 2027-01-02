"""Headless folder export of the two private control sets. No photo names in reports."""
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

import logic
import session

FIXTURE = "crates/engine/tests/fixtures/new-edit-recipe.raw.json"
SETS = {"exp19": (7, ".nef", ("jpg", "tiff")), "sony37": (10, ".arw", ("jpg",))}
SIDES = ("reference", "candidate")
PAIRS_PER_SERIES = 3
MAX_SERIES = 4


def inputs(cell):
    root = os.environ.get("RAWTONIC_SPEED_EXPORT")
    if not root:
        raise logic.Invalid("RAWTONIC_SPEED_EXPORT is missing")
    base = Path(root) / cell
    photos = base / "photos"
    count, suffix, formats = SETS[cell]
    try:
        checks = json.loads((base / "sha256.json").read_text())
        files = list(photos.iterdir())
        if len(files) != count or any(p.suffix.lower() != suffix for p in files):
            raise ValueError
        files += [base / "recipes.json", base / "edit.json"]
        if checks != {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in files}:
            raise ValueError
        recipes = json.loads((base / "recipes.json").read_text())
        edit = json.loads((base / "edit.json").read_text())
        if tuple(r["format"] for r in recipes) != formats or not isinstance(edit, dict):
            raise ValueError
        if cell == "sony37" and edit.get("clarity") != 15:
            raise ValueError
    except (OSError, ValueError, KeyError, TypeError):
        raise logic.Invalid(f"{cell}: missing or wrong export inputs or SHA-256") from None
    return photos, base / "recipes.json", edit


def adjustments(edit, fixture):
    new = fixture.get("adjustments", fixture)
    versions = {k: v for k, v in new.items() if k.endswith("Version")}
    if "toneVersion" not in versions:
        raise logic.Invalid("missing new-edit version keys")
    return {**{k: v for k, v in edit.items() if not k.endswith("Version")}, **versions}


def check_output(out, cell):
    count, _, formats = SETS[cell]
    found = []
    for path in out.rglob("*"):
        if path.is_file() and not path.name.startswith("."):
            with path.open("rb") as f:
                magic = f.read(4)
            if path.suffix.lower() in (".jpg", ".jpeg") and magic.startswith(b"\xff\xd8\xff"):
                found.append("jpg")
            elif path.suffix.lower() in (".tif", ".tiff") and magic in (b"II*\0", b"MM\0*"):
                found.append("tiff")
            else:
                raise logic.Invalid(f"{cell}: unexpected or empty export")
    if sorted(found) != sorted(formats * count):
        raise logic.Invalid(f"{cell}: incomplete or extra exports")


def idle():
    if session.idle_seconds() < 600:
        raise logic.Invalid("export needs ten minutes without input")


def launch(binary, photos, recipes, edit, home, cell):
    with tempfile.TemporaryDirectory(dir=home.parent) as out:
        command = [binary, "export", photos, "--output", out, "--recipes", recipes, "--adjustments", edit]
        idle()
        start = time.monotonic()
        try:
            done = subprocess.run(command, env=dict(os.environ, HOME=str(home)), stdout=subprocess.DEVNULL,
                                  stderr=subprocess.STDOUT, timeout=30)
        except subprocess.TimeoutExpired:
            raise logic.Invalid(f"{cell}: export reached 30 s") from None
        elapsed = time.monotonic() - start
        if done.returncode or elapsed >= 30:
            raise logic.Invalid(f"{cell}: export failed or reached 30 s")
        idle()
        check_output(Path(out), cell)
        return elapsed * 1000


def measure(cell, binaries, fixtures, folder, say, series_host):
    times = {side: [] for side in SIDES}
    with ExitStack() as scratch:
        for series in range(MAX_SERIES):
            first = series * PAIRS_PER_SERIES + 1
            with series_host():
                if series == 0:
                    photos, recipes, edit = inputs(cell)
                    tmp = Path(scratch.enter_context(tempfile.TemporaryDirectory(dir=folder)))
                    for side in SIDES:
                        (tmp / side).mkdir()
                        (tmp / f"{side}.json").write_text(json.dumps(adjustments(edit, fixtures[side])))
                for number in range(first if series else 0, first + PAIRS_PER_SERIES):
                    # Keep alternating who goes first across series boundaries.
                    for side in (SIDES[::-1] if number and number % 2 == 0 else SIDES):
                        ms = launch(binaries[side], photos, recipes, tmp / f"{side}.json", tmp / side, cell)
                        say(f"{cell} {side} {number or 'warm-up'}: {ms:.1f} ms")
                        if number:
                            times[side].append(ms)
            row = logic.export_row(cell, times["reference"], times["candidate"])
            if not logic.undecided([row]):
                break
    return row
