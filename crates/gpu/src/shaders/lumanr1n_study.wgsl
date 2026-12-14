// SPDX-License-Identifier: AGPL-3.0-or-later
// LUMANR1N study compute shaders: fundamental Luma-NR replacements (DCT1, DCT2W, BM3D-lite)
// using disjoint non-overlapping phase dispatch (zero redundant DCTs, minimal shared memory,
// exact partition-of-unity 2D Hann window aggregation -> zero block seams at stride 2 & 4)
// + 2-px matched-filter star/light guard + À-Trous luminance-guided chroma NR.
// Active only when RAWTONIC_LUMANR1N is set.

const LUMA_W: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

// Orthonormal 8x8 DCT-II basis rows packed as vec4 pairs for fast FMA dot()
// Row k: D[k][0..3] in DCT8_LO[k], D[k][4..7] in DCT8_HI[k]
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
// Transposed basis (columns of D = rows of D^T) for fast IDCT dot()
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

// 1D Hann window sin^2(pi * (i + 0.5) / 8): exact Partition of Unity for stride 4 and stride 2!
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
    guard_lo: f32,
    guard_hi: f32,
    guard_sig: f32,
    guard_blend: f32,
    phase_ox: i32,       // disjoint phase start X (0 or px - 8)
    chroma_scale: i32,
    chroma_sig_l: f32,
    chroma_sig_c: f32,
    sample_nx: u32,
    sample_ny: u32,
    sample_step_x: u32,
    sample_step_y: u32,
    sample_ox: u32,
    sample_oy: u32,
    phase_oy: i32,       // disjoint phase start Y (0 or py - 8)
    phase_flags: u32,    // bit 0 = first phase (no acc_in read), bit 1 = last phase (write tex_u_out)
    psd8: array<vec4<f32>, 16>,  // 64 floats packed as 16 vec4s
}

struct SampleBlock {
    stats: vec4<f32>,     // x=mean_y, y=lap_var, z=min_y, w=max_y
    extra: vec4<f32>,     // x=grad_e, y=chroma_a_mean, z=chroma_b_mean, w=chroma_lap_var
    pix: array<f32, 64>,  // 8x8 linear luminance values
}

@group(0) @binding(0) var<uniform> params: StudyUniforms;
@group(0) @binding(1) var tex_rgb_in: texture_2d<f32>;   // RGB input OR Rgba32Float acc_in (rg = sum, w)
@group(0) @binding(2) var tex_u_in: texture_2d<f32>;     // R32Float noisy VST U
@group(0) @binding(3) var tex_p_in: texture_2d<f32>;     // R32Float pilot VST P
@group(0) @binding(4) var tex_u_out: texture_storage_2d<r32float, write>;
@group(0) @binding(5) var tex_rgb_out: texture_storage_2d<rgba32float, write>; // RGB out OR acc_out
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

fn star_guard_mix(ci: vec2<i32>, val: f32) -> f32 {
    var sm = 0.0;
    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
            let w3 = select(select(0.0625, 0.125, dx == 0 || dy == 0), 0.25, dx == 0 && dy == 0);
            sm += w3 * load_u_clamped(ci + vec2<i32>(dx, dy));
        }
    }
    var bg = 0.0;
    var nb = 0.0;
    for (var dy: i32 = -3; dy <= 3; dy = dy + 1) {
        for (var dx: i32 = -3; dx <= 3; dx = dx + 1) {
            if (max(abs(dx), abs(dy)) == 3) {
                bg += load_u_clamped(ci + vec2<i32>(dx, dy));
                nb += 1.0;
            }
        }
    }
    let snr2 = abs(sm - bg / nb) / max(params.guard_sig, 1e-6);
    let g_st = smoothstep(params.guard_lo, params.guard_hi, snr2);
    return mix(val, load_u_clamped(ci), g_st);
}

// =========================================================================
// Pass 0: Sample evenly spaced 8x8 blocks for VST (a, b) & colored 8x8 PSD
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
// Compact shared memory for disjoint 8x8 phase DCT1 & DCT2W (only 768 bytes!)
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

fn write_phase_pixel(gx: i32, gy: i32, rec: f32, w_pix: f32, apply_guard: bool) {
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
        if (apply_guard && params.guard_lo > 0.0) {
            val = star_guard_mix(vec2<i32>(gx, gy), val);
        }
        textureStore(tex_u_out, ucoord, vec4<f32>(val, 0.0, 0.0, 1.0));
    } else {
        textureStore(tex_rgb_out, ucoord, vec4<f32>(acc_s, acc_w, 0.0, 1.0));
    }
}

// =========================================================================
// Pass 2: Disjoint-Phase Stage-1 Pilot DCT1 (64 threads/WG, 768B shared mem)
// =========================================================================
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
    write_phase_pixel(gx, gy, rec, w_pix, true);
}

// =========================================================================
// Pass 3A: Disjoint-Phase Stage-2 Empirical Wiener DCT2W (64 threads/WG, 768B)
// =========================================================================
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

    // 1. 2D-DCT of pilot P
    p_blk[k_idx] = load_p_clamped(vec2<i32>(gx, gy));
    workgroupBarrier();
    let cp = dct2d_forward_64(ix, iy, k_idx);

    // 2. 2D-DCT of noisy U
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
    write_phase_pixel(gx, gy, rec, w_pix, false);
}

// =========================================================================
// Pass 3B: Fast Disjoint-Phase Gather-Only Light BM3D (Top-K=4 2D-DCT + WHT)
// 64 threads/WG, 20x20 patch in shared mem (3.2 KB), parallel 49-candidate search
// with ZERO barriers during block-matching!
// =========================================================================
var<workgroup> bm_u: array<f32, 400>;      // 20x20 noisy U patch [ox-6 .. ox+14)
var<workgroup> bm_p: array<f32, 400>;      // 20x20 pilot P patch [ox-6 .. ox+14)
var<workgroup> bm_ssd: array<f32, 49>;     // SSD of 7x7 stride-2 candidate offsets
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

    // Load 20x20 patch [ox-6 .. ox+14) x [oy-6 .. oy+14) using all 64 threads
    for (var i = k_idx; i < 400u; i = i + 64u) {
        let py = i32(i / 20u);
        let px = i32(i % 20u);
        let coord = vec2<i32>(ox - 6 + px, oy - 6 + py);
        bm_u[i] = load_u_clamped(coord);
        bm_p[i] = load_p_clamped(coord);
    }
    workgroupBarrier();

    // Parallel block matching: threads 0..48 each evaluate one candidate (dx, dy) in {-6,-4,-2,0,2,4,6}^2
    // Subsampled 4x4 grid (16 samples) on smooth pilot P -> ZERO barriers during search!
    if (k_idx < 49u) {
        let cy = i32(k_idx / 7u) * 2 - 6;
        let cx = i32(k_idx % 7u) * 2 - 6;
        if (cx == 0 && cy == 0) {
            bm_ssd[k_idx] = 1e30; // reserve slot 0 for self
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

    // Single thread selects top-3 matches from 49 SSDs (only 49 comparisons!)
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

    // Compute 2D-DCT of K=4 pilot & noisy patches directly into registers (cp4, cu4)!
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

    // Orthonormal 4-point Walsh-Hadamard Transform across K=4 patches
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
    // Gather-only inverse WHT for reference patch (m=0): 0.5 * sum(h_filt)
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
    write_phase_pixel(gx, gy, rec, w_pix, false);
}

// =========================================================================
// Pass 4: Recombine denoised VST luminance (with optional rho fine-grain return)
// back into linear RGB (exact chromaticity preservation, wide-gamut safe)
// =========================================================================
@compute @workgroup_size(16, 16, 1)
fn recombine_luma_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }
    let ci = vec2<i32>(gid.xy);
    let rgb = load_lin_rgb(ci);
    let u0 = load_u_clamped(ci);
    var u_dn = load_p_clamped(ci);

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
        let r_fine = (u0 - u_dn) - (r_blur / w_sum);
        let r_cap = max(2.0 * params.guard_sig, 1e-5);
        let r_safe = r_cap * tanh(r_fine / r_cap);
        u_dn += params.rho * r_safe;
    }

    if (params.guard_lo > 0.0 && params.guard_blend > 0.0) {
        var sm = 0.0;
        for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
            for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
                let w3 = select(select(0.0625, 0.125, dx == 0 || dy == 0), 0.25, dx == 0 && dy == 0);
                sm += w3 * load_u_clamped(ci + vec2<i32>(dx, dy));
            }
        }
        var bg = 0.0;
        var nb = 0.0;
        for (var dy: i32 = -3; dy <= 3; dy = dy + 1) {
            for (var dx: i32 = -3; dx <= 3; dx = dx + 1) {
                if (max(abs(dx), abs(dy)) == 3) {
                    bg += load_u_clamped(ci + vec2<i32>(dx, dy));
                    nb += 1.0;
                }
            }
        }
        let snr2 = abs(sm - bg / nb) / max(params.guard_sig, 1e-6);
        let g_st = smoothstep(params.guard_lo, params.guard_hi, snr2);
        u_dn = mix(u_dn, u0, params.guard_blend * g_st * g_st);
    }

    let y_old = linear_luma(rgb);
    let y_new = max(u_dn * u_dn - params.vst_c, 0.0);
    let chroma = rgb - vec3<f32>(y_old);
    let luma_ratio = select(0.0, clamp(y_new / max(y_old, 1e-6), 0.0, 2.0), y_old > 1e-6);
    let rgb_out = vec3<f32>(y_new) + chroma * luma_ratio;
    textureStore(tex_rgb_out, gid.xy, vec4<f32>(rgb_out, 1.0));
}

// =========================================================================
// Pass 5: À-Trous Luminance-Guided Joint Bilateral Chroma NR (one scale step)
// =========================================================================
@compute @workgroup_size(16, 16, 1)
fn atrous_chroma_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= params.width || gid.y >= params.height) {
        return;
    }
    let ci = vec2<i32>(gid.xy);
    let sc = params.chroma_scale;
    let rgb_c = load_lin_rgb(ci);
    let y_c = linear_luma(rgb_c);
    let l_c = load_u_clamped(ci);

    let inv_2sL2 = 1.0 / max(2.0 * params.chroma_sig_l * params.chroma_sig_l, 1e-8);
    let inv_2sC2 = 1.0 / max(2.0 * params.chroma_sig_c * params.chroma_sig_c, 1e-8);

    // At sc==1 use luminance-weighted 3x3 guide to suppress 1-px chroma noise without crossing edges;
    // at sc>=2 previous scales already denoised fine chroma, so use c_c directly (no cross-edge box blur!).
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
    textureStore(tex_rgb_out, gid.xy, vec4<f32>(rgb_out, 1.0));
}
