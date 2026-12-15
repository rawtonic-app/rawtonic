"""Private per-edit reference selections and their checked source files."""
import hashlib
import math
import re
from dataclasses import dataclass
from io import BytesIO

import logic


@dataclass(frozen=True)
class Source:
    source: str
    version: str
    sha256: str
    base_sha256: str

    def paths(self, root, pid, edit):
        folder = root / self.source / self.version / pid
        return folder / f"{edit}.tif", folder / "def.tif"


def load_sources(root, split, edits):
    path = root / f"{split}-reference-sources.tsv"
    if not path.exists():
        return {}, None
    selected = {}
    for row in logic.read_tsv(path):
        pid, edit = row.get("id"), row.get("edit")
        key = pid, edit
        if key not in edits or edit == "def" or key in selected:
            raise ValueError(f"{path.name}: invalid or duplicate edit {pid}/{edit}")
        source, version = row.get("source"), row.get("version")
        if source != "capture-one" or not re.fullmatch(r"[0-9]+(?:\.[0-9]+)+", version or ""):
            raise ValueError(f"{path.name}: invalid source or version for {pid}/{edit}")
        sha, base_sha = row.get("sha256"), row.get("base_sha256")
        if not all(re.fullmatch(r"[a-f0-9]{64}", digest or "") for digest in (sha, base_sha)):
            raise ValueError(f"{path.name}: invalid SHA-256 for {pid}/{edit}")
        selected[key] = Source(source, version, sha, base_sha)
    # Commit only the digest; the private manifest includes photo IDs.
    return selected, hashlib.sha256(path.read_bytes()).hexdigest() if selected else None


def image(path, photo):
    import cv2
    import numpy as np

    pixels = cv2.imread(str(path), cv2.IMREAD_UNCHANGED)
    shape = (int(photo["ref_h"]), int(photo["ref_w"]), 3)
    if pixels is None or pixels.dtype != np.uint16 or pixels.shape != shape:
        raise ValueError(f"{path.name}: expected RGB16 at {shape[1]}x{shape[0]}")
    return np.ascontiguousarray(pixels[..., ::-1])


def check_srgb(path):
    """Read the TIFF's ICC tag without decoding or converting its pixels."""
    from PIL import Image, ImageCms

    try:
        with Image.open(path, formats=("TIFF",)) as tiff:
            profile = ImageCms.getOpenProfile(BytesIO(tiff.info.get("icc_profile", b"")))
        description = ImageCms.getProfileDescription(profile).strip()
    except (OSError, ImageCms.PyCMSError) as error:
        raise ValueError(f"{path.name}: expected an embedded sRGB profile") from error
    if profile.profile.xcolor_space.strip() != "RGB" or description not in (
            "sRGB", "sRGB IEC61966-2.1", "sRGB built-in"):
        raise ValueError(f"{path.name}: expected an embedded sRGB profile (found {description!r})")


def capture_one_image(path, photo):
    pixels = image(path, photo)
    check_srgb(path)
    return pixels


@dataclass
class AlignedReference:
    edit: object
    base: object
    valid: object
    source: Source


def align(root, photo, sources, cr_default):
    """Map each editor's neutral and edited render to the common Camera Raw grid."""
    import numpy as np
    import measure

    grids, aligned = {}, {}
    for edit, source in sources.items():
        target, neutral = source.paths(root, photo["id"], edit)
        if neutral not in grids:
            base = image(neutral, photo)
            reg = measure.register(base, cr_default)
            quality = reg["quality"]
            mx, my, valid = measure.maps(reg)
            if not math.isfinite(quality) or quality < measure.REG_QUALITY_MIN or not valid.any():
                raise ValueError(f"{source.source} {source.version}: registration failed ({quality:.3f})")
            grids[neutral] = mx, my, valid, measure.Reference(
                np.rint(measure.warp(base, mx, my) * 65535).astype(np.uint16))
        mx, my, valid, base = grids[neutral]
        pixels = image(target, photo)
        aligned[edit] = AlignedReference(measure.Reference(
            np.rint(measure.warp(pixels, mx, my) * 65535).astype(np.uint16)), base, valid, source)
    return aligned
