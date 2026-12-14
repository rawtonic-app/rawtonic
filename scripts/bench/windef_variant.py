"""Print a temporary git patch for the instrumented CLI. See windef_trace.py."""

from argparse import ArgumentParser
from difflib import unified_diff
from pathlib import Path


def emit(path, changes):
    original = Path(path).read_text(encoding="utf-8")
    shader = original
    for old, new, count in changes:
        assert shader.count(old) == count, old
        shader = shader.replace(old, new)
    print(
        "".join(
            unified_diff(
                original.splitlines(True),
                shader.splitlines(True),
                "a/" + path,
                "b/" + path,
            )
        ),
        end="",
    )


arg = ArgumentParser(description=__doc__)
arg.add_argument(
    "--stage",
    choices=(
        "input",
        "amounts",
        "nr",
        "detail",
        "tone",
        "display",
        "gate",
        "chroma",
        "strength",
        "closest",
        "level",
    ),
)
arg.add_argument("--warp", choices=("fma", "offset", "contract"))
arg.add_argument(
    "--soft", type=float, help="fractional half-width around squared distance cutoff"
)
arg.add_argument("--coarse-only", action="store_true")
arg.add_argument("--fine-only", action="store_true")
arg.add_argument(
    "--distance",
    type=int,
    help="tag the first reconstructed level, read through --stage level",
)
arg.add_argument("--lens", action="store_true")
arg.add_argument(
    "--fade", type=float, help="relative width on the negative side of zero"
)
arg.add_argument(
    "--shift", type=float, help="multiply squared distance cutoff for diagnosis"
)
args = arg.parse_args()

if args.stage:
    samples = {
        "input": "initial_linear_rgb",
        "level": "textureLoad(chroma_pyramid_texture, absolute_coord_i/2 - vec2<i32>(adjustments.global.color_noise_window.xy),0).yzw",
        "amounts": "vec3<f32>(t_luma_nr, t_color_nr, t_sharpness)",
        "nr": "apply_noise_reduction(initial_linear_rgb, absolute_coord_i, t_luma_nr, t_color_nr, scale, is_raw)",
        "detail": "locally_contrasted_rgb",
        "tone": "default_tonemapped",
        "display": "final_rgb",
    }
    extra = []
    if args.stage not in samples:
        samples[args.stage] = "probe"
        extra.append(
            (
                "if (DEFER_OUTPUT) {",
                "if (DEFER_OUTPUT) { let force_probe = " + samples["nr"] + ";",
                1,
            )
        )
        extra.append(
            (
                "var<private> ms_plain:",
                "var<private> probe: vec3<f32>;\nvar<private> ms_plain:",
                1,
            )
        )
        marker, expr = {
            "gate": ("ms_plain = plain;", "vec3<f32>(nearest*inv2, guide.y, plain.w)"),
            "chroma": (
                "let off = abs(ab - own);",
                "vec3<f32>(center_e.y, center_e.w, ab.y)",
            ),
            "strength": (
                "let off = abs(ab - own);",
                "vec3<f32>(sqrt(aware2), g0, cd.y)",
            ),
            "closest": (
                "let off = abs(ab - own);",
                "vec3<f32>(sqrt(aware2), guide.y, c0.y)",
            ),
        }[args.stage]
        extra.append((marker, marker + " probe = " + expr + ";", 1))
    emit(
        "crates/gpu/src/shaders/shader.wgsl",
        extra
        + [
            (
                "textureStore(output_texture, id.xy, vec4<f32>(final_rgb, original_alpha));",
                "textureStore(output_texture, id.xy, vec4<f32>("
                + samples[args.stage]
                + ", original_alpha));",
                1,
            ),
            (
                "var final_rgb = encode_output(deferred.rgb);",
                "var final_rgb = deferred.rgb;",
                1,
            ),
            (
                "vec4<f32>(clamp(final_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), deferred.a)",
                "vec4<f32>(final_rgb, deferred.a)",
                1,
            ),
        ],
    )

changes = []
if args.warp:
    for channel in ("vr", "vb"):
        for axis in ("x", "y"):
            center = f"P.c{axis}"
            pos = "s" + axis
            old = f"{center} + ({pos} - {center}) * {channel}"
            alt = {
                "fma": f"fma({pos} - {center}, {channel}, {center})",
                "offset": f"{pos} + ({pos} - {center}) * ({channel} - 1.0)",
                "contract": f"{pos} * {channel} + {center} * (1.0 - {channel})",
            }
            changes.append((old, alt[args.warp], 1))
if args.lens:
    changes.extend(
        [
            ("sx = lcx + dx * scale;", "sx = sx + dx * (scale - 1.0);", 2),
            ("sy = lcy + dy * scale;", "sy = sy + dy * (scale - 1.0);", 2),
        ]
    )
if changes:
    emit("crates/engine/src/shaders/warp.wgsl", changes)

if args.distance:
    # Only level 1. The proxy is for this one measurement of the finest
    # reconstruction of a full image, before conversion to f16.
    emit(
        "crates/gpu/src/shaders/color_noise.wgsl",
        [
            (
                "let use_plain = nearest",
                """if (textureDimensions(fifth_texture).x == WIDTHu) {
            textureStore(output_f32, t, vec4<f32>(nearest * inv2, k, 0.0, 0.0));
            return;
        }
        let use_plain = nearest""".replace("WIDTH", str(args.distance)),
                1,
            ),
        ],
    )

if args.soft:
    assert 0 < args.soft < 1 and not args.stage
    low, high = 1 - args.soft, 1 + args.soft
    if not args.fine_only:
        emit(
            "crates/gpu/src/shaders/color_noise.wgsl",
            [
                (
                    "nearest * inv2 > params.aware_far",
                    f"nearest * inv2 >= {high} * params.aware_far",
                    1,
                ),
                (
                    """r = ra / sw;
            detail = f - ca / sw;""",
                    f"""let fade = smoothstep({low} * params.aware_far, {high} * params.aware_far, nearest * inv2);
            r = mix(ra / sw, r, fade);
            detail = mix(f - ca / sw, detail, fade);""",
                    1,
                ),
            ],
        )
    if not args.coarse_only:
        emit(
            "crates/gpu/src/shaders/shader.wgsl",
            [
                (
                    "nearest * inv2 > adjustments.global.color_noise_aware_far",
                    f"nearest * inv2 >= {high} * adjustments.global.color_noise_aware_far",
                    1,
                ),
                (
                    """if (both_aware) {
        return out / sw;""",
                    f"""let cutoff = adjustments.global.color_noise_aware_far;
    let fade = smoothstep({low} * cutoff, {high} * cutoff, nearest * inv2);
    if (both_aware) {{
        return mix(out / sw, plain, fade);""",
                    1,
                ),
                (
                    "return vec4<f32>(plain.xy, out.zw / sw);",
                    "return vec4<f32>(plain.xy, mix(out.zw / sw, plain.zw, fade));",
                    1,
                ),
            ],
        )
if args.fade:
    assert args.fade > 0
    emit(
        "crates/engine/src/shaders/edge_fringe.wgsl",
        [
            (
                "if !all_finite(p) || p.x < 0.0 || p.y < 0.0 || p.z < 0.0 {",
                f"""let threshold = {args.fade} * max(max(p.x, p.y), max(p.z, 1e-6));
    let lo = min(p.x, min(p.y, p.z));
    if !all_finite(p) || lo <= -threshold {{""",
                2,
            ),
            (
                "kept(p, vec3<f32>(red * red, p.y, blue * blue))",
                "soften(p, kept(p, vec3<f32>(red * red, p.y, blue * blue)), lo, threshold)",
                1,
            ),
            ("kept(p, moved)", "soften(p, kept(p, moved), lo, threshold)", 1),
            (
                "fn enc(v: f32)",
                """fn soften(p: vec3<f32>, moved: vec3<f32>, lo: f32, threshold: f32) -> vec3<f32> {
    if lo >= 0.0 { return moved; }
    return mix(p, moved, smoothstep(-threshold, 0.0, lo));
}

fn enc(v: f32)""",
                1,
            ),
        ],
    )

if args.shift:
    assert not args.soft and (not args.stage or args.coarse_only)
    if not args.fine_only:
        emit(
            "crates/gpu/src/shaders/color_noise.wgsl",
            [
                (
                    "nearest * inv2 > params.aware_far",
                    f"nearest * inv2 > {args.shift} * params.aware_far",
                    1,
                )
            ],
        )
    if not args.coarse_only:
        emit(
            "crates/gpu/src/shaders/shader.wgsl",
            [
                (
                    "nearest * inv2 > adjustments.global.color_noise_aware_far",
                    f"nearest * inv2 > {args.shift} * adjustments.global.color_noise_aware_far",
                    1,
                )
            ],
        )
