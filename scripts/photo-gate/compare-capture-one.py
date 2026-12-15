#!/usr/bin/env python3
"""Compare GATEREF2 TIFFs against the frozen Camera Raw PNGs on macOS.

Use the photo gate's Python environment. Pass the fresh/ reference directory
and the Capture One directory containing <photo-id>/<edit>.tif. TSV goes to
stdout. A missing, incompatible or unregistered pair gives a nonzero exit.
"""

import argparse
import csv
import hashlib
from pathlib import Path
import re
import subprocess
import sys

import cv2
import numpy as np

import gate
import logic
import measure


EDITS = ("def", "exp+2", "hl-100", "sh+100")


def image(path, photo):
    pixels = cv2.imread(str(path), cv2.IMREAD_UNCHANGED)
    shape = (int(photo["ref_h"]), int(photo["ref_w"]), 3)
    if pixels is None or pixels.dtype != np.uint16 or pixels.shape != shape:
        raise ValueError(f"{path.name}: expected RGB16 at {shape[1]}x{shape[0]}")
    return np.ascontiguousarray(pixels[..., ::-1])


def capture_one_image(path, photo):
    pixels = image(path, photo)
    result = subprocess.run(["sips", "-g", "profile", str(path)], check=True,
                            capture_output=True, text=True)
    if not re.search(r"^\s*profile:\s+sRGB(?: IEC61966-2\.1)?\s*$",
                     result.stdout, re.MULTILINE):
        raise ValueError(f"{path.name}: expected an embedded sRGB profile")
    return pixels


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fresh", type=Path)
    parser.add_argument("capture_one", type=Path)
    args = parser.parse_args()
    if gate.manifest_hashes(args.fresh) != logic.FRESH_HASHES:
        parser.error("fresh manifest checksum mismatch")
    photos = logic.read_tsv(args.fresh / "set.tsv")
    edits = {(row["id"], row["edit"]): row["ref_sha256"]
             for row in logic.read_tsv(args.fresh / "edits.tsv")}

    def load_pair(photo, edit):
        pid = photo["id"]
        reference = args.fresh / "refs" / pid / f"{edit}.png"
        digest = hashlib.sha256(reference.read_bytes()).hexdigest()
        if digest != edits[pid, edit]:
            raise ValueError(f"{pid}/{edit}: Camera Raw SHA-256 differs from edits.tsv")
        capture_one = args.capture_one / pid / f"{edit}.tif"
        return capture_one_image(capture_one, photo), image(reference, photo)

    writer = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    writer.writerow(("id", "edit", "registration", "overlap_pct", "de00_median",
                     "dL_median", "abs_dL_p95", "above_3"))
    failed = False
    for photo in photos:
        pid = photo["id"]
        try:
            c1_def, cr_def = load_pair(photo, "def")
            registration = measure.register(c1_def, cr_def)
            quality = registration["quality"]
            mx, my, valid = measure.maps(registration)
            if not np.isfinite(quality) or quality < measure.REG_QUALITY_MIN or not valid.any():
                raise ValueError(f"registration failed ({quality:.3f})")
        except (OSError, ValueError, KeyError, subprocess.CalledProcessError, cv2.error) as error:
            print(f"{pid}: {error}", file=sys.stderr)
            failed = True
            continue
        for edit in EDITS:
            try:
                c1, cr = (c1_def, cr_def) if edit == "def" else load_pair(photo, edit)
                c1_lab = measure.to_lab(measure.warp(c1, mx, my))[valid]
                cr_lab = measure.to_lab(measure.f32(cr))[valid]
                de = np.median(measure.de2000(c1_lab, cr_lab))
                dl = c1_lab[:, 0] - cr_lab[:, 0]
                writer.writerow((pid, edit, f"{quality:.3f}", f"{100 * valid.mean():.2f}",
                                 f"{de:.4f}", f"{np.median(dl):.4f}",
                                 f"{np.percentile(np.abs(dl), 95):.4f}", int(de > 3)))
            except (OSError, ValueError, KeyError, subprocess.CalledProcessError, cv2.error) as error:
                print(f"{pid}/{edit}: {error}", file=sys.stderr)
                failed = True
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
