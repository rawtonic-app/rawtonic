"""Original measurement-only WGSL for full-resolution RAW, default controls."""

import math
from pathlib import Path

source = (
    Path(__file__).resolve().parents[3] / "crates/gpu/src/shaders/shader.wgsl"
).read_text()


# Orthonormal DCT-II. Each output gathers four overlapping 4x4 estimates.
# Keep DC, attenuate AC continuously, with a higher noise floor at low
# frequency for correlated demosaic noise. No inverse except at this pixel.
def basis():
    return (
        "mat4x4<f32>("
        + ",".join(
            "vec4<f32>("
            + ",".join(
                str(
                    round(
                        math.cos(math.pi * (x + 0.5) * k / 4)
                        * (math.sqrt(0.5) if k else 0.5),
                        9,
                    )
                )
                for k in range(4)
            )
            + ")"
            for x in range(4)
        )
        + ")"
    )


dct = """
    let B = BASIS;
    var estimate = 0.0;
    for (var i = 0; i < 4; i++) {
        let offset = (coords_i & vec2<i32>(1)) + vec2<i32>((i&1)*2, i&2);
        var tile: mat4x4<f32>;
        for (var x = 0; x < 4; x++) {
            for (var y = 0; y < 4; y++) {
                tile[x][y] = study_sample(coords_i - offset + vec2<i32>(x,y), max_idx);
            }
        }
        let coeff = B * tile * transpose(B);
        var value = 0.0;
        for (var x = 0; x < 4; x++) {
            let threshold = sig * max(vec4<f32>(0.65), vec4<f32>(1.5,1.25,1.0,0.75) - vec4<f32>(0.25*f32(x)));
            let ratio = coeff[x]/threshold;
            let power = ratio * ratio;
            var filtered = coeff[x] * (power * power / (vec4<f32>(1.0) + power * power));
            if (x == 0) { filtered.x = coeff[0][0]; }
            value += dot(B[offset.y], filtered) * B[offset.x][x];
        }
        estimate += value * 0.25;
    }
""".replace("BASIS", basis())

# Sparse nonlocal search. Compare the four axial samples two pixels out,
# plus the pixel at half weight. Self contributes a fixed one sample only.
patch = """
    let reference_patch = study_patch(coords_i,max_idx);
    var total = 1.0;
    var sum = center_luma;
    for (var x = -3; x <= 3; x++) {
        for (var y = -3; y <= 3; y++) {
            if (x == 0 && y == 0) { continue; }
            let p = coords_i + vec2<i32>(x,y)*2;
            let delta = study_patch(p,max_idx) - reference_patch;
            let v = study_sample(p,max_idx);
            let d = center_luma - v;
            let weight = exp2(-((dot(delta,delta)+0.5*d*d)/(4.5*sig*sig)+0.08*f32(x*x+y*y)));
            sum += weight*v;
            total += weight;
        }
    }
    let estimate = sum / total;
"""

helpers = """
fn study_sample(p: vec2<i32>, lim: vec2<i32>) -> f32 {
    return get_luma(load_input(clamp(p,vec2<i32>(0),lim)).rgb);
}

fn study_patch(p: vec2<i32>, lim: vec2<i32>) -> vec4<f32> {
    return vec4<f32>(study_sample(p+vec2<i32>(2,0),lim),study_sample(p-vec2<i32>(2,0),lim),
                     study_sample(p+vec2<i32>(0,2),lim),study_sample(p-vec2<i32>(0,2),lim));
}
"""


def generate(name):
    if name == "base":
        return source
    family, strength, residual, colour = name.split("_")
    a = source.index("fn apply_noise_reduction_default(")
    b = source.index("        var speck_shift", a)
    c = source.index("    if (color_a > 0.001)", b)
    body = """
        let scale_noise = sigma_n * prof * 2.0 * sqrt(max(l2_c, floor));
        let sig = STRENGTH * scale_noise;
    """.replace("STRENGTH", str(float(strength)))
    body += {"d": dct, "p": patch}[family]
    body += """
        new_luma = max(mix(estimate, center_luma, GRAIN),0.0);
        nr_active = true;
        nr_input = vec3<f32>(new_luma);
        nr_fine_keep = smoothstep(0.5, 3.0, abs(new_luma-l2_c)/scale_noise);
    }
    """.replace("GRAIN", str(float(residual)))
    out = source[:a] + helpers + source[a:b] + body + source[c:]
    if float(colour):
        # Return some unfiltered chroma at denoised edges only.
        pos = out.index("    // Built on the (noise-reduced) luminance")
        out = (
            out[:pos]
            + f"    ab = mix(ab, c0, {float(colour)} * nr_fine_keep);\n"
            + out[pos:]
        )
    return out
