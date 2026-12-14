"""Run from the repository root. Pass test executable, then variant names."""

import json
import os
import statistics
import subprocess
import sys
from pathlib import Path

import shader

sys.path.insert(0, "scripts/photo-gate")
import logic

s = Path(os.environ["XTDOT1N"])
recipe = s / "gate.json"
recipe.write_text(json.dumps(logic.gate_recipe(Path.cwd())))
for name in sys.argv[2:]:
    wgsl = s / f"{name}.wgsl"
    wgsl.write_text(shader.generate(name))
    out = s / f"{name}.times"
    with out.open("w") as h:
        subprocess.run(
            [sys.argv[1], "study_lumanr_clock", "--ignored", "--nocapture"],
            env=dict(os.environ, STUDY_WGSL=str(wgsl), RECIPE=str(recipe)),
            check=True,
            stdout=h,
            stderr=h,
        )
    for width in ("6000", "2400"):
        rows = [
            line.split()
            for line in out.read_text().splitlines()
            if line.startswith("STUDY " + width + " ")
        ]
        values = [float(row[3]) for row in rows[2:]]
        assert len(values) == 10 and min(values) > 0
        print(
            name, width, statistics.median(values), min(values), max(values), flush=True
        )
