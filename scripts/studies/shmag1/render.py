# SPDX-License-Identifier: AGPL-3.0-or-later
"""Render full-resolution sRGB TIFFs with the photo gate's default recipe."""
import argparse
import json
from pathlib import Path
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'scripts/photo-gate'))
import logic


def render(cli, inputs, output):
    output.mkdir(parents=True, exist_ok=True)
    recipe_path = output / 'recipe.json'
    for raw in sorted(inputs.iterdir()):
        target = output / f'{raw.stem}.tif'
        if target.exists():
            continue
        recipe = logic.gate_recipe(ROOT)
        if raw.stem == 'MVB-LouveFire_6400':
            recipe['exposure'] = 2.38
        recipe_path.write_text(json.dumps(recipe))
        print(raw.stem, flush=True)
        subprocess.run([str(cli), 'export', str(raw.resolve()), '--output', str(target.resolve()),
                        '--format', 'tiff', '--tiff-bit-depth', '16',
                        '--adjustments', str(recipe_path), '--lensfun-db',
                        str(ROOT / 'src-tauri/lensfun_db')], check=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('cli', type=Path)
    parser.add_argument('inputs', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    render(args.cli, args.inputs, args.output)
