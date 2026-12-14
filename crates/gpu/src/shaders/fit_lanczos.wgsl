// Tap tables use the engine's normalized Lanczos weights. Each row starts
// with its first source coordinate, the offset of its weights and their count.
struct Stripe {
    first_source: u32,
    first_output: u32,
    output_rows: u32,
    source_width: u32,
}
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var<storage, read> taps: array<u32>;
@group(0) @binding(2) var<uniform> stripe: Stripe;
@group(0) @binding(3) var positive: texture_storage_2d<rgba32float, write>;
@group(0) @binding(4) var negative: texture_storage_2d<rgba32float, write>;
@group(0) @binding(5) var pos: texture_2d<f32>;
@group(0) @binding(6) var neg: texture_2d<f32>;
@group(0) @binding(7) var result: texture_storage_2d<rgba32float, write>;

// Match the CPU's separately rounded multiplication and addition. The
// finite product is inspected as bits before the sum, so the backend
// cannot contract the tap into a fused multiply-add. Inputs from the
// render texture and normalized weights stay in the finite f32 range.
fn weighted(value: vec3<f32>, weight: f32) -> vec3<f32> {
    let bits = bitcast<vec3<u32>>(value * weight);
    return bitcast<vec3<f32>>(min(bits, vec3<u32>(0xff7fffffu)));
}

@compute @workgroup_size(16, 8)
fn vertical(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= stripe.source_width || id.y >= stripe.output_rows { return; }
    let k = 3u * (stripe.first_output + id.y);
    var p = vec3(0.0);
    var n = vec3(0.0);
    for (var i = 0u; i < taps[k+2u]; i++) {
        let v = textureLoad(src, vec2<i32>(i32(id.x), i32(taps[k]+i-stripe.first_source)), 0).rgb;
        let w = bitcast<f32>(taps[taps[k+1u]+i]);
        p += weighted(max(v, vec3(0.0)), w);
        n += weighted(min(v, vec3(0.0)), w);
    }
    textureStore(positive, id.xy, vec4(p, 0.0));
    textureStore(negative, id.xy, vec4(n, 0.0));
}

@compute @workgroup_size(16, 8)
fn horizontal(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= textureDimensions(result).x || id.y >= stripe.output_rows { return; }
    let k = 3u * id.x;
    var p = vec3(0.0);
    var n = vec3(0.0);
    for (var i = 0u; i < taps[k+2u]; i++) {
        let at = vec2<i32>(i32(taps[k]+i), i32(id.y));
        let w = bitcast<f32>(taps[taps[k+1u]+i]);
        p += weighted(textureLoad(pos, at, 0).rgb, w);
        n += weighted(textureLoad(neg, at, 0).rgb, w);
    }
    textureStore(result, id.xy, vec4(max(p, vec3(0.0)) + min(n, vec3(0.0)), 0.0));
}
