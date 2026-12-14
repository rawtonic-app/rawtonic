// SPDX-License-Identifier: AGPL-3.0-or-later
// LUMANR1N / LUMANR2 study compute shaders:
// - Disjoint-phase 2D-Hann DCT1, DCT2W, and Gather-Only BM3D-lite (zero redundant DCTs, zero seams)
// - Half-resolution coarse pass against 2-8 px mottle (16x16 effective support, bilinear delta)
// - Exact 2-detector sub-pixel star (beyond_5x5) & coherent 2x2 light (top2_8) guard using quiet-quadrant noise
// - Production-equivalent NRDOT1 5x5 lone-dot shape clamp + sharpen_keep gate (nr_fine_keep * (1 - speck_share))
// - Optional scale-invariant À-Trous luminance-guided chroma NR
// Active only when RAWTONIC_LUMANR1N is set.

const LUMA_W: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

const DCT8_LO: array<vec4<f32>, 8> = array<vec4<f32>, 8>(
    vec4<f32>( 0.35355338,  0.35355338,  0.35355338,  0.35355338),
    vec4<f32>( 0.49039263,  0.41573480,  0.27778512,  0.09754516),
    vec4<f32>( 0.46193975,  0.19134171, -0.19134171, -0.46193975),
    vec4<f32>( 0.41573480, -0.09754516, -0.49039263, -0.27778512),
    vec4<f32>( 0.35355338, -0.35355338, -0.35355338,  0.35355338),
    vec4<f32>( 0.27778512, -0.49039263,  0.09754516,  0.41573480),
    vec4<f32>( 0.19134171, -0.46193975,  0.46193975, -0.19134171),
    vec4<f32>( 0.09754516, -0.27778512,  0.41573480, -0.49039263),
);
const DCT8_HI: array<vec4<f32>, 8> = array<vec4<f32>, 8>(
    vec4<f32>( 0.35355338,  0.35355338,  0.35355338,  0.35355338),
    vec4<f32>(-0.09754516, -0.27778512, -0.41573480, -0.49039263),
    vec4<f32>(-0.46193975, -0.19134171,  0.19134171,  0.46193975),
    vec4<f32>( 0.27778512,  0.49039263,  0.09754516, -0.41573480),
    vec4<f32>( 0.35355338, -0.35355338, -0.35355338,  0.35355338),
    vec4<f32>(-0.41573480, -0.09754516,  0.49039263, -0.27778512),
    vec4<f32>(-0.19134171,  0.46193975, -0.46193975,  0.19134171),
    vec4<f32>( 0.49039263, -0.41573480,  0.27778512, -0.09754516),
);
const IDCT8_LO: array<vec4<f32>, 8> = array<vec4<f32>, 8>(
    vec4<f32>( 0.35355338,  0.49039263,  0.46193975,  0.41573480),
    vec4<f32>( 0.35355338,  0.41573480,  0.19134171, -0.09754516),
    vec4<f32>( 0.35355338,  0.27778512, -0.19134171, -0.49039263),
    vec4<f32>( 0.35355338,  0.09754516, -0.46193975, -0.27778512),
    vec4<f32>( 0.35355338, -0.09754516, -0.46193975,  0.27778512),
    vec4<f32>( 0.35355338, -0.27778512, -0.19134171,  0.49039263),
    vec4<f32>( 0.35355338, -0.41573480,  0.19134171,  0.09754516),
    vec4<f32>( 0.35355338, -0.49039263,  0.46193975, -0.41573480),
);
const IDCT8_HI: array<vec4<f32>, 8> = array<vec4<f32>, 8>(
    vec4<f32>( 0.35355338,  0.27778512,  0.19134171,  0.09754516),
    vec4<f32>(-0.35355338, -0.49039263, -0.46193975, -0.27778512),
    vec4<f32>(-0.35355338,  0.09754516,  0.46193975,  0.41573480),
    vec4<f32>( 0.35355338,  0.41573480, -0.19134171, -0.49039263),
    vec4<f32>( 0.35355338, -0.41573480, -0.19134171,  0.49039263),
    vec4<f32>(-0.35355338, -0.09754516,  0.46193975, -0.41573480),
    vec4<f32>(-0.35355338,  0.49039263, -0.46193975,  0.27778512),
    vec4<f32>( 0.35355338, -0.27778512,  0.19134171, -0.09754516),
);

const HANN8: array<f32, 8> = array<f32, 8>(
    0.03806023, 0.30865828, 0.69134172, 0.96193977,
    0.96193977, 0.69134172, 0.30865828, 0.03806023,
);

struct StudyUniforms {
    width: u32,
    height: u32,
    is_raw: u32,
    shrink_mode: u32,    // 0=garrote4, 1=garrote6, 2=hard
    vst_c: f32,
    tau1: f32,
    tau2: f32,
    rho: f32,
    guard_lo: f32,       // sub-pixel star beyond_5x5/sig_q lo (e.g. 6.5)
    guard_hi: f32,       // sub-pixel star beyond_5x5/sig_q hi (e.g. 9.0)
    guard_sig: f32,      // floor noise std in VST units
    guard_blend: f32,    // final blend weight for star/2x2 guard
    phase_ox: i32,
    chroma_scale: i32,
    chroma_sig_l: f32,
    chroma_sig_c: f32,
    sample_nx: u32,
    sample_ny: u32,
    sample_step_x: u32,
    sample_step_y: u32,
    sample_ox: u32,
    sample_oy: u32,
    phase_oy: i32,
    phase_flags: u32,    // bit 0=first phase, bit 1=last phase, bit 2=write sharpen_keep to .a, bit 3=apply star guard
    coh_lo: f32,         // coherent 2x2/star top2_8/sig_q lo (e.g. 3.8)
    coh_hi: f32,         // coherent 2x2/star top2_8/sig_q hi (e.g. 5.8)
    dot_strength: f32,   // NRDOT1 clamp strength (0..1)
    dot_margin: f32,     // NRDOT1 residual noise margin multiplier (tightened by Contrast)
    coarse_mix: f32,     // half-res coarse delta weight (0..1)
    med_psd: f32,        // median AC PSD in VST units (for sharpen edge_keep & fine grain cap)
    half_width: u32,
    half_height: u32,
    psd8: array<vec4<f32>, 16>,
}

struct SampleBlock {
    stats: vec4<f32>,     // x=mean_y, y=lap_var, z=min_y, w=max_y
    extra: vec4<f32>,     // x=grad_e, y=chroma_a_mean, z=chroma_b_mean, w=chroma_lap_var
    pix: array<f32, 64>,
}

@group(0) @binding(0) var<uniform> params: StudyUniforms;
@group(0) @binding(1) var tex_rgb_in: texture_2d<f32>;
@group(0) @binding(2) var tex_u_in: texture_2d<f32>;
@group(0) @binding(3) var tex_p_in: texture_2d<f32>;
@group(0) @binding(4) var tex_u_out: texture_storage_2d<r32float, write>;
@group(0) @binding(5) var tex_rgb_out: texture_storage_2d<rgba32float, write>;
@group(0) @binding(6) var<storage, read_write> sample_blocks: array<SampleBlock>;

fn srgb_to_linear_c(c: vec3<f32>) -> vec3<f32> {
    let cutoff = vec3<f32>(0.04045);
    let a = vec3<f32>(0.055);
    let hi = pow((max(c, vec3<f32>(0.0)) + a) / (1.0 + a), vec3<f32>(2.4));
    let lo = c / 12.92;
    return select(hi, lo, c <= cutoff);
}

fn load_lin_rgb(coord: vec2<i32>) -> vec3<f32> {
    let c = clamp(coord, vec2<i32>(0), vec2<i32>(i32(params.width) - 1, i32(params.height) - 1));
    var rgb = textureLoad(tex_rgb_in, vec2<u32>(c), 0).rgb;
    if (params.is_raw == 0u) {
        rgb = srgb_to_linear_c(rgb);
    }
    return rgb;
}

fn linear_luma(rgb: vec3<f32>) -> f32 {
    let safe = max(rgb, vec3<f32>(0.0));
    return max(dot(safe, LUMA_W), 0.0);
}

fn nr_enc(rgb: vec3<f32>) -> vec3<f32> {
    return sign(rgb) * sqrt(abs(rgb));
}

fn nr_dec(p: vec3<f32>) -> vec3<f32> {
    return sign(p) * p * p;
}

fn psd_at(idx: u32) -> f32 {
    return params.psd8[idx >> 2u][idx & 3u];
}

fn load_u_clamped(c: vec2<i32>) -> f32 {
    let p = clamp(c, vec2<i32>(0), vec2<i32>(i32(params.width) - 1, i32(params.height) - 1));
    return textureLoad(tex_u_in, vec2<u32>(p), 0).r;
}

fn load_p_clamped(c: vec2<i32>) -> f32 {
    let p = clamp(c, vec2<i32>(0), vec2<i32>(i32(params.width) - 1, i32(params.height) - 1));
    return textureLoad(tex_p_in, vec2<u32>(p), 0).r;
}

// =========================================================================
// Quiet-quadrant 5x5 local noise + 2-detector sub-pixel star & 2x2 light guard
// Returns vec2(g_star_or_2x2, sig_quiet) from noisy U_0 (tex_u_in).
// Zero center contamination; 100% immune to edges on one side; zero false triggers on flat sky.
// =========================================================================
fn star_and_noise_5x5(ci: vec2<i32>) -> vec2<f32> {
    var u5: array<f32, 25>;
    for (var dy: i32 = -2; dy <= 2; dy = dy + 1) {
        for (var dx: i32 = -2; dx <= 2; dx = dx + 1) {
            u5[u32((dy + 2) * 5 + (dx + 2))] = load_u_clamped(ci + vec2<i32>(dx, dy));
        }
    }
    let uc = u5[12];

    // 1. 16 outer 5x5 border pixels + 8 nearest neighbours
    var lo5 = 1e9;
    var hi5 = -1e9;
    var sum5 = 0.0;
    var top1 = -1e9;
    var top2 = -1e9;
    var bot1 = 1e9;
    var bot2 = 1e9;
    for (var dy: i32 = -2; dy <= 2; dy = dy + 1) {
        for (var dx: i32 = -2; dx <= 2; dx = dx + 1) {
            if (dx == 0 && dy == 0) { continue; }
            let v = u5[u32((dy + 2) * 5 + (dx + 2))];
            if (max(abs(dx), abs(dy)) == 2) {
                lo5 = min(lo5, v);
                hi5 = max(hi5, v);
                sum5 += v;
            } else {
                if (v > top1) { top2 = top1; top1 = v; } else if (v > top2) { top2 = v; }
                if (v < bot1) { bot2 = bot1; bot1 = v; } else if (v < bot2) { bot2 = v; }
            }
        }
    }
    let base5 = sum5 / 16.0;

    // 2. Quietest of the four 3x3 quadrants (6 adjacent differences per quadrant, excluding center 12!)
    // Indices in 5x5 row-major:
    //  0  1  2  3  4
    //  5  6  7  8  9
    // 10 11 12 13 14
    // 15 16 17 18 19
    // 20 21 22 23 24
    var q0 = 0.0;
    q0 += (u5[0] - u5[1]) * (u5[0] - u5[1]) + (u5[1] - u5[2]) * (u5[1] - u5[2]);
    q0 += (u5[5] - u5[6]) * (u5[5] - u5[6]) + (u5[0] - u5[5]) * (u5[0] - u5[5]);
    q0 += (u5[1] - u5[6]) * (u5[1] - u5[6]) + (u5[5] - u5[10]) * (u5[5] - u5[10]);

    var q1 = 0.0;
    q1 += (u5[2] - u5[3]) * (u5[2] - u5[3]) + (u5[3] - u5[4]) * (u5[3] - u5[4]);
    q1 += (u5[8] - u5[9]) * (u5[8] - u5[9]) + (u5[3] - u5[8]) * (u5[3] - u5[8]);
    q1 += (u5[4] - u5[9]) * (u5[4] - u5[9]) + (u5[9] - u5[14]) * (u5[9] - u5[14]);

    var q2 = 0.0;
    q2 += (u5[20] - u5[21]) * (u5[20] - u5[21]) + (u5[21] - u5[22]) * (u5[21] - u5[22]);
    q2 += (u5[15] - u5[16]) * (u5[15] - u5[16]) + (u5[15] - u5[20]) * (u5[15] - u5[20]);
    q2 += (u5[16] - u5[21]) * (u5[16] - u5[21]) + (u5[10] - u5[15]) * (u5[10] - u5[15]);

    var q3 = 0.0;
    q3 += (u5[22] - u5[23]) * (u5[22] - u5[23]) + (u5[23] - u5[24]) * (u5[23] - u5[24]);
    q3 += (u5[18] - u5[19]) * (u5[18] - u5[19]) + (u5[18] - u5[23]) * (u5[18] - u5[23]);
    q3 += (u5[19] - u5[24]) * (u5[19] - u5[24]) + (u5[14] - u5[19]) * (u5[14] - u5[19]);

    let qmin = min(min(q0, q1), min(q2, q3)) / 12.0; // 6 pairs * 2 = 12 -> E[qmin] = sig^2
    let sig_q = max(1.35 * sqrt(max(qmin, 0.0)), params.guard_sig);

    // 3. Detector A: bright isolated peak via 3x3 fwhm-1.0 Gaussian matched filter (mf3)
    // Immune to step edges (requires uc > hi5) AND rejects 1-px noise spikes (2.25x suppressed by mf3),
    // while preserving fwhm 1.0 / 1.3 sub-pixel stars and real bright point lights (c269).
    var g_sub = 0.0;
    if (params.guard_lo > 0.0) {
        let beyond = max(uc - hi5, 0.0);
        let sig_sub = max(min(sig_q, 2.2 * params.guard_sig), 1e-6);
        let mf3 = (uc
            + 0.25 * (u5[7] + u5[17] + u5[11] + u5[13])
            + 0.0625 * (u5[6] + u5[8] + u5[16] + u5[18])) / 2.25 - base5;
        let peak_ok = smoothstep(0.5, 2.0, beyond / sig_sub);
        let g_mf = peak_ok * smoothstep(params.guard_lo, params.guard_hi, mf3 / sig_sub);
        let g_ext = smoothstep(8.0, 11.0, beyond / sig_sub);
        g_sub = max(g_mf, g_ext);
    }

    // 4. Detector B: coherent 2x2 light or fwhm >= 1.3 star (center + >=2 of 8 neighbours share the peak!)
    var g_coh = 0.0;
    if (params.coh_lo > 0.0) {
        let bright = uc >= base5;
        let rise = select(base5 - uc, uc - base5, bright);
        let second = select(base5 - bot2, top2 - base5, bright);
        let is_coh = 1.0 - smoothstep(1.6, 2.4, rise / max(second, 1e-9 * rise));
        // Normalize by max(sig_q, med_psd * 1.15) so X-Trans 2-px correlated blobs never trigger on sky
        let sig_coh = max(sig_q, params.med_psd * 1.15);
        g_coh = is_coh * smoothstep(params.coh_lo, params.coh_hi, second / max(sig_coh, 1e-6));
    }

    return vec2<f32>(max(g_sub, g_coh), sig_q);
}

// =========================================================================
// Pass 0A: Sample evenly spaced 8x8 linear-RGB blocks (full-res VST + PSD)
// =========================================================================
@compute @workgroup_size(8, 8, 1)
fn sample_blocks_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.sample_nx || gid.y >= params.sample_ny) {
        return;
    }
    let bidx = gid.y * params.sample_nx + gid.x;
    let ox = i32(params.sample_ox + gid.x * params.sample_step_x);
    let oy = i32(params.sample_oy + gid.y * params.sample_step_y);

    var y_arr: array<f32, 64>;
    var ca_arr: array<f32, 64>;
    var cb_arr: array<f32, 64>;
    var sum_y = 0.0;
    var sum_ca = 0.0;
    var sum_cb = 0.0;
    var min_y = 1e9;
    var max_y = -1e9;

    for (var dy: i32 = 0; dy < 8; dy = dy + 1) {
        for (var dx: i32 = 0; dx < 8; dx = dx + 1) {
            let rgb = load_lin_rgb(vec2<i32>(ox + dx, oy + dy));
            let y = linear_luma(rgb);
            let p = nr_enc(rgb);
            let ca = p.r - p.g;
            let cb = p.b - p.g;
            let k = u32(dy * 8 + dx);
            y_arr[k] = y;
            ca_arr[k] = ca;
            cb_arr[k] = cb;
            sample_blocks[bidx].pix[k] = y;
            sum_y += y;
            sum_ca += ca;
            sum_cb += cb;
            min_y = min(min_y, y);
            max_y = max(max_y, y);
        }
    }

    var lap_sum = 0.0;
    var lap_sq = 0.0;
    var clap_sq = 0.0;
    var n_lap = 0.0;
    for (var dy: i32 = 1; dy < 7; dy = dy + 1) {
        for (var dx: i32 = 1; dx < 7; dx = dx + 1) {
            let k = u32(dy * 8 + dx);
            let r = y_arr[k] - 0.25 * (y_arr[k - 1u] + y_arr[k + 1u] + y_arr[k - 8u] + y_arr[k + 8u]);
            lap_sum += r;
            lap_sq += r * r;
            let ra = ca_arr[k] - 0.25 * (ca_arr[k - 1u] + ca_arr[k + 1u] + ca_arr[k - 8u] + ca_arr[k + 8u]);
            let rb = cb_arr[k] - 0.25 * (cb_arr[k - 1u] + cb_arr[k + 1u] + cb_arr[k - 8u] + cb_arr[k + 8u]);
            clap_sq += ra * ra + rb * rb;
            n_lap += 1.0;
        }
    }
    let lap_var = max(lap_sq / n_lap - (lap_sum / n_lap) * (lap_sum / n_lap), 0.0) * 0.8;

    var q0 = 0.0; var q1 = 0.0; var q2 = 0.0; var q3 = 0.0;
    for (var dy: i32 = 0; dy < 4; dy = dy + 1) {
        for (var dx: i32 = 0; dx < 4; dx = dx + 1) {
            q0 += sqrt(max(y_arr[u32(dy * 8 + dx)] + 0.002, 0.0));
            q1 += sqrt(max(y_arr[u32(dy * 8 + dx + 4)] + 0.002, 0.0));
            q2 += sqrt(max(y_arr[u32((dy + 4) * 8 + dx)] + 0.002, 0.0));
            q3 += sqrt(max(y_arr[u32((dy + 4) * 8 + dx + 4)] + 0.002, 0.0));
        }
    }
    q0 /= 16.0; q1 /= 16.0; q2 /= 16.0; q3 /= 16.0;
    let qm = 0.25 * (q0 + q1 + q2 + q3);
    let grad_e = (q0 - qm) * (q0 - qm) + (q1 - qm) * (q1 - qm) + (q2 - qm) * (q2 - qm) + (q3 - qm) * (q3 - qm);

    sample_blocks[bidx].stats = vec4<f32>(sum_y / 64.0, lap_var, min_y, max_y);
    sample_blocks[bidx].extra = vec4<f32>(grad_e, sum_ca / 64.0, sum_cb / 64.0, clap_sq / n_lap);
}

// =========================================================================
// Pass 0B: Sample 8x8 R32Float VST blocks (for exact half-res coarse PSD)
// =========================================================================
@compute @workgroup_size(8, 8, 1)
fn sample_blocks_r32_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.sample_nx || gid.y >= params.sample_ny) {
        return;
    }
    let bidx = gid.y * params.sample_nx + gid.x;
    let ox = i32(params.sample_ox + gid.x * params.sample_step_x);
    let oy = i32(params.sample_oy + gid.y * params.sample_step_y);

    var u_arr: array<f32, 64>;
    var sum_u = 0.0;
    var min_u = 1e9;
    var max_u = -1e9;
    for (var dy: i32 = 0; dy < 8; dy = dy + 1) {
        for (var dx: i32 = 0; dx < 8; dx = dx + 1) {
            let u = load_u_clamped(vec2<i32>(ox + dx, oy + dy));
            let k = u32(dy * 8 + dx);
            u_arr[k] = u;
            sample_blocks[bidx].pix[k] = u;
            sum_u += u;
            min_u = min(min_u, u);
            max_u = max(max_u, u);
        }
    }
    var q0 = 0.0; var q1 = 0.0; var q2 = 0.0; var q3 = 0.0;
    for (var dy: i32 = 0; dy < 4; dy = dy + 1) {
        for (var dx: i32 = 0; dx < 4; dx = dx + 1) {
            q0 += u_arr[u32(dy * 8 + dx)];
            q1 += u_arr[u32(dy * 8 + dx + 4)];
            q2 += u_arr[u32((dy + 4) * 8 + dx)];
            q3 += u_arr[u32((dy + 4) * 8 + dx + 4)];
        }
    }
    q0 /= 16.0; q1 /= 16.0; q2 /= 16.0; q3 /= 16.0;
    let qm = 0.25 * (q0 + q1 + q2 + q3);
    let grad_e = (q0 - qm) * (q0 - qm) + (q1 - qm) * (q1 - qm) + (q2 - qm) * (q2 - qm) + (q3 - qm) * (q3 - qm);

    sample_blocks[bidx].stats = vec4<f32>(sum_u / 64.0, 0.0, min_u, max_u);
    sample_blocks[bidx].extra = vec4<f32>(grad_e, 0.0, 0.0, 0.0);
}

// =========================================================================
// Pass 1: Extract VST luminance U = sqrt(max(Y + vst_c, 0))
// =========================================================================
@compute @workgroup_size(16, 16, 1)
fn vst_extract_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }
    let y = linear_luma(load_lin_rgb(vec2<i32>(gid.xy)));
    let u = sqrt(max(y + params.vst_c, 0.0));
    textureStore(tex_u_out, gid.xy, vec4<f32>(u, 0.0, 0.0, 1.0));
}

// =========================================================================
// Pass 4A: Downsample 2x2 R32Float (W x H -> half_width x half_height)
// =========================================================================
@compute @workgroup_size(16, 16, 1)
fn downsample_2x_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.half_width || gid.y >= params.half_height) {
        return;
    }
    let bx = i32(gid.x * 2u);
    let by = i32(gid.y * 2u);
    let v00 = load_u_clamped(vec2<i32>(bx, by));
    let v10 = load_u_clamped(vec2<i32>(bx + 1, by));
    let v01 = load_u_clamped(vec2<i32>(bx, by + 1));
    let v11 = load_u_clamped(vec2<i32>(bx + 1, by + 1));
    textureStore(tex_u_out, gid.xy, vec4<f32>(0.25 * (v00 + v10 + v01 + v11), 0.0, 0.0, 1.0));
}

// =========================================================================
// Pass 4B: Pack half-res coarse delta (U_half_dn - U_half) into Rgba32Float
// =========================================================================
@compute @workgroup_size(16, 16, 1)
fn pack_half_delta_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.half_width || gid.y >= params.half_height) {
        return;
    }
    let u_h = textureLoad(tex_u_in, gid.xy, 0).r;
    let u_hdn = textureLoad(tex_p_in, gid.xy, 0).r;
    textureStore(tex_rgb_out, gid.xy, vec4<f32>(u_hdn - u_h, 0.0, 0.0, 1.0));
}

// =========================================================================
// Disjoint 8x8 phase DCT1 & DCT2W (768 bytes shared memory)
// =========================================================================
var<workgroup> p_blk: array<f32, 64>;
var<workgroup> p_tmp: array<f32, 64>;
var<workgroup> p_red: array<f32, 64>;

fn dct2d_forward_64(ix: u32, iy: u32, k_idx: u32) -> f32 {
    let rbase = iy * 8u;
    let rv0 = vec4<f32>(p_blk[rbase], p_blk[rbase + 1u], p_blk[rbase + 2u], p_blk[rbase + 3u]);
    let rv1 = vec4<f32>(p_blk[rbase + 4u], p_blk[rbase + 5u], p_blk[rbase + 6u], p_blk[rbase + 7u]);
    p_tmp[k_idx] = dot(rv0, DCT8_LO[ix]) + dot(rv1, DCT8_HI[ix]);
    workgroupBarrier();
    let cv0 = vec4<f32>(p_tmp[ix], p_tmp[8u + ix], p_tmp[16u + ix], p_tmp[24u + ix]);
    let cv1 = vec4<f32>(p_tmp[32u + ix], p_tmp[40u + ix], p_tmp[48u + ix], p_tmp[56u + ix]);
    return dot(cv0, DCT8_LO[iy]) + dot(cv1, DCT8_HI[iy]);
}

fn dct2d_inverse_64(ix: u32, iy: u32, k_idx: u32) -> f32 {
    let rbase = iy * 8u;
    let rv0 = vec4<f32>(p_blk[rbase], p_blk[rbase + 1u], p_blk[rbase + 2u], p_blk[rbase + 3u]);
    let rv1 = vec4<f32>(p_blk[rbase + 4u], p_blk[rbase + 5u], p_blk[rbase + 6u], p_blk[rbase + 7u]);
    p_tmp[k_idx] = dot(rv0, IDCT8_LO[ix]) + dot(rv1, IDCT8_HI[ix]);
    workgroupBarrier();
    let cv0 = vec4<f32>(p_tmp[ix], p_tmp[8u + ix], p_tmp[16u + ix], p_tmp[24u + ix]);
    let cv1 = vec4<f32>(p_tmp[32u + ix], p_tmp[40u + ix], p_tmp[48u + ix], p_tmp[56u + ix]);
    return dot(cv0, IDCT8_LO[iy]) + dot(cv1, IDCT8_HI[iy]);
}

fn write_phase_pixel(gx: i32, gy: i32, rec: f32, w_pix: f32) {
    if (gx < 0 || gy < 0 || gx >= i32(params.width) || gy >= i32(params.height)) {
        return;
    }
    let ucoord = vec2<u32>(u32(gx), u32(gy));
    var prev = vec2<f32>(0.0);
    if ((params.phase_flags & 1u) == 0u) {
        prev = textureLoad(tex_rgb_in, ucoord, 0).rg;
    }
    let acc_s = prev.x + w_pix * rec;
    let acc_w = prev.y + w_pix;
    if ((params.phase_flags & 2u) != 0u) {
        var val = acc_s / max(acc_w, 1e-8);
        if ((params.phase_flags & 8u) != 0u && (params.guard_lo > 0.0 || params.coh_lo > 0.0)) {
            let sg = star_and_noise_5x5(vec2<i32>(gx, gy));
            val = mix(val, load_u_clamped(vec2<i32>(gx, gy)), sg.x);
        }
        textureStore(tex_u_out, ucoord, vec4<f32>(val, 0.0, 0.0, 1.0));
    } else {
        textureStore(tex_rgb_out, ucoord, vec4<f32>(acc_s, acc_w, 0.0, 1.0));
    }
}

@compute @workgroup_size(8, 8, 1)
fn dct1_main(
    @builtin(workgroup_id) wgid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let ix = lid.x;
    let iy = lid.y;
    let k_idx = iy * 8u + ix;
    let gx = params.phase_ox + i32(wgid.x * 8u + ix);
    let gy = params.phase_oy + i32(wgid.y * 8u + iy);

    p_blk[k_idx] = load_u_clamped(vec2<i32>(gx, gy));
    workgroupBarrier();

    let c_val = dct2d_forward_64(ix, iy, k_idx);
    var g = 1.0;
    if (k_idx > 0u) {
        let t = params.tau1 * psd_at(k_idx);
        let c2 = c_val * c_val;
        let t2 = t * t;
        if (params.shrink_mode == 2u) {
            g = select(0.0, 1.0, c2 >= t2);
        } else if (params.shrink_mode == 1u) {
            let r2 = t2 / max(c2, 1e-20);
            g = max(0.0, 1.0 - r2 * r2 * r2);
        } else {
            let r2 = t2 / max(c2, 1e-20);
            g = max(0.0, 1.0 - r2 * r2);
        }
    }
    p_blk[k_idx] = c_val * g;
    p_red[k_idx] = g * g;
    workgroupBarrier();

    for (var off: u32 = 32u; off > 0u; off = off >> 1u) {
        if (k_idx < off) {
            p_red[k_idx] += p_red[k_idx + off];
        }
        workgroupBarrier();
    }
    let w_blk = 1.0 / max(p_red[0], 1.0);
    let rec = dct2d_inverse_64(ix, iy, k_idx);
    let w_pix = w_blk * HANN8[ix] * HANN8[iy];
    write_phase_pixel(gx, gy, rec, w_pix);
}

@compute @workgroup_size(8, 8, 1)
fn dct2w_main(
    @builtin(workgroup_id) wgid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let ix = lid.x;
    let iy = lid.y;
    let k_idx = iy * 8u + ix;
    let gx = params.phase_ox + i32(wgid.x * 8u + ix);
    let gy = params.phase_oy + i32(wgid.y * 8u + iy);

    p_blk[k_idx] = load_p_clamped(vec2<i32>(gx, gy));
    workgroupBarrier();
    let cp = dct2d_forward_64(ix, iy, k_idx);

    p_blk[k_idx] = load_u_clamped(vec2<i32>(gx, gy));
    workgroupBarrier();
    let cu = dct2d_forward_64(ix, iy, k_idx);

    var g = 1.0;
    if (k_idx > 0u) {
        let n_sig = params.tau2 * psd_at(k_idx);
        let cp2 = cp * cp;
        g = cp2 / max(cp2 + n_sig * n_sig, 1e-20);
    }
    p_blk[k_idx] = cu * g;
    p_red[k_idx] = g * g;
    workgroupBarrier();

    for (var off: u32 = 32u; off > 0u; off = off >> 1u) {
        if (k_idx < off) {
            p_red[k_idx] += p_red[k_idx + off];
        }
        workgroupBarrier();
    }
    let w_blk = 1.0 / max(p_red[0], 1.0);
    let rec = dct2d_inverse_64(ix, iy, k_idx);
    let w_pix = w_blk * HANN8[ix] * HANN8[iy];
    write_phase_pixel(gx, gy, rec, w_pix);
}

// =========================================================================
// Disjoint-phase Gather-Only Light BM3D (Top-K=4 2D-DCT + 4-pt WHT)
// =========================================================================
var<workgroup> bm_u: array<f32, 400>;
var<workgroup> bm_p: array<f32, 400>;
var<workgroup> bm_ssd: array<f32, 49>;
var<workgroup> bm_best_dx: array<i32, 4>;
var<workgroup> bm_best_dy: array<i32, 4>;

@compute @workgroup_size(8, 8, 1)
fn bm3d_gather_main(
    @builtin(workgroup_id) wgid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let ix = lid.x;
    let iy = lid.y;
    let k_idx = iy * 8u + ix;
    let ox = params.phase_ox + i32(wgid.x * 8u);
    let oy = params.phase_oy + i32(wgid.y * 8u);
    let gx = ox + i32(ix);
    let gy = oy + i32(iy);

    for (var i = k_idx; i < 400u; i = i + 64u) {
        let py = i32(i / 20u);
        let px = i32(i % 20u);
        let coord = vec2<i32>(ox - 6 + px, oy - 6 + py);
        bm_u[i] = load_u_clamped(coord);
        bm_p[i] = load_p_clamped(coord);
    }
    workgroupBarrier();

    if (k_idx < 49u) {
        let cy = i32(k_idx / 7u) * 2 - 6;
        let cx = i32(k_idx % 7u) * 2 - 6;
        if (cx == 0 && cy == 0) {
            bm_ssd[k_idx] = 1e30;
        } else {
            var s = 0.0;
            for (var r: i32 = 0; r < 8; r = r + 2) {
                let r_ref = (6 + r) * 20 + 6;
                let r_cnd = (6 + cy + r) * 20 + (6 + cx);
                let d0 = bm_p[u32(r_ref)] - bm_p[u32(r_cnd)];
                let d2 = bm_p[u32(r_ref + 2)] - bm_p[u32(r_cnd + 2)];
                let d4 = bm_p[u32(r_ref + 4)] - bm_p[u32(r_cnd + 4)];
                let d6 = bm_p[u32(r_ref + 6)] - bm_p[u32(r_cnd + 6)];
                s += d0 * d0 + d2 * d2 + d4 * d4 + d6 * d6;
            }
            bm_ssd[k_idx] = s;
        }
    }
    workgroupBarrier();

    if (k_idx == 0u) {
        bm_best_dx[0] = 0;
        bm_best_dy[0] = 0;
        var b1 = 1e30; var i1: u32 = 24u;
        var b2 = 1e30; var i2: u32 = 24u;
        var b3 = 1e30; var i3: u32 = 24u;
        for (var m: u32 = 0u; m < 49u; m = m + 1u) {
            let d = bm_ssd[m];
            if (d < b1) {
                b3 = b2; i3 = i2;
                b2 = b1; i2 = i1;
                b1 = d;  i1 = m;
            } else if (d < b2) {
                b3 = b2; i3 = i2;
                b2 = d;  i2 = m;
            } else if (d < b3) {
                b3 = d;  i3 = m;
            }
        }
        bm_best_dx[1] = i32(i1 % 7u) * 2 - 6; bm_best_dy[1] = i32(i1 / 7u) * 2 - 6;
        bm_best_dx[2] = i32(i2 % 7u) * 2 - 6; bm_best_dy[2] = i32(i2 / 7u) * 2 - 6;
        bm_best_dx[3] = i32(i3 % 7u) * 2 - 6; bm_best_dy[3] = i32(i3 / 7u) * 2 - 6;
    }
    workgroupBarrier();

    var cp4 = vec4<f32>(0.0);
    var cu4 = vec4<f32>(0.0);
    for (var m: u32 = 0u; m < 4u; m = m + 1u) {
        let sy = 6 + bm_best_dy[m] + i32(iy);
        let sx = 6 + bm_best_dx[m] + i32(ix);
        let pidx = u32(sy * 20 + sx);

        p_blk[k_idx] = bm_p[pidx];
        workgroupBarrier();
        let cp = dct2d_forward_64(ix, iy, k_idx);

        p_blk[k_idx] = bm_u[pidx];
        workgroupBarrier();
        let cu = dct2d_forward_64(ix, iy, k_idx);

        if (m == 0u) { cp4.x = cp; cu4.x = cu; }
        else if (m == 1u) { cp4.y = cp; cu4.y = cu; }
        else if (m == 2u) { cp4.z = cp; cu4.z = cu; }
        else { cp4.w = cp; cu4.w = cu; }
    }

    let hp = vec4<f32>(
        0.5 * (cp4.x + cp4.y + cp4.z + cp4.w),
        0.5 * (cp4.x - cp4.y + cp4.z - cp4.w),
        0.5 * (cp4.x + cp4.y - cp4.z - cp4.w),
        0.5 * (cp4.x - cp4.y - cp4.z + cp4.w),
    );
    let hu = vec4<f32>(
        0.5 * (cu4.x + cu4.y + cu4.z + cu4.w),
        0.5 * (cu4.x - cu4.y + cu4.z - cu4.w),
        0.5 * (cu4.x + cu4.y - cu4.z - cu4.w),
        0.5 * (cu4.x - cu4.y - cu4.z + cu4.w),
    );

    let sig = params.tau2 * psd_at(k_idx);
    let sig2 = sig * sig;
    var g4: vec4<f32>;
    if (k_idx == 0u) {
        let hp2 = hp * hp;
        let dc_sig2 = (params.tau2 * psd_at(1u)) * (params.tau2 * psd_at(1u));
        g4 = vec4<f32>(
            1.0,
            hp2.y / max(hp2.y + dc_sig2, 1e-20),
            hp2.z / max(hp2.z + dc_sig2, 1e-20),
            hp2.w / max(hp2.w + dc_sig2, 1e-20),
        );
    } else {
        let hp2 = hp * hp;
        g4 = hp2 / max(hp2 + vec4<f32>(sig2), vec4<f32>(1e-20));
    }

    let h_filt = hu * g4;
    p_blk[k_idx] = 0.5 * (h_filt.x + h_filt.y + h_filt.z + h_filt.w);
    p_red[k_idx] = dot(g4, g4);
    workgroupBarrier();

    for (var off: u32 = 32u; off > 0u; off = off >> 1u) {
        if (k_idx < off) {
            p_red[k_idx] += p_red[k_idx + off];
        }
        workgroupBarrier();
    }
    let w_grp = 4.0 / max(p_red[0], 1.0);
    let rec = dct2d_inverse_64(ix, iy, k_idx);
    let w_pix = w_grp * HANN8[ix] * HANN8[iy];
    write_phase_pixel(gx, gy, rec, w_pix);
}

// =========================================================================
// Pass 5: Combine full-res denoised U_fine + half-res coarse delta + bounded rho fine grain
// + 2-detector sub-pixel star & 2x2 light guard -> writes U_pre_dot to tex_u_out!
// =========================================================================
@compute @workgroup_size(16, 16, 1)
fn combine_coarse_rho_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }
    let ci = vec2<i32>(gid.xy);
    let u0 = load_u_clamped(ci);
    var u_dn = load_p_clamped(ci);

    // Precompute star/2x2 guard so coarse delta never dims real pinpoint lights/stars
    var g_star = 0.0;
    if (params.guard_lo > 0.0 || params.coh_lo > 0.0) {
        g_star = star_and_noise_5x5(ci).x;
    }

    // 1. Add bilinearly upsampled half-res coarse delta (targets 2-8 px mottle ONLY; leaves 1-2 px detail & stars intact)
    if (params.coarse_mix > 0.001 && params.half_width > 1u && params.half_height > 1u) {
        let fx = (f32(gid.x) + 0.5) * 0.5 - 0.5;
        let fy = (f32(gid.y) + 0.5) * 0.5 - 0.5;
        let x0 = clamp(i32(floor(fx)), 0, i32(params.half_width) - 1);
        let y0 = clamp(i32(floor(fy)), 0, i32(params.half_height) - 1);
        let x1 = min(x0 + 1, i32(params.half_width) - 1);
        let y1 = min(y0 + 1, i32(params.half_height) - 1);
        let tx = clamp(fx - f32(x0), 0.0, 1.0);
        let ty = clamp(fy - f32(y0), 0.0, 1.0);
        let d00 = textureLoad(tex_rgb_in, vec2<u32>(u32(x0), u32(y0)), 0).r;
        let d10 = textureLoad(tex_rgb_in, vec2<u32>(u32(x1), u32(y0)), 0).r;
        let d01 = textureLoad(tex_rgb_in, vec2<u32>(u32(x0), u32(y1)), 0).r;
        let d11 = textureLoad(tex_rgb_in, vec2<u32>(u32(x1), u32(y1)), 0).r;
        let d_coarse = mix(mix(d00, d10, tx), mix(d01, d11, tx), ty);
        u_dn = max(u_dn + params.coarse_mix * (1.0 - g_star) * d_coarse, 0.0);
    }

    // 2. Bounded organic fine-grain return (0-2 px) for natural grain & mottle_fine balance
    if (params.rho > 0.001) {
        var r_blur = 0.0;
        var w_sum = 0.0;
        for (var dy: i32 = -2; dy <= 2; dy = dy + 1) {
            for (var dx: i32 = -2; dx <= 2; dx = dx + 1) {
                let w = exp(-f32(dx * dx + dy * dy) / 8.0);
                let p = ci + vec2<i32>(dx * 2, dy * 2);
                r_blur += w * (load_u_clamped(p) - load_p_clamped(p));
                w_sum += w;
            }
        }
        let r_fine = (u0 - load_p_clamped(ci)) - (r_blur / w_sum);
        let r_cap = max(1.8 * params.guard_sig, 1e-5);
        let r_safe = r_cap * tanh(r_fine / r_cap);
        u_dn += params.rho * r_safe;
    }

    // 3. Exact 2-detector sub-pixel star & 2x2 light protection
    if (g_star > 0.0 && params.guard_blend > 0.0) {
        u_dn = mix(u_dn, u0, params.guard_blend * g_star);
    }

    textureStore(tex_u_out, gid.xy, vec4<f32>(max(u_dn, 0.0), 0.0, 0.0, 1.0));
}

// =========================================================================
// Pass 6: Production-equivalent NRDOT1 5x5 lone-dot shape clamp + RGB recombine
// Reads tex_rgb_in (orig RGB), tex_u_in (orig U_0), tex_p_in (U_pre_dot),
// writes denoised linear RGB + optional sharpen_keep in .a!
// =========================================================================
@compute @workgroup_size(16, 16, 1)
fn recombine_luma_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }
    let ci = vec2<i32>(gid.xy);
    let rgb = load_lin_rgb(ci);
    var u_dn = load_p_clamped(ci);
    var speck_sharpen = 0.0;

    // Local quiet-quadrant noise & star/2x2 detector on U_0
    let sg = star_and_noise_5x5(ci);
    let g_star = sg.x;
    let sig_q = sg.y;

    // Read 5x5 denoised neighbourhood of U_pre_dot (exact denoised neighbours!)
    var p5: array<f32, 25>;
    for (var dy: i32 = -2; dy <= 2; dy = dy + 1) {
        for (var dx: i32 = -2; dx <= 2; dx = dx + 1) {
            p5[u32((dy + 2) * 5 + (dx + 2))] = load_p_clamped(ci + vec2<i32>(dx, dy));
        }
    }
    var lo5 = 1e9;
    var hi5 = -1e9;
    var sum5 = 0.0;
    var sum5_sq = 0.0;
    var top1 = -1e9;
    var top2 = -1e9;
    var bot1 = 1e9;
    var bot2 = 1e9;
    for (var dy: i32 = -2; dy <= 2; dy = dy + 1) {
        for (var dx: i32 = -2; dx <= 2; dx = dx + 1) {
            if (dx == 0 && dy == 0) { continue; }
            let v = p5[u32((dy + 2) * 5 + (dx + 2))];
            if (max(abs(dx), abs(dy)) == 2) {
                lo5 = min(lo5, v);
                hi5 = max(hi5, v);
                sum5 += v;
                sum5_sq += v * v;
            } else {
                if (v > top1) { top2 = top1; top1 = v; } else if (v > top2) { top2 = v; }
                if (v < bot1) { bot2 = bot1; bot1 = v; } else if (v < bot2) { bot2 = v; }
            }
        }
    }
    let base5 = sum5 / 16.0;
    let border_var = max(sum5_sq / 16.0 - base5 * base5, 0.0);
    let border_std = sqrt(border_var);

    // Linear-gradient-invariant finest-band texture energy along the 4 straight sides of the 5x5 ring
    // (12 2nd differences: exact 0 on any 2D ramp/wall, high on real texture/print/busy lights).
    var d2_sum = 0.0;
    // Top row: indices 0,1,2,3,4
    let dt0 = p5[0] - 2.0 * p5[1] + p5[2];
    let dt1 = p5[1] - 2.0 * p5[2] + p5[3];
    let dt2 = p5[2] - 2.0 * p5[3] + p5[4];
    // Bottom row: indices 20,21,22,23,24
    let db0 = p5[20] - 2.0 * p5[21] + p5[22];
    let db1 = p5[21] - 2.0 * p5[22] + p5[23];
    let db2 = p5[22] - 2.0 * p5[23] + p5[24];
    // Left col: indices 0,5,10,15,20
    let dl0 = p5[0] - 2.0 * p5[5] + p5[10];
    let dl1 = p5[5] - 2.0 * p5[10] + p5[15];
    let dl2 = p5[10] - 2.0 * p5[15] + p5[20];
    // Right col: indices 4,9,14,19,24
    let dr0 = p5[4] - 2.0 * p5[9] + p5[14];
    let dr1 = p5[9] - 2.0 * p5[14] + p5[19];
    let dr2 = p5[14] - 2.0 * p5[19] + p5[24];
    d2_sum = dt0*dt0 + dt1*dt1 + dt2*dt2 + db0*db0 + db1*db1 + db2*db2
           + dl0*dl0 + dl1*dl1 + dl2*dl2 + dr0*dr0 + dr1*dr1 + dr2*dr2;
    let ring_hp = sqrt(d2_sum / 72.0); // 12 * 6 = 72 -> E[ring_hp] = residual sigma

    // Production NRDOT1 5x5 lone-dot shape clamp (shader.wgsl lines 10163-10253)
    if (params.dot_strength > 0.001) {
        // Residual noise margin in VST units (tightened by Contrast via params.dot_margin)
        let res_frac = sqrt(params.rho * params.rho * 0.45 + 0.03);
        let margin = params.dot_margin * sig_q * res_frac;
        let beyond = max(u_dn - hi5, lo5 - u_dn);
        if (beyond > margin) {
            let bright = u_dn > hi5;
            let rise = select(base5 - u_dn, u_dn - base5, bright);
            let second = select(base5 - bot2, top2 - base5, bright);
            let lone = smoothstep(1.5, 2.5, rise / max(second, 1e-9 * rise));
            let sig_far = min(sig_q, 2.2 * params.guard_sig);
            let keep_far = 1.0 - smoothstep(6.0, 8.0, beyond / max(sig_far, 1e-9));
            let calm = 1.0 - smoothstep(0.65, 1.80, ring_hp / max(params.guard_sig, 1e-6));
            let share = params.dot_strength * lone * keep_far * calm * (1.0 - g_star);
            speck_sharpen = share * smoothstep(0.0, 1.0, beyond / max(margin, 1e-6) - 1.0);
            u_dn = mix(u_dn, clamp(u_dn, lo5 - margin, hi5 + margin), share);
        }
    }

    // Production sharpen_keep gate (nr_fine_keep * (1 - nr_speck_sharpen)):
    // Suppresses sharpening on flat residual grain & clamped specks while preserving 100% sharpening on edges & stars!
    var out_a = 1.0;
    if ((params.phase_flags & 4u) != 0u) {
        let edge_keep = smoothstep(0.30, 1.40, border_std / max(params.med_psd, 1e-6));
        out_a = clamp(max(edge_keep, g_star) * (1.0 - speck_sharpen), 0.0, 1.0);
    }

    let y_old = linear_luma(rgb);
    let y_new = max(u_dn * u_dn - params.vst_c, 0.0);
    let chroma = rgb - vec3<f32>(y_old);
    let luma_ratio = select(0.0, clamp(y_new / max(y_old, 1e-6), 0.0, 2.0), y_old > 1e-6);
    let rgb_out = vec3<f32>(y_new) + chroma * luma_ratio;
    textureStore(tex_rgb_out, gid.xy, vec4<f32>(rgb_out, out_a));
}

// =========================================================================
// Optional Pass 7: À-Trous Luminance-Guided Joint Bilateral Chroma NR
// =========================================================================
@compute @workgroup_size(16, 16, 1)
fn atrous_chroma_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }
    let ci = vec2<i32>(gid.xy);
    let sc = params.chroma_scale;
    let rgb_c = load_lin_rgb(ci);
    let alpha_c = textureLoad(tex_rgb_in, gid.xy, 0).a;
    let y_c = linear_luma(rgb_c);
    let l_c = load_u_clamped(ci);

    let inv_2sL2 = 1.0 / max(2.0 * params.chroma_sig_l * params.chroma_sig_l, 1e-8);
    let inv_2sC2 = 1.0 / max(2.0 * params.chroma_sig_c * params.chroma_sig_c, 1e-8);

    let p_c = nr_enc(rgb_c);
    var cg_c = vec2<f32>(p_c.r - p_c.g, p_c.b - p_c.g);
    if (sc == 1) {
        var g_acc = vec2<f32>(0.0);
        var g_w = 0.0;
        for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
            for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
                let q = ci + vec2<i32>(dx, dy);
                let dLg = load_u_clamped(q) - l_c;
                let wg = exp(-(dLg * dLg) * inv_2sL2);
                let ps = nr_enc(load_lin_rgb(q));
                g_acc += wg * vec2<f32>(ps.r - ps.g, ps.b - ps.g);
                g_w += wg;
            }
        }
        cg_c = g_acc / max(g_w, 1e-8);
    }

    var acc = vec2<f32>(0.0);
    var wsum = 0.0;
    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
            let ws = select(select(0.25, 0.5, dx == 0 || dy == 0), 1.0, dx == 0 && dy == 0);
            let q = ci + vec2<i32>(dx * sc, dy * sc);
            let l_q = load_u_clamped(q);
            let p_q = nr_enc(load_lin_rgb(q));
            let c_q = vec2<f32>(p_q.r - p_q.g, p_q.b - p_q.g);
            let dL = l_q - l_c;
            let dC = c_q - cg_c;
            let w = ws * exp(-(dL * dL) * inv_2sL2 - dot(dC, dC) * inv_2sC2);
            acc += w * c_q;
            wsum += w;
        }
    }
    let ab = acc / max(wsum, 1e-8);
    let chroma = vec3<f32>(ab.x, 0.0, ab.y) - vec3<f32>(LUMA_W.r * ab.x + LUMA_W.b * ab.y);
    var b = sqrt(max(y_c, 0.0));
    for (var it: i32 = 0; it < 5; it = it + 1) {
        let v = vec3<f32>(b) + chroma;
        let dec = nr_dec(v);
        let f = dot(dec, LUMA_W) - y_c;
        let df = max(2.0 * dot(abs(v), LUMA_W), 1e-4);
        b -= f / df;
    }
    let rgb_out = nr_dec(vec3<f32>(b) + chroma);
    textureStore(tex_rgb_out, gid.xy, vec4<f32>(rgb_out, alpha_c));
}
