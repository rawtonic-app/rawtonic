// Raised Shadows' level of tone version 27 (clarity_base.rs
// `ClarityBasePasses::shadows_level`; notes: G02, benchmark-results/
// shc1-2026-12-10).
//
// Up to version 26 the level is a small blur's mean log luminance
// (shader.wgsl `shadows_v19_level`, sigma 4 px per 1080 px of the short
// side). Beside the edge of a dark area against a light ground that blur
// takes in the light side, so the dark side's pixels near the edge are
// lifted less than those further in: a dark band along the edge (2.4 L* at
// +100 on the evidence photo, 9 L* on the artefact gate's grey steps). And
// everything wider than the blur gets its own gain, so the lift flattens
// hair, a face or the folds of fabric.
//
// Version 27 reads the histogram of each pixel's surroundings over the
// levels (clarity_levels.wgsl in its histogram form; sigma 30 px per
// 1080 px) and takes two things from it:
//
// - D(l), the mean of ψ(L(q) − l) over the surroundings, with ψ counting
//   offsets up to about R_CLIP EV and fading out across steps of more than
//   about R_EDGE EV: l + D(l) lies between l and the mean level of the
//   surroundings near it, and is l where they are further away. The fine
//   level moves by D, so tones within about an EV of each other move
//   towards one gain, and a step of 3 EV is not crossed. A wider ψ keeps
//   more of a region's contrast and draws a halo tens of pixels wide beside
//   every edge of 2 to 5 EV (the first form of this version: 271 new and 210
//   worse cells of the artefact gate).
// - the share of the surroundings darker than the pixel's own level plus
//   MARGIN. Where it is large (MAJORITY_FROM … MAJORITY_TO) the pixel is
//   part of a dark area, and the level is not above the reading at the
//   pixel's own level (5 × 5 binomial): the fine level of a pixel beside the
//   area's edge holds the light side, its own level does not, so the dark
//   band falls to a quarter (2.4 → 0.6 L* on the evidence photo). Thin dark
//   detail on a light ground (a small share) keeps the fine level's reading
//   and is not lifted as a shadow area would be; for the same reason D
//   lowers the fine level only where that share, taken at the fine level,
//   is large (see `shadows_level`).
//   Fields of one ψ cannot give this share: a ψ narrow enough for the first
//   point counts the area's pixels an EV below a pixel in the foot of the
//   edge against it.
//
// The dark area's own level bounds the result only where Camera Raw lifts a
// dark area up to its edge too (user decision 2026-12-10: where the
// references differ, Camera Raw's rendering counts; the photo gate's frozen
// Camera Raw references decide):
//
// - beside light far above the pixel (`light_step`, STEP_FROM … STEP_TO EV):
//   on the evidence photo (a black sweater about 5 EV below a lit wall)
//   Camera Raw at Shadows +100 leaves no band. Beside steps of about 3 EV
//   (timber beams in a white wall, shade on sunlit pavement, asphalt beside a
//   road marking) it keeps the dark side darker, as the fine level does:
//   without this condition 41 places on 11 of the gate's 90 photos moved 5
//   to 11 dE00 away from Camera Raw.
// - and not beside light near the clip (LIGHT_FROM … LIGHT_TO): there
//   Camera Raw keeps a darker rim (a wall beside a blown window, +7 dE00
//   over 443 px without this condition; notes: benchmark-results/
//   shh1-2026-11-30 found the same for window panes and twigs against sky).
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
    histogram: u32,
    _pad4: u32,
}

const F16_MAX = 65504.0;
// shader.wgsl SH_V19_SOFT.
const SH_V19_SOFT: f32 = 0.1;
// ψ of the reading: offsets count up to about R_CLIP EV and fade out across
// steps of more than about R_EDGE EV. Chosen on the artefact gate's step
// charts (edges of 1, 4 and 12 px blur) and the evidence photo together:
// with R_CLIP 1 or 4, or R_EDGE 1, hair and a face keep 10 to 20 % more of
// their coarse contrast and 6 to 21 cells of the gate fail by up to 1.3 L*
// (a darker band 70 to 100 px wide beside a defocused edge).
const R_EDGE: f32 = 0.8;
const R_CLIP: f32 = 0.5;
// A pixel is part of a dark area from this share of its surroundings darker
// than MARGIN EV above its own level (fully from MAJORITY_TO): about half
// beside a straight edge, a sixth inside a dark line 12 px wide.
const MARGIN: f32 = 0.5;
const MAJORITY_FROM: f32 = 0.3;
const MAJORITY_TO: f32 = 0.5;
// The dark area's level bounds the result only beside light that lies this
// far above the pixel (EV, fully from STEP_TO): with 5 … 6.5 the evidence
// photo's band is back (2.5 L*); 4 … 5.5 keeps the photo gate's 3 EV steps
// within its budgets (lower values not tried).
const STEP_FROM: f32 = 4.0;
const STEP_TO: f32 = 5.5;
// ... and only where that light lies below these levels (log2 of the linear
// luminance, the bound fully off from LIGHT_TO, half the clip): beside light
// near the clip the fine level stays.
const LIGHT_FROM: f32 = -2.0;
const LIGHT_TO: f32 = -1.0;
// gpu_processing.rs TILE_OVERLAP.
const TILE_OVERLAP: i32 = 128;
// A drag's largest grain and Glow block (effect_passes.rs `MAX_BLOCK_SHIFT`):
// the main pass renders a block's first pixel, which can lie in the overlap
// before the tile (`with_block_starts`).
const MAX_BLOCK: i32 = 4;
// clarity_levels.wgsl MAX_LEVELS.
const MAX_LEVELS: u32 = 64u;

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

fn psi(x: f32) -> f32 {
    let t = x / R_EDGE;
    return R_CLIP * tanh(clamp(x / R_CLIP, -9.0, 9.0)) * exp(-0.5 * t * t);
}

// What one pixel adds to all levels together: its Gaussian (sigma
// `params.edge`) summed every `params.level_step`.
fn hist_norm() -> f32 {
    return params.edge * 2.5066283 / params.level_step;
}

// At step 16 a 16 × 16 group crosses at most one block boundary
// per axis, even with a tile offset. Include the bilinear neighbour.
// Finer fields (small previews) can span many more blocks.
var<workgroup> blocks: array<f32, 9 * MAX_LEVELS>;
var<workgroup> patch_log: array<f32, 400>;

fn block_coord(p: vec2<i32>) -> vec2<f32> {
    let origin = vec2<f32>(f32(params.origin_x), f32(params.origin_y));
    return (vec2<f32>(p) + vec2<f32>(0.5)) / f32(params.step) - vec2<f32>(0.5) - origin;
}

fn bounded_block(b: vec2<i32>) -> vec2<i32> {
    let last = vec2<i32>(i32(params.blocks_x), i32(params.blocks_y)) - vec2<i32>(1);
    return clamp(b, vec2<i32>(0), last);
}

// Where the pixel lies among the blocks (`locate`): its first block in
// `blocks` and the blocks around it, and its share between them.
var<private> at_start: i32;
var<private> at_b0: vec2<i32>;
var<private> at_b1: vec2<i32>;
var<private> at_t: vec2<f32>;

fn locate(p: vec2<i32>, first: vec2<i32>) {
    let u = block_coord(p);
    let b = floor(u);
    let offset = vec2<i32>(b) - first;
    at_t = u - b;
    at_start = offset.y * 3 + offset.x;
    at_b0 = bounded_block(vec2<i32>(b));
    at_b1 = bounded_block(vec2<i32>(b) + vec2<i32>(1));
}

// Far above any share (at most about 1), so it never acts: it keeps Metal's
// relaxed math from pulling the division into `offsets`' difference, which
// changed exported pixels.
const HIST_CAP: f32 = 8.0;

// The surroundings' histogram at the pixel (sum 1 over the reference
// levels), level `k`: its field, bilinear between block centres. Read where
// it is used: a pixel needs only some of the levels, and gathering all of
// them into a private array first was slower (EXPTONE1).
fn hist(k: i32) -> f32 {
    if (params.step >= 16u) {
        let i = 9 * k + at_start;
        return min(mix(mix(blocks[i], blocks[i+1], at_t.x),
                       mix(blocks[i+3], blocks[i+4], at_t.x), at_t.y) / hist_norm(), HIST_CAP);
    }
    let v00 = textureLoad(levels_in, at_b0, k, 0).r;
    let v10 = textureLoad(levels_in, vec2<i32>(at_b1.x, at_b0.y), k, 0).r;
    let v01 = textureLoad(levels_in, vec2<i32>(at_b0.x, at_b1.y), k, 0).r;
    let v11 = textureLoad(levels_in, at_b1, k, 0).r;
    return min(mix(mix(v00, v10, at_t.x), mix(v01, v11, at_t.x), at_t.y) / hist_norm(), HIST_CAP);
}

// D: the surroundings' clipped offsets from the level `l`. What a flat
// surrounding at `l` gives is taken out, so flat input gives zero whatever
// lies between the levels.
fn offsets(l: f32) -> f32 {
    let last = i32(params.levels) - 1;
    let reach = 3.5 * R_EDGE;
    let k0 = clamp(i32(floor((l - reach - params.level_lo) / params.level_step)), 0, last);
    let k1 = clamp(i32(ceil((l + reach - params.level_lo) / params.level_step)), 0, last);
    let norm = hist_norm();
    var d = 0.0;
    for (var k = k0; k <= k1; k = k + 1) {
        let x = params.level_lo + f32(k) * params.level_step - l;
        let u = x / params.edge;
        d += (hist(k) - exp(-0.5 * u * u) / norm) * psi(x);
    }
    return d;
}

// The share of the surroundings darker than the level `l` (each level's
// share counted linearly across its own step).
fn share_below(l: f32) -> f32 {
    // Levels from half a step above `l` count nothing.
    let top = clamp(i32(ceil((l - params.level_lo) / params.level_step + 0.5)) + 1, 0, i32(params.levels));
    var s = 0.0;
    for (var k = 0; k < top; k = k + 1) {
        let x = (l - params.level_lo) / params.level_step - f32(k);
        s += hist(k) * clamp(x + 0.5, 0.0, 1.0);
    }
    return s;
}

// How far above the level `l` the light lies that raises a blur's level
// there (EV): the mean offset of the surroundings lighter than `l`, each
// counted by its offset, as it adds to a blur's mean log luminance.
fn light_step(l: f32) -> f32 {
    var first = 0.0;
    var second = 0.0;
    for (var k = 0; k < i32(params.levels); k = k + 1) {
        let x = max(params.level_lo + f32(k) * params.level_step - l, 0.0);
        let h = hist(k);
        first += h * x;
        second += h * x * x;
    }
    return second / max(first, 0.000001);
}

// A blur's mean log2 luminance: alpha holds it against the log luminance of
// the blur's colour (blur.wgsl flag bit 2).
fn mean_log(s: vec4<f32>) -> f32 {
    return s.a + log2(luma(sample_range(s.rgb)));
}

@compute @workgroup_size(16, 16, 1)
fn shadows_level(@builtin(global_invocation_id) id: vec3<u32>,
                 @builtin(local_invocation_id) local: vec3<u32>,
                 @builtin(workgroup_id) group: vec3<u32>,
                 @builtin(local_invocation_index) lane: u32) {
    let dims = textureDimensions(tile_out);
    let p = vec2<i32>(id.xy) + vec2<i32>(i32(params.tile_x), i32(params.tile_y));
    let lo = vec2<i32>(i32(params.window_x), i32(params.window_y));
    let hi = lo + vec2<i32>(i32(params.window_width), i32(params.window_height)) - vec2<i32>(1);
    // The main pass reads the level only at the pixels it renders (the
    // tile's and those `MAX_BLOCK` allows for), in the rest of the overlap
    // only the blur's colour (its neighbourhoods): groups that lie whole
    // there skip the level.
    let tile = vec2<i32>(i32(params.tile_x), i32(params.tile_y));
    let first_read = select(vec2<i32>(0), vec2<i32>(TILE_OVERLAP - MAX_BLOCK), tile > lo);
    let last_read = vec2<i32>(dims) - vec2<i32>(1)
        - select(vec2<i32>(0), vec2<i32>(TILE_OVERLAP), tile + vec2<i32>(dims) <= hi);
    let group_first = vec2<i32>(group.xy) * 16;
    if (any(group_first + vec2<i32>(15) < first_read) || any(group_first > last_read)) {
        if (id.x < dims.x && id.y < dims.y) {
            textureStore(tile_out, id.xy, vec4<f32>(textureLoad(tonal_texture, id.xy, 0).rgb, 0.0));
        }
        return;
    }
    // Populate both neighbourhoods before even the partial edge groups
    // return. Clamp sample positions, never the interpolation weights.
    let corner = p - vec2<i32>(local.xy);
    let first_block = vec2<i32>(floor(block_coord(corner)));
    if (params.step >= 16u) {
        for (var i = lane; i < 9u * params.levels; i += 256u) {
            let b = first_block + vec2<i32>(i32(i % 3u), i32(i / 3u % 3u));
            blocks[i] = textureLoad(levels_in, bounded_block(b), i32(i / 9u), 0).r;
        }
    }
    for (var i = lane; i < 400u; i += 256u) {
        let pixel = corner + vec2<i32>(i32(i % 20u), i32(i / 20u)) - vec2<i32>(2);
        let c = sample_range(textureLoad(source, clamp(pixel, lo, hi) - lo, 0).rgb);
        patch_log[i] = log2(luma(c) + params.floor);
    }
    workgroupBarrier();
    if (id.x >= dims.x || id.y >= dims.y) {
        return;
    }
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
    // Written out: about a tenth of the pass faster than the loops.
    let c = i32(local.y) * 20 + i32(local.x);
    var own_level = 0.00390625 * patch_log[c];
    own_level += 0.015625 * patch_log[c + 1];
    own_level += 0.0234375 * patch_log[c + 2];
    own_level += 0.015625 * patch_log[c + 3];
    own_level += 0.00390625 * patch_log[c + 4];
    own_level += 0.015625 * patch_log[c + 20];
    own_level += 0.0625 * patch_log[c + 21];
    own_level += 0.09375 * patch_log[c + 22];
    own_level += 0.0625 * patch_log[c + 23];
    own_level += 0.015625 * patch_log[c + 24];
    own_level += 0.0234375 * patch_log[c + 40];
    own_level += 0.09375 * patch_log[c + 41];
    own_level += 0.140625 * patch_log[c + 42];
    own_level += 0.09375 * patch_log[c + 43];
    own_level += 0.0234375 * patch_log[c + 44];
    own_level += 0.015625 * patch_log[c + 60];
    own_level += 0.0625 * patch_log[c + 61];
    own_level += 0.09375 * patch_log[c + 62];
    own_level += 0.0625 * patch_log[c + 63];
    own_level += 0.015625 * patch_log[c + 64];
    own_level += 0.00390625 * patch_log[c + 80];
    own_level += 0.015625 * patch_log[c + 81];
    own_level += 0.0234375 * patch_log[c + 82];
    own_level += 0.015625 * patch_log[c + 83];
    own_level += 0.00390625 * patch_log[c + 84];
    locate(p, first_block);
    let majority = smoothstep(MAJORITY_FROM, MAJORITY_TO, share_below(own_level + MARGIN));
    // The fine level moves up freely and down (a larger lift) only where a
    // good share of the surroundings is as dark as it: inside thin dark
    // detail on a light ground the fine level lies above the detail's own
    // pixels, which are then the only surroundings near it, and following
    // them would lift the detail's middle more than its border (review r1:
    // the rim inside a 12 px bar 1.07 → 1.16 L*). The share is taken at the
    // fine level, not the pixel's own: at the own level it follows the
    // pixel's noise (a 1.6 L* turn in a dark ground at ISO 6400).
    let moved = offsets(fine_level);
    let lowering = smoothstep(MAJORITY_FROM, MAJORITY_TO, share_below(fine_level + MARGIN));
    let from_fine = fine_level + max(moved, 0.0) + lowering * min(moved, 0.0);
    // The pixel's own level is read twice: the first reading is nearer the
    // mean level of the pixel's side, so the second follows the pixel's
    // noise less.
    let first = own_level + offsets(own_level);
    let from_own = first + offsets(first);
    let step = light_step(own_level);
    let strong = smoothstep(STEP_FROM, STEP_TO, step)
        * (1.0 - smoothstep(LIGHT_FROM, LIGHT_TO, own_level + step));
    let level = from_fine - majority * strong * max(from_fine - from_own, 0.0);
    let plain = fine + log2(max(exp2(level) - params.floor, 0.0001)) - larger;
    textureStore(tile_out, id.xy, vec4<f32>(tonal.rgb, plain - log2(luma(sample_range(tonal.rgb)))));
}
