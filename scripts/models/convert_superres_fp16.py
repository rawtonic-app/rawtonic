#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-or-later
"""Convert the Super Resolution ONNX graph to fp16 compute for GPU providers.

Sources: the pinned Full and Fast ONNX graphs from export_superres.py
(Philip Hofmann's 2xBHI_small_compact_pretrain, CC BY 4.0). The result
stores the weights as fp16 and computes in
fp16 between a cast after the fp32 input and a cast before the fp32 output,
so the app feeds and reads it like the fp32 graph. Changes made (CC BY 4.0
asks to indicate them): the weights are rounded to fp16 (the converter
raises magnitudes below 1e-7 to 1e-7; that touches one weight, 4.5e-8) and
the network computes in fp16. Same graph otherwise, with four rotations for Full and one pass for Fast.

On an RTX 3080 (Linux) a 45 MP photo's enlargement took 15.4 s with CUDA
instead of 22.2 s and 29.0 s with WebGPU instead of 40.4 s; 16-bit exports
differ from the fp32 graph's by PSNR 75 / 73 dB, at most 1 / 2 8-bit codes
(docs/benchmark-results/srf16-superres-fp16-2026-11-20/REPORT.md).
For the Fast graph's timing and TIFF16 evidence, see
`docs/benchmark-results/srf4-fast-fp16-2026-12-04/REPORT.md`.
ONNX Runtime's CPU provider has no fp16 convolution on x86 and casts back
to fp32, so the app uses this graph only on a GPU provider.

Usage: convert_superres_fp16.py SOURCE.onnx OUT_DIR
Needs: onnx 1.23.2, onnxconverter-common 1.16.0 (build_model_pack.py
SUPERRES_FP16_EXPORT), in which the output repeats byte for byte.
"""
import hashlib
import os
import sys
import tempfile
from pathlib import Path

import onnx
from onnxconverter_common import float16

OUTPUT_BY_SOURCE_SHA256 = {
    "088990646244e01a74c12460dda5a86547d967299d70b4e58afd4904abecd0d8": "superres_compact_x2_fp16.onnx",
    "3ad7b2ebfa053e930c5356db5d326b7587b458ae9fab4869f9e0534fbf563c1e": "superres_compact_x2_fp16_single.onnx",
}


def convert(source: Path, out: Path) -> Path:
    digest = hashlib.sha256(source.read_bytes()).hexdigest()
    name = OUTPUT_BY_SOURCE_SHA256.get(digest)
    if name is None:
        sys.exit(f"{source}: SHA-256 {digest} is not a pinned Super Resolution source")
    model = onnx.load(str(source))
    # keep_io_types: the graph's input and output stay float32.
    converted = float16.convert_float_to_float16(model, keep_io_types=True)
    onnx.checker.check_model(converted)
    data = converted.SerializeToString(deterministic=True)
    out.mkdir(parents=True, exist_ok=True)
    path = out / name
    if path.exists():
        # Never replaced: an earlier conversion is kept only when identical.
        if path.read_bytes() != data:
            sys.exit(f"{path} exists with other bytes; convert into an empty directory")
        return path
    # A staging file of its own, published without replacing anything.
    fd, part = tempfile.mkstemp(dir=out, prefix=f".{name}.", suffix=".part")
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        os.link(part, path)  # fails if `path` appeared meanwhile
    finally:
        os.unlink(part)
    return path


def main() -> None:
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    path = convert(Path(sys.argv[1]), Path(sys.argv[2]))
    print(path, hashlib.sha256(path.read_bytes()).hexdigest())


if __name__ == "__main__":
    main()
