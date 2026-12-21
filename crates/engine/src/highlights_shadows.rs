//! Lowered Highlights and raised Shadows on the RAW look, `toneVersion` 30:
//! model H7 of study HLSH7, model H5 of study HLSH5 refitted with a coarse
//! contrast constraint (notes: benchmark-results/hlsh7-2026-12-21,
//! `frozen_H7.json`, SHA-256 `9e5a50e1…`; benchmark-results/hlsh5-2026-12-20).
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
/// `(X − U) / 20` (`frozen_H7.json` `tables`, rounded to f32).
pub const TABLES: [[[f32; 8]; 5]; 3] = [
    // Highlights −100
    [
        [
            -0.4420401, -1.2534142, -2.0937207, -2.4361062, -3.8035278, -2.924134, -0.6110513,
            1.118611,
        ],
        [
            -0.16528322,
            -2.4312236,
            -3.566553,
            -4.7138476,
            -4.765879,
            -2.5223894,
            -2.8890448,
            -2.4320238,
        ],
        [
            -0.2828442,
            -0.54817224,
            -1.2458444,
            -0.85827893,
            -0.34989858,
            0.45491913,
            -0.19878238,
            0.19878238,
        ],
        [
            0.8152989, 0.45019305, 2.0111494, 3.0741522, 1.3680768, 3.5466497, -2.7984626, 4.524199,
        ],
        [
            1.4006264, 3.9167666, 4.8800955, 2.7098536, 2.5970843, 6.8365927, -2.5888352, 5.1721416,
        ],
    ],
    // Shadows +100
    [
        [
            0.7032024,
            0.005112854,
            -0.93634105,
            -1.6040742,
            -2.2684822,
            0.39575028,
            -0.64314467,
            -0.8115038,
        ],
        [
            1.4437587,
            -0.82278603,
            -1.1639116,
            -0.82360065,
            1.0387088,
            0.10760316,
            0.3302007,
            -3.2905765,
        ],
        [
            -2.1285732,
            -3.4558072,
            -2.4937522,
            0.45629674,
            1.0851167,
            0.56193566,
            -0.12678103,
            0.12678103,
        ],
        [
            -3.6599557,
            -0.64113516,
            0.43584612,
            1.4129245,
            0.71368843,
            0.08764494,
            -0.09571634,
            -2.6421967,
        ],
        [
            2.3241596, 3.9938478, 3.715666, 2.898149, 2.0158355, 0.85956985, -1.3856877, -0.8343967,
        ],
    ],
    // Both
    [
        [
            -2.695735,
            -0.7904587,
            -1.3026092,
            -1.7146527,
            -1.5334927,
            -2.2287683,
            -0.24631211,
            0.19838059,
        ],
        [
            -0.80757177,
            -1.6733649,
            -2.6683104,
            -2.5788062,
            -2.2928843,
            -1.8228004,
            -0.82123065,
            -1.232709,
        ],
        [
            -2.205036,
            0.69861573,
            -0.5702236,
            0.045679912,
            0.99017197,
            2.5429926,
            -1.9505839,
            1.9505839,
        ],
        [
            3.3396761,
            1.2334806,
            -1.101937,
            -0.18935676,
            0.8116175,
            5.479782,
            2.2751262,
            7.22061,
        ],
        [
            9.125531, 7.6336823, 5.7040825, 5.1298847, 6.3929267, 5.869222, -2.6187434, 3.496627,
        ],
    ],
];

/// Strength per component and anchor, the table's coefficients are taken
/// that many times (`frozen_H7.json` `tstrength`).
pub const STRENGTH: [[f32; 5]; 3] = [
    [1.0, 1.0, 1.0, 1.0, 1.0],
    [1.0, 1.0, 1.0, 1.0, 1.0],
    [1.0, 1.0, 0.65, 1.0, 1.0],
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
        // Highlights −100 at −2 EV: the H table at its strength.
        let b = coefficients(&sliders(-100.0, 0.0, -2.0)).unwrap();
        for j in 0..8 {
            assert!((b[j] - STRENGTH[0][0] * TABLES[0][0][j]).abs() < 1e-5);
        }
        // Both at 0 EV: the B table only, at its strength.
        let b = coefficients(&sliders(-100.0, 100.0, 0.0)).unwrap();
        for j in 0..8 {
            assert!((b[j] - STRENGTH[2][2] * TABLES[2][2][j]).abs() < 1e-5);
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
