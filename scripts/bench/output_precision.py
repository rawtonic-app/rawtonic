"""Study the RAW sRGB output stage in isolation. Run at repo root with numpy and wgpu.
Optional .npy input is N x 3 signed display RGB immediately before encode_output.
"""

import re
import sys
from pathlib import Path

import numpy as np
import wgpu
from wgpu.utils.compute import compute_with_buffers

src = Path("crates/gpu/src/shaders/shader.wgsl").read_text()


def section(first, after):
    return src[src.index(first) : src.index(after, src.index(first))]


def gpu(d):
    # Keep both shader paths. Specialise only the uniform values for RAW sRGB.
    shader = (
        section("fn srgb_to_linear(", "// Scene-linear colour clipped")
        + section("fn encode_signed(", "// Display values → linear")
        + section("const PROOF_WARNING_COLOUR:", "// The clipping warnings' tests")
    )
    shader = shader.replace("adjustments.global.gamut_mapping", "2u")
    shader = shader.replace("adjustments.global.output_space", "vec3<u32>(0u)")
    for name in ("output_matrix", "proof_matrix", "proof_inverse"):
        shader = shader.replace("adjustments.global." + name, "identity")
    shader += """
const identity = mat3x3<f32>(1.,0.,0.,0.,1.,0.,0.,0.,1.);
@group(0) @binding(0) var<storage,read> inputs: array<vec4<f32>>;
@group(0) @binding(1) var<storage,read_write> outputs: array<vec4<f32>>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&inputs)) { return; }
    let d = inputs[id.x].xyz;
    let lin = decode_signed(d);
    let eased = ease_into_gamut(lin, identity);
    outputs[3u*id.x] = vec4<f32>(lin, 0.);
    outputs[3u*id.x+1u] = vec4<f32>(eased, 0.);
    outputs[3u*id.x+2u] = vec4<f32>(encode_output(d), 0.);
}
"""
    padded = np.pad(d.astype("f"), ((0, 0), (0, 1)))
    buf = compute_with_buffers(
        {0: padded}, {1: padded.nbytes * 3}, shader, n=(len(d) + 63) // 64
    )
    return np.frombuffer(buf[1], "f").reshape(-1, 3, 4)[:, :, :3].astype(float)


def matrix(key, rows):
    return np.array(
        [
            np.fromstring(
                re.search(rf"const CAM_{key}_{row}: .*?\((.*?)\);", src).group(1),
                sep=",",
            )
            for row in rows
        ]
    ).T


cin, cout, opp, cone = [
    matrix(k, rows)
    for k, rows in (("IN", "RGB"), ("OUT", "RGB"), ("OPP", "JAB"), ("CONE", "RGB"))
]


def cam(c):
    a = c @ cin
    y = np.maximum(abs(a), 1e-12) ** 0.42
    return (np.sign(a) * y / (y + 27.13)) @ opp


def rgb(j, direction, c):
    a = np.column_stack((j, direction * c[:, None])) @ cone
    y = np.minimum(abs(a), 0.9999)
    return (np.sign(a) * np.maximum(27.13 * y / (1 - y), 1e-12) ** (1 / 0.42)) @ cout


def excess(c):
    return np.maximum(-c, c - 1).max(axis=1)


def crossing(j, slope, direction, lo, hi, left, right):
    side = 0
    for i in range(8):
        t = 0.5 if i < 4 else np.clip(-left / np.maximum(right - left, 1e-12), 0, 1)
        x = lo + (hi - lo) * t
        if i == 7:
            return x
        e = excess(rgb(j + slope * x, direction, x))
        inside = e <= 0
        lo, hi = np.where(inside, x, lo), np.where(inside, hi, x)
        left = np.where(inside, e, np.where(side == 1, left * 0.5, left))
        right = np.where(inside, np.where(side == -1, right * 0.5, right), e)
        if i >= 4:
            side = np.where(inside, -1, 1)


def clipped(c, direction):
    p = cam(np.clip(c, 0, 1))
    j = p[:, 0]
    ch = np.linalg.norm(p[:, 1:], axis=1)
    right = excess(rgb(j, direction, ch))
    zeros = np.zeros_like(j)
    left = excess(rgb(j, direction, zeros))
    root = crossing(j, 0, direction, zeros, ch, left, right)
    return j, np.where(right <= 0, ch, root)


def decode(d):
    x = abs(d)
    return np.sign(d) * np.where(x <= 0.04045, x / 12.92, ((x + 0.055) / 1.055) ** 2.4)


def cpu(d):
    c = decode(d)
    p = cam(c)
    j = p[:, 0].copy()
    ch = np.linalg.norm(p[:, 1:], axis=1)
    direction = p[:, 1:] / np.maximum(ch, 1e-6)[:, None]
    base = ch.copy()
    u = np.zeros_like(j)
    out = excess(c) > 0
    j[out], base[out] = clipped(c[out], direction[out])
    u[out] = np.maximum(ch[out] / np.maximum(base[out], 1e-9), 1)
    focal = np.clip(j, 0.28848386, 0.75139565)
    slope = (j - focal) / np.maximum(ch, 1e-6)
    reach = ch / 0.95
    right = excess(rgb(focal + slope * reach, direction, reach))
    m = ~out & (right > 0)
    edge = crossing(
        focal[m], slope[m], direction[m], ch[m], reach[m], excess(c[m]), right[m]
    )
    u[m] = np.minimum(ch[m] / np.maximum(edge, 1e-9), 1)
    m = (ch >= 1e-6) & (u > 0.95)
    past = u[m] - 0.95
    t = np.minimum(ch[m] / 0.02, 1)
    kept = 1 + ((0.95 + past / (1 + past / 0.05)) / np.minimum(u[m], 1) - 1) * t * t * (
        3 - 2 * t
    )
    eased = c.copy()
    eased[m] = rgb(j[m], direction[m], base[m] * kept)
    final = np.clip(eased, 0, 1)
    restore = excess(eased) > 0
    p = cam(eased[restore])
    ch = np.linalg.norm(p[:, 1:], axis=1)
    direction = p[:, 1:] / np.maximum(ch, 1e-6)[:, None]
    j, base = clipped(eased[restore], direction)
    final[restore] = np.where(
        (ch >= 1e-6)[:, None], np.clip(rgb(j, direction, base), 0, 1), final[restore]
    )
    encoded = np.where(
        final <= 0.0031308, 12.92 * final, 1.055 * final ** (1 / 2.4) - 0.055
    )
    return np.stack((c, eased, encoded), axis=1)


def lab(d):
    xyz = decode(d) @ np.array(
        [[0.4124, 0.2126, 0.0193], [0.3576, 0.7152, 0.1192], [0.1805, 0.0722, 0.9505]]
    )
    xyz /= [0.9505, 1, 1.089]
    x, y, z = np.where(xyz > 0.008856, np.cbrt(xyz), 7.787 * xyz + 16 / 116).T
    return np.column_stack((116 * y - 16, 500 * (x - y), 200 * (y - z)))


def compare(d, a, b):
    delta = np.linalg.norm(lab(a) - lab(b), axis=1)
    i = delta.argmax()
    print("worst", d[i], "=>", a[i], b[i])
    print(
        "max dE76",
        delta.max(),
        "max abs codes",
        abs(a - b).max() * 65535,
        "pixels >256",
        (abs(a - b).max(axis=1) * 65535 > 256).sum(),
    )


if __name__ == "__main__":
    print(wgpu.utils.get_default_device().adapter.info)
    if len(sys.argv) > 1:
        d = np.load(sys.argv[1]).reshape(-1, 3).astype("f")
    else:
        # Signed display values straddling the B=0 face and spanning both
        # WINDEF1 blue examples. Uniform sampling, not a scene distribution.
        d = (
            np.stack(
                np.meshgrid(
                    np.linspace(0.2, 0.95, 64),
                    np.linspace(0.4, 1, 64),
                    np.linspace(-0.35, 0.35, 71),
                ),
                axis=-1,
            )
            .reshape(-1, 3)
            .astype("f")
        )
    g = gpu(d)
    f = cpu(d.astype(float))
    print(len(d), "max abs by stage", abs(g - f).max(axis=(0, 2)))
    print("CPU vs GPU")
    compare(d, f[:, 2], g[:, 2])
    if len(sys.argv) == 1:
        for step in (1e-6, 1 / 65535):
            print("GPU B perturbation", step)
            shift = d + np.array([0, 0, step], dtype="f")
            compare(d, g[:, 2], gpu(shift)[:, 2])
            print("CPU B perturbation", step)
            compare(d, f[:, 2], cpu(shift.astype(float))[:, 2])
    else:
        np.set_printoptions(precision=8)
        for row, a, b in zip(d, f, g):
            print(row, "CPU", a, "GPU", b)
