
// Study only. Stretch encoded colour differences, shifting the origin
// towards the peak as white approaches. Leave a margin at both ends.
fn encode_output(d: vec3<f32>) -> vec3<f32> {
    let rgb = encode_before_satout(d);
    if (adjustments.global.gamut_mapping < 2u || adjustments.global.output_space.x != 0u || adjustments.global.output_space.y != 0u) {
        return rgb;
    }
    let peak = max(rgb.r, max(rgb.g, rgb.b));
    let low = min(rgb.r, min(rgb.g, rgb.b));
    let y = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    let pivot = mix(y, peak, smoothstep(0.7, 0.99, peak));
    let gain = SATOUT_GAIN * smoothstep(0.52, 0.82, y) * smoothstep(0.15, 0.40, peak - low);
    let room = max(0.0, low - 0.01);
    let scale = gain * room / max(room + gain * (pivot - low), 1e-6);
    return rgb + scale * (rgb - vec3<f32>(pivot));
}
