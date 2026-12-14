"""Part 1A: Compare TONE1A rational, own Weibull, and LightCraft rolloff_past shoulders on ramps.

Evaluates monotonicity (min dL*/dEV), hue shift (max |dh| in CIELAB),
highlight slope, and partial clipping at identical knee, white target, and
single-point brightness match (x = white) within each placement group
(pre-curve ProPhoto at knee 0.55 vs. post-look sRGB at knee 0.88 / 0.93).
"""
import json
import math
import sys
from pathlib import Path
import numpy as np

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "scripts/photo-gate"))
import measure as m

# Exact shader constants from crates/gpu/src/shaders/shader.wgsl
DEFAULT_TONE_CURVE = np.array([
    -12.6791, -12.4256, -12.1734, -11.9225, -11.6728, -11.4243, -11.1769, -10.9307,
    -10.6855, -10.4413, -10.1982, -9.9560, -9.7147, -9.4743, -9.2347, -8.9960,
    -8.7580, -8.5290, -8.3113, -8.0961, -7.8747, -7.6383, -7.3780, -7.0836,
    -6.7571, -6.4083, -6.0468, -5.6825, -5.3250, -4.9658, -4.5939, -4.2154,
    -3.8364, -3.4631, -3.1015, -2.7578, -2.4380, -2.1334, -1.8352, -1.5494,
    -1.2821, -1.0392, -0.8270, -0.6413, -0.4743, -0.3264, -0.1980, -0.0893, 0.0000,
], dtype=np.float64)

SRGB_TO_PROPHOTO = np.array([
    [0.5293458, 0.3300728, 0.1405812],
    [0.0983744, 0.8734611, 0.0281647],
    [0.0168832, 0.1176725, 0.8654443],
], dtype=np.float64)

PROPHOTO_TO_SRGB = np.array([
    [2.0340763, -0.7273343, -0.3067417],
    [-0.2288135, 1.2317302, -0.0029169],
    [-0.0085698, -0.1532866, 1.1618565],
], dtype=np.float64)

CR_ROLLOFF_KNEE = 0.55
CR_ROLLOFF_LIMIT = 1.02
CR_ROLLOFF_CONVERGE = 0.5
CR_TAIL_START = 1.4
CR_TAIL_POWER = 2.0


def solve_weibull_lambda(beta: float, t_ref: float = 1.0, target_g: float | None = None) -> float:
    """Solve lambda > 0 so C1 Weibull matches rational value at t_ref (default t=1 -> 1/sqrt(2))."""
    if target_g is None:
        target_g = t_ref / math.sqrt(1.0 + t_ref * t_ref)
    target_expo = -math.log(1.0 - target_g)
    if abs(beta - 1.0) < 1e-9:
        return 1.0
    # expo(lam) = lam * ((1 + t_ref / (beta * lam))^beta - 1) is strictly decreasing in lam for beta > 1.
    lo, hi = 1e-4, 1e4
    for _ in range(80):
        mid = 0.5 * (lo + hi)
        val = mid * ((1.0 + t_ref / (beta * mid)) ** beta - 1.0)
        if (val > target_expo) == (beta > 1.0):
            lo = mid
        else:
            hi = mid
    return 0.5 * (lo + hi)


def solve_lc_krate(knee: float, white: float, d_term: float = 0.0,
                   target_g: float | None = None) -> float:
    """Solve stop-domain rate k_rate > 0 for LightCraft rolloff_past so f(white) matches target_g.

    Formula (storytold/craft-libs crates/develop/src/tone.rs rolloff_past, MIT OR Apache-2.0):
    f(y) = white - gap / (1 + c*u + d*(u - ln(1 + u))), u = (y/knee)^k_rate - 1,
    gap = white - knee, c = knee / (gap * k_rate) for exact C1 slope=1 at y=knee.
    """
    if target_g is None:
        target_g = 1.0 / math.sqrt(2.0)
    gap = max(white - knee, 1e-5)
    target_denom_minus_1 = target_g / (1.0 - target_g)
    ratio = white / knee
    # As k_rate -> 0+, c*u -> (knee/gap)*ln(white/knee) < 1; as k_rate -> inf, c*u -> inf.
    lo, hi = 1e-3, 100.0
    for _ in range(80):
        mid = 0.5 * (lo + hi)
        u = math.pow(ratio, mid) - 1.0
        c = knee / (gap * mid)
        val = c * u + d_term * (u - math.log1p(u))
        if val < target_denom_minus_1:
            lo = mid
        else:
            hi = mid
    return 0.5 * (lo + hi)


def shoulder_eval(x: np.ndarray, shape: str, knee: float, white: float,
                  beta: float = 2.0, lam: float = 1.09675, d_term: float = 0.0) -> np.ndarray:
    x = np.asarray(x, dtype=np.float64)
    span = max(white - knee, 1e-5)
    t = np.maximum((x - knee) / span, 0.0)
    if shape == "rat":
        y = knee + span * t / np.sqrt(1.0 + t * t)
    elif shape == "weib":
        u = 1.0 + t / (beta * lam)
        expo = np.minimum(lam * (np.power(u, beta) - 1.0), 80.0)
        y = knee + span * (1.0 - np.exp(-expo))
    elif shape == "lc":
        # Stop-domain rolloff_past (LightCraft idea, own matched k_rate=beta, d=d_term).
        k_rate = max(beta, 1e-4)
        ratio = np.maximum(x / knee, 1.0)
        # u = 2^(k_rate * log2(x/knee)) - 1 = (x/knee)^k_rate - 1
        log_u1 = np.minimum(k_rate * np.log(ratio), 40.0)
        u = np.expm1(log_u1)
        c = knee / (span * k_rate)
        denom = 1.0 + c * u + d_term * (u - log_u1)
        y = white - span / denom
    else:
        raise ValueError(shape)
    return np.where(x <= knee, x, y)


def camera_raw_curve(x: np.ndarray) -> np.ndarray:
    x = np.asarray(x, dtype=np.float64)
    out = np.zeros_like(x)
    pos_mask = (x > 0.0) & (x < 1.0)
    out[x >= 1.0] = 1.0
    if np.any(pos_mask):
        ev = np.log2(x[pos_mask])
        pos = (ev - (-12.0)) * 4.0
        below = pos <= 0.0
        res = np.empty_like(ev)
        res[below] = np.exp2(ev[below] + DEFAULT_TONE_CURVE[0] - (-12.0))
        in_rng = ~below
        p_in = pos[in_rng]
        idx = np.minimum(np.floor(p_in).astype(int), 47)
        frac = p_in - idx
        res[in_rng] = np.exp2(DEFAULT_TONE_CURVE[idx] * (1.0 - frac) + DEFAULT_TONE_CURVE[idx + 1] * frac)
        out[pos_mask] = res
    return out


def cr_rolloff(x: np.ndarray) -> np.ndarray:
    x = np.asarray(x, dtype=np.float64)
    span = CR_ROLLOFF_LIMIT - CR_ROLLOFF_KNEE
    falloff = np.exp(-np.maximum(x - CR_ROLLOFF_KNEE, 0.0) / span)
    exp_part = CR_ROLLOFF_KNEE + span * (1.0 - falloff)
    slope = math.exp(-(CR_TAIL_START - CR_ROLLOFF_KNEE) / span)
    room = 1.0 - (CR_ROLLOFF_KNEE + span * (1.0 - slope))
    u = 1.0 + slope * np.maximum(x - CR_TAIL_START, 0.0) / (room * CR_TAIL_POWER)
    tail_part = 1.0 - room * np.power(u, -CR_TAIL_POWER)
    rolled = np.where(x <= CR_TAIL_START, exp_part, tail_part)
    return np.where(x <= CR_ROLLOFF_KNEE, x, rolled)


def linear_to_srgb(c: np.ndarray) -> np.ndarray:
    c = np.clip(c, 0.0, 1.0)
    return np.where(c <= 0.0031308, c * 12.92, 1.055 * np.power(c, 1.0 / 2.4) - 0.055)


def tonemap_ramp(scene_srgb: np.ndarray, mode: str, knee: float, white: float,
                 beta: float = 2.0, lam: float = 1.09675) -> np.ndarray:
    """Apply camera_raw_tonemap core + selected shoulder mode to linear scene RGB at +2 EV."""
    p = np.maximum(scene_srgb @ SRGB_TO_PROPHOTO.T, 0.0)
    # Scene black ramp at +2 EV (baseline 0.4 -> ev = 2.0 -> black = 0.006 * 2^0.5 = 0.008485)
    black = min(0.006 * (2.0 ** 0.5), 0.05)
    slope = 1.0 / (1.0 - black)
    top = 3.5 * black
    ramped = np.where(
        p >= top,
        (p - black) * slope,
        np.where(p <= 0.0, 0.0, slope * (top - black) * np.power(np.maximum(p / top, 0.0), top / (top - black))),
    )
    hi = ramped.max(axis=-1)
    lo = ramped.min(axis=-1)
    white_level = CR_ROLLOFF_KNEE + (CR_ROLLOFF_LIMIT - CR_ROLLOFF_KNEE) * math.log(
        (CR_ROLLOFF_LIMIT - CR_ROLLOFF_KNEE) / (CR_ROLLOFF_LIMIT - 1.0)
    )
    if mode in ("pre_ch_rat", "pre_ch_weib", "pre_ch_lc"):
        shape = mode.split("_")[-1]
        s = shoulder_eval(ramped, shape, knee, white, beta, lam)
        toned = camera_raw_curve(s)
    else:
        if mode in ("pre_rat", "pre_weib", "pre_lc"):
            shape = mode.split("_")[-1]
            hi_rolled = shoulder_eval(hi, shape, knee, white, beta, lam)
            roll = hi > knee
            wl_sh = float(shoulder_eval(np.array([white_level]), shape, knee, white, beta, lam)[0])
            room_sh = max(white - wl_sh, 1e-4)
            closed = np.clip(1.0 - (white - hi_rolled) / room_sh, 0.0, 1.0)
        else:
            hi_rolled = cr_rolloff(hi)
            roll = hi > CR_ROLLOFF_KNEE
            room_orig = 1.0 - float(cr_rolloff(np.array([white_level]))[0])
            closed = np.clip(1.0 - (1.0 - hi_rolled) / room_orig, 0.0, 1.0)
        hi_t = camera_raw_curve(np.where(roll, hi_rolled, hi))
        lo_t = camera_raw_curve(lo)
        scaled = camera_raw_curve(lo * hi_rolled / np.maximum(hi, 1e-6))
        converged = hi_t * lo_t / np.maximum(camera_raw_curve(hi), 1e-6)
        lo_rolled = scaled * (1.0 - CR_ROLLOFF_CONVERGE) + converged * CR_ROLLOFF_CONVERGE
        lo_rolled = np.where(hi > white_level, lo_rolled * (1.0 - closed) + hi_t * closed, lo_rolled)
        lo_t = np.where(roll, lo_rolled, lo_t)
        span = hi - lo
        toned = np.where(
            (span > 0.0)[..., None],
            lo_t[..., None] + (ramped - lo[..., None]) * ((hi_t - lo_t) / np.maximum(span, 1e-9))[..., None],
            hi_t[..., None],
        )
    rgb = toned @ PROPHOTO_TO_SRGB.T
    # Gamut clamp to ProPhoto unit cube (as shader gamut_unit does)
    p_chk = rgb @ SRGB_TO_PROPHOTO.T
    out_mask = (rgb < 0.0).any(axis=-1) | (rgb > 1.0).any(axis=-1)
    rgb = np.where(out_mask[..., None], np.clip(p_chk, 0.0, 1.0) @ PROPHOTO_TO_SRGB.T, rgb)
    if mode in ("post_rat", "post_weib", "post_lc"):
        shape = mode.split("_")[-1]
        peak = rgb.max(axis=-1)
        limit = shoulder_eval(peak, shape, knee, white, beta, lam)
        ratio = np.where(peak > knee, limit / np.maximum(peak, 1e-9), 1.0)
        rgb = rgb * ratio[..., None]
    elif mode in ("post_ch_rat", "post_ch_weib", "post_ch_lc"):
        shape = mode.split("_")[-1]
        rgb = shoulder_eval(rgb, shape, knee, white, beta, lam)
    return linear_to_srgb(rgb).astype(np.float32)


def circular_hue_diff(h1: np.ndarray, h2: np.ndarray) -> np.ndarray:
    d = (h1 - h2 + 180.0) % 360.0 - 180.0
    return np.abs(d)


def evaluate_all():
    lam_m = solve_weibull_lambda(2.0, t_ref=1.0)
    lam_c2 = 0.5  # (beta - 1) / beta for beta = 2.0 -> C2 continuous at knee
    lc_k_88 = solve_lc_krate(0.88, 0.985)
    lc_k_93 = solve_lc_krate(0.93, 0.9905)
    lc_k_55 = solve_lc_krate(0.55, 0.985)
    configs = [
        ("main", "main", 0.55, 1.0, 2.0, lam_m),
        # Same knee=0.88, white=0.985, matched brightness at t=1 (post-look)
        ("post_rat_88", "post_rat", 0.88, 0.985, 2.0, lam_m),
        ("post_weib_m_88", "post_weib", 0.88, 0.985, 2.0, lam_m),
        ("post_weib_c2_88", "post_weib", 0.88, 0.985, 2.0, lam_c2),
        ("post_lc_m_88", "post_lc", 0.88, 0.985, lc_k_88, 0.0),
        # High-knee post-look (matches main brightness, stays below 0.996 sRGB = 0.9909 linear)
        ("post_rat_93", "post_rat", 0.93, 0.9905, 2.0, lam_m),
        ("post_weib_m_93", "post_weib", 0.93, 0.9905, 2.0, lam_m),
        ("post_lc_m_93", "post_lc", 0.93, 0.9905, lc_k_93, 0.0),
        ("post_ch_rat_93", "post_ch_rat", 0.93, 0.9905, 2.0, lam_m),
        ("post_ch_weib_93", "post_ch_weib", 0.93, 0.9905, 2.0, lam_m),
        ("post_ch_lc_93", "post_ch_lc", 0.93, 0.9905, lc_k_93, 0.0),
        # Pre-curve ProPhoto (same knee=0.55, white=0.985)
        ("pre_rat_55", "pre_rat", 0.55, 0.985, 2.0, lam_m),
        ("pre_weib_m_55", "pre_weib", 0.55, 0.985, 2.0, lam_m),
        ("pre_weib_c2_55", "pre_weib", 0.55, 0.985, 2.0, lam_c2),
        ("pre_lc_m_55", "pre_lc", 0.55, 0.985, lc_k_55, 0.0),
        # Pre-curve per-channel ProPhoto (same knee=0.55, white=0.985)
        ("pre_ch_rat_55", "pre_ch_rat", 0.55, 0.985, 2.0, lam_m),
        ("pre_ch_weib_m_55", "pre_ch_weib", 0.55, 0.985, 2.0, lam_m),
        ("pre_ch_lc_m_55", "pre_ch_lc", 0.55, 0.985, lc_k_55, 0.0),
    ]
    evs = np.linspace(-6.0, 4.0, 201)  # 0.05 EV steps
    scale = np.exp2(evs)[:, None]
    primaries = {
        "neutral": np.array([1.0, 1.0, 1.0]),
        "red": np.array([1.0, 0.25, 0.20]),
        "skin_orange": np.array([1.0, 0.55, 0.35]),
        "yellow": np.array([1.0, 0.90, 0.20]),
        "green": np.array([0.25, 1.0, 0.30]),
        "cyan": np.array([0.20, 0.90, 1.0]),
        "blue": np.array([0.22, 0.35, 1.0]),
        "magenta": np.array([1.0, 0.25, 0.85]),
    }
    report = {"lambda_matched_beta2": round(lam_m, 6), "configs": {}}
    for name, mode, knee, white, beta, lam in configs:
        res = {}
        max_hue_all = 0.0
        min_dL_all = 1e9
        pclip_sat = []
        for pname, base_rgb in primaries.items():
            # Normalize base_rgb so max channel = 1.0 at EV 0
            srgb = tonemap_ramp(scale * base_rgb[None, :], mode, knee, white, beta, lam)
            lab = m.to_lab(srgb[None, :, :])[0]
            L, a, b = lab[:, 0], lab[:, 1], lab[:, 2]
            C = np.hypot(a, b)
            h = np.degrees(np.arctan2(b, a)) % 360.0
            dL = np.diff(L) / np.diff(evs)
            min_dL = float(dL.min())
            min_dL_all = min(min_dL_all, min_dL)
            # Slope in top highlight bands: EV [0, +2] and [+2, +4]
            s_0_2 = float((L[evs == 2.0][0] - L[evs == 0.0][0]) / 2.0)
            s_2_4 = float((L[evs == 4.0][0] - L[evs == 2.0][0]) / 2.0)
            # Reference hue at midtone L* closest to 55
            ref_idx = int(np.argmin(np.abs(L - 55.0)))
            hi_mask = (L >= 65.0) & (C >= 5.0)
            max_dh = float(circular_hue_diff(h[hi_mask], h[ref_idx]).max()) if (pname != "neutral" and hi_mask.any()) else 0.0
            if pname != "neutral":
                max_hue_all = max(max_hue_all, max_dh)
            _, pmask = m.clip_kinds(srgb[None, :, :])
            pclip_pct = float(100.0 * pmask.mean())
            if pname != "neutral":
                pclip_sat.append(pclip_pct)
            res[pname] = {
                "min_dL_per_EV": round(min_dL, 4),
                "L_ev0": round(float(L[evs == 0.0][0]), 2),
                "L_ev2": round(float(L[evs == 2.0][0]), 2),
                "L_ev4": round(float(L[evs == 4.0][0]), 2),
                "slope_0_2": round(s_0_2, 3),
                "slope_2_4": round(s_2_4, 3),
                "max_hue_deg": round(max_dh, 2),
                "pclip_pct": round(pclip_pct, 2),
            }
        report["configs"][name] = {
            "mode": mode,
            "knee": knee,
            "white": white,
            "beta": beta,
            "lam": round(lam, 6),
            "monotone": bool(min_dL_all >= -1e-4),
            "min_dL_per_EV": round(min_dL_all, 4),
            "neutral_L_ev0_ev2_ev4": [res["neutral"]["L_ev0"], res["neutral"]["L_ev2"], res["neutral"]["L_ev4"]],
            "neutral_slope_0_2": res["neutral"]["slope_0_2"],
            "neutral_slope_2_4": res["neutral"]["slope_2_4"],
            "max_sat_hue_deg": round(max_hue_all, 2),
            "mean_sat_pclip_pct": round(float(np.mean(pclip_sat)), 2),
            "per_hue": res,
        }
    return report


if __name__ == "__main__":
    rep = evaluate_all()
    print(f"Matched Weibull (beta=2.0) lambda at t=1: {rep['lambda_matched_beta2']}")
    hdr = f"{'config':<18} {'mono':<5} {'min_dL':>7} {'L(0/2/4 EV)':<19} {'sl0-2':>6} {'sl2-4':>6} {'maxHue':>7} {'satPClip%':>9}"
    print(hdr)
    print("-" * len(hdr))
    for name, c in rep["configs"].items():
        ls = "/".join(f"{v:.1f}" for v in c["neutral_L_ev0_ev2_ev4"])
        print(f"{name:<18} {str(c['monotone']):<5} {c['min_dL_per_EV']:>7.3f} {ls:<19} "
              f"{c['neutral_slope_0_2']:>6.2f} {c['neutral_slope_2_4']:>6.2f} "
              f"{c['max_sat_hue_deg']:>7.2f} {c['mean_sat_pclip_pct']:>9.2f}")
    if len(sys.argv) > 1:
        Path(sys.argv[1]).write_text(json.dumps(rep, indent=2))
