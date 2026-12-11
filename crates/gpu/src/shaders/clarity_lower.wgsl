// Lowered Clarity's fields (clarity_lower.rs, shader.wgsl
// `clarity_lower_gain`): two self-guided filters of the input's log
// luminance e (box radii 0.8 % and 2.5 % of the long edge, ε 4 EV²) and the
// light a 1 % Gaussian spreads in linear light over the same blur of e (the
// "glow"), on blocks of `step` × `step` pixels anchored at the photo's
// origin. Guided filters as He and Sun's fast form: the box means and the
// coefficients a, b on the blocks, the coefficients' box means read
// bilinearly by the main pass and applied to the pixel's own e
// (B = A · e + B₀), so edges stay as sharp as the input.
//
// The output texture holds `blocks_y` rows of (A₁, B₁, A₂, B₂) and below
// them `blocks_y` rows of (glow, 0, 0, 0). Every field is offset-free in e
// except B₀, which the main pass only uses as e − B, so Exposure and white
// balance do not move it.

struct Params {
    step: u32,
    origin_x: u32,
    origin_y: u32,
    blocks_x: u32,
    blocks_y: u32,
    window_x: u32,
    window_y: u32,
    window_width: u32,
    window_height: u32,
    // Bit 1: the input is sRGB-encoded (not a RAW).
    flags: u32,
    // Box radii (blocks) of the two guided filters, the glow's Gaussian
    // sigma (blocks) and its reach.
    radius1: u32,
    radius2: u32,
    glow_sigma: f32,
    glow_reach: u32,
    eps: f32,
    _pad: u32,
}

const E_LO: f32 = -16.0;
const E_HI: f32 = 4.0;
const F16_MAX = 65504.0;

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var destination: texture_storage_2d<rgba32float, write>;
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var glow_destination: texture_storage_2d<rgba32float, write>;

// The log2 luminance the fields are made of (shader.wgsl
// `clarity_lower_level` reads the pixel's own the same way).
fn level_of(c: vec3<f32>) -> f32 {
    var lin = clamp(c, vec3(-F16_MAX), vec3(F16_MAX));
    if ((params.flags & 2u) != 0u) {
        let s = max(lin, vec3<f32>(0.0));
        lin = select(pow((s + 0.055) / 1.055, vec3<f32>(2.4)), s / 12.92, s <= vec3<f32>(0.04045));
    }
    let y = dot(lin, vec3<f32>(0.2126, 0.7152, 0.0722));
    return clamp(log2(max(y, exp2(E_LO))), E_LO, E_HI);
}

// Each block's mean of e and e² (twice, one pair per guided filter) and of
// 2^e and e (the glow's linear light and level). Pixels outside the input
// window do not count; a block with none repeats the nearest window pixel.
@compute @workgroup_size(8, 8, 1)
fn reduce_blocks(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.blocks_x || id.y >= params.blocks_y) { return; }
    let lo = vec2<i32>(i32(params.window_x), i32(params.window_y));
    let hi = lo + vec2<i32>(i32(params.window_width), i32(params.window_height)) - vec2<i32>(1);
    let start = (vec2<i32>(i32(params.origin_x), i32(params.origin_y)) + vec2<i32>(id.xy)) * i32(params.step);
    let first = clamp(start, lo, hi);
    let last = clamp(start + vec2<i32>(i32(params.step) - 1), lo, hi);
    var s = vec4<f32>(0.0);
    for (var y = first.y; y <= last.y; y = y + 1) {
        for (var x = first.x; x <= last.x; x = x + 1) {
            let e = level_of(textureLoad(source, vec2<i32>(x, y) - lo, 0).rgb);
            s += vec4<f32>(e, e * e, exp2(e), 1.0);
        }
    }
    let m = s.xyz / s.w;
    textureStore(destination, id.xy, vec4<f32>(m.x, m.y, m.x, m.y));
    textureStore(glow_destination, id.xy, vec4<f32>(m.z, m.x, 0.0, 0.0));
}

fn radii() -> vec4<i32> {
    let r1 = i32(params.radius1);
    let r2 = i32(params.radius2);
    return vec4<i32>(r1, r1, r2, r2);
}

// Box means along the rows: channels x, y over `radius1`, z, w over
// `radius2`; the edge blocks repeat.
@group(0) @binding(4) var box_source: texture_2d<f32>;

@compute @workgroup_size(8, 8, 1)
fn box_horizontal(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.blocks_x || id.y >= params.blocks_y) { return; }
    let r = radii();
    let last = i32(params.blocks_x) - 1;
    var near = vec2<f32>(0.0);
    var far = vec2<f32>(0.0);
    for (var o = -r.z; o <= r.z; o = o + 1) {
        let v = textureLoad(box_source, vec2<i32>(clamp(i32(id.x) + o, 0, last), i32(id.y)), 0);
        far += v.zw;
        if (abs(o) <= r.x) { near += v.xy; }
    }
    let out = vec4<f32>(near / f32(2 * r.x + 1), far / f32(2 * r.z + 1));
    textureStore(destination, id.xy, out);
}

@compute @workgroup_size(8, 8, 1)
fn box_vertical(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.blocks_x || id.y >= params.blocks_y) { return; }
    let r = radii();
    let last = i32(params.blocks_y) - 1;
    var near = vec2<f32>(0.0);
    var far = vec2<f32>(0.0);
    for (var o = -r.z; o <= r.z; o = o + 1) {
        let v = textureLoad(box_source, vec2<i32>(i32(id.x), clamp(i32(id.y) + o, 0, last)), 0);
        far += v.zw;
        if (abs(o) <= r.x) { near += v.xy; }
    }
    let out = vec4<f32>(near / f32(2 * r.x + 1), far / f32(2 * r.z + 1));
    textureStore(destination, id.xy, out);
}

// The guided filters' coefficients from the box means of e and e²:
// a = var / (var + ε), b = mean − a · mean.
@compute @workgroup_size(8, 8, 1)
fn coefficients(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.blocks_x || id.y >= params.blocks_y) { return; }
    let m = textureLoad(box_source, vec2<i32>(id.xy), 0);
    let v1 = max(m.y - m.x * m.x, 0.0);
    let v2 = max(m.w - m.z * m.z, 0.0);
    let a1 = v1 / (v1 + params.eps);
    let a2 = v2 / (v2 + params.eps);
    textureStore(destination, id.xy, vec4<f32>(a1, m.x - a1 * m.x, a2, m.z - a2 * m.z));
}

fn gauss_weight(o: i32) -> f32 {
    let d = f32(o) / params.glow_sigma;
    return exp(-0.5 * d * d);
}

// The glow's Gaussian along the rows (linear light and level).
@compute @workgroup_size(8, 8, 1)
fn glow_horizontal(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.blocks_x || id.y >= params.blocks_y) { return; }
    let reach = i32(params.glow_reach);
    let last = i32(params.blocks_x) - 1;
    var sum = vec2<f32>(0.0);
    var total = 0.0;
    for (var o = -reach; o <= reach; o = o + 1) {
        let w = gauss_weight(o);
        sum += w * textureLoad(box_source, vec2<i32>(clamp(i32(id.x) + o, 0, last), i32(id.y)), 0).xy;
        total += w;
    }
    textureStore(destination, id.xy, vec4<f32>(sum / total, 0.0, 0.0));
}

// Along the columns, then the glow log2(G(2^e)) − G(e) (≥ 0) into the rows
// below the coefficients.
@compute @workgroup_size(8, 8, 1)
fn glow_vertical(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.blocks_x || id.y >= params.blocks_y) { return; }
    let reach = i32(params.glow_reach);
    let last = i32(params.blocks_y) - 1;
    var sum = vec2<f32>(0.0);
    var total = 0.0;
    for (var o = -reach; o <= reach; o = o + 1) {
        let w = gauss_weight(o);
        sum += w * textureLoad(box_source, vec2<i32>(i32(id.x), clamp(i32(id.y) + o, 0, last)), 0).xy;
        total += w;
    }
    let g = sum / total;
    let glow = max(log2(max(g.x, exp2(E_LO))) - g.y, 0.0);
    textureStore(destination, vec2<u32>(id.x, id.y + params.blocks_y), vec4<f32>(glow, 0.0, 0.0, 0.0));
}
