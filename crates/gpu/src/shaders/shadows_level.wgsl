// Raised Shadows' level of tone version 27 (clarity_base.rs
// `ClarityBasePasses::shadows_level`; notes: G02, benchmark-results/
// shc1-2026-12-10): the level of the region a pixel belongs to.
//
// Up to version 26 the level is a small blur's mean log luminance
// (shader.wgsl `shadows_v19_level`, sigma 4 px per 1080 px of the short
// side). Everything wider than that blur gets its own gain, so the lift
// flattens it: hair, a face or the folds of dark fabric lose their depth,
// and beside the edge of a dark figure against a light ground the blur of
// the dark side takes in the light one, the lift falls there and leaves a
// dark band along the edge (2.4 L* at +100 on the evidence photo).
//
// Version 27 moves that fine level by its surroundings' clipped offsets
// from it, read from level fields (clarity_levels.wgsl; here sigma 30 px per
// 1080 px, ψ with clip 4 EV and edge 2 EV): D(l) is the blurred mean of
// ψ(L(q) − l) around the pixel, so l + D(l) is the mean level of the
// surroundings that lie within about 2 EV of l, and l itself where they are
// further away. A region is lifted by one gain, a strong edge is not
// crossed (no halo on either side). The pixel's own level (5 × 5 binomial)
// gives a second reading of the same kind, and where the pixel's side is a
// fair share of its surroundings (N, the share of them near its level,
// MAJORITY_FROM … MAJORITY_TO) the level is not above that one: on the dark
// side of a strong edge the fine level is half-way across the step, where
// no surroundings are near and it would stay as it is, the dark band. Thin
// dark detail on a light ground has a small share and keeps the fine
// level's reading, so it is not lifted as a shadow area would be.
//
// Levels are log2(Y + floor): the floor (2^−11) keeps the noise of the
// deepest tones from counting as structure and bounds the reference levels.
// The result replaces the tonal blur's mean log luminance in the tile's
// alpha (stored against the log luminance of the blur's colour, as blur.wgsl
// stores it), which only raised Shadows reads.
//
// Layout and helpers as clarity_levels.wgsl.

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
    clip: f32,
    edge: f32,
    level_lo: f32,
    level_step: f32,
    levels: u32,
    floor: f32,
    _pad3: u32,
    _pad4: u32,
}

const F16_MAX = 65504.0;
// shader.wgsl SH_V19_SOFT.
const SH_V19_SOFT: f32 = 0.1;
// The share of the surroundings near the pixel's own level from which its
// own reading starts to bound the level, and from which it does fully.
const MAJORITY_FROM: f32 = 0.1;
const MAJORITY_TO: f32 = 0.3;

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: LevelParams;
// The tile's tonal blur (colour, mean log luminance in alpha) and its small
// blur (the same, sigma 4 px per 1080 px).
@group(0) @binding(3) var tonal_texture: texture_2d<f32>;
@group(0) @binding(4) var tile_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var levels_in: texture_2d_array<f32>;
@group(0) @binding(7) var small_texture: texture_2d<f32>;

fn sample_range(c: vec3<f32>) -> vec3<f32> {
    return clamp(c, vec3(-F16_MAX), vec3(F16_MAX));
}

// Linear luminance, as blur.wgsl's `log_luma` takes it.
fn luma(c: vec3<f32>) -> f32 {
    var lin = c;
    if ((params.flags & 2u) != 0u) {
        let s = max(c, vec3<f32>(0.0));
        lin = select(pow((s + 0.055) / 1.055, vec3<f32>(2.4)), s / 12.92, s <= vec3<f32>(0.04045));
    }
    return max(dot(lin, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0001);
}

fn level_offset(x: f32) -> f32 {
    let t = x / params.edge;
    return params.clip * tanh(clamp(x / params.clip, -9.0, 9.0)) * exp(-0.5 * t * t);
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

// D (x: the surroundings' clipped offsets from the level `l`, zero on flat
// input) and N (y: the share of the surroundings near `l`, minus the
// fields' slope over the level, 1 on flat input) at the photo pixel `p`.
fn read_fields(p: vec2<i32>, l: f32) -> vec2<f32> {
    let t = clamp((l - params.level_lo) / params.level_step, 0.0, f32(params.levels - 1u));
    let k0 = min(i32(floor(t)), i32(params.levels) - 2);
    let w = t - f32(k0);
    let g0 = params.level_lo + f32(k0) * params.level_step;
    let g1 = g0 + params.level_step;
    let a = level_at(p, k0);
    let b = level_at(p, k0 + 1);
    return vec2<f32>(mix(a - level_offset(l - g0), b - level_offset(l - g1), w), (a - b) / params.level_step);
}

// A blur's mean log2 luminance: alpha holds it against the log luminance of
// the blur's colour (blur.wgsl flag bit 2).
fn mean_log(s: vec4<f32>) -> f32 {
    return s.a + log2(luma(sample_range(s.rgb)));
}

@compute @workgroup_size(16, 16, 1)
fn shadows_level(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = textureDimensions(tile_out);
    if (id.x >= dims.x || id.y >= dims.y) {
        return;
    }
    let p = vec2<i32>(id.xy) + vec2<i32>(i32(params.tile_x), i32(params.tile_y));
    let lo = vec2<i32>(i32(params.window_x), i32(params.window_y));
    let hi = lo + vec2<i32>(i32(params.window_width), i32(params.window_height)) - vec2<i32>(1);
    // Version 19's level: the small blur's mean log luminance, not below the
    // tonal blur's (shader.wgsl `shadows_v19_level`).
    let tonal = textureLoad(tonal_texture, id.xy, 0);
    let wide = mean_log(textureLoad(small_texture, id.xy, 0));
    let d = mean_log(tonal) - wide;
    let q = clamp(d + SH_V19_SOFT, 0.0, 2.0 * SH_V19_SOFT);
    let fine = wide + select(q * q / (4.0 * SH_V19_SOFT), d, d >= SH_V19_SOFT);
    // The fields are read at the larger of the two levels itself; what they
    // change is added to version 19's level, whose smooth maximum lies up
    // to SH_V19_SOFT / 4 EV above it, so flat areas keep that level exactly.
    let larger = wide + max(d, 0.0);
    let fine_level = log2(exp2(larger) + params.floor);
    // The pixel's own level, 5 × 5 binomial ([1 4 6 4 1] each way).
    let binomial = array<f32, 3>(6.0, 4.0, 1.0);
    var own_level = 0.0;
    for (var dy = -2; dy <= 2; dy = dy + 1) {
        for (var dx = -2; dx <= 2; dx = dx + 1) {
            let w = binomial[abs(dx)] * binomial[abs(dy)] / 256.0;
            let c = sample_range(textureLoad(source, clamp(p + vec2<i32>(dx, dy), lo, hi) - lo, 0).rgb);
            own_level += w * log2(luma(c) + params.floor);
        }
    }
    let from_fine = fine_level + read_fields(p, fine_level).x;
    // Read twice: the first reading is near the mean level of the pixel's
    // side, so the second one's offsets are small and ψ takes them in full.
    // One reading falls short of that mean by about 0.15 EV for a pixel 1 EV
    // below it, which followed each pixel's noise in lifted deep shadows.
    let own = read_fields(p, own_level);
    let first = own_level + own.x;
    let from_own = first + read_fields(p, first).x;
    let majority = smoothstep(MAJORITY_FROM, MAJORITY_TO, own.y);
    let level = from_fine - majority * max(from_fine - from_own, 0.0);
    let plain = fine + log2(max(exp2(level) - params.floor, 0.0001)) - larger;
    textureStore(tile_out, id.xy, vec4<f32>(tonal.rgb, plain - log2(luma(sample_range(tonal.rgb)))));
}
