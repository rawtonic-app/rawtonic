"""Patch a scratch copy of Rawtonic for the TONE1N study. Never used by product builds."""
from pathlib import Path
import sys


SHADER_HELPERS = """
// ---- TONE1N study helpers (scratch build only) ----
fn tone1n_shoulder_eval(x: f32, shape: u32, knee: f32, white: f32, beta: f32, lam: f32) -> f32 {
    if (x <= knee) {
        return x;
    }
    let span = max(white - knee, 1e-5);
    let t = (x - knee) / span;
    if (shape == 1u) {
        // TONE1A rational form: C2 at knee, slope = (1 + t^2)^(-3/2).
        return knee + span * t * inverseSqrt(1.0 + t * t);
    }
    // Own Weibull survival form (idea only from vkdt filmcurv, own constants):
    // C1 at knee (value=knee, slope=1), asymptote=white; C2 when lam == (beta-1)/beta.
    let bl = max(beta * lam, 1e-4);
    let u = 1.0 + t / bl;
    let expo = lam * (pow(u, beta) - 1.0);
    return knee + span * (1.0 - exp(-min(expo, 80.0)));
}

fn tone1n_pull_ramp(x: f32, xlo: f32, xhi: f32) -> f32 {
    return smoothstep(xlo, xhi, x);
}

fn tone1n_luma_log(c: vec3<f32>) -> f32 {
    // Matches SHADOWS_LEVEL_SHAPE in clarity_levels.wgsl / shadows_level.wgsl.
    let lin = clamp(c, vec3<f32>(-65504.0), vec3<f32>(65504.0));
    return log2(max(dot(lin, LUMA_COEFF), 0.0001) + 0.00048828125);
}

fn tone1n_own_level(coord: vec2<i32>) -> f32 {
    let lo = vec2<i32>(adjustments.source_window.xy);
    let hi = lo + vec2<i32>(textureDimensions(input_texture)) - vec2<i32>(1);
    var l = 0.0;
    for (var dy = -1; dy <= 1; dy = dy + 1) {
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            let w = f32((2 - abs(dx)) * (2 - abs(dy))) / 16.0;
            l += w * tone1n_luma_log(load_input(clamp(coord + vec2<i32>(dx, dy), lo, hi)).rgb);
        }
    }
    return l;
}

fn tone1n_apply_highlights(
    color_in: vec3<f32>,
    coord: vec2<i32>,
    t_highlights: f32,
    t_exposure: f32
) -> vec3<f32> {
    let hl_mode = u32(adjustments.global.relight[18].y + 0.5);
    let xlo = adjustments.global.relight[18].z;
    let xhi = adjustments.global.relight[18].w;
    let sr = max(adjustments.global.relight[19].x, 0.05);
    let use_exp = adjustments.global.relight[19].y;
    let pmax = adjustments.global.relight[19].z;
    let step = max(u32(adjustments.global.relight[19].w + 0.5), 1u);
    let pull_max = pmax * clamp(-t_highlights / HL_K100, 0.0, 1.0);
    if (pull_max <= 0.0) {
        return color_in;
    }
    let l_own = tone1n_own_level(coord);
    let shift = adjustments.global.baseline_exposure + select(0.0, t_exposure, use_exp > 0.5);
    if (hl_mode == 4u) {
        // Point-wise control (3x3 denoised own level, zero spatial coupling).
        let p = tone1n_pull_ramp(l_own + shift, xlo, xhi);
        return color_in * exp2(-pull_max * p);
    }
    // Dense edge-preserving histogram level field (SHADOWS_LEVEL_SHAPE: -11..+4 EV, 0.25 EV step, 61 levels).
    let level_lo = -11.0;
    let level_step = 0.25;
    let last = 60;
    let l_clamped = clamp(l_own, level_lo, 4.0);
    if (hl_mode == 3u) {
        // Dense Local-Laplacian offset base B = l_own + D(l_own), zero ripple on flat areas.
        let r_clip = 0.5;
        let r_edge = sr;
        let reach = 3.5 * r_edge;
        let k0 = clamp(i32(floor((l_clamped - reach - level_lo) / level_step)), 0, last);
        let k1 = clamp(i32(ceil((l_clamped + reach - level_lo) / level_step)), 0, last);
        let norm = 2.5066283; // edge(0.25) * sqrt(2*pi) / step(0.25)
        var d = 0.0;
        for (var k = k0; k <= k1; k = k + 1) {
            let g = level_lo + f32(k) * level_step;
            let x = g - l_clamped;
            let u_hist = x / 0.25;
            let h_k = tex_v4_level_at(coord, k, step) / norm;
            let flat_k = exp(-0.5 * u_hist * u_hist) / norm;
            let t_e = x / r_edge;
            let psi = r_clip * tanh(clamp(x / r_clip, -9.0, 9.0)) * exp(-0.5 * t_e * t_e);
            d += (h_k - flat_k) * psi;
        }
        let base_ev = l_own + d;
        let p = tone1n_pull_ramp(base_ev + shift, xlo, xhi);
        return color_in * exp2(-pull_max * p);
    }
    // hl_mode == 1: dense bilateral average of pull P(g_k)
    // hl_mode == 2: dense bilateral base B = avg(g_k), then P(B)
    let reach = 4.0 * sr;
    let k0 = clamp(i32(floor((l_clamped - reach - level_lo) / level_step)), 0, last);
    let k1 = clamp(i32(ceil((l_clamped + reach - level_lo) / level_step)), 0, last);
    let self_val = select(l_own, tone1n_pull_ramp(l_own + shift, xlo, xhi), hl_mode == 1u);
    var sum_val = 1e-6 * self_val;
    var sum_w = 1e-6;
    for (var k = k0; k <= k1; k = k + 1) {
        let g = level_lo + f32(k) * level_step;
        let delta = (g - l_clamped) / sr;
        let w = tex_v4_level_at(coord, k, step) * exp(-0.5 * delta * delta);
        let val = select(g, tone1n_pull_ramp(g + shift, xlo, xhi), hl_mode == 1u);
        sum_val += w * val;
        sum_w += w;
    }
    let avg = sum_val / sum_w;
    let p = select(tone1n_pull_ramp(avg + shift, xlo, xhi), avg, hl_mode == 1u);
    return color_in * exp2(-pull_max * p);
}
// ---- end TONE1N helpers ----
"""

RUST_HELPER = """
#[derive(Clone, Copy, Debug)]
struct Tone1nSpec {
    sh: u32,
    knee: f32,
    white: f32,
    beta: f32,
    lam: f32,
    hl: u32,
    xlo: f32,
    xhi: f32,
    sr: f32,
    use_exp: f32,
    rmult: f32,
    pmax: f32,
}

fn tone1n_spec() -> Option<Tone1nSpec> {
    let raw = std::env::var("RAWTONIC_TONE1N").ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut s = Tone1nSpec {
        sh: 0,
        knee: 0.88,
        white: 0.985,
        beta: 2.0,
        lam: 1.09675,
        hl: 0,
        xlo: -4.5,
        xhi: 0.75,
        sr: 0.70,
        use_exp: 0.0,
        rmult: 1.0,
        pmax: 2.0,
    };
    for part in trimmed.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (k, v) = part
            .split_once('=')
            .unwrap_or_else(|| panic!("invalid RAWTONIC_TONE1N token: {part}"));
        match k.trim() {
            "sh" => s.sh = v.trim().parse().expect("tone1n sh"),
            "knee" => s.knee = v.trim().parse().expect("tone1n knee"),
            "white" => s.white = v.trim().parse().expect("tone1n white"),
            "beta" => s.beta = v.trim().parse().expect("tone1n beta"),
            "lam" => s.lam = v.trim().parse().expect("tone1n lam"),
            "hl" => s.hl = v.trim().parse().expect("tone1n hl"),
            "xlo" => s.xlo = v.trim().parse().expect("tone1n xlo"),
            "xhi" => s.xhi = v.trim().parse().expect("tone1n xhi"),
            "sr" => s.sr = v.trim().parse().expect("tone1n sr"),
            "exp" => s.use_exp = v.trim().parse().expect("tone1n exp"),
            "rmult" => s.rmult = v.trim().parse().expect("tone1n rmult"),
            "pmax" => s.pmax = v.trim().parse().expect("tone1n pmax"),
            other => panic!("unknown RAWTONIC_TONE1N key: {other}"),
        }
    }
    Some(s)
}
"""


def patch_shader(src: str) -> str:
    # 1. Insert helpers right before camera_raw_tonemap.
    anchor_fn = "fn camera_raw_tonemap(scene: vec3<f32>) -> vec3<f32> {"
    assert src.count(anchor_fn) == 1
    src = src.replace(anchor_fn, SHADER_HELPERS + "\n" + anchor_fn, 1)

    # 2. Pre-curve shoulders inside camera_raw_tonemap (sh = 3,4,5,6).
    pre_target = """    let hi = max(ramped.r, max(ramped.g, ramped.b));
    let lo = min(ramped.r, min(ramped.g, ramped.b));
    let roll = adjustments.global.profile_curve[15].w > 1.5 && hi > CR_ROLLOFF_KNEE;
    let hi_t = camera_raw_curve(select(hi, cr_rolloff(hi), roll));
    var lo_t = camera_raw_curve(lo);
    if (roll) {
        let scaled = camera_raw_curve(lo * cr_rolloff(hi) / hi);
        let converged = hi_t * lo_t / max(camera_raw_curve(hi), 1e-6);
        lo_t = mix(scaled, converged, CR_ROLLOFF_CONVERGE);
        // toneVersion 11: above the level where version 10 clipped, the
        // smallest channel follows the largest towards white as the tail
        // closes in on it, so bright near-neutral colours keep their
        // gradation instead of holding a fixed tint (which rendered the
        // RAW's top EVs as one flat tone).
        let white_level = cr_rolloff_white_level();
        if (cr_white_tail() && hi > white_level) {
            let room = 1.0 - cr_rolloff(white_level);
            let closed = clamp(1.0 - (1.0 - cr_rolloff(hi)) / room, 0.0, 1.0);
            lo_t = mix(lo_t, hi_t, closed);
        }
    }
    var toned = vec3<f32>(hi_t);
    if (hi > lo) {
        toned = lo_t + (ramped - vec3<f32>(lo)) * ((hi_t - lo_t) / (hi - lo));
    }"""
    assert src.count(pre_target) == 1
    pre_replacement = """    let t1n_sh = u32(adjustments.global.relight[17].x + 0.5);
    let t1n_knee = adjustments.global.relight[17].y;
    let t1n_white = adjustments.global.relight[17].z;
    let t1n_beta = adjustments.global.relight[17].w;
    let t1n_lam = adjustments.global.relight[18].x;
    let t1n_pre_active = (t1n_sh >= 3u && t1n_sh <= 6u)
        && adjustments.global.exposure > 0.0
        && adjustments.global.profile_curve[15].w > 1.5;
    let t1n_wexp = smoothstep(0.0, 2.0, adjustments.global.exposure);
    let hi = max(ramped.r, max(ramped.g, ramped.b));
    let lo = min(ramped.r, min(ramped.g, ramped.b));
    let roll = adjustments.global.profile_curve[15].w > 1.5 && hi > CR_ROLLOFF_KNEE;
    var hi_rolled = select(hi, cr_rolloff(hi), roll);
    let pre_hi_mode = t1n_pre_active && (t1n_sh == 3u || t1n_sh == 4u);
    if (pre_hi_mode) {
        let shape = select(2u, 1u, t1n_sh == 3u);
        let hi_sh = tone1n_shoulder_eval(hi, shape, t1n_knee, t1n_white, t1n_beta, t1n_lam);
        hi_rolled = mix(hi_rolled, hi_sh, t1n_wexp);
    }
    let hi_t = camera_raw_curve(hi_rolled);
    var lo_t = camera_raw_curve(lo);
    if (roll || (pre_hi_mode && hi > t1n_knee)) {
        let scaled = camera_raw_curve(lo * hi_rolled / max(hi, 1e-6));
        let converged = hi_t * lo_t / max(camera_raw_curve(hi), 1e-6);
        lo_t = mix(scaled, converged, CR_ROLLOFF_CONVERGE);
        let white_level = cr_rolloff_white_level();
        if (cr_white_tail() && hi > white_level) {
            let room_orig = 1.0 - cr_rolloff(white_level);
            var closed = clamp(1.0 - (1.0 - cr_rolloff(hi)) / room_orig, 0.0, 1.0);
            if (pre_hi_mode) {
                let shape = select(2u, 1u, t1n_sh == 3u);
                let hi_sh = tone1n_shoulder_eval(hi, shape, t1n_knee, t1n_white, t1n_beta, t1n_lam);
                let wl_sh = tone1n_shoulder_eval(white_level, shape, t1n_knee, t1n_white, t1n_beta, t1n_lam);
                let room_sh = max(t1n_white - wl_sh, 1e-4);
                let closed_sh = clamp(1.0 - (t1n_white - hi_sh) / room_sh, 0.0, 1.0);
                closed = mix(closed, closed_sh, t1n_wexp);
            }
            lo_t = mix(lo_t, hi_t, closed);
        }
    }
    var toned = vec3<f32>(hi_t);
    if (hi > lo) {
        toned = lo_t + (ramped - vec3<f32>(lo)) * ((hi_t - lo_t) / (hi - lo));
    }
    if (t1n_pre_active && (t1n_sh == 5u || t1n_sh == 6u)) {
        let shape = select(2u, 1u, t1n_sh == 5u);
        let sr = tone1n_shoulder_eval(ramped.r, shape, t1n_knee, t1n_white, t1n_beta, t1n_lam);
        let sg = tone1n_shoulder_eval(ramped.g, shape, t1n_knee, t1n_white, t1n_beta, t1n_lam);
        let sb = tone1n_shoulder_eval(ramped.b, shape, t1n_knee, t1n_white, t1n_beta, t1n_lam);
        let toned_ch = vec3<f32>(camera_raw_curve(sr), camera_raw_curve(sg), camera_raw_curve(sb));
        toned = mix(toned, toned_ch, t1n_wexp);
    }"""
    src = src.replace(pre_target, pre_replacement, 1)

    # 3. Highlights block before camera_raw_tonemap.
    hl_target = """    if (ENABLE_HIGHLIGHTS) {
        if (HIGHLIGHTS_V14 && adjustments.global.tone_version > 13.5) {
            composite_rgb_linear = apply_highlights_adjustment_v14(composite_rgb_linear, absolute_coord_i, scale, is_raw, t_highlights);
        } else {
            composite_rgb_linear = apply_highlights_adjustment(composite_rgb_linear, absolute_coord_i, scale, is_raw, t_highlights);
        }
    }"""
    assert src.count(hl_target) == 1
    hl_replacement = """    if (ENABLE_HIGHLIGHTS) {
        let t1n_hl = u32(adjustments.global.relight[18].y + 0.5);
        if (t1n_hl > 0u && t_highlights < 0.0 && is_raw == 1u) {
            composite_rgb_linear = tone1n_apply_highlights(composite_rgb_linear, absolute_coord_i, t_highlights, t_exposure);
        } else if (HIGHLIGHTS_V14 && adjustments.global.tone_version > 13.5) {
            composite_rgb_linear = apply_highlights_adjustment_v14(composite_rgb_linear, absolute_coord_i, scale, is_raw, t_highlights);
        } else {
            composite_rgb_linear = apply_highlights_adjustment(composite_rgb_linear, absolute_coord_i, scale, is_raw, t_highlights);
        }
    }"""
    src = src.replace(hl_target, hl_replacement, 1)

    # 4. Post-look shoulders before range_view (sh = 1,2 peak-scaling; sh = 7,8 per-channel).
    post_marker = "    var range_view = -1.0;"
    assert src.count(post_marker) == 1
    post_insert = """    {
        let t1n_sh = u32(adjustments.global.relight[17].x + 0.5);
        if (t_exposure > 0.0 && (t1n_sh == 1u || t1n_sh == 2u || t1n_sh == 7u || t1n_sh == 8u)) {
            let knee = adjustments.global.relight[17].y;
            let white = adjustments.global.relight[17].z;
            let beta = adjustments.global.relight[17].w;
            let lam = adjustments.global.relight[18].x;
            let w_exp = smoothstep(0.0, 2.0, t_exposure);
            let rgb = decode_signed(default_tonemapped);
            if (t1n_sh == 1u || t1n_sh == 2u) {
                let peak = max(rgb.x, max(rgb.y, rgb.z));
                if (peak > knee) {
                    let shape = select(2u, 1u, t1n_sh == 1u);
                    let limit = tone1n_shoulder_eval(peak, shape, knee, white, beta, lam);
                    let ratio = mix(1.0, limit / peak, w_exp);
                    default_tonemapped = encode_signed(rgb * ratio);
                }
            } else {
                let shape = select(2u, 1u, t1n_sh == 7u);
                let out_rgb = vec3<f32>(
                    mix(rgb.x, tone1n_shoulder_eval(rgb.x, shape, knee, white, beta, lam), w_exp),
                    mix(rgb.y, tone1n_shoulder_eval(rgb.y, shape, knee, white, beta, lam), w_exp),
                    mix(rgb.z, tone1n_shoulder_eval(rgb.z, shape, knee, white, beta, lam), w_exp)
                );
                default_tonemapped = encode_signed(out_rgb);
            }
        }
    }
"""
    src = src.replace(post_marker, post_insert + post_marker, 1)
    return src


def patch_gpu_processing(src: str) -> str:
    # 1. Add Tone1nSpec parser near shadows_v27.
    anchor_helper = "fn shadows_v27(adjustments: &AllAdjustments) -> bool {"
    assert src.count(anchor_helper) == 1
    src = src.replace(anchor_helper, RUST_HELPER + "\n" + anchor_helper, 1)

    # 2. Populate texture_field with SHADOWS_LEVEL_SHAPE dense histogram when tone1n hl in 1..=3.
    tf_target = """        let texture_field = if structure_v4(adjustments) {
            let compile_device = Arc::clone(device);
            let passes = self.clarity_base.get_or_make(move || {
                gpu_scoped(&compile_device, || {
                    clarity_base::ClarityBasePasses::new(&compile_device)
                })
                .and_then(|passes| passes)
            })?;
            let passes = passes.as_ref().map_err(Clone::clone)?;
            let detail_scale = if adjustments.global.detail_scale > 0.0 {
                adjustments.global.detail_scale
            } else {
                1.0
            };
            let radius = clarity_base::texture_level_radius(detail_scale);
            let srgb_input = adjustments.global.is_raw_image != 1;
            let shape = Some(clarity_base::TEXTURE_LEVEL_SHAPE);
            let mut cache = blur_cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.input.as_ref() != Some(input_texture_view) {
                *cache = BlurCache {
                    input: Some(input_texture_view.clone()),
                    ..Default::default()
                };
            }
            let field = match &cache.texture_field {
                Some(field)
                    if !force_full_preparation
                        && clarity_base::ClarityBasePasses::matches(
                            field, window, radius, srgb_input, shape,
                        ) =>
                {
                    field.clone()
                }
                _ => passes.field(
                    device,
                    queue,
                    input_texture_view,
                    window,
                    radius,
                    srgb_input,
                    shape,
                )?,
            };
            cache.texture_field = Some(field.clone());
            Some(field)
        } else {
            None
        };"""
    assert src.count(tf_target) == 1
    tf_replacement = """        let t1n = tone1n_spec();
        let t1n_needs_field = t1n.is_some_and(|s| s.hl >= 1 && s.hl <= 3)
            && adjustments.global.highlights < 0.0
            && adjustments.global.is_raw_image == 1
            && !structure_v4(adjustments);
        let mut t1n_hl_step: u32 = 1;
        let texture_field = if structure_v4(adjustments) || t1n_needs_field {
            let compile_device = Arc::clone(device);
            let passes = self.clarity_base.get_or_make(move || {
                gpu_scoped(&compile_device, || {
                    clarity_base::ClarityBasePasses::new(&compile_device)
                })
                .and_then(|passes| passes)
            })?;
            let passes = passes.as_ref().map_err(Clone::clone)?;
            let (radius, shape) = if t1n_needs_field {
                let rmult = t1n.unwrap().rmult.max(0.1);
                let r = ((60.0 * scale * rmult).ceil().max(1.0)) as u32;
                t1n_hl_step = clarity_base::level_block_step(r);
                (r, Some(clarity_base::SHADOWS_LEVEL_SHAPE))
            } else {
                let detail_scale = if adjustments.global.detail_scale > 0.0 {
                    adjustments.global.detail_scale
                } else {
                    1.0
                };
                (
                    clarity_base::texture_level_radius(detail_scale),
                    Some(clarity_base::TEXTURE_LEVEL_SHAPE),
                )
            };
            let srgb_input = adjustments.global.is_raw_image != 1;
            let mut cache = blur_cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.input.as_ref() != Some(input_texture_view) {
                *cache = BlurCache {
                    input: Some(input_texture_view.clone()),
                    ..Default::default()
                };
            }
            let field = match &cache.texture_field {
                Some(field)
                    if !force_full_preparation
                        && clarity_base::ClarityBasePasses::matches(
                            field, window, radius, srgb_input, shape,
                        ) =>
                {
                    field.clone()
                }
                _ => passes.field(
                    device,
                    queue,
                    input_texture_view,
                    window,
                    radius,
                    srgb_input,
                    shape,
                )?,
            };
            cache.texture_field = Some(field.clone());
            Some(field)
        } else {
            None
        };"""
    src = src.replace(tf_target, tf_replacement, 1)

    # 3. Pack Tone1nSpec into unused relight[17..20] when relight light 4 is inactive.
    upload_target = "                tile_adjustments.source_window = source_window;"
    assert src.count(upload_target) == 1
    upload_replacement = """                tile_adjustments.source_window = source_window;
                if let Some(s) = t1n {
                    if tile_adjustments.global.relight[15][3] == 0.0 {
                        tile_adjustments.global.relight[17] = [s.sh as f32, s.knee, s.white, s.beta];
                        tile_adjustments.global.relight[18] = [s.lam, s.hl as f32, s.xlo, s.xhi];
                        tile_adjustments.global.relight[19] = [s.sr, s.use_exp, s.pmax, t1n_hl_step as f32];
                    }
                }"""
    src = src.replace(upload_target, upload_replacement, 1)
    return src


def main():
    root = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(".")
    shader_path = root / "crates/gpu/src/shaders/shader.wgsl"
    gpu_path = root / "crates/gpu/src/gpu_processing.rs"
    shader_path.write_text(patch_shader(shader_path.read_text()))
    gpu_path.write_text(patch_gpu_processing(gpu_path.read_text()))
    print("Patched", shader_path, "and", gpu_path)


if __name__ == "__main__":
    main()
