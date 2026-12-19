//! Raised Whites and lowered Blacks on the RAW look, `toneVersion` 29
//! (WHITES1D; the model is study WHITES1CN3's J1, notes:
//! benchmark-results/whites1cn3-2026-12-19/REPORT.md and frozen.json).
//!
//! Both act per sRGB channel in L* (the channel's linear value read as a
//! luminance) on the look's finished colour (after the tone map, the base colour table,
//! the highlight shoulder and the base curve; before the colour controls),
//! where the study measured it: Whites first, then Blacks on the whitened
//! value. Each slider has two shift functions of the
//! channel's L*: one for ±50, one for ±100. A shift function is a sum of
//! five inner Bernstein polynomials of degree 6 whose weights follow two
//! image statistics of the photo with Whites and Blacks at 0 (B): `H`, the
//! mean L* of its brightest 2 %, and `T`, the mean L* of its darkest 0.1 %,
//! plus Exposure (Blacks). Each function's slope is then bounded from both
//! sides (Whites +50's bounds narrow with raised Shadows), smoothed over
//! ±6 L* and floored at zero. This module builds the four functions on a
//! 0.1 L* grid once per render ([`tables`]); the shader samples them
//! linearly (`whites_blacks_v29`).
//!
//! In the shader Whites +50's shift is scaled per channel by
//! `WHITE50_SCALE · (1 − FEEDBACK · tanh((x − a) / WIDTH))`, with `x` the
//! channel's L* and `a` its L* in the photo's default rendering (Exposure,
//! the other tone sliders, Clarity and Dehaze at 0): a channel that the
//! other sliders already brightened gets less of Whites' lift, a darkened
//! one more. Up to 50 the slider scales a function by
//! `t · (1 − k + k · t)` (`t` = slider / 50); from 50 to 100 it moves
//! linearly to the ±100 function, which is at least the (scaled) ±50 one.
//!
//! The functions and parameters are our own fit to Camera Raw's output on
//! our own test photos (21 training photos, leave-one-photo-out; checked
//! on nine further photos), not a table of another product.

use bytemuck::{Pod, Zeroable};

/// Grid points of the shift tables: L* 0 to 100 in steps of 0.1.
pub const TABLE_SIZE: usize = 1001;

/// Whites +50's shift scale (`cW`) and its feedback from the change since
/// the default rendering (`feedback`, `width` in L*).
pub const WHITE50_SCALE: f32 = 0.8;
pub const FEEDBACK: f32 = 0.65;
pub const FEEDBACK_WIDTH: f32 = 12.0;
/// Raised Whites' push to white (WHITES1E): after the lift above, a
/// channel moves towards L* 100 by the share [`top_share`] of its distance
/// to white,
/// `min(1, (w / 100)^TOP_POWER · (TOP_BASE · ramp(x) + TOP_PER_TEN ·
/// (100 − H) / 10 · ramp(min(x, H + TOP_REACH))))`
/// (`x` the channel's L* before Whites, `w` the slider, `H` the anchor).
/// Camera Raw clips a bright photo's near-white areas at Whites +50/+100
/// (snow, sky, white walls go white), and the lower the photo's brightest
/// tones `H`, the further down; the bounded shift tables alone never reach
/// white. The part that grows as `H` falls stops at `H + TOP_REACH`, so a
/// small bright subject far above a dark photo's brightest 2 % (a moon in
/// a night sky) keeps its detail. Fitted on the 21 SLIDE1 photos with
/// Camera Raw's tones at L* 85 and above weighing 0.85 per case, so the
/// near-white areas decide rather than the more numerous midtones (notes:
/// benchmark-results/whites1e-2026-12-19).
pub const TOP_RATE: f32 = 0.071;
pub const TOP_POWER: f32 = 1.6058;
pub const TOP_BASE: f32 = 1.4741;
pub const TOP_PER_TEN: f32 = 2.0573;
pub const TOP_REACH: f32 = 15.9221;

/// The share of the distance to white that Whites `whites` (0…100) adds
/// for a channel at L* `x` (before Whites) of a photo with anchor `h`.
/// The ramp rises with `x`, so `ramp(min(x, H + TOP_REACH))` is
/// `min(ramp(x), top_cap(H))`.
pub fn top_share(x: f32, whites: f32, h: f32) -> f32 {
    let w = (whites / 100.0).clamp(0.0, 1.0);
    let extra = TOP_PER_TEN * (100.0 - h).max(0.0) / 10.0;
    let ramp = top_ramp(x);
    w.powf(TOP_POWER) * (TOP_BASE * ramp + extra * ramp.min(top_cap(h)))
}

/// The ramp at `H + TOP_REACH`, where the part of the push that grows as
/// `H` falls stops (the renderer passes it to the shader beside `H`).
pub fn top_cap(h: f32) -> f32 {
    top_ramp(h + TOP_REACH)
}

/// `exp(−TOP_RATE · (100 − x))`, shifted and scaled to run from 0 at L* 0
/// (black stays black) to 1 at L* 100.
pub fn top_ramp(x: f32) -> f32 {
    let floor = (-TOP_RATE * 100.0).exp();
    let r = ((-TOP_RATE * (100.0 - x.clamp(0.0, 100.0))).exp() - floor) / (1.0 - floor);
    r.clamp(0.0, 1.0)
}

/// The curvature `k` of the travel from 0 to ±50, `t · (1 − k + k · t)`.
pub const WHITES_TRAVEL_K: f32 = 0.793_783_26;
pub const BLACKS_TRAVEL_K: f32 = 0.302_102_1;

/// Shift-function weights (rows: image features, columns: the five inner
/// Bernstein polynomials j = 1…5), frozen.json `a` in order white50,
/// white100, black50, black100. Whites' features are `[1, min(1.5,
/// (100 − H) / 30)]`, Blacks' `[1, min(1.5, T / 10), max(0, −EV) / 2]`.
const WHITE50: [[f64; 5]; 2] = [
    [
        -1.0174155535274043,
        2.338339337911022,
        0.24892217380055928,
        1.7357490649133405,
        10.603791484320947,
    ],
    [
        4.49678509125148,
        3.1553327874497166,
        5.815764292131548,
        13.651217546316161,
        18.418416520574546,
    ],
];
const WHITE100: [[f64; 5]; 2] = [
    [
        -8.119972024345325,
        35.60495734697441,
        2.3920169390504347,
        29.484990035141788,
        11.291010923033387,
    ],
    [
        83.62113873596145,
        41.03293660116077,
        25.03232317840158,
        34.02568385299844,
        19.6958980643126,
    ],
];
const BLACK50: [[f64; 5]; 3] = [
    [
        21.074459559533615,
        0.4420625482118574,
        3.341876407549238,
        4.054587819054909,
        -0.2701274030342146,
    ],
    [
        3.5767983049919905,
        1.6461784313576324,
        -0.6994323989153506,
        1.4949592067095892,
        0.1332710017185271,
    ],
    [
        -3.050199502845426,
        -4.285025592628048,
        -2.088888787755562,
        -0.8109831118898226,
        -0.3471924964912869,
    ],
];
const BLACK100: [[f64; 5]; 3] = [
    [
        19.739701338172964,
        48.13705748382198,
        6.75410187902018,
        6.492069412227745,
        4.539034781264377,
    ],
    [
        -7.953275862475728,
        11.00773483547317,
        0.3997257837161886,
        -0.6533625130429075,
        -0.705782395915488,
    ],
    [0.0, 0.0, 0.0, 0.0, 0.0],
];

/// Half width of the smoothing window in grid points (121 points, ±6 L*).
const SMOOTH_RADIUS: usize = 60;

/// Shares of the photo whose mean L* gives `H` (brightest) and `T`
/// (darkest).
const WHITE_SHARE: f64 = 0.02;
const BLACK_SHARE: f64 = 0.001;

/// The four shift tables, one vec4 per grid point: x = Whites +50,
/// y = Whites +100, z = Blacks −50, w = Blacks −100 (L*, ≥ 0; Whites +50
/// before its scale and feedback).
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct Table(pub [[f32; 4]; TABLE_SIZE]);

impl Default for Table {
    fn default() -> Self {
        Zeroable::zeroed()
    }
}

impl std::fmt::Debug for Table {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Table({:?} … {:?})", self.0[0], self.0[TABLE_SIZE - 1])
    }
}

/// An anchor rounded to 1/64 L*: far below a visible change of the tables
/// (Whites' feature moves by 0.0005 per step), far above the f32 rounding
/// in which two downsamples of the same photo differ.
pub fn quantize_anchor(l: f64) -> f64 {
    (l * 64.0).round() / 64.0
}

/// CIE L* of a relative luminance `y` (0…1).
pub fn lstar(y: f64) -> f64 {
    const EPSILON: f64 = 216.0 / 24389.0;
    const KAPPA: f64 = 24389.0 / 27.0;
    let y = y.clamp(0.0, 1.0);
    if y > EPSILON {
        116.0 * y.cbrt() - 16.0
    } else {
        KAPPA * y
    }
}

/// `H` and `T`: the mean L* of the brightest 2 % and of the darkest 0.1 %
/// of `lumas` (linear Rec. 709 luminances of the photo with Whites and
/// Blacks at 0; the counts rounded half to even, at least one pixel).
/// `None` without a finite value.
pub fn anchors(lumas: &[f32]) -> Option<(f64, f64)> {
    let mut l: Vec<f64> = lumas
        .iter()
        .filter(|y| y.is_finite())
        .map(|&y| lstar(f64::from(y)))
        .collect();
    let n = l.len();
    if n == 0 {
        return None;
    }
    let top = ((WHITE_SHARE * n as f64).round_ties_even() as usize).clamp(1, n);
    let bottom = ((BLACK_SHARE * n as f64).round_ties_even() as usize).clamp(1, n);
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    l.select_nth_unstable_by(n - top, f64::total_cmp);
    let h = mean(&l[n - top..]);
    l.select_nth_unstable_by(bottom - 1, f64::total_cmp);
    let t = mean(&l[..bottom]);
    Some((h, t))
}

fn shift_function(weights: &[f64; 5]) -> Vec<f64> {
    // C(6, j) for j = 1…5.
    const BINOMIAL: [f64; 5] = [6.0, 15.0, 20.0, 15.0, 6.0];
    (0..TABLE_SIZE)
        .map(|i| {
            let x = i as f64 * 0.1 / 100.0;
            let mut sum = 0.0;
            for (j, (w, c)) in weights.iter().zip(BINOMIAL).enumerate() {
                let j = j as i32 + 1;
                sum += w * c * x.powi(j) * (1.0 - x).powi(6 - j);
            }
            sum.max(0.0)
        })
        .collect()
}

fn weighted(rows: &[[f64; 5]], features: &[f64]) -> [f64; 5] {
    let mut out = [0.0; 5];
    for (row, f) in rows.iter().zip(features) {
        for (o, w) in out.iter_mut().zip(row) {
            *o += f * w;
        }
    }
    out
}

/// The slope bounds (per L*: rising `u` from the left, falling `w` from
/// the right), odd reflection at both ends, a centred mean over 121
/// points, floored at zero. `reversed`: Blacks' functions are bounded with
/// L* running from 100 down to 0.
fn bound_and_smooth(mut d: Vec<f64>, u: f64, w: f64, reversed: bool) -> Vec<f64> {
    if reversed {
        d.reverse();
    }
    for i in 1..d.len() {
        d[i] = d[i].min(d[i - 1] + 0.1 * u);
    }
    for i in (0..d.len() - 1).rev() {
        d[i] = d[i].min(d[i + 1] + 0.1 * w);
    }
    let n = d.len();
    let r = SMOOTH_RADIUS;
    // Odd extension about both end points: d[−k] = 2 d[0] − d[k].
    let at = |i: isize| -> f64 {
        if i < 0 {
            2.0 * d[0] - d[(-i) as usize]
        } else if i as usize >= n {
            2.0 * d[n - 1] - d[2 * (n - 1) - i as usize]
        } else {
            d[i as usize]
        }
    };
    // Prefix sums of the extended sequence: one pass per table.
    let mut prefix = Vec::with_capacity(n + 2 * r + 1);
    prefix.push(0.0);
    let mut sum = 0.0;
    for i in -(r as isize)..(n + r) as isize {
        sum += at(i);
        prefix.push(sum);
    }
    let window = (2 * r + 1) as f64;
    let mut out: Vec<f64> = (0..n)
        .map(|i| ((prefix[i + 2 * r + 1] - prefix[i]) / window).max(0.0))
        .collect();
    if reversed {
        out.reverse();
    }
    out
}

/// The four shift tables for a photo whose rendering with Whites and
/// Blacks at 0 has the anchors `h` and `t` ([`anchors`]), at the Exposure
/// slider `exposure` (EV) and Shadows slider `shadows` (−100…100).
pub fn tables(h: f64, t: f64, exposure: f64, shadows: f64) -> Table {
    let white_feature = ((100.0 - h) / 30.0).min(1.5);
    let white = [1.0, white_feature];
    let black = [1.0, (t / 10.0).min(1.5), (-exposure).max(0.0) / 2.0];
    let s = (shadows / 100.0).clamp(0.0, 1.0);
    let hw = white_feature.min(1.0);
    let white50 = bound_and_smooth(
        shift_function(&weighted(&WHITE50, &white)),
        0.12 - 0.02 * s,
        0.30 - 0.10 * s,
        false,
    );
    let white100 = bound_and_smooth(
        shift_function(&weighted(&WHITE100, &white)),
        0.15 + 0.50 * hw,
        0.30 + 0.50 * hw,
        false,
    );
    let black50 = bound_and_smooth(
        shift_function(&weighted(&BLACK50, &black)),
        0.15,
        0.70,
        true,
    );
    let black100 = bound_and_smooth(
        shift_function(&weighted(&BLACK100, &black)),
        0.35,
        0.75,
        true,
    );
    let mut table = Table::default();
    for (i, entry) in table.0.iter_mut().enumerate() {
        *entry = [
            white50[i] as f32,
            white100[i] as f32,
            black50[i] as f32,
            black100[i] as f32,
        ];
    }
    table
}

/// The per-channel mapping the shader applies (`whites_blacks_v29`), for
/// tests and measurements: channel L* `x`, its L* `a` in the default
/// rendering (the shader keeps it in tenths of L*), Whites `whites` (0…100) and Blacks magnitude `blacks`
/// (0…100, the slider's −value), `h` the anchor `H` of the tables.
pub fn apply(table: &Table, h: f32, x: f32, a: f32, whites: f32, blacks: f32) -> f32 {
    let sample = |l: f32, c: usize| -> f32 {
        let p = (l.clamp(0.0, 100.0)) * 10.0;
        let i = (p.floor() as usize).min(TABLE_SIZE - 2);
        let f = p - i as f32;
        table.0[i][c] + (table.0[i + 1][c] - table.0[i][c]) * f
    };
    let travel = |amount: f32, k: f32, d50: f32, d100: f32| -> f32 {
        if amount <= 50.0 {
            let t = amount / 50.0;
            d50 * t * (1.0 - k + k * t)
        } else {
            d50 + (d100.max(d50) - d50) * ((amount - 50.0) / 50.0).min(1.0)
        }
    };
    let mut l = x;
    if whites > 0.0 {
        let feedback = WHITE50_SCALE
            * (1.0 - FEEDBACK * ((x - a).clamp(-100.0, 100.0) / FEEDBACK_WIDTH).tanh());
        l += travel(
            whites,
            WHITES_TRAVEL_K,
            sample(x, 0) * feedback,
            sample(x, 1),
        );
        let l_top = l.clamp(0.0, 100.0);
        l = l_top + (100.0 - l_top) * top_share(x, whites, h).min(1.0);
    }
    if blacks > 0.0 {
        l -= travel(blacks, BLACKS_TRAVEL_K, sample(l, 2), sample(l, 3));
    }
    l.clamp(0.0, 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_take_the_mean_of_the_brightest_two_and_darkest_tenth_percent() {
        // 10 000 luminances evenly in L*: the top 200 and the bottom 10.
        let lumas: Vec<f32> = (0..10_000)
            .map(|i| {
                let l = i as f64 / 9_999.0 * 100.0;
                let f = (l + 16.0) / 116.0;
                (if l > 8.0 {
                    f * f * f
                } else {
                    l / (24389.0 / 27.0)
                }) as f32
            })
            .collect();
        let (h, t) = anchors(&lumas).unwrap();
        let expect_h = (9_800..10_000)
            .map(|i| i as f64 / 9_999.0 * 100.0)
            .sum::<f64>()
            / 200.0;
        let expect_t = (0..10).map(|i| i as f64 / 9_999.0 * 100.0).sum::<f64>() / 10.0;
        assert!((h - expect_h).abs() < 1e-3, "{h} {expect_h}");
        assert!((t - expect_t).abs() < 1e-3, "{t} {expect_t}");
        assert_eq!(anchors(&[f32::NAN]), None);
        // One pixel is both anchors: 18 % grey is L* 49.5.
        let (h, t) = anchors(&[0.18]).unwrap();
        assert!((h - 49.496).abs() < 1e-3 && h == t, "{h} {t}");
    }

    #[test]
    fn tables_are_non_negative_and_vanish_at_the_ends() {
        for (h, t, ev, sh) in [
            (95.0, 2.0, 0.0, 0.0),
            (60.0, 0.0, -2.0, 100.0),
            (99.9, 20.0, 2.0, 50.0),
        ] {
            let table = tables(h, t, ev, sh);
            for entry in table.0 {
                for v in entry {
                    assert!(v.is_finite() && v >= 0.0, "{entry:?}");
                }
            }
            // White stays white and black stays black.
            assert!(table.0[TABLE_SIZE - 1][0] < 1e-3 && table.0[TABLE_SIZE - 1][1] < 1e-3);
            assert!(table.0[0][2] < 1e-3 && table.0[0][3] < 1e-3);
        }
    }

    #[test]
    fn the_mapping_keeps_tones_in_order_at_every_step() {
        for (h, t, ev, sh) in [
            (95.0, 2.0, 0.0, 0.0),
            (70.0, 0.5, -2.0, 100.0),
            (99.0, 12.0, 2.0, 30.0),
        ] {
            let table = tables(h, t, ev, sh);
            let anchor = h as f32;
            for whites in [0.0, 10.0, 30.0, 50.0, 75.0, 100.0] {
                for blacks in [0.0, 10.0, 30.0, 50.0, 75.0, 100.0] {
                    for offset in [-30.0f32, -5.0, 0.0, 5.0, 30.0] {
                        let mut last = -1.0f32;
                        for i in 0..=2000 {
                            let x = i as f32 * 0.05;
                            let a = (x - offset).clamp(0.0, 100.0);
                            let y = apply(&table, anchor, x, a, whites, blacks);
                            assert!(
                                y >= last - 1e-4,
                                "{h} {t} {ev} {sh} W{whites} B{blacks} offset {offset} at {x}: {y} < {last}"
                            );
                            last = y;
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn zero_sliders_change_nothing_and_the_ends_stay() {
        let table = tables(92.0, 1.0, 0.0, 0.0);
        let anchor = 92.0;
        for i in 0..=100 {
            let x = i as f32;
            assert_eq!(apply(&table, anchor, x, x, 0.0, 0.0), x);
        }
        assert!((apply(&table, anchor, 100.0, 100.0, 100.0, 100.0) - 100.0).abs() < 1e-3);
        assert!(apply(&table, anchor, 0.0, 0.0, 100.0, 100.0) < 1e-3);
    }

    /// Pure white stays white and pure black stays black over the whole
    /// anchor range at every strength of both sliders (WHITES1C2: a fitted
    /// global curve had lowered white to 96.5 L* at Whites +100 on bright
    /// photos), whatever the channel's default-rendering L*.
    #[test]
    fn white_and_black_stay_over_every_anchor_and_strength() {
        for h in [30.0, 50.0, 70.0, 85.0, 95.0, 99.0, 100.0] {
            for t in [0.0, 0.5, 2.0, 8.0, 20.0, 40.0] {
                for (ev, sh) in [(0.0, 0.0), (-3.0, 0.0), (3.0, 100.0), (0.0, 50.0)] {
                    let table = tables(h, t, ev, sh);
                    let anchor = h as f32;
                    for step in 0..=20 {
                        let whites = step as f32 * 5.0;
                        for blacks in [0.0, 25.0, 50.0, 75.0, 100.0] {
                            for a in [0.0, 50.0, 100.0] {
                                let white = apply(&table, anchor, 100.0, a, whites, blacks);
                                let black = apply(&table, anchor, 0.0, a, whites, blacks);
                                assert!(
                                    white > 100.0 - 1e-3 && black < 1e-3,
                                    "H {h} T {t} EV {ev} Sh {sh} W{whites} B{blacks} a {a}: white {white}, black {black}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn raised_shadows_narrow_whites_plus_fifty() {
        let open = tables(92.0, 1.0, 0.0, 0.0);
        let narrow = tables(92.0, 1.0, 0.0, 100.0);
        let peak = |t: &Table| t.0.iter().map(|e| e[0]).fold(0.0f32, f32::max);
        assert!(peak(&narrow) <= peak(&open) + 1e-4);
        // Whites +100 and the Blacks functions do not follow Shadows.
        for (a, b) in open.0.iter().zip(narrow.0.iter()) {
            assert_eq!(a[1], b[1]);
            assert_eq!(a[2], b[2]);
            assert_eq!(a[3], b[3]);
        }
    }

    /// WHITES1E: Camera Raw's Whites +100 turns a bright photo's near-white
    /// areas white (snow, sky, white backgrounds), and Whites +50 most of
    /// the way; the lower the photo's brightest tones, the further down.
    #[test]
    fn raised_whites_push_near_white_to_white() {
        let bright = tables(99.0, 1.0, 0.0, 0.0);
        let anchor = 99.0;
        assert!(apply(&bright, anchor, 93.0, 93.0, 100.0, 0.0) > 99.0);
        let at50 = apply(&bright, anchor, 93.0, 93.0, 50.0, 0.0);
        assert!(at50 > 95.0 && at50 < 99.0, "{at50}");
        // Low Whites stay a gentle lift.
        assert!(apply(&bright, anchor, 93.0, 93.0, 15.0, 0.0) < 95.0);
        // A dark photo (brightest 2 % at L* 60 on average): Whites +100 makes
        // its brightest tones white.
        let dark = tables(60.0, 1.0, 0.0, 0.0);
        assert!(apply(&dark, 60.0, 75.0, 75.0, 100.0, 0.0) > 99.9);
        // The push grows as the brightest tones fall, but its growing part
        // stops at H + TOP_REACH: above that only the base push is added.
        assert!(top_share(85.0, 50.0, 90.0) > top_share(85.0, 50.0, 99.0));
        let q = 0.3f32.powf(TOP_POWER);
        let above = top_share(95.0, 30.0, 45.0) - top_share(80.0, 30.0, 45.0);
        let base = q * TOP_BASE * (top_ramp(95.0) - top_ramp(80.0));
        assert!((above - base).abs() < 1e-5, "{above} {base}");
        assert_eq!(top_ramp(0.0), 0.0);
        assert!((top_ramp(100.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn whites_lift_less_where_the_channel_was_already_brightened() {
        let table = tables(92.0, 1.0, 0.0, 0.0);
        let anchor = 92.0;
        let x = 60.0;
        let same = apply(&table, anchor, x, x, 50.0, 0.0) - x;
        let brightened = apply(&table, anchor, x, x - 10.0, 50.0, 0.0) - x;
        let darkened = apply(&table, anchor, x, x + 10.0, 50.0, 0.0) - x;
        assert!(same > 0.0);
        assert!(
            brightened < same && same < darkened,
            "{brightened} {same} {darkened}"
        );
    }
}
