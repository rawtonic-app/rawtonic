#!/usr/bin/env python3
"""Build Rawtonic's self-hosted AI model pack from the original upstream files.

Every file comes from its authors' own release (or is exported from their
checkpoint by the scripts/models/export_*.py scripts) and is checked against the
SHA-256 recorded here, so the pack can be rebuilt and audited. The output
directory holds the model files, the ONNX Runtime libraries the app's opt-in
build bundles, the license texts and `models.json` (file, size, SHA-256,
source, license), all at the top level: they are uploaded as the assets of a
release of github.com/rawtonic-app/models, and the app downloads
`<release URL>/<file>` and verifies the hash (docs/MODELS.md).

Usage:
  SAM2_BUILD_CUDA=0 uv run --python 3.12 --with torch==2.9.1 --with torchvision==0.24.1 \
      --with segment-anything==1.0 \
      --with "SAM-2 @ git+https://github.com/facebookresearch/sam2@2b90b9f5ceec907a1c18123530e92e794ad901a4" \
      --with transformers==4.57.3 --with sentencepiece \
      --with timm==1.0.30 --with kornia==0.8.3 --with einops==0.8.2 \
      --with onnx==1.23.2 --with onnxruntime==1.22.0 \
      python scripts/models/build_model_pack.py OUT_DIR [--cache CACHE_DIR] [--previous PACK_DIR] \
      [--own-runtime DIR] [--fast-denoise FILE] [--xtrans-denoise FILE]
`--fast-denoise FILE` is Rawtonic's own trained Fast AI Denoise network
(FAST_DENOISE below), needed until a previous pack carries it: its weights
come from Rawtonic's training run, not from an upstream release.
`--xtrans-denoise FILE` is the same for Rawtonic's X-Trans AI Denoise network
(XTRANS_DENOISE below).
`--own-runtime` is the folder of the ONNX Runtime libraries Rawtonic builds
itself (scripts/models/build_onnxruntime.sh and .ps1; ORT130_OWN below), needed
until a previous pack carries them.
`--previous` takes an earlier pack (its release assets with `models.json`,
e.g. `gh release download pack-2026-10-08 --repo rawtonic-app/models`): its
files go into the new pack unchanged, checked against its `models.json` and
against the SHA-256 pinned here, and only the files it lacks are built. That
keeps files the current steps no longer build (older builds' models) and
leaves the heavy exports out when a pack only adds a model.
The face models are converted in an environment of their own (TensorFlow,
tf2onnx), which `uv` sets up (export_faces.py).
"""
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
LICENSES = REPO / "licenses" / "models"

# Upstream files that go into the pack unchanged. `sha256` is the published
# file's hash; the pack's copy is byte-identical.
DIRECT = [
    {
        "file": "depth_anything_v2_vits.onnx",
        "url": "https://github.com/fabio-sim/Depth-Anything-ONNX/releases/download/v2.0.0/depth_anything_v2_vits.onnx",
        "sha256": "d2b11a11c1d4a12b47608fa65a17ee9a4c605b55ee1730c8e3b526304f2562be",
        "used_by": "Depth mask",
        "source": "Depth Anything V2 Small (github.com/DepthAnything/Depth-Anything-V2), ONNX export by fabio-sim",
        "license": "Apache-2.0 (Small only; Base/Large/Giant are CC BY-NC 4.0)",
        "license_files": ["Depth-Anything-V2-Apache-2.0.txt", "Depth-Anything-ONNX-Apache-2.0.txt"],
    },
    {
        "file": "migan_pipeline_v2.onnx",
        "url": "https://huggingface.co/andraniksargsyan/migan/resolve/406830d0fa60666da0071c342ad2fbc8f30c5c64/migan_pipeline_v2.onnx",
        "sha256": "6f1f3530a1a2324b19752018ce756088b07973cda8d7d890034ace5c8a48c40b",
        "used_by": "Object removal (inpainting)",
        "source": "MI-GAN 512 Places2 (Picsart AI Research, github.com/Picsart-AI-Research/MI-GAN), ONNX pipeline by its first author (huggingface.co/andraniksargsyan/migan, revision 406830d), unchanged",
        "license": "MIT (weights, LICENSE-WEIGHTS)",
        "license_files": ["MI-GAN-weights-MIT.txt"],
    },
]

# YuNet face detector (Shiqi Yu et al., OpenCV Zoo, MIT), unchanged; the
# Git LFS object of opencv/opencv_zoo at commit f12e127.
DIRECT.append({
    "file": "face_detection_yunet_2023mar.onnx",
    "url": "https://media.githubusercontent.com/media/opencv/opencv_zoo/f12e12798e8314f7c074a6656816c048dcc95b7a/models/face_detection_yunet/face_detection_yunet_2023mar.onnx",
    "sha256": "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
    "used_by": "People masks (face detection)",
    "source": "YuNet 2023mar (Wu, Peng and Yu; github.com/opencv/opencv_zoo, models/face_detection_yunet at f12e127), unchanged",
    "license": "MIT",
    "license_files": ["YuNet-MIT.txt"],
})

# DAViD Base surface normals of people (Microsoft, ICCV 2025), the rights
# holder's own ONNX file, unchanged. Weights and runtime code MIT (README
# "Model License" of github.com/microsoft/DAViD at 20a3eb6).
DIRECT.append({
    "file": "relight_people_normals_david_base.onnx",
    "url": "https://facesyntheticspubwedata.z6.web.core.windows.net/iccv-2025/models/normal-model-vitb16_384.onnx",
    "sha256": "3d37ecc812b6b50a09c514f3c8c8ad95da5cd6ae9b68c425bc52f1c9cd78c344",
    "used_by": "Relight surface normals of people",
    "source": "DAViD normal-model-vitb16_384 (Saleh, Hewitt et al., Microsoft; github.com/microsoft/DAViD at 20a3eb6), unchanged",
    "license": "MIT",
    "license_files": ["DAViD-MIT.txt"],
})

MATCHFILTER = "https://huggingface.co/sheldonxxxx/RapidRAW-Nonlocal-Denoise/resolve/af6bf36ca55591d103e465200efc4f13b7112a7b/"
MATCHFILTER_ENTRY = {
    "source": "Nonlocal MatchFilter (Sanchez-Beeckman and Buades, github.com/MIA-UIB/nonlocal-matchfilter, checkpoint rawnoise_25_15_9nbr), Core ML and ONNX conversions by sheldonxxxx/RapidRAW-Nonlocal-Denoise (revision af6bf36), unchanged",
    "license": "MIT",
    "license_files": ["nonlocal-matchfilter-MIT.txt", "nonlocal-matchfilter-NOTICE.txt"],
}
# The Core ML package is a folder; its three files go in as separate assets
# and the app puts them back together (nlmf.mlpackage).
for name, path, sha in (
    ("nlmf_coreml_Manifest.json", "coreml/packed.mlpackage/Manifest.json",
     "434aa032d34804d4de386d2e6aeee6a0cb1b37a2e244c5819e6163238141b9d3"),
    ("nlmf_coreml_model.mlmodel", "coreml/packed.mlpackage/Data/com.apple.CoreML/model.mlmodel",
     "92f31612c9f526395f7c6cad010d157e94663e77394c16fff755126fb176aa9b"),
    ("nlmf_coreml_weight.bin", "coreml/packed.mlpackage/Data/com.apple.CoreML/weights/weight.bin",
     "a5bf7b0b9d7efc24b3141f09b8c6fc7cadd61f46eea874a41326de8216a500a0"),
    ("nlmf.onnx", "onnx/model.onnx", "ba788a97f247058ea03d14bbf2f289adc8f4666039f27d0d530e6f67d23dd73c"),
):
    DIRECT.append({"file": name, "url": MATCHFILTER + path, "sha256": sha,
                   "used_by": "AI Denoise (raw Bayer mosaic)"} | MATCHFILTER_ENTRY)

SAM_CHECKPOINT = {
    "url": "https://dl.fbaipublicfiles.com/segment_anything/sam_vit_b_01ec64.pth",
    "sha256": "ec2df62732614e57411cdcf32a23ffdf28910380d03139ee0f4fcbe91eb8c912",
}
RELIGHT_SHA256 = "070a4ff34ed406d057044daf9b84fd6287e5a7cc66134060acf2ccfe5d5dea23"
RELIGHT_ENTRY = {
    "used_by": "Relight relative scene geometry and camera",
    "source": "DA3 Base (ByteDance-Seed/Depth-Anything-3 source 3d835ec1a5802d64a8b8b15f817a1ab54809bfe4; depth-anything/DA3-BASE revision f4a6c9b3c95e41c82048423d3493a81ec3fa810e), exported by scripts/models/export_relight.py",
    "license": "Apache-2.0",
    "license_files": ["Depth-Anything-3-Apache-2.0.txt"],
    "checkpoint_sha256": "e01067dc1659613083d9145a9a2547ccdbe6ccbbf83c4fe7b3e8a4e2bdae78b5",
}
RELIGHT_EXPORT = [
    "uv", "run", "--python", "3.12", "--with", "torch==2.14.1",
    "--with", "numpy==2.5.4", "--with", "onnx==1.23.2",
    "--with", "safetensors==0.8.0", "--with", "omegaconf==2.4.0",
    "--with", "einops==0.8.2", "--with", "addict==2.4.0",
    "python", str(Path(__file__).resolve().parent / "export_relight.py"),
]

SIGLIP_ENTRY = {
    "source": "SigLIP 2 B/16 (google/siglip2-base-patch16-224, revision 75de2d5), exported by scripts/models/export_siglip2.py",
    "license": "Apache-2.0",
    "license_files": ["siglip2-Apache-2.0.txt"],
}
SIGLIP_USE = {
    "siglip2_vision.onnx": "Automatic tags (image encoder)",
    "siglip2_tags.bin": "Automatic tags (text embeddings of the built-in tag list)",
    "siglip2_text.onnx": "Automatic tags (text encoder, only for the user's own tags)",
    "siglip2_tokenizer.json": "Automatic tags (tokenizer, only for the user's own tags)",
}
# The text encoder of siglip2_text.onnx with its weights as ONNX external
# data (scripts/models/external_data.py: same graph and weights, outputs
# bit-identical): ONNX Runtime maps the data file, so a loaded session
# holds +0.35 GB instead of +2.68 GB (notes: benchmark-results/
# srs-search-ceiling-2026-11-03 § SRS2). The app loads this pair for
# content search (the user's own tags still load siglip2_text.onnx).
SIGLIP_TEXT_EXT_SHA256 = {
    "siglip2_text_ext.onnx": "8850287083d7a450ec8112162ccc82c0c830432aee4f7814bcc090de65218dba",
    "siglip2_text_ext.onnx.data": "d7721a55cb0242769a6d4b1031ef14c48df21609757a63b856cb00c21e502348",
}
SIGLIP_TEXT_EXT_USE = "Content search (text encoder as ONNX external data)"

SKY_ENTRY = {
    "used_by": "Sky mask",
    "source": "UperNet + ConvNeXt-T on ADE20K (Meta, facebookresearch/ConvNeXt; transformers conversion openmmlab/upernet-convnext-tiny, revision 876ffc5), exported by scripts/models/export_sky.py",
    "license": "MIT",
    "license_files": ["ConvNeXt-MIT.txt"],
}
SKY_SHA256 = "e5dc2a0bee8b4cdfbd866d8f811b4390d04ba621644d99de25478338a5b15bbf"
# The same checkpoint with a head of seven landscape-part probabilities
# (mountains, water, vegetation, natural and artificial ground,
# architecture, sky), exported by export_landscape.py (reproducible: same SHA-256
# in two exports in this environment).
LANDSCAPE_ENTRY = SKY_ENTRY | {
    "used_by": "Landscape mask",
    "source": SKY_ENTRY["source"].replace("export_sky.py", "export_landscape.py (seven part probabilities "
                                          "summed from the 150-class softmax: changed head)"),
}
LANDSCAPE_SHA256 = "36faaefebdaacc743fa89a592b2a0ebcc35c561661a56ecf8566ab0d90f21451"
# The same checkpoint as a Core ML program (macOS's fast path), converted by
# convert_sky_coreml.py in the BiRefNet Core ML environment (PYTHONHASHSEED=0;
# the converter numbers generated ops by position, so the bytes repeat).
SKY_COREML_ENTRY = SKY_ENTRY | {
    "used_by": "Sky mask (Core ML, macOS)",
    "source": SKY_ENTRY["source"].replace("export_sky.py", "convert_sky_coreml.py (Core ML, fp32)"),
}
SKY_COREML_SHA256 = {
    "skyseg_coreml_Manifest.json": "935b1ef0c97fe51b4999919c28b9c91151c648c72571c1d5c3c49dd6e9b3b184",
    "skyseg_coreml_model.mlmodel": "514793240a846abdee20271682172fc7da03c4642e5d9fff37f3edd18502aec5",
    "skyseg_coreml_weight.bin": "33bf57800ebd7ccd2005133e997dd064c8b59d0e7c8cac99d8a69728642206f3",
}

SUBJECT_ENTRY = {
    "used_by": "Subject and background masks",
    "source": "BiRefNet general checkpoint (Peng Zheng et al., github.com/ZhengPeng7/BiRefNet; huggingface.co/ZhengPeng7/BiRefNet, revision e2bf8e4), exported by scripts/models/export_birefnet.py",
    "license": "MIT",
    "license_files": ["BiRefNet-MIT.txt"],
}
SUBJECT_SHA256 = "1019aa4d150a10830d95d05b0e0e08ed2703c39d3e168dea3333bb0272c16cbf"
# The same network rewritten for a lower working-memory peak on the CPU by
# convert_birefnet_low_peak.py from the pinned graph above (same weights; the
# app uses it only on the CPU of machines with at most 16 GB). Added to
# pack-2026-11-26.
SUBJECT_LOW_PEAK_SHA256 = {"birefnet_subject_low_peak.onnx": "8f42980863f6161a8c4368022b6299ee11d58372b5aea9b6a7424e82cbb3c9a1"}
SUBJECT_LOW_PEAK_ENTRY = SUBJECT_ENTRY | {
    "used_by": "Subject and background masks on the CPU of machines with at most 16 GB of memory",
    "source": SUBJECT_ENTRY["source"] + "; rewritten by scripts/models/convert_birefnet_low_peak.py for a lower "
              "memory peak: the last 1x1 convolution applied before its upsample, the large deformable "
              "convolutions computed in bands of rows (same weights)",
}
SUBJECT_LOW_PEAK_EXPORT = [
    "uv", "run", "--python", "3.12", "--with", "onnx==1.23.2", "--with", "onnxruntime==1.30.0",
    "--with", "sympy==1.14.0", "--with", "numpy==2.2.6",
    "python", str(Path(__file__).resolve().parent / "convert_birefnet_low_peak.py"),
]
# The same checkpoint as a Core ML program (macOS's fast path), converted by
# convert_birefnet_coreml.py in an environment of its own (coremltools 9.0
# is tested with torch up to 2.7). fp16 since 2026-10-11: equal to fp32
# against subject references, a third of the time and of the memory a run
# holds (docs/MODELS.md). The fp32 files (birefnet_coreml_*, `--precision
# fp32`: Manifest 935b1ef0…, model 7cce117a…, weight 24a474c2…) stay in
# pack-2026-10-08 for earlier builds. The package's three files go in as
# separate assets; the app puts them back together.
SUBJECT_COREML_ENTRY = SUBJECT_ENTRY | {
    "used_by": "Subject and background masks (Core ML, macOS)",
    "source": SUBJECT_ENTRY["source"].replace("export_birefnet.py", "convert_birefnet_coreml.py (Core ML, fp16)"),
}
SUBJECT_COREML_SHA256 = {
    "birefnet_fp16_coreml_Manifest.json": "935b1ef0c97fe51b4999919c28b9c91151c648c72571c1d5c3c49dd6e9b3b184",
    "birefnet_fp16_coreml_model.mlmodel": "5ca548c32b1427581c1011b65b60027686b925dfbb218db80b3084cfef27c544",
    "birefnet_fp16_coreml_weight.bin": "3e890026789c6dbe487caff5d28dde5df6baea9e4e117fc8071b07d88b1259ae",
}
SUBJECT_COREML_EXPORT = [
    "uv", "run", "--python", "3.12", "--with", "torch==2.7.0", "--with", "torchvision==0.22.0",
    "--with", "transformers==4.57.3", "--with", "timm==1.0.30", "--with", "kornia==0.8.3",
    "--with", "einops==0.8.2", "--with", "onnx==1.23.2", "--with", "coremltools==9.0", "--with", "numpy==2.5.3",
    "python", str(Path(__file__).resolve().parent / "convert_birefnet_coreml.py"),
]

# AI Denoise version 3 on macOS: the same MatchFilter checkpoint converted by
# convert_nlmf_coreml.py from the authors' release (mixed precision, 640 px
# tiles, macOS 13 like the app; reproducible). In the packs from
# pack-2026-10-18. That release also holds a macOS 15 build of it
# (nlmf_mixed640_coreml_*, model a4da0846…), uploaded first and used by no
# build; it is carried over with the pack, not built again.
MATCHFILTER_MIXED_ENTRY = {
    "used_by": "AI Denoise version 3 (raw Bayer mosaic, Core ML, macOS 13 and later)",
    "source": "Nonlocal MatchFilter (Sanchez-Beeckman and Buades, github.com/MIA-UIB/nonlocal-matchfilter, release v1.0.0 checkpoint rawnoise_25_15_9nbr), converted by convert_nlmf_coreml.py (Core ML for macOS 13, convolutions fp16, matching fp32, 640 px tiles) with RapidRAW's vendored network and static packed sampler (sheldonxxxx/RapidRAW denoise/, commit 2375e17)",
    "license": "MIT",
    "license_files": ["nonlocal-matchfilter-MIT.txt", "nonlocal-matchfilter-NOTICE.txt"],
}
MATCHFILTER_MIXED_SHA256 = {
    "nlmf_mixed640_macos13_coreml_Manifest.json": "935b1ef0c97fe51b4999919c28b9c91151c648c72571c1d5c3c49dd6e9b3b184",
    "nlmf_mixed640_macos13_coreml_model.mlmodel": "e466563ad1dba0ee8d143b43c930dee9852b77e2cbb492f7b89cde991044c164",
    "nlmf_mixed640_macos13_coreml_weight.bin": "e50e91a84be8ca50f58566020eae4dc0bcd165e77c2c999bab418a4c492e3fe9",
}
MATCHFILTER_MIXED_EXPORT = [
    "uv", "run", "--python", "3.12", "--with", "torch==2.7.0", "--with", "coremltools==9.0",
    "--with", "numpy==2.2.6", "--with", "einops==0.8.1", "--with", "omegaconf==2.3.0",
    "python", str(Path(__file__).resolve().parent / "convert_nlmf_coreml.py"),
]

# AI Denoise's Fast quality: Rawtonic's own U-Net (fast_denoise_net.py, size
# L) distilled from MatchFilter on 110 RawNIND frames (CC BY-SA 4.0), so the
# weights are published under CC BY-SA 4.0; trained by Rawtonic, so the file
# comes from `--fast-denoise` (or a previous pack) and is pinned here.
FAST_DENOISE = {
    "file": "fast_denoise_v1.onnx",
    "sha256": "95e4e3f168d98f030b25f4f0c7d44337cc168d80d63af48227357d6f616914a6",
    "used_by": "AI Denoise, Fast quality (ONNX Runtime, every platform)",
    "source": "Rawtonic's own network (scripts/models/fast_denoise_net.py, size L, 9.6 M parameters) trained by Rawtonic by distillation from Nonlocal MatchFilter (Sanchez-Beeckman and Buades, MIT) on 110 noisy Bayer frames of RawNIND (Brummer and De Vleeschouwer, UCLouvain, doi:10.14428/DVN/DEQCIM, CC BY-SA 4.0); exported to ONNX (opset 17, fp32, 512 px tiles)",
    "license": "CC BY-SA 4.0",
    "license_files": ["fast-denoise-CC-BY-SA-4.0.txt", "nonlocal-matchfilter-MIT.txt"],
}

# AI Denoise on X-Trans sensors: Rawtonic's own U-Net on the X-Trans mosaic
# (xtrans_denoise_net.py, size L) trained on the X-Trans pairs of 96 RawNIND
# scenes (CC BY-SA 4.0), so the weights are published under CC BY-SA 4.0;
# trained by Rawtonic, so the file comes from `--xtrans-denoise` (or a
# previous pack) and is pinned here.
XTRANS_DENOISE = {
    "file": "xtrans_denoise_v1.onnx",
    "sha256": "de33162b2fc6ac8217e3f9a7becf9d6831fed6a269a4614613300f0bd4c32e2d",
    "used_by": "AI Denoise on X-Trans sensors (ONNX Runtime, every platform)",
    "source": "Rawtonic's own network (scripts/models/xtrans_denoise_net.py, size L, 9.6 M parameters) trained by Rawtonic with supervision on the X-Trans frames of 96 scenes of RawNIND (Brummer and De Vleeschouwer, UCLouvain, doi:10.14428/DVN/DEQCIM, CC BY-SA 4.0): noisy frames as inputs, the scenes' clean frames as targets; exported to ONNX (opset 17, fp32, 1008 px tiles, EMA weights)",
    "license": "CC BY-SA 4.0",
    "license_files": ["xtrans-denoise-CC-BY-SA-4.0.txt"],
}

# Moebius (hustvl, Apache-2.0), Remove's guide for large holes on macOS, and
# the SDXL VAE fp16-fix (MIT) it works in, as Core ML programs converted by
# convert_moebius_coreml.py in an environment of its own (the bytes repeat);
# the network's 20 learned embeddings are a file beside them (an input of
# the UNet: baked in, Core ML's GPU computed the network wrongly).
MOEBIUS_ENTRY = {
    "used_by": "Remove, large holes (Core ML, macOS)",
    "source": "Moebius ft_places2 (Kangsheng Duan, Ziyang Xu et al., github.com/hustvl/Moebius at b88d462; huggingface.co/hustvl/Moebius, revision cd01f47), converted by scripts/models/convert_moebius_coreml.py (Core ML, fp16)",
    "license": "Apache-2.0 (repository and README; the Hugging Face card says MIT)",
    "license_files": ["Moebius-Apache-2.0.txt"],
}
SDXL_VAE_ENTRY = {
    "used_by": "Remove, large holes: Moebius's image encoder and decoder (Core ML, macOS)",
    "source": "SDXL-VAE-FP16-Fix (huggingface.co/madebyollin/sdxl-vae-fp16-fix, revision 207b116; from Stability AI's SDXL VAE), converted by scripts/models/convert_moebius_coreml.py (Core ML, fp16)",
    "license": "MIT",
    "license_files": ["sdxl-vae-fp16-fix-MIT.txt"],
}
MOEBIUS_SHA256 = {
    "moebius_embeddings.bin": "1b46b6251205fd7473f9edb834073848df00fe83e3224ee1f4a2f1bc4bb52c8e",
    "moebius_unet_fp16_coreml_Manifest.json": "935b1ef0c97fe51b4999919c28b9c91151c648c72571c1d5c3c49dd6e9b3b184",
    "moebius_unet_fp16_coreml_model.mlmodel": "cfa6c064e439ceb7904fb1f396986a5b067219acb2ff2dca52f3bd5ce55640a7",
    "moebius_unet_fp16_coreml_weight.bin": "5a70ccf4037c43560f2a81dacd494a9c8fe3937715becf14d4cf7e4d0d28d859",
    "sdxl_vae_encoder_fp16_coreml_Manifest.json": "935b1ef0c97fe51b4999919c28b9c91151c648c72571c1d5c3c49dd6e9b3b184",
    "sdxl_vae_encoder_fp16_coreml_model.mlmodel": "73532ac0c8eec0fe13fca9d6fb2ed6bdc2a54cecf7d1956070e1a31eef60c5cb",
    "sdxl_vae_encoder_fp16_coreml_weight.bin": "1ab2c204f5b39ec9ad32226638e53be2ad169f1f6b6b438547350128a5125ca5",
    "sdxl_vae_decoder_fp16_coreml_Manifest.json": "935b1ef0c97fe51b4999919c28b9c91151c648c72571c1d5c3c49dd6e9b3b184",
    "sdxl_vae_decoder_fp16_coreml_model.mlmodel": "17e00d408ff23eab25fbd2d1c081223c87e6b3fde4588d7c94308339dda5aca2",
    "sdxl_vae_decoder_fp16_coreml_weight.bin": "a08df0be795fc242c02d8af66b1f4e0daf8a0b7951a41d55bf88707125763650",
}
MOEBIUS_EXPORT = [
    "uv", "run", "--python", "3.12", "--with", "torch==2.7.0", "--with", "coremltools==9.0",
    "--with", "diffusers==0.38.0", "--with", "numpy==2.2.6", "--with", "einops==0.8.1", "--with", "timm==1.0.30",
    "--with", "pyyaml==6.0.3", "--with", "safetensors==0.8.0", "--with", "pillow==12.0.0",
    "python", str(Path(__file__).resolve().parent / "convert_moebius_coreml.py"),
]

# The same networks as ONNX models for Windows and Linux (WebGPU or CUDA
# provider; fp16 weights, fp32 compute), from convert_moebius_coreml.py
# --onnx --no-coreml in an environment of its own (the bytes repeat). They
# share moebius_embeddings.bin with the Core ML programs.
MOEBIUS_ONNX_SHA256 = {
    "moebius_unet_fp16w.onnx": "a93b4880344c252a30bf39fcb2f29e6d5a68e8ea3c5a00e1aadeb4d63f18851d",
    "sdxl_vae_encoder_fp16w.onnx": "866b0df3037855cb3464dd7aab9a0b8c8f7326df1e93c856adc7dc8517866961",
    "sdxl_vae_decoder_fp16w.onnx": "307bf01ebd3105b99f0742eae74ecbaaaf5aa6be84d1ddd17318473e83130150",
}
MOEBIUS_ONNX_EXPORT = [
    "uv", "run", "--python", "3.12", "--index-url", "https://download.pytorch.org/whl/cpu",
    "--extra-index-url", "https://pypi.org/simple", "--index-strategy", "unsafe-best-match",
    "--with", "torch==2.7.0+cpu", "--with", "torchvision==0.22.0+cpu", "--with", "onnx==1.23.2",
    "--with", "onnxruntime==1.30.0", "--with", "diffusers==0.38.0", "--with", "numpy==2.2.6",
    "--with", "einops==0.8.1", "--with", "timm==1.0.30", "--with", "pyyaml==6.0.3",
    "--with", "safetensors==0.8.0", "--with", "pillow==12.0.0",
    "python", str(Path(__file__).resolve().parent / "convert_moebius_coreml.py"),
]

# Super Resolution (export option): Philip Hofmann's 2xBHI_small_compact_pretrain
# (CC BY 4.0), exported by export_superres.py with the four-rotation average in
# the graph (a change from the author's release, credited as such); ONNX for
# every platform and a Core ML program for macOS. The bytes repeat in this
# environment.
SUPERRES_ENTRY = {
    "used_by": "Super Resolution (export option, 2x enlargement)",
    "source": "2xBHI_small_compact_pretrain (Philip Hofmann, github.com/Phhofm/models release 2xBHI_small_compact_pretrain, .pth SHA-256 17135b91d28e6e11583c96ec6d0d8e05f89a1c7dc0906234ff16a43d633f9ddc), changed: exported by scripts/models/export_superres.py with each tile's four right-angle rotations averaged and clamped (ONNX fp32; Core ML fp16)",
    "license": "CC BY 4.0",
    "license_files": ["2xBHI-small-compact-pretrain-CC-BY-4.0.txt"],
}
SUPERRES_SHA256 = {
    "superres_compact_x2.onnx": "088990646244e01a74c12460dda5a86547d967299d70b4e58afd4904abecd0d8",
    "superres_coreml_Manifest.json": "935b1ef0c97fe51b4999919c28b9c91151c648c72571c1d5c3c49dd6e9b3b184",
    "superres_coreml_model.mlmodel": "59668d6013f38bcd11e721b80379f2cb5d0e896b754095f08433d469988cb132",
    "superres_coreml_weight.bin": "1df839340b0df1bb953ec97b0e084008c3d44557483d6009fed732d635b3a5fe",
}
SUPERRES_CPU_SHA256 = {"superres_compact_x2_cpu.onnx": "40bf5c362bad13ca57c1e4493f66f9ab5f2ce7f57156e1d20a77aad7322cd7a1"}
# Super Resolution's Fast quality: the same weights without the rotation
# average (export_superres.py --single), ONNX for every provider (its
# published name from pack-2026-11-25) and a Core ML program (from
# pack-2026-11-25c).
SUPERRES_SINGLE_SHA256 = {
    "superres_compact_x2_cpu_single.onnx": "3ad7b2ebfa053e930c5356db5d326b7587b458ae9fab4869f9e0534fbf563c1e",
    "superres_single_coreml_Manifest.json": "935b1ef0c97fe51b4999919c28b9c91151c648c72571c1d5c3c49dd6e9b3b184",
    "superres_single_coreml_model.mlmodel": "181860c6811ef1539244bf964b8570c8ff85ca377e39bf7f993ebcba5d461db3",
    "superres_single_coreml_weight.bin": "1df839340b0df1bb953ec97b0e084008c3d44557483d6009fed732d635b3a5fe",
}

# fp16 compute for GPU providers, converted from the pinned fp32 graph by
# convert_superres_fp16.py (fp32 input and output; the app uses it only on a
# GPU provider, the fp32 graph stays the CPU and older builds' file).
SUPERRES_FP16_GRAPHS = (
    ("superres_compact_x2.onnx", "superres_compact_x2_fp16.onnx",
     "4ee4e846aebe963d9739cca170df56b6b13f0fb6f604483d284ac227d250289d", False),
    ("superres_compact_x2_cpu_single.onnx", "superres_compact_x2_fp16_single.onnx",
     "e721706882fb44f32cd34e32dfd2edd9af184dc990829fac83f38ef948ada461", True),
)
SUPERRES_FP16_EXPORT = [
    "uv", "run", "--python", "3.12", "--with", "onnx==1.23.2", "--with", "onnxconverter-common==1.16.0",
    "--with", "numpy==2.2.6",
    "python", str(Path(__file__).resolve().parent / "convert_superres_fp16.py"),
]

SUPERRES_EXPORT = [
    "uv", "run", "--python", "3.12", "--with", "torch==2.7.0", "--with", "coremltools==9.0",
    "--with", "numpy==2.2.6", "--with", "onnx==1.23.2", "--with", "onnxruntime==1.30.0",
    "--with", "pillow==12.0.0",
    "python", str(Path(__file__).resolve().parent / "export_superres.py"),
]

SAM_ENTRY = {
    "used_by": "Subject mask (point/box prompts; builds before 2026-10-09)",
    "source": "Segment Anything ViT-B checkpoint sam_vit_b_01ec64.pth (Meta), exported by scripts/models/export_sam.py",
    "license": "Apache-2.0",
    "license_files": ["segment-anything-Apache-2.0.txt"],
}

# SAM 2.1 Hiera-T (Meta): the checkpoint of facebookresearch/sam2's README
# ("The SAM 2 model checkpoints ... are licensed under Apache 2.0").
SAM2_CHECKPOINT = {
    "url": "https://dl.fbaipublicfiles.com/segment_anything_2/092824/sam2.1_hiera_tiny.pt",
    "sha256": "7402e0d864fa82708a20fbd15bc84245c2f26dff0eb43a4b5b93452deb34be69",
}
SAM2_ENTRY = {
    "used_by": "Click and box masks (point/box prompts)",
    "source": "SAM 2.1 Hiera-T checkpoint sam2.1_hiera_tiny.pt (Meta, github.com/facebookresearch/sam2 at 2b90b9f), exported by scripts/models/export_sam2.py",
    "license": "Apache-2.0",
    "license_files": ["sam2-Apache-2.0.txt"],
}
SAM2_SHA256 = {
    "sam2.1_tiny_encoder.onnx": "b6249b5dfb882d3eaf447d57273340005cd6efd9645c0004f86ab197a7170226",
    "sam2.1_tiny_decoder.onnx": "998c1cc053a2aad703fd2519fe890a1f80115b238a0da6d7b5fba70b210131d7",
}
# The same encoder as a Core ML program (macOS's fast path, from
# pack-2026-11-26), converted by convert_sam2_coreml.py from the checkpoint
# (fp32 compute, the ONNX file's fp16-rounded weights; reproducible: same
# SHA-256 in two conversions). The package's three files go in as separate
# assets; the app puts them back together.
SAM2_COREML_ENTRY = SAM2_ENTRY | {
    "used_by": "Click and box masks (image encoder, Core ML, macOS)",
    "source": SAM2_ENTRY["source"].replace("export_sam2.py", "convert_sam2_coreml.py (Core ML, fp32 compute; "
                                           "position embedding kept as a constant: changed graph)"),
}
SAM2_COREML_SHA256 = {
    "sam2_tiny_encoder_coreml_Manifest.json": "935b1ef0c97fe51b4999919c28b9c91151c648c72571c1d5c3c49dd6e9b3b184",
    "sam2_tiny_encoder_coreml_model.mlmodel": "b162a38bf7f49516a7b2ad61d05040d01299f039f7e9e88efc6b79ac02b067ac",
    "sam2_tiny_encoder_coreml_weight.bin": "c57153f55bd4cfabbd31de6807025c996222e9cb1c575b6fec160f43e17adfa0",
}
SAM2_COREML_EXPORT = [
    "uv", "run", "--python", "3.12", "--with", "torch==2.7.0", "--with", "torchvision==0.22.0",
    "--with", "SAM-2 @ git+https://github.com/facebookresearch/sam2@2b90b9f5ceec907a1c18123530e92e794ad901a4",
    "--with", "coremltools==9.0", "--with", "numpy==2.2.6", "--with", "onnx==1.23.2",
    "python", str(Path(__file__).resolve().parent / "convert_sam2_coreml.py"),
]

# MediaPipe Face Mesh V2 and multiclass selfie segmentation (Google,
# Apache-2.0 by their model cards), converted by export_faces.py, which
# needs TensorFlow and tf2onnx in an environment of its own.
FACES_ENTRY = {
    "source": "MediaPipe (Google; storage.googleapis.com/mediapipe-models, version 1), converted by scripts/models/export_faces.py",
    "license": "Apache-2.0",
    "license_files": ["mediapipe-Apache-2.0.txt"],
}
FACES_USE = {
    "face_mesh_v2.onnx": "People masks (478 face landmarks: eyes, brows, lips, teeth)",
    "selfie_multiclass_256.onnx": "People masks (hair, face and body skin, clothes)",
}
FACES_SHA256 = {
    "face_mesh_v2.onnx": "5e82081f46411caa2b8a6734bd977c0120293f0debe29cf76cbc0c5703d48be3",
    "selfie_multiclass_256.onnx": "c949f945f549e3f865a19b67753694b928e061e40217ac38c0ad39daa8c4b194",
}
FACES_EXPORT = [
    "uv", "run", "--python", "3.11", "--with", "tensorflow==2.15.1", "--with", "tf2onnx==1.16.1",
    "--with", "numpy<2", "--with", "onnx==1.16.2", "--with", "onnxruntime==1.19.2",
    "python", str(Path(__file__).resolve().parent / "export_faces.py"),
]

# The face retouch's eye and teeth parser: EasyPortrait's FPN + ResNet-50
# (SberDevices, the authors' variant of CC BY-SA 4.0), converted by
# export_easyportrait.py (ONNX, every platform) and
# convert_easyportrait_coreml.py (Core ML, macOS); the converted files are
# published under CC BY-SA 4.0 (licenses/models/easyportrait-*.txt).
EASYPORTRAIT_CHECKPOINT = {
    "url": "https://rndml-team-cv.obs.ru-moscow-1.hc.sbercloud.ru/datasets/easyportrait/experiments/models/fpn-fp-1024.pth",
    "sha256": "3543661ad51e08fe49c2f202fafc39d99d1a1c78e9de033c67b532ee5401ef40",
}
EASYPORTRAIT_ENTRY = {
    "used_by": "Face retouch Eyes and Teeth (eye openings and teeth)",
    "source": "EasyPortrait FPN + ResNet-50 face parsing fpn-fp-1024.pth (SberDevices: Kapitanov, Kvanchiani, Petrova, Efremyan, Sautin; github.com/hukenovs/easyportrait at 1b3d3e5, SHA-256 3543661ad51e08fe49c2f202fafc39d99d1a1c78e9de033c67b532ee5401ef40), changed: re-implemented in plain PyTorch, optimizer state removed, normalisation, mirror pass and eye-class merge in the graph, converted by scripts/models/export_easyportrait.py (ONNX, fp16 storage) and convert_easyportrait_coreml.py (Core ML, fp16)",
    "license": "CC BY-SA 4.0 (converted files; original: the authors' variant of CC BY-SA 4.0)",
    "license_files": ["easyportrait-LICENSE.txt", "easyportrait-CC-BY-SA-4.0.txt"],
}
EASYPORTRAIT_SHA256 = {"easyportrait_fpn_1024.onnx": "4ddf76e62492273fa25d731722e71413f20038546be51e9ab03d3419d954219c"}
EASYPORTRAIT_COREML_SHA256 = {
    "easyportrait_coreml_Manifest.json": "935b1ef0c97fe51b4999919c28b9c91151c648c72571c1d5c3c49dd6e9b3b184",
    "easyportrait_coreml_model.mlmodel": "bee5760ef6a038aa02193b93671484add681ab65cb4680cd5bc59655ddc2fd26",
    "easyportrait_coreml_weight.bin": "d0d2e88f41652514494c0fd273666b26add3bc91e72ddf26187ff071e11427b9",
}
EASYPORTRAIT_ENV = [
    "uv", "run", "--python", "3.12", "--with", "torch==2.7.0", "--with", "transformers==4.57.3",
    "--with", "onnx==1.23.2", "--with", "onnxruntime==1.22.0", "--with", "coremltools==9.0",
    "--with", "numpy==2.2.6", "python",
]

# Microsoft's ONNX Runtime 1.22.0 release archives; the library inside each is
# the file src-tauri/build.rs pins (same hash).
ORT_BASE = "https://github.com/microsoft/onnxruntime/releases/download/v1.22.0/"
ORT = [
    ("onnxruntime-osx-arm64-1.22.0.tgz", "onnxruntime-osx-arm64-1.22.0/lib/libonnxruntime.1.22.0.dylib",
     "libonnxruntime-macos-aarch64.dylib", "2b885992d3d6fa4130d39ec84a80d7504ff52750027c547bb22c86165f19406a"),
    ("onnxruntime-osx-x86_64-1.22.0.tgz", "onnxruntime-osx-x86_64-1.22.0/lib/libonnxruntime.1.22.0.dylib",
     "libonnxruntime-macos-x86_64.dylib", "283e595e61cf65df7a6b1d59a1616cbd35c8b6399dd90d799d99b71a3ff83160"),
    ("onnxruntime-linux-x64-1.22.0.tgz", "onnxruntime-linux-x64-1.22.0/lib/libonnxruntime.so.1.22.0",
     "libonnxruntime-linux-x86_64.so", "3da6146e14e7b8aaec625dde11d6114c7457c87a5f93d744897da8781e35c673"),
    ("onnxruntime-linux-aarch64-1.22.0.tgz", "onnxruntime-linux-aarch64-1.22.0/lib/libonnxruntime.so.1.22.0",
     "libonnxruntime-linux-aarch64.so", "0afd69a0ae38c5099fd0e8604dda398ac43dee67cd9c6394b5142b19e82528de"),
    ("onnxruntime-win-x64-1.22.0.zip", "onnxruntime-win-x64-1.22.0/lib/onnxruntime.dll",
     "onnxruntime-windows-x86_64.dll", "579b636403983254346a5c1d80bd28f1519cd1e284cd204f8d4ff41f8d711559"),
    ("onnxruntime-win-arm64-1.22.0.zip", "onnxruntime-win-arm64-1.22.0/lib/onnxruntime.dll",
     "onnxruntime-windows-aarch64.dll", "79281671a386ed1baab9dbdbb09fe55f99577011472e9526cf9d0b468bb6bcc7"),
]
# macOS shutdown fixes; versioned filenames retain compatibility with old builds.
ORT123_BASE = "https://github.com/microsoft/onnxruntime/releases/download/v1.23.2/"
ORT123 = [
    ("onnxruntime-osx-arm64-1.23.2.tgz", "onnxruntime-osx-arm64-1.23.2/lib/libonnxruntime.1.23.2.dylib",
     "libonnxruntime-1.23.2-macos-aarch64.dylib", "d306d2bc768540766c7ed8a1e0ff05d2870c77a934ebeee4a7bafa1b732ef299"),
    ("onnxruntime-osx-x86_64-1.23.2.tgz", "onnxruntime-osx-x86_64-1.23.2/lib/libonnxruntime.1.23.2.dylib",
     "libonnxruntime-1.23.2-macos-x86_64.dylib", "8c9c78de65ea3786f987c0d980e9c1b13a3a5fbc6b3e2965ba05b450e6e4c054"),
]
# Windows and Linux: ONNX Runtime 1.30.0 (plugin execution providers need
# 1.24.4 or later) and Microsoft's WebGPU plugin 0.4.0, built from the same
# revision (docs/decisions/0011-gpu-ai.md). New file names, so builds that
# pin the 1.22.0 files keep working. The plugin comes from Microsoft's PyPI
# wheels (onnxruntime-ep-webgpu; the GitHub release has no binaries); the
# Windows wheel's DirectX Shader Compiler (dxcompiler.dll, dxil.dll:
# Microsoft Software License Terms) is not taken. (archive URL, archive
# SHA-256, member, pack name, member SHA-256)
ORT130_BASE = "https://github.com/microsoft/onnxruntime/releases/download/v1.30.0/"
WEBGPU_WHEELS = "https://files.pythonhosted.org/packages/"
ORT130 = [
    (ORT130_BASE + "onnxruntime-linux-x64-1.30.0.tgz", "a5ed5a3cac51fbb2e90da632ae43d19212faaa20e76484e62bcb7c23ddb3b3fd",
     "onnxruntime-linux-x64-1.30.0/lib/libonnxruntime.so.1.30.0",
     "libonnxruntime-1.30.0-linux-x86_64.so", "245a6f8c38127551057a1cd1ffd59f0a186a227ade4f3492dea2494eb565542e"),
    (ORT130_BASE + "onnxruntime-linux-aarch64-1.30.0.tgz", "e16a27a8ed330bbc698df7330b0cf56e722f354e3bcc92118682c74ef3c3e3da",
     "onnxruntime-linux-aarch64-1.30.0/lib/libonnxruntime.so.1.30.0",
     "libonnxruntime-1.30.0-linux-aarch64.so", "64e903a43a041240fd6bcffe0ac6d4fea47ef87bf24b9d097801bd00a9612a4b"),
    (ORT130_BASE + "onnxruntime-osx-arm64-1.30.0.tgz", "6ebb5062a934537c352937821f9fe9718e7de1a2db1122a93dd363ffd53a7012",
     "./onnxruntime-osx-arm64-1.30.0/lib/libonnxruntime.1.30.0.dylib",
     "libonnxruntime-1.30.0-macos-aarch64.dylib", "bcc9110f9d638a119de2db7afb3ba9a1da8085f0cb3401e1c48ae1caf450b6fa"),
    (ORT130_BASE + "onnxruntime-win-x64-1.30.0.zip", "c6ba983baf5681af108599675d2a89c2d145512d02de28aed0bff177cd0ba949",
     "onnxruntime-win-x64-1.30.0/lib/onnxruntime.dll",
     "onnxruntime-1.30.0-windows-x86_64.dll", "7e39e2bdbba836d98071ef28620735ba36a47c554cf794585269aecc50fab0da"),
    (ORT130_BASE + "onnxruntime-win-arm64-1.30.0.zip", "e53db8a50b23ae35be901cc93428baf997dc8d420333b097b2eae53d3ea9f2d3",
     "onnxruntime-win-arm64-1.30.0/lib/onnxruntime.dll",
     "onnxruntime-1.30.0-windows-aarch64.dll", "46b7ec24a6ee2932bb315edb39d26d6b2d51eef21f02c8e1ceafe801fe991a89"),
]
WEBGPU = [
    (WEBGPU_WHEELS + "c1/96/2a18a45079250afcd825687aef2895de266d5abc1cff9f52d2dede7598f2/onnxruntime_ep_webgpu-0.4.0-py3-none-manylinux_2_28_x86_64.whl",
     "5d8c961eda91a88961cad1fb7621f389f006b18497d6ea9ecf96f729f066cbfb",
     "onnxruntime_ep_webgpu/libonnxruntime_providers_webgpu.so",
     "libonnxruntime_providers_webgpu-0.4.0-linux-x86_64.so", "9f76e3dc4459421958ad086a9da03bf7e5de9289e9a3a56e28bbb459773dec81"),
    (WEBGPU_WHEELS + "4e/ca/00c70322c19913c81a6bb2239aca83781b97a818b55c2ec3d25cec72dc4c/onnxruntime_ep_webgpu-0.4.0-py3-none-manylinux_2_28_aarch64.whl",
     "17f660db53b1a509c63e721ac6784a2daa1c4e91a968523ee9986505ee5b0a55",
     "onnxruntime_ep_webgpu/libonnxruntime_providers_webgpu.so",
     "libonnxruntime_providers_webgpu-0.4.0-linux-aarch64.so", "720e1288e7e465f924db44b88a98a9d1c543eba3fbb2ff801cf2545f5e7f0279"),
    (WEBGPU_WHEELS + "d7/a4/c98a9e9433b3eeb576977b26c5c1cd0364f15ba9d198bb16101e7563ab06/onnxruntime_ep_webgpu-0.4.0-py3-none-win_amd64.whl",
     "7db646669d1a2390551da675115ea125e68cb3d4d2c3a2d6e463372bf8d6ea87",
     "onnxruntime_ep_webgpu/onnxruntime_providers_webgpu.dll",
     "onnxruntime_providers_webgpu-0.4.0-windows-x86_64.dll", "85d7b2065b1968b846cd00d5d87d5286d3c44e8f6c557cd382d96300e524b6cb"),
    (WEBGPU_WHEELS + "cd/35/e1b1b12e596354d05af43cea09cd9fbd8a24b6df3853c527307b5cfb8d4b/onnxruntime_ep_webgpu-0.4.0-py3-none-win_arm64.whl",
     "a9586f6744370776059edd794c11bca2f563258a5bd2707864aefff31d3af39f",
     "onnxruntime_ep_webgpu/onnxruntime_providers_webgpu.dll",
     "onnxruntime_providers_webgpu-0.4.0-windows-aarch64.dll", "e2a72894617c0519cae3080534ca1fc957c4ab607a993c05f326d83b322a581d"),
]
# NVIDIA GPUs, optional (install_models.sh --cuda; never bundled): Microsoft's
# CUDA plugin 0.2.0 (MIT, matched to 1.30.0) for CUDA 13. It needs the
# user's own CUDA 13 runtime, cuBLAS and cuDNN 9 (NVIDIA's licenses), which
# Rawtonic does not distribute.
CUDA_BASE = "https://github.com/microsoft/onnxruntime/releases/download/plugin-ep-cuda%2Fv0.2.0/"
CUDA = [
    (CUDA_BASE + "cuda_ep_cuda13_0.2.0_linux-x64.tar.gz", "5c4ede4442427bcfb6e5cdc3298b27ca32ec8174688c06d01a47b5632d66ba19",
     "libonnxruntime_providers_cuda.so",
     "libonnxruntime_providers_cuda-0.2.0-cuda13-linux-x86_64.so", "279d14b03d7ed7856d273326d4cde90489c51d41da2c88dc4eb2dda1ea946422"),
    (CUDA_BASE + "cuda_ep_cuda13_0.2.0_win-x64.zip", "e204c362a151e157cc56e047c76a3de54dd12c9a55d6ba3b1068686f4b47a489",
     "onnxruntime_providers_cuda.dll",
     "onnxruntime_providers_cuda-0.2.0-cuda13-windows-x86_64.dll", "ecbd0f4a75c172a63b93bf93cb4484b24aa7d488c99b957f55b86a77f195225f"),
]
# Apple silicon and Linux x86_64 and aarch64 without Microsoft's usage
# uploader: ONNX Runtime 1.30.0 built by scripts/models/build_onnxruntime.sh
# (`--no_telemetry`, otherwise the build.py flags of Microsoft's release build
# of the platform, but third-party libraries through ORT's FetchContent path
# pinned by cmake/deps.txt instead of vcpkg's ports — versions can differ
# from vcpkg's, e.g. Boost.MP11 — with ORT's own patches) from the commit Microsoft's library names. CPU outputs bit-identical to
# Microsoft's library of the same platform: macOS on the 15 ONNX files of the
# QA model folder (notes: benchmark-results/ortt2-2026-11-18/REPORT.md),
# Linux x86_64 on 20 model files incl. Moebius, SDXL VAE and the Super
# Resolution CPU graphs (notes: benchmark-results/ortt3-2026-11-18/linux.md),
# Linux aarch64 only under qemu-user emulation, on the model files listed in
# notes: benchmark-results/ortt3-2026-11-18/linux-arm64.md (no arm64 hardware
# run yet), Windows x64 on 14 ONNX files from the QA model folder (39
# outputs); one synthetic input per model, which supports equality only for
# the tested cases. Both Windows builds matched Microsoft's CPU outputs. See
# benchmark-results/ortt3-2026-11-18/windows/report.md#build-a-verification
# for the /Qspectre build's SHA-256 and verification results.
# On Windows build_onnxruntime.ps1 also drops the ETW
# telemetry provider, which `--no_telemetry` alone keeps. Builds are not byte-reproducible across build directories
# (embedded paths), so each library comes from `--own-runtime DIR` and its
# SHA-256 is pinned here. (pack name, SHA-256, used_by)
ORT130_OWN = [
    ("libonnxruntime-1.30.0-notelemetry-macos-aarch64.dylib",
     "49a8b6906c0e09c26e078bec8b53b1cfcb2be366e70cfa58b95bf812f9c57cde",
     "Runtime for all models on Apple silicon Macs, bundled by the opt-in build (RAWTONIC_BUNDLE_ONNX=1) since 2026-11-19"),
    ("libonnxruntime-1.30.0-notelemetry-linux-x86_64.so",
     "620d32796c8ff40f23431e37bf417107635bf3f3d40398c5ffbbf370de3f1ad4",
     "Runtime for all models on Linux x86_64, bundled by the opt-in build (RAWTONIC_BUNDLE_ONNX=1) since 2026-11-19"),
    ("libonnxruntime-1.30.0-notelemetry-linux-aarch64.so",
     "870f287be9adac99845de22fdd1f1996f8ca10f048396a5a64b74666a2268199",
     "Runtime for all models on Linux aarch64, bundled by the opt-in build (RAWTONIC_BUNDLE_ONNX=1) since 2026-11-19"),
    ("onnxruntime-1.30.0-notelemetry-windows-x86_64.dll",
     "72c305db97f93d1ce6c4d0bcd5cc312d9f3a6044efdb74c7ffd871553d0e3434",
     "Runtime for all models on Windows x64, bundled by the opt-in build (RAWTONIC_BUNDLE_ONNX=1) since 2026-11-19"),
]
ORT130_OWN_ENTRY = {
    "source": "ONNX Runtime 1.30.0 (commit f2c39fe2f838cf35ce7da92824f5a5e3ee6e88a7), built by Rawtonic without telemetry (scripts/models/build_onnxruntime.sh, build_onnxruntime.ps1 on Windows)",
    "license": "MIT",
    "license_files": ["onnxruntime-MIT.txt", "onnxruntime-1.30.0-ThirdPartyNotices.txt"],
}
ORT130_ENTRY = {
    "used_by": "Runtime for all models on Windows arm64 (bundled by the opt-in build, RAWTONIC_BUNDLE_ONNX=1); on Windows x64, Linux and Apple silicon Macs until 2026-11-19, when the own build (ORT130_OWN) replaced it",
    "source": "ONNX Runtime 1.30.0 release (github.com/microsoft/onnxruntime)",
    "license": "MIT",
    "license_files": ["onnxruntime-MIT.txt", "onnxruntime-1.30.0-ThirdPartyNotices.txt"],
}
WEBGPU_ENTRY = {
    "used_by": "GPU for the AI models on Windows (Direct3D 12) and Linux (Vulkan), bundled beside the runtime",
    "source": "ONNX Runtime WebGPU plugin execution provider 0.4.0 (Microsoft; PyPI onnxruntime-ep-webgpu, built from ONNX Runtime 1.30.0), library unchanged",
    "license": "MIT (includes Dawn, BSD-3-Clause; notices as ONNX Runtime 1.30.0)",
    "license_files": ["onnxruntime-MIT.txt", "onnxruntime-1.30.0-ThirdPartyNotices.txt"],
}
CUDA_ENTRY = {
    "used_by": "NVIDIA GPUs for the AI models (optional; install_models.sh --cuda), with the user's CUDA 13 and cuDNN 9",
    "source": "ONNX Runtime CUDA plugin execution provider 0.2.0 (Microsoft, github.com/microsoft/onnxruntime release plugin-ep-cuda/v0.2.0), unchanged",
    "license": "MIT (CUDA and cuDNN are not included)",
    "license_files": ["onnxruntime-MIT.txt", "onnxruntime-1.30.0-ThirdPartyNotices.txt"],
}

ORT_ENTRY = {
    "used_by": "Runtime for all models (bundled by the opt-in build, RAWTONIC_BUNDLE_ONNX=1)",
    "source": "ONNX Runtime 1.22.0 release (github.com/microsoft/onnxruntime)",
    "license": "MIT",
    "license_files": ["onnxruntime-MIT.txt", "onnxruntime-ThirdPartyNotices.txt"],
}


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def fetch(url: str, expected: str, cache: Path, name: str | None = None) -> Path:
    target = cache / (name or url.rsplit("/", 1)[1])
    if not target.exists() or sha256(target) != expected:
        partial = target.with_suffix(target.suffix + ".part")
        with urllib.request.urlopen(url) as response, partial.open("wb") as out:
            shutil.copyfileobj(response, out)
        partial.replace(target)
    actual = sha256(target)
    if actual != expected:
        sys.exit(f"{url}: SHA-256 {actual}, expected {expected}")
    return target


def place(source: Path, out: Path, name: str, expected: str | None = None) -> dict:
    target = out / name
    if target.exists():
        sys.exit(f"{target} exists; build into an empty directory")
    shutil.copyfile(source, target)
    digest = sha256(target)
    if expected and digest != expected:
        sys.exit(f"{name}: SHA-256 {digest}, expected {expected}")
    return {"file": name, "size": target.stat().st_size, "sha256": digest}


def carry_over(previous: Path, out: Path) -> tuple[list[dict], dict[str, str]]:
    """The files of an earlier pack, copied unchanged and checked against its
    models.json; returns their entries and SHA-256 by name."""
    own = {name: used_by for name, _, used_by in ORT130_OWN}
    entries = []
    for entry in json.loads((previous / "models.json").read_text())["files"]:
        meta = {k: v for k, v in entry.items() if k not in ("file", "size", "sha256")}
        if entry["file"] in own:
            # The description follows the pins here, not an older pack's
            # (whether the app bundles the library changes over time).
            meta |= {"used_by": own[entry["file"]]} | ORT130_OWN_ENTRY
        entries.append(place(previous / entry["file"], out, entry["file"], entry["sha256"]) | meta)
    return entries, {entry["file"]: entry["sha256"] for entry in entries}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("out", type=Path)
    parser.add_argument("--cache", type=Path, default=Path("model-pack-cache"))
    parser.add_argument("--previous", type=Path, help="earlier pack whose files are carried over unchanged")
    parser.add_argument("--fast-denoise", type=Path,
                        help="Rawtonic's trained Fast AI Denoise network (FAST_DENOISE)")
    parser.add_argument("--xtrans-denoise", type=Path,
                        help="Rawtonic's trained X-Trans AI Denoise network (XTRANS_DENOISE)")
    parser.add_argument("--own-runtime", type=Path,
                        help="folder with the ONNX Runtime libraries build_onnxruntime.sh built (ORT130_OWN)")
    args = parser.parse_args()
    # Before anything is written: a missing or rebuilt own runtime library
    # (another SHA-256) fails here, not halfway through the pack. Libraries
    # the previous pack carries are checked against the pins when carried.
    # src-tauri/build.rs bundles them since pack-2026-11-19, so a pack
    # without them would break the app's runtime build.
    in_previous = set()
    if args.previous is not None:
        in_previous = {entry["file"] for entry in
                       json.loads((args.previous / "models.json").read_text())["files"]}
    for name, expected, _ in ORT130_OWN:
        if name in in_previous:
            continue
        if args.own_runtime is None:
            sys.exit(f"{name}: missing; pass --previous with a pack that has it "
                     "(pack-2026-11-19 or later) or --own-runtime DIR")
        source = args.own_runtime / name
        if not source.is_file():
            sys.exit(f"{source} missing")
        if sha256(source) != expected:
            sys.exit(f"{source}: SHA-256 {sha256(source)}, expected {expected}")
    args.out.mkdir(parents=True, exist_ok=True)
    args.cache.mkdir(parents=True, exist_ok=True)
    entries, carried = carry_over(args.previous, args.out) if args.previous else ([], {})

    def todo(pinned: dict[str, str | None]) -> bool:
        """Whether a step has to run: some of its files are not carried over.
        A carried file must have the SHA-256 pinned here (None: not pinned)."""
        for name, expected in pinned.items():
            if name in carried and expected and carried[name] != expected:
                sys.exit(f"{name}: SHA-256 {carried[name]} in the previous pack, expected {expected}")
        return any(name not in carried for name in pinned)

    for model in DIRECT:
        if not todo({model["file"]: model["sha256"]}):
            continue
        source = fetch(model["url"], model["sha256"], args.cache, model["file"])
        meta = {k: v for k, v in model.items() if k not in ("file", "sha256")}
        entries.append(place(source, args.out, model["file"], model["sha256"]) | meta)

    relight_name = "relight_geometry_da3_base.onnx"
    if todo({relight_name: RELIGHT_SHA256}):
        relight_dir = args.cache / "relight"
        subprocess.run(RELIGHT_EXPORT + [str(relight_dir)], check=True)
        entries.append(place(relight_dir / relight_name, args.out, relight_name, RELIGHT_SHA256) | RELIGHT_ENTRY)

    if todo({f"sam_vit_b_01ec64_{part}.onnx": None for part in ("encoder", "decoder")}):
        from export_sam import export  # needs torch; imported only when building

        checkpoint = fetch(SAM_CHECKPOINT["url"], SAM_CHECKPOINT["sha256"], args.cache)
        for path in export(checkpoint, args.cache / "sam"):
            if path.name in carried:  # a group step builds all its files; carried ones stay
                continue
            entries.append(place(path, args.out, path.name) | SAM_ENTRY | {"checkpoint_sha256": SAM_CHECKPOINT["sha256"]})

    if todo(SAM2_SHA256):
        from export_sam2 import export as export_sam2

        checkpoint = fetch(SAM2_CHECKPOINT["url"], SAM2_CHECKPOINT["sha256"], args.cache)
        for path in export_sam2(checkpoint, "tiny", args.cache / "sam2"):
            if path.name in carried:  # a group step builds all its files; carried ones stay
                continue
            entries.append(place(path, args.out, path.name, SAM2_SHA256[path.name]) | SAM2_ENTRY
                           | {"checkpoint_sha256": SAM2_CHECKPOINT["sha256"]})
    if todo(SAM2_COREML_SHA256):
        checkpoint = fetch(SAM2_CHECKPOINT["url"], SAM2_CHECKPOINT["sha256"], args.cache)
        sam2_coreml = args.cache / "sam2-coreml"
        subprocess.run(SAM2_COREML_EXPORT + [str(checkpoint), str(sam2_coreml)], check=True,
                       env=os.environ | {"SAM2_BUILD_CUDA": "0"})
        for name, expected in SAM2_COREML_SHA256.items():
            if name in carried:  # a group step builds all its files; carried ones stay
                continue
            entries.append(place(sam2_coreml / name, args.out, name, expected) | SAM2_COREML_ENTRY
                           | {"checkpoint_sha256": SAM2_CHECKPOINT["sha256"]})

    if todo(dict.fromkeys(SIGLIP_USE)):
        from export_siglip2 import export as export_siglip2

        for path in export_siglip2(args.cache / "siglip2"):
            if path.name in carried:  # a group step builds all its files; carried ones stay
                continue
            entries.append(place(path, args.out, path.name) | {"used_by": SIGLIP_USE[path.name]} | SIGLIP_ENTRY)
    if todo(SIGLIP_TEXT_EXT_SHA256):
        from external_data import check as check_external, convert as external_data

        text, tokenizer = args.out / "siglip2_text.onnx", args.out / "siglip2_tokenizer.json"
        converted = external_data(text, Path(tempfile.mkdtemp(dir=args.cache)), "siglip2_text_ext")
        check_external(text, converted[0], tokenizer)
        for path in converted:
            if path.name in carried:  # a group step builds all its files; carried ones stay
                continue
            entries.append(place(path, args.out, path.name, SIGLIP_TEXT_EXT_SHA256[path.name])
                           | {"used_by": SIGLIP_TEXT_EXT_USE} | SIGLIP_ENTRY | {
                               "source": SIGLIP_ENTRY["source"] + "; weights saved as external data by "
                                         "scripts/models/external_data.py"})

    if todo({"skyseg_upernet_convnext_t.onnx": SKY_SHA256}):
        from export_sky import export as export_sky

        sky = export_sky(args.cache / "sky")
        entries.append(place(sky, args.out, sky.name, SKY_SHA256) | SKY_ENTRY)
    if todo({"landscape_upernet_convnext_t.onnx": LANDSCAPE_SHA256}):
        from export_landscape import export as export_landscape

        landscape = export_landscape(args.cache / "landscape")
        entries.append(place(landscape, args.out, landscape.name, LANDSCAPE_SHA256) | LANDSCAPE_ENTRY)
    if todo(SKY_COREML_SHA256):
        sky_coreml = args.cache / "sky-coreml"
        subprocess.run(SUBJECT_COREML_EXPORT[:-1] + [str(Path(__file__).resolve().parent / "convert_sky_coreml.py"),
                                                     str(sky_coreml)],
                       check=True, env=os.environ | {"PYTHONHASHSEED": "0"})
        for name, expected in SKY_COREML_SHA256.items():
            if name in carried:  # a group step builds all its files; carried ones stay
                continue
            entries.append(place(sky_coreml / name, args.out, name, expected) | SKY_COREML_ENTRY)

    if todo({"birefnet_subject.onnx": SUBJECT_SHA256}):
        from export_birefnet import export as export_birefnet

        subject = export_birefnet(args.cache / "subject")
        entries.append(place(subject, args.out, subject.name, SUBJECT_SHA256) | SUBJECT_ENTRY)
    if todo(SUBJECT_LOW_PEAK_SHA256):
        low_peak = args.cache / "subject-low-peak"
        source = args.out / "birefnet_subject.onnx"  # placed above, SHA-256 checked
        subprocess.run(SUBJECT_LOW_PEAK_EXPORT + [str(source), str(low_peak)], check=True)
        for name, expected in SUBJECT_LOW_PEAK_SHA256.items():
            if name not in carried:
                entries.append(place(low_peak / name, args.out, name, expected) | SUBJECT_LOW_PEAK_ENTRY)
    if todo(SUBJECT_COREML_SHA256):
        subject_coreml = args.cache / "subject-coreml"
        subprocess.run(SUBJECT_COREML_EXPORT + [str(subject_coreml), "--precision", "fp16"], check=True)
        for name, expected in SUBJECT_COREML_SHA256.items():
            if name in carried:  # a group step builds all its files; carried ones stay
                continue
            entries.append(place(subject_coreml / name, args.out, name, expected) | SUBJECT_COREML_ENTRY)

    if todo({FAST_DENOISE["file"]: FAST_DENOISE["sha256"]}):
        if args.fast_denoise is None:
            sys.exit(f"{FAST_DENOISE['file']}: missing; pass --fast-denoise FILE or --previous with a pack that has it")
        meta = {k: v for k, v in FAST_DENOISE.items() if k not in ("file", "sha256")}
        entries.append(place(args.fast_denoise, args.out, FAST_DENOISE["file"], FAST_DENOISE["sha256"]) | meta)

    if todo({XTRANS_DENOISE["file"]: XTRANS_DENOISE["sha256"]}):
        if args.xtrans_denoise is None:
            sys.exit(f"{XTRANS_DENOISE['file']}: missing; pass --xtrans-denoise FILE or --previous with a pack that has it")
        meta = {k: v for k, v in XTRANS_DENOISE.items() if k not in ("file", "sha256")}
        entries.append(place(args.xtrans_denoise, args.out, XTRANS_DENOISE["file"], XTRANS_DENOISE["sha256"]) | meta)

    if todo(MATCHFILTER_MIXED_SHA256):
        nlmf_mixed = args.cache / "nlmf-mixed"
        subprocess.run(MATCHFILTER_MIXED_EXPORT + [str(nlmf_mixed)], check=True)
        for name, expected in MATCHFILTER_MIXED_SHA256.items():
            if name in carried:  # a group step builds all its files; carried ones stay
                continue
            entries.append(place(nlmf_mixed / name, args.out, name, expected) | MATCHFILTER_MIXED_ENTRY)

    if todo(MOEBIUS_SHA256):
        moebius = args.cache / "moebius-coreml"
        subprocess.run(MOEBIUS_EXPORT + [str(moebius), "--cache", str(args.cache / "moebius")], check=True)
        for name, expected in MOEBIUS_SHA256.items():
            if name in carried:  # a group step builds all its files; carried ones stay
                continue
            entry = SDXL_VAE_ENTRY if name.startswith("sdxl_vae_") else MOEBIUS_ENTRY
            entries.append(place(moebius / name, args.out, name, expected) | entry)
    if todo(MOEBIUS_ONNX_SHA256):
        moebius_onnx = args.cache / "moebius-onnx"
        subprocess.run(MOEBIUS_ONNX_EXPORT + [str(moebius_onnx), "--cache", str(args.cache / "moebius"), "--onnx",
                                              "--no-coreml"], check=True)
        for name, expected in MOEBIUS_ONNX_SHA256.items():
            if name in carried:  # a group step builds all its files; carried ones stay
                continue
            entry = SDXL_VAE_ENTRY if name.startswith("sdxl_vae_") else MOEBIUS_ENTRY
            entries.append(place(moebius_onnx / name, args.out, name, expected) | entry | {
                "used_by": entry["used_by"].replace("(Core ML, macOS)", "(ONNX on a GPU, Windows and Linux)"),
                "source": entry["source"].replace("(Core ML, fp16)", "--onnx (ONNX, fp16 weights, fp32 compute)"),
            })

    if todo(SUPERRES_SHA256):
        superres = args.cache / "superres"
        subprocess.run(SUPERRES_EXPORT + [str(superres)], check=True)
        for name, expected in SUPERRES_SHA256.items():
            if name in carried:  # a group step builds all its files; carried ones stay
                continue
            entries.append(place(superres / name, args.out, name, expected) | SUPERRES_ENTRY)

    if todo(SUPERRES_CPU_SHA256):
        superres = args.cache / "superres-cpu"
        subprocess.run(SUPERRES_EXPORT + [str(superres), "--cpu-only"], check=True)
        for name, expected in SUPERRES_CPU_SHA256.items():
            if name not in carried:
                entries.append(place(superres / name, args.out, name, expected) | SUPERRES_ENTRY | {
                    "source": SUPERRES_ENTRY["source"] + "; CPU conversion runs the rotations sequentially (same weights and average)",
                })

    if todo(SUPERRES_SINGLE_SHA256):
        superres = args.cache / "superres-single"
        subprocess.run(SUPERRES_EXPORT + [str(superres), "--single"], check=True)
        for name, expected in SUPERRES_SINGLE_SHA256.items():
            if name in carried:  # a group step builds all its files; carried ones stay
                continue
            coreml = "_coreml_" in name
            entries.append(place(superres / name, args.out, name, expected) | SUPERRES_ENTRY | {
                "used_by": SUPERRES_ENTRY["used_by"] + ", Fast quality" + (" (Core ML, macOS)" if coreml else ""),
                "source": SUPERRES_ENTRY["source"].replace(
                    "with each tile's four right-angle rotations averaged and clamped (ONNX fp32; Core ML fp16)",
                    "--single: each tile enlarged once (no rotation average) and clamped ("
                    + ("Core ML fp16)" if coreml else "ONNX fp32)")),
            })

    for source, name, expected, fast in SUPERRES_FP16_GRAPHS:
        if not todo({name: expected}):
            continue
        superres = args.cache / "superres-fp16"
        subprocess.run(SUPERRES_FP16_EXPORT + [str(args.out / source), str(superres)], check=True)
        description = SUPERRES_ENTRY["source"]
        if fast:
            description = description.replace(
                "with each tile's four right-angle rotations averaged and clamped (ONNX fp32; Core ML fp16)",
                "--single: each tile enlarged once (no rotation average) and clamped (ONNX fp32)",
            )
        entries.append(place(superres / name, args.out, name, expected) | SUPERRES_ENTRY | {
            "used_by": SUPERRES_ENTRY["used_by"] + (", Fast quality" if fast else "") + " on a GPU provider (CUDA, WebGPU)",
            "source": description + "; GPU conversion by scripts/models/convert_superres_fp16.py: "
                                     "weights rounded to fp16 and fp16 compute, fp32 input and output",
        })

    if todo(EASYPORTRAIT_SHA256) or todo(EASYPORTRAIT_COREML_SHA256):
        checkpoint = fetch(EASYPORTRAIT_CHECKPOINT["url"], EASYPORTRAIT_CHECKPOINT["sha256"], args.cache)
        here = Path(__file__).resolve().parent
        easyportrait = args.cache / "easyportrait"
        if todo(EASYPORTRAIT_SHA256):
            subprocess.run(EASYPORTRAIT_ENV + [str(here / "export_easyportrait.py"), str(checkpoint), str(easyportrait)],
                           check=True)
        if todo(EASYPORTRAIT_COREML_SHA256):
            subprocess.run(EASYPORTRAIT_ENV + [str(here / "convert_easyportrait_coreml.py"), str(checkpoint),
                                               str(easyportrait)], check=True, env=os.environ | {"PYTHONHASHSEED": "0"})
        for name, expected in (EASYPORTRAIT_SHA256 | EASYPORTRAIT_COREML_SHA256).items():
            if name in carried:  # a group step builds all its files; carried ones stay
                continue
            entries.append(place(easyportrait / name, args.out, name, expected) | EASYPORTRAIT_ENTRY
                           | {"checkpoint_sha256": EASYPORTRAIT_CHECKPOINT["sha256"]})

    if todo(FACES_SHA256):
        faces = args.cache / "faces-out"
        subprocess.run(FACES_EXPORT + [str(faces), "--cache", str(args.cache / "faces")], check=True)
        for name, expected in FACES_SHA256.items():
            if name in carried:  # a group step builds all its files; carried ones stay
                continue
            entries.append(place(faces / name, args.out, name, expected) | {"used_by": FACES_USE[name]} | FACES_ENTRY)

    for archive_name, member, name, expected in ORT + ORT123:
        if not todo({name: expected}):
            continue
        base = ORT123_BASE if "1.23.2" in archive_name else ORT_BASE
        meta = ORT_ENTRY if base == ORT_BASE else ORT_ENTRY | {
            "source": "ONNX Runtime 1.23.2 release (github.com/microsoft/onnxruntime)",
            "license_files": ["onnxruntime-MIT.txt", "onnxruntime-1.23.2-ThirdPartyNotices.txt"],
        }
        archive = args.cache / archive_name
        if not archive.exists():
            fetch_url = base + archive_name
            with urllib.request.urlopen(fetch_url) as response, archive.open("wb") as out:
                shutil.copyfileobj(response, out)
        extracted = args.cache / name
        if archive_name.endswith(".zip"):
            with zipfile.ZipFile(archive) as bundle:
                extracted.write_bytes(bundle.read(member))
        else:
            with tarfile.open(archive) as bundle:
                extracted.write_bytes(bundle.extractfile(member).read())
        entries.append(place(extracted, args.out, name, expected) | {"url": base + archive_name} | meta)

    for files, meta in ((ORT130, ORT130_ENTRY), (WEBGPU, WEBGPU_ENTRY), (CUDA, CUDA_ENTRY)):
        for url, archive_sha, member, name, expected in files:
            if not todo({name: expected}):
                continue
            archive = fetch(url, archive_sha, args.cache)
            extracted = args.cache / name
            if archive.name.endswith((".zip", ".whl")):
                with zipfile.ZipFile(archive) as bundle:
                    extracted.write_bytes(bundle.read(member))
            else:
                with tarfile.open(archive) as bundle:
                    extracted.write_bytes(bundle.extractfile(member).read())
            entries.append(place(extracted, args.out, name, expected) | {"url": url} | meta)

    for name, expected, used_by in ORT130_OWN:
        if not todo({name: expected}):
            continue
        # Checked before anything was written (top of main).
        entries.append(place(args.own_runtime / name, args.out, name, expected)
                       | {"used_by": used_by} | ORT130_OWN_ENTRY)

    licenses = args.out / "licenses"
    licenses.mkdir(exist_ok=True)
    for name in sorted({f for entry in entries for f in entry["license_files"]}):
        shutil.copyfile(LICENSES / name, licenses / name)
    (args.out / "models.json").write_text(json.dumps({"version": 1, "files": entries}, indent=2) + "\n")
    for entry in entries:
        print(f"{entry['sha256']}  {entry['size']:>11}  {entry['file']}")


if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    main()
