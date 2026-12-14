"""Print an experimental shader to stdout. Never used by the product build."""
from pathlib import Path

shader = Path("crates/gpu/src/shaders/shader.wgsl").read_text()
start = shader.index("    if (ENABLE_HIGHLIGHTS) {", shader.index("var t_exposure ="))
end = shader.index("    composite_rgb_linear = apply_color_calibration", start)
# Sparse bilateral quadrature on the unexposed frame. Average the EV pull,
# not the colour. Magnitude is a sweep parameter, encoded via Highlights.
shader = shader[:start] + """
    if (t_highlights < 0.0) {
        let first = vec2<i32>(adjustments.source_window.xy);
        let last = first + vec2<i32>(textureDimensions(input_texture)) - vec2<i32>(1);
        let centre = log2(max(get_luma(load_input(absolute_coord_i).rgb), 0.00001526));
        let radius = max(full_dims.x, full_dims.y) * 0.016;
        var sum_pull = 0.0;
        var sum_weight = 0.0;
        for (var j = -2; j <= 2; j++) {
            for (var i = -2; i <= 2; i++) {
                let offset = vec2<f32>(f32(i), f32(j));
                let at = clamp(absolute_coord_i + vec2<i32>(round(offset * radius)), first, last);
                let ev = log2(max(get_luma(load_input(at).rgb), 0.00001526));
                let delta = (ev - centre) / 0.75;
                let weight = exp(-0.5 * (dot(offset, offset) + delta * delta));
                let x = ev + adjustments.global.baseline_exposure;
                sum_pull += weight * smoothstep(-4.5, 0.75, x);
                sum_weight += weight;
            }
        }
        let pull = 2.0 * clamp(-t_highlights / HL_K100, 0.0, 1.0);
        composite_rgb_linear *= exp2(-pull * sum_pull / sum_weight);
    }
""" + shader[end:]
# Shoulder in linear working RGB at the output of the look, before
# the output conversion. Keep all ratios, including negative channels.
marker = "    var range_view = -1.0;"
assert shader.count(marker) == 1
print(shader.replace(marker, """
    if (t_exposure > 0.0) {
        let rgb = decode_signed(default_tonemapped);
        let peak = max(rgb.x, max(rgb.y, rgb.z));
        let knee = 0.88;
        if (peak > knee) {
            let span = 0.985 - knee;
            let t = (peak - knee) / span;
            let limit = knee + span * t * inverseSqrt(1.0 + t*t);
            let ratio = mix(1.0, limit / peak, smoothstep(0.0, 2.0, t_exposure));
            default_tonemapped = encode_signed(rgb * ratio);
        }
    }
""" + marker), end="")
