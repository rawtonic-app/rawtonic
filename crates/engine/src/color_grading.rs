//! Lightroom-style colour grading (shadows, midtones, highlights and global
//! wheels with hue, saturation and luminance; blending; balance).
//!
//! The model was fitted to Camera Raw renders (notes: reference/color-grading.md)
//! and acts on display values: every wheel moves Oklab lightness and colour
//! by an amount that depends only on the pixel's display lightness L.
//! It is therefore evaluated here once per recipe (and mask layer) into a
//! small table of (dL, da, db) by L, which the shader interpolates
//! (`apply_grading`); clipping to sRGB there limits strong tints as Camera
//! Raw's are limited.
//!
//! - Tint: weight(x) x capacity(L) x saturation / 50 x hue vector. The
//!   capacity is how far Camera Raw moves colours of that lightness for the
//!   global wheel at saturation 50; the hue vector (every 15 degrees) also
//!   carries the lightness change Camera Raw couples to global and midtone
//!   tints (blue darkens, yellow brightens).
//! - Region weights: shadows and highlights from tables by blending (0, 50,
//!   100), midtones a bump (4·tm·(1 − tm))^p that blending leaves alone,
//!   global 1. x is the lightness after Balance, a logit shift.
//! - Luminance acts like a tone curve per region: lifting is limited by the
//!   headroom to white, lowering by the distance to black.
//!
//! `colorGradingVersion` 2 (`v2`, notes:
//! benchmark-results/cg1-colour-grading-2026-11-15) refits what the slider
//! atlas found off Camera Raw on 24 photographs: the Shadows and Highlights
//! wheels get their own hue directions (which turn with lightness), ranges
//! and Balance travel, lowering the Highlights luminance keeps white. The
//! Midtones and Global wheels and the other luminances are version 1's.
//!
//! `colorGradingVersion` 3 (`v3`, notes:
//! benchmark-results/cg2-colour-grading-2026-11-15) follows what Camera Raw
//! does beyond a table by lightness: the shader limits the graded colour per
//! channel to the sRGB cube and applies the Luminance sliders as a tone
//! curve per channel (`apply_grading`, the table's fourth value). The table
//! adds the change of Shadows and Highlights tints above saturation 50, own
//! hue tables for the Midtones and Global wheels, and a refitted Balance and
//! Blending.
use crate::recipe_versions::ColorGradingVersion;
use rawtonic_recipe::color;
use serde_json::Value;

pub const GRADING_LUT_SIZE: usize = 32;

/// How much of the tint `colorGradingVersion` 4 applies to each channel by
/// its own lightness (the shader's `GRADING_CHANNEL_WEIGHT`; chosen on the
/// fit photographs, notes: benchmark-results/cg3-2026-11-17).
pub const GRADING_CHANNEL_WEIGHT: f32 = 0.5;

/// Capacity knots at L = 0, 0.1, … 0.9, 1.
const CAPACITY: [f32; 11] = [
    0.0, 0.0164, 0.0253, 0.0373, 0.0448, 0.0533, 0.0587, 0.0576, 0.0492, 0.0327, 0.0,
];

/// (dL, da, db) per unit capacity at saturation 50, every 15 degrees of
/// Lightroom hue from 0.
const HUE: [[f32; 3]; 24] = [
    [-0.1144, 1.1597, 0.1996],
    [0.0741, 0.8615, 0.3293],
    [0.2803, 0.5568, 0.4409],
    [0.4942, 0.2372, 0.5641],
    [0.7192, -0.0781, 0.6910],
    [0.5828, -0.3907, 0.6476],
    [0.4453, -0.6817, 0.6067],
    [0.3204, -0.9629, 0.5666],
    [0.1977, -1.2415, 0.5274],
    [0.2011, -1.2270, 0.3628],
    [0.2071, -1.2108, 0.1858],
    [0.2147, -1.1938, 0.0067],
    [0.2232, -1.1801, -0.1797],
    [-0.0122, -0.8714, -0.3220],
    [-0.2531, -0.5715, -0.4686],
    [-0.4788, -0.2712, -0.6162],
    [-0.6983, 0.0269, -0.7612],
    [-0.5573, 0.3402, -0.7013],
    [-0.4059, 0.6440, -0.6408],
    [-0.2447, 0.9449, -0.5777],
    [-0.0731, 1.2377, -0.5113],
    [-0.0844, 1.2238, -0.3212],
    [-0.0947, 1.2057, -0.1369],
    [-0.1050, 1.1836, 0.0394],
];

/// Shadow and highlight tint weights by balance-shifted lightness x = 0,
/// 0.1 … 1, for blending 0, 50 and 100 (linear in blending between).
const SHADOW_WEIGHTS: [[f32; 11]; 3] = [
    [
        1.482, 1.571, 1.662, 1.504, 0.903, 0.279, 0.032, 0.002, 0.02, 0.09, 0.099,
    ],
    [
        1.678, 1.704, 1.578, 1.357, 0.99, 0.564, 0.313, 0.222, 0.15, 0.117, 0.075,
    ],
    [
        1.93, 1.79, 1.772, 1.845, 1.676, 1.399, 1.128, 0.837, 0.513, 0.281, 0.006,
    ],
];
const HIGHLIGHT_WEIGHTS: [[f32; 11]; 3] = [
    [
        0.012, 0.006, 0.0, 0.0, 0.0, 0.0, 0.003, 0.223, 0.781, 1.222, 1.659,
    ],
    [
        0.0, 0.0, 0.034, 0.072, 0.123, 0.189, 0.273, 0.489, 1.198, 1.93, 1.976,
    ],
    [
        0.0, 0.0, 0.061, 0.231, 0.445, 0.738, 1.028, 1.308, 1.652, 1.73, 1.96,
    ],
];

/// Tint: balance as a logit shift per 100, midtone bump (gain, centre,
/// width, power), lightness coupling of shadow and highlight tints per unit
/// colour shift.
struct Tint {
    balance: f32,
    midtones: [f32; 4],
    shadows_lift: f32,
    highlights_lift: f32,
}

const TINT: Tint = Tint {
    balance: 1.861,
    midtones: [1.012, 0.6018, 0.2556, 4.933],
    shadows_lift: 0.0248,
    highlights_lift: -0.0039,
};

/// Luminance: region edges (centre and width at blending 0, 50, 100),
/// balance, midtone bump (centre, width), width factor and centre offsets of
/// the shadow/highlight edges; per region (shadows, midtones, highlights,
/// global) the exponent of |l| / 50, the gain and the headroom exponent,
/// each for raising and lowering.
struct Luminance {
    centre: [f32; 3],
    width: [f32; 3],
    balance: f32,
    midtones: [f32; 2],
    width_factor: f32,
    shadows_offset: f32,
    highlights_offset: f32,
    power: [[f32; 2]; 4],
    gain: [[f32; 2]; 4],
    headroom: [[f32; 2]; 4],
}

/// Global luminance for raising / lowering: gain, a, b, exponent of |l| / 50.
const GLOBAL_LUMINANCE: [[f32; 4]; 2] = [
    [0.1402, 1.164, 0.8213, 1.017],
    [0.1158, 1.1747, 0.6176, 1.0189],
];

const LUMINANCE: Luminance = Luminance {
    centre: [0.6532, 0.6269, 0.6254],
    width: [0.1358, 0.1227, 0.1474],
    balance: 1.6847,
    midtones: [0.6015, 0.0973],
    width_factor: 0.9925,
    shadows_offset: -0.2538,
    highlights_offset: 0.3095,
    power: [
        [0.9825, 1.3914],
        [1.2421, 0.9935],
        [1.0291, 0.8246],
        [1.0276, 1.0244],
    ],
    gain: [
        [0.0791, 0.1236],
        [0.0386, 0.0432],
        [0.3906, 0.13],
        [0.0305, 0.0373],
    ],
    headroom: [
        [0.4028, 0.5496],
        [0.2, 0.2546],
        [0.6194, 0.2],
        [0.2, 0.4364],
    ],
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wheel {
    pub hue: f32,
    pub saturation: f32,
    pub luminance: f32,
}

impl Wheel {
    fn from_json(value: &Value) -> Self {
        let get = |key: &str| value[key].as_f64().unwrap_or(0.0) as f32;
        Self {
            hue: get(color::HUE.name()).rem_euclid(360.0),
            saturation: get(color::SATURATION.name()).clamp(0.0, 100.0),
            luminance: get(color::LUMINANCE.name()).clamp(-100.0, 100.0),
        }
    }

    fn is_neutral(&self) -> bool {
        self.saturation <= 0.0 && self.luminance == 0.0
    }
}

/// A recipe's `colorGrading` in Lightroom's units (hue 0–360, saturation
/// 0–100, luminance −100…100, blending 0–100, balance −100…100).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grading {
    pub shadows: Wheel,
    pub midtones: Wheel,
    pub highlights: Wheel,
    pub global: Wheel,
    pub blending: f32,
    pub balance: f32,
}

impl Default for Grading {
    fn default() -> Self {
        Self {
            shadows: Wheel::default(),
            midtones: Wheel::default(),
            highlights: Wheel::default(),
            global: Wheel::default(),
            blending: 50.0,
            balance: 0.0,
        }
    }
}

impl Grading {
    pub fn from_recipe(value: rawtonic_recipe::color::Grading) -> Self {
        let wheels = value.wheels.map(|wheel| Wheel {
            hue: (wheel.hue as f32).rem_euclid(360.0),
            saturation: (wheel.saturation as f32).clamp(0.0, 100.0),
            luminance: (wheel.luminance as f32).clamp(-100.0, 100.0),
        });
        Self {
            shadows: wheels[0],
            midtones: wheels[1],
            highlights: wheels[2],
            global: wheels[3],
            blending: value.blending.clamp(0.0, 100.0) as f32,
            balance: value.balance.clamp(-100.0, 100.0) as f32,
        }
    }
    pub fn from_json(value: &Value) -> Self {
        if value.is_null() {
            return Self::default();
        }
        Self {
            shadows: Wheel::from_json(&value[color::GRADING_WHEELS[0].name()]),
            midtones: Wheel::from_json(&value[color::GRADING_WHEELS[1].name()]),
            highlights: Wheel::from_json(&value[color::GRADING_WHEELS[2].name()]),
            global: Wheel::from_json(&value[color::GRADING_WHEELS[3].name()]),
            blending: value[color::BLENDING.name()]
                .as_f64()
                .unwrap_or(50.0)
                .clamp(0.0, 100.0) as f32,
            balance: value[color::BALANCE.name()]
                .as_f64()
                .unwrap_or(0.0)
                .clamp(-100.0, 100.0) as f32,
        }
    }

    pub fn is_neutral(&self) -> bool {
        [self.shadows, self.midtones, self.highlights, self.global]
            .iter()
            .all(Wheel::is_neutral)
    }
}

fn logistic(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

fn by_blending(values: [f32; 3], blending: f32) -> f32 {
    if blending <= 50.0 {
        values[0] + (values[1] - values[0]) * blending / 50.0
    } else {
        values[2] * (blending - 50.0) / 50.0 + values[1] * (100.0 - blending) / 50.0
    }
}

fn capacity(lightness: f32) -> f32 {
    let x = lightness.clamp(0.0, 1.0) * 10.0;
    let i = (x as usize).min(9);
    let f = x - i as f32;
    CAPACITY[i] * (1.0 - f) + CAPACITY[i + 1] * f
}

fn hue_vector(hue: f32) -> [f32; 3] {
    let x = hue.rem_euclid(360.0) / 15.0;
    let i = (x as usize) % 24;
    let f = x - x.floor();
    let (a, b) = (HUE[i], HUE[(i + 1) % 24]);
    std::array::from_fn(|k| a[k] * (1.0 - f) + b[k] * f)
}

fn table(weights: &[[f32; 11]; 3], blending: f32, x: f32) -> f32 {
    let at = |row: &[f32; 11]| {
        let p = x.clamp(0.0, 1.0) * 10.0;
        let i = (p as usize).min(9);
        let f = p - i as f32;
        row[i] * (1.0 - f) + row[i + 1] * f
    };
    by_blending(
        [at(&weights[0]), at(&weights[1]), at(&weights[2])],
        blending,
    )
}

fn shifted(l: f32, balance: f32, per_100: f32) -> f32 {
    let l = l.clamp(1.0e-4, 1.0 - 1.0e-4);
    logistic((l / (1.0 - l)).ln() + per_100 * balance / 100.0)
}

/// Luminance shift of one region at display lightness `l`. `region`:
/// 0 shadows, 1 midtones, 2 highlights, 3 global.
fn luminance_shift(region: usize, amount: f32, l: f32, grading: &Grading) -> f32 {
    if amount == 0.0 {
        return 0.0;
    }
    if region == 3 {
        // Global luminance is a midtone bump g · L^a · (1 − L)^b (fitted
        // directly to Camera Raw's ±50 / ±100 responses).
        let [g, a, b, q] = GLOBAL_LUMINANCE[usize::from(amount < 0.0)];
        let l = l.clamp(0.0, 1.0);
        return amount.signum() * g * l.powf(a) * (1.0 - l).powf(b) * (amount.abs() / 50.0).powf(q);
    }
    let p = &LUMINANCE;
    let x = shifted(l, grading.balance, p.balance);
    let side = usize::from(amount < 0.0);
    let magnitude = (amount.abs() / 50.0).powf(p.power[region][side]) * amount.signum();
    let centre = by_blending(p.centre, grading.blending);
    let width = by_blending(p.width, grading.blending) * p.width_factor;
    let shape = match region {
        0 => 1.0 - logistic((x - centre - p.shadows_offset) / width),
        1 => {
            let tm = logistic((x - p.midtones[0]) / p.midtones[1]);
            4.0 * tm * (1.0 - tm)
        }
        2 => logistic((x - centre - p.highlights_offset) / width),
        _ => 1.0,
    };
    let headroom = if amount > 0.0 {
        (1.0 - l).max(0.0).powf(p.headroom[region][0])
    } else {
        l.max(0.0).powf(p.headroom[region][1])
    };
    magnitude * p.gain[region][side] * shape * headroom
}

/// Oklab shift (dL, da, db) of a grey of display lightness `l`.
pub fn shift(grading: &Grading, version: ColorGradingVersion, l: f32) -> [f32; 3] {
    if version.per_channel() {
        let [dl, da, db] = v3::tint(grading, l);
        [dl + v3::luminance(grading, l), da, db]
    } else if version.per_wheel() {
        v2::shift(grading, l)
    } else {
        shift_v1(grading, l)
    }
}

fn shift_v1(grading: &Grading, l: f32) -> [f32; 3] {
    let t = &TINT;
    let x = shifted(l, grading.balance, t.balance);
    let tm = logistic((x - t.midtones[1]) / t.midtones[2]);
    let weights = [
        table(&SHADOW_WEIGHTS, grading.blending, x),
        t.midtones[0] * (4.0 * tm * (1.0 - tm)).powf(t.midtones[3]),
        table(&HIGHLIGHT_WEIGHTS, grading.blending, x),
        1.0,
    ];
    let lift = [t.shadows_lift, 0.0, t.highlights_lift, 0.0];
    let wheels = [
        grading.shadows,
        grading.midtones,
        grading.highlights,
        grading.global,
    ];
    let cap = capacity(l);
    let mut out = [0.0f32; 3];
    for (region, wheel) in wheels.iter().enumerate() {
        if wheel.saturation > 0.0 {
            let v = hue_vector(wheel.hue);
            let scale = weights[region] * cap * wheel.saturation / 50.0;
            let (da, db) = (v[1] * scale, v[2] * scale);
            out[1] += da;
            out[2] += db;
            // Shadow and highlight tints lift lightness slightly whatever
            // the hue; global and midtone tints carry the hue's own change.
            out[0] += if region == 0 || region == 2 {
                lift[region] * da.hypot(db)
            } else {
                v[0] * scale
            };
        }
        out[0] += luminance_shift(region, wheel.luminance, l, grading);
    }
    out
}

/// `colorGradingVersion` 2: what differs from the first response.
mod v2 {
    use super::*;

    /// A Shadows or Highlights wheel.
    pub(super) struct Wheel {
        /// Balanced lightness (the weights' x) of the two hue tables;
        /// between them the tint direction turns linearly, beyond them it
        /// stays.
        pub anchors: [f32; 2],
        /// (da, db) per unit capacity at saturation 50, every 15 degrees of
        /// Lightroom hue from 0, at the two anchors.
        pub hue: [[[f32; 2]; 24]; 2],
        /// Tint weights by balance-shifted lightness x = 0, 0.1 … 1, for
        /// blending 0, 50 and 100.
        pub weights: [[f32; 11]; 3],
        /// Lightness change per unit colour shift.
        pub lift: f32,
        /// Balance: a logit shift of k · sign · (|balance| / 100)^q.
        pub balance: [f32; 2],
    }

    /// Lowering the Highlights luminance: its own edge (offset and width
    /// factor), gain, exponent of |l| / 50, exponents of the lightness and
    /// of the room to white.
    pub(super) struct HighlightsLowering {
        pub offset: f32,
        pub width_factor: f32,
        pub gain: f32,
        pub power: f32,
        pub lightness: f32,
        pub white_room: f32,
    }

    // Fitted values; one of them reads like a mathematical constant.
    #[allow(clippy::approx_constant)]
    mod tables {
        use super::{HighlightsLowering, Wheel};
        include!("color_grading_v2_tables.rs");
    }
    use tables::{HIGHLIGHTS, HIGHLIGHTS_LOWERING, SHADOWS};

    fn hue_vector(table: &[[f32; 2]; 24], hue: f32) -> [f32; 2] {
        let x = hue.rem_euclid(360.0) / 15.0;
        let i = (x as usize) % 24;
        let f = x - x.floor();
        let (a, b) = (table[i], table[(i + 1) % 24]);
        [a[0] * (1.0 - f) + b[0] * f, a[1] * (1.0 - f) + b[1] * f]
    }

    fn balanced(l: f32, balance: f32, [k, q]: [f32; 2]) -> f32 {
        let l = l.clamp(1.0e-4, 1.0 - 1.0e-4);
        let travel = balance.signum() * (balance.abs() / 100.0).powf(q);
        logistic((l / (1.0 - l)).ln() + k * if balance == 0.0 { 0.0 } else { travel })
    }

    /// (dL, da, db) of a Shadows or Highlights wheel at lightness `l`.
    fn wheel_tint(model: &Wheel, wheel: &super::Wheel, grading: &Grading, l: f32) -> [f32; 3] {
        let x = balanced(l, grading.balance, model.balance);
        let scale =
            table(&model.weights, grading.blending, x) * capacity(l) * wheel.saturation / 50.0;
        let t = ((x - model.anchors[0]) / (model.anchors[1] - model.anchors[0])).clamp(0.0, 1.0);
        let (dark, light) = (
            hue_vector(&model.hue[0], wheel.hue),
            hue_vector(&model.hue[1], wheel.hue),
        );
        let da = (dark[0] * (1.0 - t) + light[0] * t) * scale;
        let db = (dark[1] * (1.0 - t) + light[1] * t) * scale;
        [model.lift * da.hypot(db), da, db]
    }

    pub(super) fn highlights_lowering(
        h: &HighlightsLowering,
        amount: f32,
        l: f32,
        grading: &Grading,
    ) -> f32 {
        let p = &LUMINANCE;
        let x = shifted(l, grading.balance, p.balance);
        let centre = by_blending(p.centre, grading.blending);
        let width = by_blending(p.width, grading.blending) * h.width_factor;
        -(amount.abs() / 50.0).powf(h.power)
            * h.gain
            * logistic((x - centre - h.offset) / width)
            * l.max(0.0).powf(h.lightness)
            * (1.0 - l).max(0.0).powf(h.white_room)
    }

    pub(super) fn shift(grading: &Grading, l: f32) -> [f32; 3] {
        let t = &TINT;
        let mut out = [0.0f32; 3];
        for (model, wheel) in [
            (&SHADOWS, &grading.shadows),
            (&HIGHLIGHTS, &grading.highlights),
        ] {
            if wheel.saturation > 0.0 {
                let tint = wheel_tint(model, wheel, grading, l);
                for k in 0..3 {
                    out[k] += tint[k];
                }
            }
        }
        // Midtones and Global as in the first response.
        let x = shifted(l, grading.balance, t.balance);
        let tm = logistic((x - t.midtones[1]) / t.midtones[2]);
        let cap = capacity(l);
        for (weight, wheel) in [
            (
                t.midtones[0] * (4.0 * tm * (1.0 - tm)).powf(t.midtones[3]),
                &grading.midtones,
            ),
            (1.0, &grading.global),
        ] {
            if wheel.saturation > 0.0 {
                let v = super::hue_vector(wheel.hue);
                let scale = weight * cap * wheel.saturation / 50.0;
                for k in 0..3 {
                    out[k] += v[k] * scale;
                }
            }
        }
        for (region, wheel) in [
            grading.shadows,
            grading.midtones,
            grading.highlights,
            grading.global,
        ]
        .iter()
        .enumerate()
        {
            out[0] += if region == 2 && wheel.luminance < 0.0 {
                highlights_lowering(&HIGHLIGHTS_LOWERING, wheel.luminance, l, grading)
            } else {
                luminance_shift(region, wheel.luminance, l, grading)
            };
        }
        out
    }
}

/// `colorGradingVersion` 3: the tint (with what Shadows and Highlights
/// tints change above saturation 50, own hue tables for Midtones and
/// Global, Balance with its own travel per direction and a slope) and,
/// apart from it, the Luminance sliders' curve.
mod v3 {
    use super::*;

    /// A Shadows or Highlights wheel.
    pub(super) struct Wheel {
        /// Where the tint has the dark hue table's direction, and (by
        /// blending 0, 50, 100) where the light one's; between them the
        /// direction turns linearly.
        pub dark_anchor: f32,
        pub light_anchor: [f32; 3],
        /// (da, db) per unit capacity at saturation 50, every 15 degrees of
        /// Lightroom hue from 0, at the two anchors.
        pub hue: [[[f32; 2]; 24]; 2],
        /// Tint weights by balanced lightness x = 0, 0.1 … 1, for blending
        /// 0, 50 and 100.
        pub weights: [[f32; 11]; 3],
        /// Lightness change per unit colour shift.
        pub lift: f32,
        /// Balance: x = logistic((1 − c · |b|) · logit(l) + k · sign · |b|^q)
        /// with b = balance / 100; k and c for negative and positive
        /// balance.
        pub balance_shift: [f32; 2],
        pub balance_power: f32,
        pub balance_slope: [f32; 2],
        /// The direction turns by this share of the balanced lightness and
        /// the rest of the plain one,
        pub turn_by_balance: f32,
        /// from this turn on (0: the dark table's direction; below 0 the
        /// direction keeps turning below the dark anchor).
        pub turn_from: f32,
        /// What saturation 100 adds to twice the tint of saturation 50:
        /// (dL, da, db) per unit weight × capacity, every 15 degrees, at
        /// the two anchors.
        pub excess: [[[f32; 3]; 24]; 2],
    }

    // Fitted values; some read like mathematical constants.
    #[allow(clippy::approx_constant)]
    mod tables {
        use super::Wheel;
        use crate::color_grading::v2::HighlightsLowering;
        include!("color_grading_v3_tables.rs");
    }
    use tables::{
        EXCESS_POWER, GLOBAL_ANCHORS, GLOBAL_HUE, HIGHLIGHTS, HIGHLIGHTS_LOWERING, MIDTONES,
        MIDTONES_ANCHORS, MIDTONES_HUE, SHADOWS,
    };

    fn at_hue<const N: usize>(table: &[[f32; N]; 24], hue: f32) -> [f32; N] {
        let x = hue.rem_euclid(360.0) / 15.0;
        let i = (x as usize) % 24;
        let f = x - x.floor();
        let (a, b) = (table[i], table[(i + 1) % 24]);
        std::array::from_fn(|k| a[k] * (1.0 - f) + b[k] * f)
    }

    fn balanced(model: &Wheel, l: f32, balance: f32) -> f32 {
        let l = l.clamp(1.0e-4, 1.0 - 1.0e-4);
        let logit = (l / (1.0 - l)).ln();
        if balance == 0.0 {
            return logistic(logit);
        }
        let side = usize::from(balance > 0.0);
        let b = balance.abs() / 100.0;
        logistic(
            (1.0 - model.balance_slope[side] * b) * logit
                + model.balance_shift[side] * balance.signum() * b.powf(model.balance_power),
        )
    }

    /// (dL, da, db) of a Shadows or Highlights wheel at lightness `l`.
    fn wheel_tint(model: &Wheel, wheel: &super::Wheel, grading: &Grading, l: f32) -> [f32; 3] {
        let x = balanced(model, l, grading.balance);
        let reach = table(&model.weights, grading.blending, x) * capacity(l);
        let scale = reach * wheel.saturation / 50.0;
        let u = model.turn_by_balance * x + (1.0 - model.turn_by_balance) * l.clamp(0.0, 1.0);
        let light = by_blending(model.light_anchor, grading.blending);
        let t = ((u - model.dark_anchor) / (light - model.dark_anchor)).clamp(model.turn_from, 1.0);
        let (dark, light) = (
            at_hue(&model.hue[0], wheel.hue),
            at_hue(&model.hue[1], wheel.hue),
        );
        let da = (dark[0] * (1.0 - t) + light[0] * t) * scale;
        let db = (dark[1] * (1.0 - t) + light[1] * t) * scale;
        let mut out = [model.lift * da.hypot(db), da, db];
        if wheel.saturation > 50.0 {
            let more = ((wheel.saturation - 50.0) / 50.0).powf(EXCESS_POWER) * reach;
            let t = t.clamp(0.0, 1.0);
            let (dark, light) = (
                at_hue(&model.excess[0], wheel.hue),
                at_hue(&model.excess[1], wheel.hue),
            );
            for k in 0..3 {
                out[k] += more * (dark[k] * (1.0 - t) + light[k] * t);
            }
        }
        out
    }

    /// The tint (dL, da, db) at display lightness `l`.
    pub(super) fn tint(grading: &Grading, l: f32) -> [f32; 3] {
        let mut out = [0.0f32; 3];
        for (model, wheel) in [
            (&SHADOWS, &grading.shadows),
            (&HIGHLIGHTS, &grading.highlights),
        ] {
            if wheel.saturation > 0.0 {
                let tint = wheel_tint(model, wheel, grading, l);
                for k in 0..3 {
                    out[k] += tint[k];
                }
            }
        }
        let x = shifted(l, grading.balance, TINT.balance);
        let tm = logistic((x - MIDTONES[1]) / MIDTONES[2]);
        let cap = capacity(l);
        // Midtones and Global: (dL, da, db) per unit capacity at saturation
        // 50 at two lightness anchors, linear between, constant beyond.
        for (weight, hues, anchors, wheel) in [
            (
                MIDTONES[0] * (4.0 * tm * (1.0 - tm)).powf(MIDTONES[3]),
                &MIDTONES_HUE,
                MIDTONES_ANCHORS,
                &grading.midtones,
            ),
            (1.0, &GLOBAL_HUE, GLOBAL_ANCHORS, &grading.global),
        ] {
            if wheel.saturation > 0.0 {
                let t =
                    ((l.clamp(0.0, 1.0) - anchors[0]) / (anchors[1] - anchors[0])).clamp(0.0, 1.0);
                let (dark, light) = (at_hue(&hues[0], wheel.hue), at_hue(&hues[1], wheel.hue));
                let scale = weight * cap * wheel.saturation / 50.0;
                for k in 0..3 {
                    out[k] += (dark[k] * (1.0 - t) + light[k] * t) * scale;
                }
            }
        }
        out
    }

    /// The Luminance sliders' lightness change of a grey of display
    /// lightness `l` (version 2's curves, the lowering of the Highlights
    /// refitted for a curve per channel, as the shader applies them).
    pub(super) fn luminance(grading: &Grading, l: f32) -> f32 {
        let mut out = 0.0f32;
        for (region, wheel) in [
            grading.shadows,
            grading.midtones,
            grading.highlights,
            grading.global,
        ]
        .iter()
        .enumerate()
        {
            out += if region == 2 && wheel.luminance < 0.0 {
                v2::highlights_lowering(&HIGHLIGHTS_LOWERING, wheel.luminance, l, grading)
            } else {
                luminance_shift(region, wheel.luminance, l, grading)
            };
        }
        out
    }

    /// `colorGradingVersion` 4: version 3's tint with the four atlas hues of
    /// every wheel refitted for the shader's tint per channel (the table
    /// applied to each channel by its own lightness, mixed in with
    /// `GRADING_CHANNEL_WEIGHT`; notes: benchmark-results/cg3-2026-11-17).
    /// The refit is a correction on version 3's tables at the same places
    /// of the model, so version 3's own code stays as it was.
    pub(super) mod v4 {
        use super::*;

        /// Corrections of version 3's tables (same layout): Shadows and
        /// Highlights (da, db) and the excess above saturation 50
        /// (dL, da, db), Midtones and Global (dL, da, db), each at the two
        /// anchors, every 15 degrees.
        pub(super) struct Corrections {
            pub hue: [[[[f32; 2]; 24]; 2]; 2],
            pub excess: [[[[f32; 3]; 24]; 2]; 2],
            pub midtones_global: [[[[f32; 3]; 24]; 2]; 2],
        }

        // Fitted values; some read like mathematical constants.
        #[allow(clippy::approx_constant)]
        mod tables {
            use super::Corrections;
            include!("color_grading_v4_tables.rs");
        }
        use tables::CORRECTIONS;

        /// How much each wheel's correction counts at lightness `l`, as
        /// version 3 weighs that wheel's own table there: per wheel
        /// (Shadows, Highlights, Midtones, Global) the weights of the dark
        /// and the light anchor's entries and of the dark and light excess.
        pub(in super::super) fn factors(grading: &Grading, l: f32) -> [[f32; 4]; 4] {
            let mut out = [[0.0f32; 4]; 4];
            for (n, (model, wheel)) in [
                (&SHADOWS, &grading.shadows),
                (&HIGHLIGHTS, &grading.highlights),
            ]
            .into_iter()
            .enumerate()
            {
                if wheel.saturation <= 0.0 {
                    continue;
                }
                let x = balanced(model, l, grading.balance);
                let reach = table(&model.weights, grading.blending, x) * capacity(l);
                let scale = reach * wheel.saturation / 50.0;
                let u =
                    model.turn_by_balance * x + (1.0 - model.turn_by_balance) * l.clamp(0.0, 1.0);
                let light = by_blending(model.light_anchor, grading.blending);
                let t = ((u - model.dark_anchor) / (light - model.dark_anchor))
                    .clamp(model.turn_from, 1.0);
                out[n][0] = scale * (1.0 - t);
                out[n][1] = scale * t;
                if wheel.saturation > 50.0 {
                    let more = ((wheel.saturation - 50.0) / 50.0).powf(EXCESS_POWER) * reach;
                    let t = t.clamp(0.0, 1.0);
                    out[n][2] = more * (1.0 - t);
                    out[n][3] = more * t;
                }
            }
            let x = shifted(l, grading.balance, TINT.balance);
            let tm = logistic((x - MIDTONES[1]) / MIDTONES[2]);
            let cap = capacity(l);
            for (n, (weight, anchors, wheel)) in [
                (
                    MIDTONES[0] * (4.0 * tm * (1.0 - tm)).powf(MIDTONES[3]),
                    MIDTONES_ANCHORS,
                    &grading.midtones,
                ),
                (1.0, GLOBAL_ANCHORS, &grading.global),
            ]
            .into_iter()
            .enumerate()
            {
                if wheel.saturation > 0.0 {
                    let t = ((l.clamp(0.0, 1.0) - anchors[0]) / (anchors[1] - anchors[0]))
                        .clamp(0.0, 1.0);
                    let scale = weight * cap * wheel.saturation / 50.0;
                    out[2 + n][0] = scale * (1.0 - t);
                    out[2 + n][1] = scale * t;
                }
            }
            out
        }

        /// The tint (dL, da, db) at display lightness `l`.
        pub(in super::super) fn tint(grading: &Grading, l: f32) -> [f32; 3] {
            let mut out = super::tint(grading, l);
            let f = factors(grading, l);
            let c = &CORRECTIONS;
            for (n, wheel) in [&grading.shadows, &grading.highlights]
                .into_iter()
                .enumerate()
            {
                if wheel.saturation <= 0.0 {
                    continue;
                }
                let (dark, light) = (
                    at_hue(&c.hue[n][0], wheel.hue),
                    at_hue(&c.hue[n][1], wheel.hue),
                );
                let (more_dark, more_light) = (
                    at_hue(&c.excess[n][0], wheel.hue),
                    at_hue(&c.excess[n][1], wheel.hue),
                );
                for k in 0..2 {
                    out[k + 1] += f[n][0] * dark[k] + f[n][1] * light[k];
                }
                for k in 0..3 {
                    out[k] += f[n][2] * more_dark[k] + f[n][3] * more_light[k];
                }
            }
            for (n, wheel) in [&grading.midtones, &grading.global].into_iter().enumerate() {
                if wheel.saturation <= 0.0 {
                    continue;
                }
                let table = &c.midtones_global[n];
                let (dark, light) = (at_hue(&table[0], wheel.hue), at_hue(&table[1], wheel.hue));
                for k in 0..3 {
                    out[k] += f[2 + n][0] * dark[k] + f[2 + n][1] * light[k];
                }
            }
            out
        }
    }
}

/// The shader's grading table at L = i / (size − 1): (dL, da, db, 0), or
/// from `colorGradingVersion` 3 on the tint's (dL, da, db) and the
/// Luminance sliders' dL, which the shader applies per channel.
pub fn lut(grading: &Grading, version: ColorGradingVersion) -> [[f32; 4]; GRADING_LUT_SIZE] {
    std::array::from_fn(|i| {
        let l = i as f32 / (GRADING_LUT_SIZE - 1) as f32;
        if version.tint_per_channel() {
            let [dl, da, db] = v3::v4::tint(grading, l);
            [dl, da, db, v3::luminance(grading, l)]
        } else if version.per_channel() {
            let [dl, da, db] = v3::tint(grading, l);
            [dl, da, db, v3::luminance(grading, l)]
        } else {
            let [dl, da, db] = shift(grading, version, l);
            [dl, da, db, 0.0]
        }
    })
}

#[cfg(test)]
mod tests {
    /// Writes the grading response as JSON to `$GRADING_RESPONSE`: per
    /// region (shadows, midtones, highlights, global), the shift at
    /// saturation 50 for hues 0–355° in 5° steps and luminance ±50, at
    /// display lightness 0, 0.1 … 1 (for fitting importers);
    /// `GRADING_VERSION` chooses the response (default: the newest).
    #[test]
    #[ignore = "tool: needs GRADING_RESPONSE"]
    fn write_grading_response() {
        let version = ColorGradingVersion::of(&json!({
            "colorGradingVersion": std::env::var("GRADING_VERSION")
                .map_or(crate::image_processing::COLOR_GRADING_VERSION, |v| v.parse().unwrap())
        }));
        let ls: Vec<f32> = (0..=10).map(|i| i as f32 / 10.0).collect();
        let mut regions = Vec::new();
        for region in 0..4 {
            let blending: f32 =
                std::env::var("GRADING_BLENDING").map_or(50.0, |v| v.parse().unwrap());
            let balance: f32 = std::env::var("GRADING_BALANCE").map_or(0.0, |v| v.parse().unwrap());
            let set = |wheel: Wheel| {
                let mut g = Grading {
                    blending,
                    balance,
                    ..Grading::default()
                };
                match region {
                    0 => g.shadows = wheel,
                    1 => g.midtones = wheel,
                    2 => g.highlights = wheel,
                    _ => g.global = wheel,
                }
                g
            };
            let hues: Vec<Vec<[f32; 3]>> = (0..72)
                .map(|h| {
                    let g = set(Wheel {
                        hue: h as f32 * 5.0,
                        saturation: 50.0,
                        luminance: 0.0,
                    });
                    ls.iter().map(|&l| shift(&g, version, l)).collect()
                })
                .collect();
            let lum: Vec<Vec<f32>> = [-50.0f32, 50.0]
                .iter()
                .map(|&amount| {
                    let g = set(Wheel {
                        hue: 0.0,
                        saturation: 0.0,
                        luminance: amount,
                    });
                    ls.iter().map(|&l| shift(&g, version, l)[0]).collect()
                })
                .collect();
            regions.push(serde_json::json!({ "hues": hues, "luminance": lum }));
        }
        std::fs::write(
            std::env::var("GRADING_RESPONSE").unwrap(),
            serde_json::to_string(&regions).unwrap(),
        )
        .unwrap();
    }

    /// Prints the time of one table per response (the work a wheel drag
    /// adds per frame on the CPU; the shader is the same for both).
    #[test]
    #[ignore = "tool: timing"]
    fn table_timing() {
        let g = grading(json!({
            "shadows": {"hue": 220, "saturation": 50, "luminance": -20},
            "midtones": {"hue": 120, "saturation": 30, "luminance": 10},
            "highlights": {"hue": 40, "saturation": 60, "luminance": -40},
            "global": {"hue": 300, "saturation": 10, "luminance": 5},
            "blending": 70, "balance": -30,
        }));
        for v in shipped() {
            let start = std::time::Instant::now();
            let mut sum = 0.0f32;
            for _ in 0..10_000 {
                sum += std::hint::black_box(lut(std::hint::black_box(&g), v))[9][1];
            }
            eprintln!(
                "colorGradingVersion {}: {:.2} µs per table ({sum})",
                v.get(),
                start.elapsed().as_secs_f64() * 100.0
            );
        }
    }

    /// Gradings whose whole tables are pinned per version in
    /// `tests/data/grading_tables.json`: every wheel, hues on and off the
    /// fitted grid, saturations below and above 50, the Luminance sliders,
    /// Blending 0 / 100 and Balance ±50 / ±100.
    fn pinned_gradings() -> Vec<Value> {
        vec![
            json!({
                "shadows": {"hue": 220, "saturation": 50, "luminance": -20},
                "midtones": {"hue": 120, "saturation": 30, "luminance": 10},
                "highlights": {"hue": 40, "saturation": 60, "luminance": -40},
                "global": {"hue": 300, "saturation": 10, "luminance": 5},
                "blending": 70, "balance": -30,
            }),
            json!({"shadows": {"hue": 120, "saturation": 100},
                "highlights": {"hue": 300, "saturation": 75}, "blending": 100, "balance": 100}),
            json!({"shadows": {"luminance": 60}, "highlights": {"luminance": -100}}),
            json!({"midtones": {"hue": 300, "saturation": 100},
                "global": {"hue": 30, "saturation": 40, "luminance": -20}, "blending": 0, "balance": -50}),
            json!({"highlights": {"hue": 120, "saturation": 100}, "balance": -100}),
            json!({"shadows": {"hue": 30, "saturation": 25, "luminance": -30},
                "midtones": {"hue": 210, "saturation": 50, "luminance": 40},
                "highlights": {"hue": 75, "saturation": 85, "luminance": 20},
                "global": {"hue": 255, "saturation": 20}, "blending": 20, "balance": 50}),
        ]
    }

    /// The versions whose tables are pinned (every version saved edits may
    /// carry; a new version is added here when it ships).
    fn shipped() -> [ColorGradingVersion; 4] {
        [1, 2, 3, 4].map(|v| ColorGradingVersion::of(&json!({ "colorGradingVersion": v })))
    }

    /// Writes the pinned tables to `$GRADING_TABLES`, a new file (only when
    /// a version is added: the tables of a shipped version never change).
    #[test]
    #[ignore = "tool: needs GRADING_TABLES"]
    fn write_pinned_tables() {
        let tables: Vec<Vec<_>> = shipped()
            .iter()
            .map(|&v| {
                pinned_gradings()
                    .iter()
                    .map(|g| lut(&grading(g.clone()), v))
                    .collect()
            })
            .collect();
        // Never over an existing file: a synced temporary file beside it,
        // published without clobbering (delete the old fixture by hand).
        let path = std::path::PathBuf::from(std::env::var("GRADING_TABLES").unwrap());
        let mut temp = rawtonic_fs::temp::file_for(&path).unwrap();
        std::io::Write::write_all(
            &mut temp,
            serde_json::to_string(&json!({ "versions": [1, 2, 3, 4], "tables": tables }))
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        rawtonic_fs::sync_file(temp.as_file()).unwrap();
        rawtonic_fs::no_clobber::persist(temp, &path)
            .expect("GRADING_TABLES must name a file that does not exist yet");
    }

    /// Saved edits keep their colour grading: every shipped version's whole
    /// table for the pinned gradings, bit for bit on Apple silicon (where
    /// the tables were written and the preservation exports run) and within
    /// float rounding of other platforms' maths libraries elsewhere.
    /// Versions 1 and 2 share the shader path (`grading_active` 1), which
    /// the preservation exports cover with version-1 recipes, so this pins
    /// what is left of a version-2 export: its table.
    #[test]
    fn the_shipped_tables_are_frozen() {
        let pinned: Value =
            serde_json::from_str(include_str!("../tests/data/grading_tables.json")).unwrap();
        let exact = cfg!(all(target_os = "macos", target_arch = "aarch64"));
        for (n, &version) in shipped().iter().enumerate() {
            assert_eq!(pinned["versions"][n], json!(version.get()));
            for (k, g) in pinned_gradings().into_iter().enumerate() {
                let table = lut(&grading(g), version);
                let want = &pinned["tables"][n][k];
                for (i, row) in table.iter().enumerate() {
                    for (c, &value) in row.iter().enumerate() {
                        let expected = want[i][c].as_f64().unwrap() as f32;
                        let ok = if exact {
                            value.to_bits() == expected.to_bits()
                        } else {
                            (value - expected).abs() <= 2.0e-6
                        };
                        assert!(
                            ok,
                            "version {} grading {k} entry {i}.{c}: {value} != {expected}",
                            version.get()
                        );
                    }
                }
            }
        }
    }

    use super::*;
    use serde_json::json;

    fn versions() -> [ColorGradingVersion; 3] {
        [1, 2, 3].map(|v| ColorGradingVersion::of(&json!({ "colorGradingVersion": v })))
    }

    #[test]
    fn neutral_grading_is_detected() {
        assert!(Grading::from_json(&json!({"blending": 50, "balance": 20})).is_neutral());
        assert!(Grading::from_json(&Value::Null).is_neutral());
        assert!(
            !Grading::from_json(&json!({"shadows": {"hue": 220, "saturation": 10}})).is_neutral()
        );
        assert!(!Grading::from_json(&json!({"global": {"luminance": -5}})).is_neutral());
    }

    fn grading(value: Value) -> Grading {
        Grading::from_json(&value)
    }

    fn chroma(shift: [f32; 3]) -> f32 {
        shift[1].hypot(shift[2])
    }

    #[test]
    fn blending_moves_the_shadow_and_highlight_edges() {
        for v in versions() {
            let shadows = |blending: f32| {
                grading(json!({"shadows": {"hue": 0, "saturation": 50}, "blending": blending}))
            };
            // Blending 0 keeps the shadow tint out of the light tones, 100
            // lets it reach past the middle (Camera Raw).
            assert!(chroma(shift(&shadows(0.0), v, 0.7)) < 0.002);
            assert!(chroma(shift(&shadows(100.0), v, 0.7)) > 0.02);
            assert!(chroma(shift(&shadows(0.0), v, 0.2)) > 0.03);
            let highlights =
                grading(json!({"highlights": {"hue": 40, "saturation": 50}, "blending": 0}));
            assert!(chroma(shift(&highlights, v, 0.4)) < 0.002);
            assert!(chroma(shift(&highlights, v, 0.85)) > 0.02);
        }
    }

    #[test]
    fn balance_extends_the_highlight_tint_downwards() {
        for v in versions() {
            let at = |balance: f32| {
                let g = grading(
                    json!({"highlights": {"hue": 40, "saturation": 50}, "balance": balance}),
                );
                chroma(shift(&g, v, 0.5))
            };
            assert!(at(100.0) > 2.0 * at(0.0));
            assert!(at(-100.0) < 0.5 * at(0.0));
        }
    }

    #[test]
    fn hue_follows_lightrooms_wheel() {
        for v in versions() {
            // Hue 0 tints towards red (+a), 240 towards blue (−b), on every
            // wheel.
            for wheel in ["shadows", "midtones", "highlights", "global"] {
                let red = shift(
                    &grading(json!({wheel: {"hue": 0, "saturation": 50}})),
                    v,
                    0.5,
                );
                assert!(red[1] > 0.0 && red[2].abs() < red[1] * 0.3, "{wheel}");
                let blue = shift(
                    &grading(json!({wheel: {"hue": 240, "saturation": 50}})),
                    v,
                    0.5,
                );
                assert!(blue[2] < 0.0 && blue[1].abs() < -blue[2] * 0.3, "{wheel}");
            }
            let red = shift(
                &grading(json!({"global": {"hue": 0, "saturation": 50}})),
                v,
                0.5,
            );
            assert!(red[1] > 0.04);
            let blue = shift(
                &grading(json!({"global": {"hue": 240, "saturation": 50}})),
                v,
                0.5,
            );
            assert!(blue[2] < -0.03 && blue[0] < 0.0);
        }
    }

    #[test]
    fn luminance_keeps_black_and_white() {
        for v in versions() {
            let up = grading(json!({"global": {"luminance": 100}}));
            let down = grading(json!({"global": {"luminance": -100}}));
            assert!(shift(&up, v, 0.5)[0] > 0.02);
            assert!(shift(&down, v, 0.5)[0] < -0.02);
            assert!(shift(&up, v, 1.0)[0].abs() < 1.0e-4);
            assert!(shift(&down, v, 0.0)[0].abs() < 1.0e-4);
            // Shadow luminance lifts the deepest tones most.
            let shadows = grading(json!({"shadows": {"luminance": 100}}));
            assert!(shift(&shadows, v, 0.1)[0] > shift(&shadows, v, 0.5)[0]);
        }
    }

    #[test]
    fn neutral_grading_has_an_empty_table() {
        for v in versions() {
            assert!(
                lut(&Grading::default(), v)
                    .iter()
                    .all(|row| row.iter().all(|v| *v == 0.0))
            );
        }
    }

    /// Recipes without `colorGradingVersion` keep the first response bit for
    /// bit (values of the table before version 2 existed).
    #[test]
    fn the_first_response_is_unchanged() {
        let g = grading(json!({
            "shadows": {"hue": 220, "saturation": 50, "luminance": -20},
            "midtones": {"hue": 120, "saturation": 30, "luminance": 10},
            "highlights": {"hue": 40, "saturation": 60, "luminance": -40},
            "global": {"hue": 300, "saturation": 10, "luminance": 5},
            "blending": 70, "balance": -30,
        }));
        let first = lut(&g, ColorGradingVersion::FIRST);
        assert_eq!(first, lut(&g, ColorGradingVersion::of(&json!({}))));
        for (i, row) in [0usize, 9, 20, 31].iter().zip(PINNED_FIRST) {
            for k in 0..3 {
                assert!(
                    (first[*i][k] - row[k]).abs() < 2.0e-6,
                    "entry {i}: {:?}",
                    first[*i]
                );
            }
        }
    }

    const PINNED_FIRST: [[f32; 3]; 4] = [
        [4.306869e-5, 0.0, 0.0],
        [-0.010716482, -0.014270613, -0.03625285],
        [0.002296502, -0.031681065, -0.0033103623],
        [-0.06727066, 0.0, 0.0],
    ];

    /// Version 2 moves what it was fitted for and leaves the Midtones and
    /// Global wheels and the other luminances as they were.
    #[test]
    fn version_2_changes_shadows_highlights_and_balance_only() {
        let [v1, v2, _] = versions();
        for value in [
            json!({"midtones": {"hue": 30, "saturation": 50, "luminance": -30}}),
            json!({"global": {"hue": 210, "saturation": 80, "luminance": 40}}),
            json!({"shadows": {"luminance": -60}, "highlights": {"luminance": 70}}),
        ] {
            let g = grading(value);
            assert_eq!(lut(&g, v1), lut(&g, v2));
        }
        // The highlight tint is weaker in the light tones (Camera Raw's is).
        let highlights = grading(json!({"highlights": {"hue": 120, "saturation": 50}}));
        let (a, b) = (
            chroma(shift(&highlights, v1, 0.85)),
            chroma(shift(&highlights, v2, 0.85)),
        );
        assert!(b < 0.9 * a && b > 0.6 * a, "{a} {b}");
        // Lowering the Highlights luminance leaves white where it is.
        let lowered = grading(json!({"highlights": {"luminance": -100}}));
        assert!(shift(&lowered, v2, 1.0)[0].abs() < 1.0e-4);
        assert!(shift(&lowered, v2, 0.97)[0].abs() < shift(&lowered, v1, 0.97)[0].abs());
        // Balance −50 moves the shadow range less than half as far as −100.
        let shadows = |balance: f32| {
            grading(json!({"shadows": {"hue": 220, "saturation": 50}, "balance": balance}))
        };
        let reach = |balance: f32| chroma(shift(&shadows(balance), v2, 0.6));
        assert!(reach(-50.0) - reach(0.0) < 0.5 * (reach(-100.0) - reach(0.0)));
    }

    /// Version 4's table is version 3's but at the corrected entries: the
    /// Shadows and Highlights tints up to saturation 50 change at the four
    /// atlas hues only, the Luminance sliders not at all.
    #[test]
    fn version_4_refits_the_atlas_hues_and_the_strong_tints() {
        let [v3, v4] =
            [3, 4].map(|v| ColorGradingVersion::of(&json!({ "colorGradingVersion": v })));
        for value in [
            json!({"shadows": {"hue": 45, "saturation": 50}, "highlights": {"hue": 255, "saturation": 30}}),
            json!({"shadows": {"luminance": -60}, "midtones": {"luminance": 30}, "highlights": {"luminance": -100}}),
        ] {
            assert_eq!(lut(&grading(value.clone()), v3), lut(&grading(value), v4));
        }
        for value in [
            json!({"midtones": {"hue": 300, "saturation": 100}}),
            json!({"highlights": {"hue": 120, "saturation": 100}}),
            json!({"shadows": {"hue": 30, "saturation": 50}}),
            json!({"highlights": {"hue": 45, "saturation": 100}}),
        ] {
            assert_ne!(lut(&grading(value.clone()), v3), lut(&grading(value), v4));
        }
    }

    /// Version 3's table keeps the Luminance sliders' curve apart from the
    /// tint (the shader applies it per channel), and a Shadows or
    /// Highlights tint is linear in the saturation up to 50 only.
    #[test]
    fn version_3_keeps_luminance_apart_and_changes_tints_above_50() {
        let [_, v2, v3] = versions();
        let luminance = grading(json!({"shadows": {"luminance": -60},
            "midtones": {"luminance": 30}, "highlights": {"luminance": 40}, "balance": 20}));
        let (old, new) = (lut(&luminance, v2), lut(&luminance, v3));
        for (a, b) in old.iter().zip(&new) {
            assert_eq!([b[0], b[1], b[2]], [0.0; 3]);
            assert!((a[0] - b[3]).abs() < 1.0e-6, "{a:?} {b:?}");
        }
        // Lowering the Highlights is refitted for the curve per channel
        // and still leaves white where it is.
        let lowered = grading(json!({"highlights": {"luminance": -100}}));
        assert!(lut(&lowered, v3)[31][3].abs() < 1.0e-4);
        assert_ne!(lut(&lowered, v3)[27][3], lut(&lowered, v2)[27][0]);
        let tinted = grading(json!({"global": {"hue": 300, "saturation": 80}}));
        assert!(lut(&tinted, v3).iter().all(|entry| entry[3] == 0.0));
        // A grey's shift is the sum of both.
        let both = grading(json!({"shadows": {"hue": 30, "saturation": 40, "luminance": 50}}));
        let entry = lut(&both, v3)[8];
        let whole = shift(&both, v3, 8.0 / 31.0);
        assert!((whole[0] - entry[0] - entry[3]).abs() < 1.0e-6);
        assert_eq!([whole[1], whole[2]], [entry[1], entry[2]]);
        for (region, l) in [("shadows", 0.3f32), ("highlights", 0.85)] {
            let at = |saturation: f32| {
                let g = grading(json!({region: {"hue": 120, "saturation": saturation}}));
                shift(&g, v3, l)
            };
            let (quarter, half, full) = (at(25.0), at(50.0), at(100.0));
            for k in 0..3 {
                assert!((half[k] - 2.0 * quarter[k]).abs() < 1.0e-6, "{region} {k}");
            }
            let excess = (1..3).map(|k| (full[k] - 2.0 * half[k]).abs()).sum::<f32>()
                + (full[0] - 2.0 * half[0]).abs();
            assert!(excess > 0.003, "{region} {excess}");
        }
    }
}
