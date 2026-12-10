// Level fields: a local-Laplacian-style base for Clarity version 5
// (clarity_base.rs `ClarityBasePasses::level_field`), reusable by any
// operator that needs "the surroundings' clipped offsets from my level".
//
// For each reference level g_k (log2 luminance, `level_lo` + k × `level_step`)
// a field holds the Gaussian-blurred mean of ψ(L(q) − g_k) over the photo,
// with ψ(x) = clip · tanh(x / clip) · exp(−x² / (2 · edge²)): the offset of
// every pixel q from the level, softly clipped and fading out across steps
// of more than about `edge` EV. A pixel p reads D(p) = the field at its own
// level (linear between the two nearest), so its base is L(p) + D(p): the
// local mean where its surroundings are near its level, its own level where
// they are far (a lit post against a dark room keeps its level, no rim, no
// halo beside it). Clipping before blurring is what keeps wide structures
// free of the first form's halos: a blurred value half-way across a step
// never counts as a nearby level (version 5's first form sampled the blurred field and
// drew halos 2–3 L* wide inside bright blocks; notes: benchmark-results/
// clrim1-2026-11-29).
//
// Layout and edges as clarity_base.wgsl: F × F-pixel blocks anchored at the
// photo's origin, the full-resolution blur's taps summed over each block,
// edge columns and rows (`pad`) repeating the window's edge pixels; one
// array layer per level. The helpers below are clarity_base.wgsl's.

struct LevelParams {
    step: u32,
    window_x: u32,
    window_y: u32,
    window_width: u32,
    window_height: u32,
    origin_x: u32,
    origin_y: u32,
    blocks_x: u32,
    blocks_y: u32,
    radius: u32,
    flags: u32,
    tile_x: u32,
    tile_y: u32,
    tile_flags: u32,
    pad: u32,
    _pad1: u32,
    // ψ: soft clip and fade-out range (EV).
    clip: f32,
    edge: f32,
    // The first reference level and the distance between levels (EV), and
    // their number (array layers).
    level_lo: f32,
    level_step: f32,
    levels: u32,
    // Added to the linear luminance before its log (0: plain log2).
    floor: f32,
    // 1: a pixel adds exp(−x² / (2 · edge²)) to each level instead of ψ, so
    // the fields hold the surroundings' histogram over the levels (raised
    // Shadows of tone version 27, shadows_level.wgsl, which applies its own
    // ψ when it reads them).
    histogram: u32,
    _pad4: u32,
}

const MAX_LEVELS: u32 = 64u;
const F16_MAX = 65504.0;

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var levels_out: texture_storage_2d_array<r32float, write>;
@group(0) @binding(2) var<uniform> params: LevelParams;
@group(0) @binding(3) var colour_texture: texture_2d<f32>;
@group(0) @binding(4) var tile_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(5) var<storage, read> weights: array<f32>;
@group(0) @binding(6) var levels_in: texture_2d_array<f32>;

fn sample_range(c: vec3<f32>) -> vec3<f32> {
    return clamp(c, vec3(-F16_MAX), vec3(F16_MAX));
}

fn log_luma(c: vec3<f32>) -> f32 {
    var lin = c;
    if ((params.flags & 2u) != 0u) {
        let s = max(c, vec3<f32>(0.0));
        lin = select(pow((s + 0.055) / 1.055, vec3<f32>(2.4)), s / 12.92, s <= vec3<f32>(0.04045));
    }
    return log2(max(dot(lin, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0001) + params.floor);
}

// ψ: the offset softly clipped, faded out across strong steps (tanh's
// argument bounded: some drivers build it from exponentials).
fn level_offset(x: f32) -> f32 {
    let t = x / params.edge;
    if (params.histogram != 0u) {
        return exp(-0.5 * t * t);
    }
    return params.clip * tanh(clamp(x / params.clip, -9.0, 9.0)) * exp(-0.5 * t * t);
}

fn block_span(index: u32, blocks: u32, origin: u32, lo: i32, hi: i32) -> vec2<i32> {
    if (params.pad == 1u && index == 0u) {
        return vec2<i32>(lo, 1);
    }
    if (params.pad == 1u && index > blocks) {
        return vec2<i32>(hi, 1);
    }
    let f = i32(params.step);
    return vec2<i32>((i32(origin) + i32(index) - i32(params.pad)) * f, f);
}

// Each block's (and edge column's and row's) mean of ψ(L − g_k), one layer
// per level; pixels beyond the window repeat its edge. A level more than
// four `edge`s from a pixel gets nothing from it (ψ < 3.4e-4 · clip there;
// the histogram's Gaussian is 3.4e-4 there).
@compute @workgroup_size(8, 8, 1)
fn reduce_levels(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.blocks_x + 2u * params.pad || id.y >= params.blocks_y + 2u * params.pad) {
        return;
    }
    let lo = vec2<i32>(i32(params.window_x), i32(params.window_y));
    let hi = lo + vec2<i32>(i32(params.window_width), i32(params.window_height)) - vec2<i32>(1);
    let xs = block_span(id.x, params.blocks_x, params.origin_x, lo.x, hi.x);
    let ys = block_span(id.y, params.blocks_y, params.origin_y, lo.y, hi.y);
    var acc: array<f32, MAX_LEVELS>;
    let reach = 4.0 * params.edge;
    let last = i32(params.levels) - 1;
    for (var dy = 0; dy < ys.y; dy = dy + 1) {
        for (var dx = 0; dx < xs.y; dx = dx + 1) {
            let p = clamp(vec2<i32>(xs.x + dx, ys.x + dy), lo, hi);
            let own = log_luma(sample_range(textureLoad(source, p - lo, 0).rgb));
            // A histogram counts every pixel: one beyond the levels counts
            // at the nearest.
            let l = select(
                own,
                clamp(own, params.level_lo, params.level_lo + f32(last) * params.level_step),
                params.histogram != 0u,
            );
            let k0 = clamp(i32(ceil((l - reach - params.level_lo) / params.level_step)), 0, last);
            let k1 = clamp(i32(floor((l + reach - params.level_lo) / params.level_step)), 0, last);
            for (var k = k0; k <= k1; k = k + 1) {
                acc[k] += level_offset(l - (params.level_lo + f32(k) * params.level_step));
            }
        }
    }
    let n = f32(xs.y * ys.y);
    for (var k = 0u; k < params.levels; k = k + 1u) {
        textureStore(levels_out, id.xy, k, vec4<f32>(acc[k] / n, 0.0, 0.0, 1.0));
    }
}

// Along the rows, every layer (z), as clarity_base.wgsl's blur_horizontal.
@compute @workgroup_size(8, 8, 1)
fn blur_levels_horizontal(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.blocks_x || id.y >= params.blocks_y + 2u * params.pad || id.z >= params.levels) {
        return;
    }
    let radius = i32(params.radius);
    let pad = i32(params.pad);
    let last = i32(params.blocks_x) - 1 + 2 * pad;
    var total = 0.0;
    var sum = 0.0;
    for (var offset = -radius; offset <= radius; offset = offset + 1) {
        let x = clamp(i32(id.x) + pad + offset, 0, last);
        let w = weights[abs(offset)];
        total += textureLoad(levels_in, vec2<i32>(x, i32(id.y)), i32(id.z), 0).r * w;
        sum += w;
    }
    textureStore(levels_out, id.xy, id.z, vec4<f32>(total / sum, 0.0, 0.0, 1.0));
}

// Along the columns, every layer (z), as clarity_base.wgsl's blur_vertical.
@compute @workgroup_size(8, 8, 1)
fn blur_levels_vertical(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.blocks_x || id.y >= params.blocks_y || id.z >= params.levels) {
        return;
    }
    let radius = i32(params.radius);
    let pad = i32(params.pad);
    let last = i32(params.blocks_y) - 1 + 2 * pad;
    var total = 0.0;
    var sum = 0.0;
    for (var offset = -radius; offset <= radius; offset = offset + 1) {
        let y = clamp(i32(id.y) + pad + offset, 0, last);
        let w = weights[abs(offset)];
        total += textureLoad(levels_in, vec2<i32>(i32(id.x), y), i32(id.z), 0).r * w;
        sum += w;
    }
    textureStore(levels_out, id.xy, id.z, vec4<f32>(total / sum, 0.0, 0.0, 1.0));
}

// Level `k`'s field at a photo pixel, bilinear between block centres.
fn level_at(p: vec2<i32>, k: i32) -> f32 {
    let f = f32(params.step);
    let origin = vec2<f32>(f32(params.origin_x), f32(params.origin_y));
    let u = (vec2<f32>(p) + vec2<f32>(0.5)) / f - vec2<f32>(0.5) - origin;
    let b = floor(u);
    let t = u - b;
    let last = vec2<i32>(i32(params.blocks_x), i32(params.blocks_y)) - vec2<i32>(1);
    let b0 = clamp(vec2<i32>(b), vec2<i32>(0), last);
    let b1 = clamp(vec2<i32>(b) + vec2<i32>(1), vec2<i32>(0), last);
    let v00 = textureLoad(levels_in, b0, k, 0).r;
    let v10 = textureLoad(levels_in, vec2<i32>(b1.x, b0.y), k, 0).r;
    let v01 = textureLoad(levels_in, vec2<i32>(b0.x, b1.y), k, 0).r;
    let v11 = textureLoad(levels_in, b1, k, 0).r;
    return mix(mix(v00, v10, t.x), mix(v01, v11, t.x), t.y);
}

// One tile's large blur for version 5: D(p) (the blurred clipped offsets
// at the pixel's own level, `source` its input) in alpha, the colour from
// the full-resolution blur when Dehaze or Glow read it.
@compute @workgroup_size(16, 16, 1)
fn upsample_levels(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = textureDimensions(tile_out);
    if (id.x >= dims.x || id.y >= dims.y) {
        return;
    }
    let p = vec2<i32>(id.xy) + vec2<i32>(i32(params.tile_x), i32(params.tile_y));
    let lo = vec2<i32>(i32(params.window_x), i32(params.window_y));
    let hi = lo + vec2<i32>(i32(params.window_width), i32(params.window_height)) - vec2<i32>(1);
    // The pixel's level over its 3 × 3 neighbourhood with binomial weights
    // ([1 2 1] each way), so the band carries the structure around the
    // pixel, not its own noise (a pixel's noise raised in log space
    // brightens flat noisy areas and undoes noise reduction). A plain 3 × 3
    // mean reversed one-pixel stripes (its response is negative near
    // Nyquist), so Clarity lowered the contrast of 2 px patterns (review
    // r2); the binomial kernel's is never negative.
    var l = 0.0;
    for (var dy = -1; dy <= 1; dy = dy + 1) {
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            let w = f32((2 - abs(dx)) * (2 - abs(dy))) / 16.0;
            l += w * log_luma(sample_range(textureLoad(source, clamp(p + vec2<i32>(dx, dy), lo, hi) - lo, 0).rgb));
        }
    }
    let t = clamp((l - params.level_lo) / params.level_step, 0.0, f32(params.levels - 1u));
    let k0 = min(i32(floor(t)), i32(params.levels) - 2);
    let w = t - f32(k0);
    // Each level's field less what a flat surrounding at the pixel's own
    // level would give it (ψ(l − g_k)): exact (zero) on flat input, so the
    // band does not swing with the level between reference levels (it did
    // by ±0.08 EV, banding smooth skies; review r1).
    let g0 = params.level_lo + f32(k0) * params.level_step;
    let g1 = g0 + params.level_step;
    let d = mix(level_at(p, k0) - level_offset(l - g0), level_at(p, k0 + 1) - level_offset(l - g1), w);
    var colour = vec3<f32>(0.0);
    if ((params.tile_flags & 1u) != 0u) {
        colour = textureLoad(colour_texture, id.xy, 0).rgb;
    }
    textureStore(tile_out, id.xy, vec4<f32>(colour, d));
}
