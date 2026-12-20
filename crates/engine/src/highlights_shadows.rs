//! Lowered Highlights and raised Shadows on the RAW look, `toneVersion` 30:
//! model H5 of study HLSH5 (notes: benchmark-results/hlsh5-2026-12-20,
//! `frozen_H5.json`, SHA-256 `bc403fb2…`).
//!
//! The tone stage's Highlights and Shadows stay as they are; a global
//! correction `q` of the finished colour's CIELAB L* (a\* and b\* kept)
//! brings their result closer to Camera Raw's. Per pixel it reads three
//! lightnesses of the same photo:
//!
//! - `Z`, the L* of the photo's default rendering at Exposure 0,
//! - `X`, the L* of the default rendering at the edit's Exposure,
//! - `U`, the L* of the edit as the earlier tone versions finish it.
//!
//! For each component (Highlights −100 `H`, Shadows +100 `S`, both `B`) and
//! Exposure anchor (−2 … +2 EV) a table gives
//! `F(Z) + c · (U − Z) / 20 + c' · (X − U) / 20`, `F` linear between L* 0,
//! 20, …, 100 ([`raw_q`]). The components are weighted `h · (1 − s)`,
//! `s · (1 − h)` and `h · s` (`h = −Highlights / 100`, `s = Shadows / 100`),
//! the anchors linearly by Exposure (clamped to ±2 EV), and raised Dehaze
//! fades the correction out. Built-in limits, by construction: chroma is
//! kept (only L* moves), every linear sRGB channel stays within
//! `[min(c, 0.0004), max(c, 0.98)]` of its value `c` (no new clipping), and
//! brightening rolls off towards white ([`limit_q`], [`apply`]).
//!
//! Two per-photo guards, measured once per edit on a downsampled proxy
//! (`highlights_shadows_guard`), scale `q` down where the correction would
//! draw bands beside edges or leave spots: the renderer passes the chosen
//! step as one number.
//!
//! The numbers are our own fit to Camera Raw's output on our own test
//! photos (34 fit photos, judged once on 16 new ones), not a table or curve
//! of another product.

/// Exposure anchors of the tables, in EV.
pub const ANCHORS: [f32; 5] = [-2.0, -1.0, 0.0, 1.0, 2.0];

/// Coefficients per component (H, S, B) and anchor: six hat functions of
/// `Z` at L* 0, 20, …, 100, then `c` of `(U − Z) / 20` and `c'` of
/// `(X − U) / 20` (`frozen_H5.json` `tables`, rounded to f32).
pub const TABLES: [[[f32; 8]; 5]; 3] = [
    // Highlights −100
    [
        [
            -1.3165262,
            -0.44597572,
            -0.3816198,
            -2.6400478,
            -7.2814612,
            -11.551617,
            0.23076485,
            -0.15197529,
        ],
        [
            -0.7786732, -2.6799874, -4.581241, -7.5358796, -9.866632, -9.865757, -3.6889384,
            0.30240658,
        ],
        [
            -0.2748006,
            -1.1150595,
            -1.962673,
            -1.7615542,
            -0.234565,
            0.092781655,
            -0.32644004,
            0.32644004,
        ],
        [
            1.3051327, 0.53871864, 2.2261684, 3.2764642, 1.9849982, 2.1251583, -3.3478632, 4.189705,
        ],
        [
            5.1601114, 7.055971, 9.294736, 5.558, 4.297135, 1.9364179, -4.7154956, 7.9310513,
        ],
    ],
    // Shadows +100
    [
        [
            1.2543554,
            2.052774,
            -0.1983748,
            -1.7280508,
            -3.4228055,
            -0.65904385,
            -1.2098455,
            2.7062697,
        ],
        [
            3.4228818,
            -0.31554195,
            -3.234756,
            -2.5783637,
            0.67297953,
            0.16580264,
            0.080875754,
            -6.6680326,
        ],
        [
            1.742565,
            -3.0360258,
            -1.1959339,
            1.0026054,
            1.3563395,
            0.622843,
            -0.89354235,
            0.89354235,
        ],
        // Robust L1 fit (`frozen_H5.json` `s1_note`).
        [-6.12, 1.85, 5.45, 4.42, 2.37, 0.07, -3.02, -8.16],
        [
            9.329275, 8.72086, 5.2690578, 2.6606917, 1.1968262, 0.55123675, -1.1494313, 2.6459887,
        ],
    ],
    // Both
    [
        [
            -1.8111601, -1.8935112, -4.7080483, -8.486769, -11.585744, -14.203415, -3.3946452,
            0.30212957,
        ],
        [
            1.9786651, 0.6031088, -2.336887, -4.293994, -4.061126, -1.1232398, 1.2358391,
            -0.8245152,
        ],
        [
            1.852115,
            -1.6157254,
            -1.1495456,
            -0.36033562,
            0.09656123,
            0.43691128,
            -2.9354737,
            2.9354737,
        ],
        [
            5.810817,
            3.997926,
            4.880914,
            3.7100897,
            1.7219449,
            4.5578494,
            -0.055440407,
            5.9659915,
        ],
        [
            19.173653, 16.243847, 12.961568, 8.356052, 5.7007666, 2.7051282, -4.318607, 5.192678,
        ],
    ],
];

/// Strength per component and anchor, the table's coefficients are taken
/// that many times (`frozen_H5.json` `tstrength`).
pub const STRENGTH: [[f32; 5]; 3] = [
    [0.65, 0.65, 1.0, 1.0, 1.0],
    [0.65, 1.0, 1.0, 1.0, 1.0],
    [0.35, 1.0, 0.65, 1.0, 1.0],
];

/// The sliders the correction reads, in recipe units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sliders {
    /// Highlights (−100 … 100); only lowered Highlights count.
    pub highlights: f32,
    /// Shadows (−100 … 100); only raised Shadows count.
    pub shadows: f32,
    /// Exposure in EV.
    pub exposure: f32,
    /// Dehaze (−100 … 100); raised Dehaze fades the correction out.
    pub dehaze: f32,
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The components' weights (H, S, B) of lowered Highlights' share `h` and
/// raised Shadows' share `s` (0 … 1).
pub fn component_weights(h: f32, s: f32) -> [f32; 3] {
    [h * (1.0 - s), s * (1.0 - h), h * s]
}

/// The anchors' weights at Exposure `ev`: linear between neighbours,
/// clamped to ±2 EV.
pub fn anchor_weights(ev: f32) -> [f32; 5] {
    let e = ev.clamp(ANCHORS[0], ANCHORS[4]) - ANCHORS[0];
    let i = (e.floor() as usize).min(3);
    let t = e - i as f32;
    let mut w = [0.0; 5];
    w[i] = 1.0 - t;
    w[i + 1] = t;
    w
}

/// The correction's fade by Dehaze (1 without, 0 from Dehaze +50).
pub fn dehaze_fade(dehaze: f32) -> f32 {
    1.0 - smoothstep(0.0, 50.0, dehaze)
}

/// The eight coefficients of `sliders`: the tables blended by component
/// and anchor, with their strengths and the Dehaze fade. `None` when the
/// sliders do not lower Highlights or raise Shadows, or Dehaze fades the
/// correction out.
pub fn coefficients(sliders: &Sliders) -> Option<[f32; 8]> {
    let h = (-sliders.highlights / 100.0).clamp(0.0, 1.0);
    let s = (sliders.shadows / 100.0).clamp(0.0, 1.0);
    let fade = dehaze_fade(sliders.dehaze);
    if fade <= 0.0 || (h == 0.0 && s == 0.0) {
        return None;
    }
    let cw = component_weights(h, s);
    let aw = anchor_weights(sliders.exposure);
    let mut b = [0.0f32; 8];
    for (k, &wk) in cw.iter().enumerate() {
        for (e, &we) in aw.iter().enumerate() {
            let w = wk * we * fade * STRENGTH[k][e];
            if w == 0.0 {
                continue;
            }
            for (bj, t) in b.iter_mut().zip(TABLES[k][e]) {
                *bj += w * t;
            }
        }
    }
    Some(b)
}

/// The correction (L*) before the built-in limits at a pixel with default
/// L* `z`, edit L* `u` and default L* at the edit's Exposure `x`, from the
/// blended coefficients `b` ([`coefficients`]).
pub fn raw_q(b: &[f32; 8], z: f32, u: f32, x: f32) -> f32 {
    let p = z.clamp(0.0, 100.0) / 20.0;
    let mut q = 0.0;
    for (j, bj) in b[..6].iter().enumerate() {
        q += bj * (1.0 - (p - j as f32).abs()).clamp(0.0, 1.0);
    }
    q + b[6] * (u - z) / 20.0 + b[7] * (x - u) / 20.0
}

/// The built-in limits of a correction `q` at edit L* `u`: brightening
/// rolls off towards white (`q / sqrt(1 + (q / (100 − u))²)`), and `q`
/// stays within `[−0.55 u, 0.9 (100 − u)]`; near-black pixels (`u < 3`) are
/// darkened less, below L* 1 not at all.
pub fn limit_q(q: f32, u: f32) -> f32 {
    let q = if q > 0.0 {
        let room = (100.0 - u).max(1e-4);
        q / (1.0 + (q / room) * (q / room)).sqrt()
    } else {
        q
    };
    let lo = -0.55 * u * smoothstep(1.0, 3.0, u);
    let hi = (0.9 * (100.0 - u)).min(0.55 * u + 100.0);
    q.max(lo).min(hi.max(0.0))
}

const WHITE: [f32; 3] = [0.95047, 1.0, 1.08883];
const M_XYZ: [[f32; 3]; 3] = [
    [0.4124564, 0.3575761, 0.1804375],
    [0.2126729, 0.7151522, 0.0721750],
    [0.0193339, 0.119192, 0.9503041],
];
/// The inverse of `M_XYZ` (XYZ to linear sRGB).
const M_RGB: [[f32; 3]; 3] = [
    [3.2404542, -1.5371385, -0.4985314],
    [-0.969266, 1.8760108, 0.0415560],
    [0.0556434, -0.2040259, 1.0572252],
];

/// sRGB decoding of a channel clipped to 0 … 1.
pub fn srgb_to_lin(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// sRGB encoding of a channel clipped to 0 … 1.
pub fn lin_to_srgb(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// CIELAB (D65) of an sRGB colour clipped to the cube, as the photo gate
/// measures it (`measure.to_lab`).
pub fn to_lab(rgb: [f32; 3]) -> [f32; 3] {
    let lin = rgb.map(srgb_to_lin);
    let mut f = [0.0f32; 3];
    for (i, row) in M_XYZ.iter().enumerate() {
        let v = (row[0] * lin[0] + row[1] * lin[1] + row[2] * lin[2]) / WHITE[i];
        f[i] = if v > 0.008856 {
            v.cbrt()
        } else {
            7.787 * v + 16.0 / 116.0
        };
    }
    [
        116.0 * f[1] - 16.0,
        500.0 * (f[0] - f[1]),
        200.0 * (f[1] - f[2]),
    ]
}

/// Linear sRGB (unclipped) of a CIELAB colour (D65).
pub fn lab_to_lin(lab: [f32; 3]) -> [f32; 3] {
    let fy = (lab[0] + 16.0) / 116.0;
    let fx = fy + lab[1] / 500.0;
    let fz = fy - lab[2] / 200.0;
    let finv = |f: f32| {
        if f > 6.0 / 29.0 {
            f * f * f
        } else {
            (f - 16.0 / 116.0) / 7.787
        }
    };
    let xyz = [
        finv(fx) * WHITE[0],
        finv(fy) * WHITE[1],
        finv(fz) * WHITE[2],
    ];
    M_RGB.map(|row| row[0] * xyz[0] + row[1] * xyz[1] + row[2] * xyz[2])
}

/// Bisection steps towards the largest share of `q` that keeps every
/// channel in its bounds.
pub const APPLY_STEPS: usize = 10;

/// The sRGB colour `rgb` (0 … 1, its CIELAB `lab`) with L* moved by the
/// correction `q` (limited by [`limit_q`]), a\* and b\* kept, every linear
/// channel within `[min(c, 0.0004), max(c, 0.98)]` of its value `c`: where
/// the whole correction would leave that range it is halved towards 0
/// ([`APPLY_STEPS`] times) to the largest share that stays.
pub fn apply(rgb: [f32; 3], lab: [f32; 3], q: f32) -> [f32; 3] {
    let q = limit_q(q, lab[0]);
    if q.abs() <= 1e-4 {
        return rgb;
    }
    let lin = rgb.map(srgb_to_lin);
    let lo = lin.map(|c| c.min(0.0004) - 1e-6);
    let hi = lin.map(|c| c.max(0.98) + 1e-6);
    let moved = |t: f32| lab_to_lin([lab[0] + t * q, lab[1], lab[2]]);
    let inside = |n: [f32; 3]| (0..3).all(|i| n[i] >= lo[i] && n[i] <= hi[i]);
    let mut t = 1.0;
    if !inside(moved(1.0)) {
        let (mut lo_t, mut hi_t) = (0.0f32, 1.0f32);
        for _ in 0..APPLY_STEPS {
            let mid = (lo_t + hi_t) / 2.0;
            if inside(moved(mid)) {
                lo_t = mid;
            } else {
                hi_t = mid;
            }
        }
        t = lo_t;
    }
    if t <= 0.0 {
        return rgb;
    }
    moved(t).map(|c| lin_to_srgb(c.clamp(0.0, 1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sliders(highlights: f32, shadows: f32, exposure: f32) -> Sliders {
        Sliders {
            highlights,
            shadows,
            exposure,
            dehaze: 0.0,
        }
    }

    #[test]
    fn the_anchors_blend_linearly_and_clamp() {
        assert_eq!(anchor_weights(0.0), [0.0, 0.0, 1.0, 0.0, 0.0]);
        assert_eq!(anchor_weights(2.0), [0.0, 0.0, 0.0, 0.0, 1.0]);
        assert_eq!(anchor_weights(3.0), [0.0, 0.0, 0.0, 0.0, 1.0]);
        assert_eq!(anchor_weights(-5.0), [1.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(anchor_weights(1.5), [0.0, 0.0, 0.0, 0.5, 0.5]);
        assert_eq!(anchor_weights(-0.25), [0.0, 0.25, 0.75, 0.0, 0.0]);
    }

    #[test]
    fn untouched_sliders_and_raised_dehaze_leave_the_photo() {
        assert_eq!(coefficients(&sliders(0.0, 0.0, 1.0)), None);
        assert_eq!(coefficients(&sliders(30.0, -40.0, 1.0)), None);
        let mut dehazed = sliders(-100.0, 0.0, 0.0);
        dehazed.dehaze = 50.0;
        assert_eq!(coefficients(&dehazed), None);
        dehazed.dehaze = 25.0;
        let half = coefficients(&dehazed).unwrap();
        let full = coefficients(&sliders(-100.0, 0.0, 0.0)).unwrap();
        assert!((half[0] - 0.5 * full[0]).abs() < 1e-6);
    }

    #[test]
    fn a_table_is_taken_at_its_strength() {
        // Highlights −100 at −2 EV: strength 0.65.
        let b = coefficients(&sliders(-100.0, 0.0, -2.0)).unwrap();
        for j in 0..8 {
            assert!((b[j] - 0.65 * TABLES[0][0][j]).abs() < 1e-5);
        }
        // Both at 0 EV: strength 0.65 of the B table only.
        let b = coefficients(&sliders(-100.0, 100.0, 0.0)).unwrap();
        for j in 0..8 {
            assert!((b[j] - 0.65 * TABLES[2][2][j]).abs() < 1e-5);
        }
    }

    #[test]
    fn the_hats_interpolate_between_the_knots() {
        let mut b = [0.0; 8];
        b[2] = 4.0; // L* 40
        b[3] = 8.0; // L* 60
        assert!((raw_q(&b, 40.0, 40.0, 40.0) - 4.0).abs() < 1e-6);
        assert!((raw_q(&b, 50.0, 50.0, 50.0) - 6.0).abs() < 1e-6);
        assert!((raw_q(&b, 120.0, 50.0, 50.0)).abs() < 1e-6);
        let mut d = [0.0; 8];
        d[6] = 2.0;
        d[7] = -1.0;
        // c (U − Z) / 20 + c' (X − U) / 20
        assert!((raw_q(&d, 30.0, 50.0, 70.0) - (2.0 - 1.0)).abs() < 1e-6);
    }

    #[test]
    fn the_limits_roll_off_brightening_and_spare_black() {
        // Brightening by the room left to white rolls off to 1/√2 of it.
        assert!((limit_q(10.0, 90.0) - 10.0 / 2f32.sqrt()).abs() < 1e-4);
        assert!(limit_q(50.0, 95.0) <= 0.9 * 5.0 + 1e-6);
        assert_eq!(limit_q(-10.0, 0.5), 0.0);
        assert!((limit_q(-30.0, 40.0) + 22.0).abs() < 1e-4);
    }

    #[test]
    fn lab_round_trips_and_apply_keeps_chroma_and_bounds() {
        for rgb in [[0.2, 0.4, 0.6], [0.9, 0.1, 0.1], [0.5, 0.5, 0.5]] {
            let lab = to_lab(rgb);
            let back = lab_to_lin(lab).map(lin_to_srgb);
            for i in 0..3 {
                assert!((back[i] - rgb[i]).abs() < 2e-4, "{rgb:?} {back:?}");
            }
            let out = apply(rgb, lab, -8.0);
            let out_lab = to_lab(out);
            assert!((out_lab[1] - lab[1]).abs() < 0.3 && (out_lab[2] - lab[2]).abs() < 0.3);
            // The red's weak channels would fall below their bound at the
            // whole correction: it takes the largest share that keeps them.
            let moved = lab[0] - out_lab[0];
            if rgb[1] > 0.3 {
                assert!((moved - 8.0).abs() < 0.05, "{lab:?} {out_lab:?}");
            } else {
                assert!(moved > 1.0 && moved < 8.0, "{lab:?} {out_lab:?}");
                assert!(out.map(srgb_to_lin).iter().all(|&c| c >= 0.0004 - 1e-5));
            }
        }
        // A saturated red cannot go much brighter without leaving its
        // bounds: the correction stops at the largest share that fits, and
        // no channel newly reaches 0.98 linear.
        let rgb = [0.95, 0.2, 0.15];
        let out = apply(rgb, to_lab(rgb), 30.0);
        let lin = out.map(srgb_to_lin);
        assert!(lin.iter().all(|&c| c <= 0.98 + 1e-3), "{lin:?}");
        assert!(to_lab(out)[0] > to_lab(rgb)[0]);
        // Nothing to do.
        assert_eq!(apply(rgb, to_lab(rgb), 0.0), rgb);
    }
}
