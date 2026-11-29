//! Kelvin white balance over the whole slider range: the colour a fixed
//! grey takes must follow Temp and Tint smoothly, without a jump, NaN or a
//! silent fallback to another balance (WBLK1: at 2000 K with Tint above
//! about +25 the white's Bradford cone response crossed zero and the
//! adaptation exploded; further out the camera neutral left the positive
//! range and the balance was dropped).

use rawler::imgop::xyz::{FlatColorMatrix, Illuminant};
use rawtonic_rawdecode::color_calibration::{
    CameraCalibration, WhiteLimits, white_balance_multipliers,
};
use rawtonic_rawdecode::raw_processing::{BalanceOverride, image_color_at};
use std::collections::HashMap;

struct Camera {
    name: &'static str,
    a: [f32; 9],
    d65: [f32; 9],
    calibration: Option<CameraCalibration>,
}

/// Standard-light-A and D65 calibrations of the decoder's camera data
/// (third_party/rawler/data/cameras); the ILCE-7M3 with a per-unit
/// calibration as its SR2 reference gives one.
const CAMERAS: [Camera; 6] = [
    Camera {
        name: "Sony ZV-E10M2",
        a: [
            0.793, -0.406, 0.0417, -0.374, 1.1119, 0.3015, -0.0202, 0.0741, 0.6896,
        ],
        d65: [
            0.6972, -0.2408, -0.06, -0.433, 1.2101, 0.2515, -0.0388, 0.1277, 0.5847,
        ],
        calibration: None,
    },
    Camera {
        name: "Leica V-Lux 5",
        a: [
            1.0745, -0.6036, 0.0459, -0.2974, 1.1274, 0.1932, -0.0078, 0.0806, 0.5819,
        ],
        d65: [
            0.9803, -0.4185, -0.0992, -0.4066, 1.2578, 0.1628, -0.0838, 0.1824, 0.5288,
        ],
        calibration: None,
    },
    Camera {
        name: "Sony ILCE-7M3",
        a: [
            0.8664, -0.4056, 0.0403, -0.4565, 1.2378, 0.2453, -0.0301, 0.0889, 0.7157,
        ],
        d65: [
            0.7374, -0.2389, -0.0551, -0.5435, 1.3162, 0.2519, -0.1006, 0.1795, 0.6552,
        ],
        calibration: Some([[1.0476, 1.0, 0.9106], [1.0476, 1.0, 0.9106]]),
    },
    Camera {
        name: "Canon EOS R5",
        a: [
            1.16, -0.6048, 0.0405, -0.3331, 1.0643, 0.3113, -0.0007, 0.0513, 0.6109,
        ],
        d65: [
            0.9766, -0.2953, -0.1254, -0.4276, 1.2116, 0.2433, -0.0437, 0.1336, 0.5131,
        ],
        calibration: None,
    },
    Camera {
        name: "Canon EOS-1Ds Mark III",
        a: [
            0.6705, -0.1154, -0.0458, -0.6783, 1.4191, 0.2848, -0.0853, 0.1159, 0.749,
        ],
        d65: [
            0.5858, -0.0211, -0.093, -0.8254, 1.6018, 0.2354, -0.1732, 0.1888, 0.7448,
        ],
        calibration: None,
    },
    Camera {
        name: "Nikon Z 6",
        a: [
            1.1395, -0.5115, 0.0263, -0.4486, 1.2207, 0.2568, -0.045, 0.1207, 0.8802,
        ],
        d65: [
            0.9943, -0.3269, -0.0839, -0.5323, 1.3269, 0.2259, -0.1198, 0.2083, 0.7557,
        ],
        calibration: None,
    },
];

fn calibrations(camera: &Camera) -> HashMap<Illuminant, FlatColorMatrix> {
    HashMap::from([
        (Illuminant::A, camera.a.to_vec()),
        (Illuminant::D65, camera.d65.to_vec()),
    ])
}

/// What can go wrong at one Temp/Tint.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Failure {
    /// No multipliers (the balance would be dropped).
    NoMultipliers,
    /// Multipliers not finite and positive.
    BadMultipliers,
    /// The decode's colour could not be made for these multipliers.
    NoColour,
    /// The decode replaced the multipliers by another balance.
    Replaced,
    /// The grey came out NaN or infinite.
    NotFinite,
}

/// CIE Lab (D65) of a grey ramp (three levels of a surface lit by
/// daylight) as the decode renders it at `temperature`/`tint`.
fn grey_ramp(
    camera: &Camera,
    temperature: f64,
    tint: f64,
    limits: WhiteLimits,
) -> Result<[[f64; 3]; 3], Failure> {
    let calibrations = calibrations(camera);
    let wb = white_balance_multipliers(
        &calibrations,
        camera.calibration.as_ref(),
        temperature,
        tint,
        1.0,
        limits,
    )
    .ok_or(Failure::NoMultipliers)?;
    if !wb[..3].iter().all(|v| v.is_finite() && *v > 0.0) {
        return Err(Failure::BadMultipliers);
    }
    let colour = image_color_at(&calibrations, false, BalanceOverride { wb, limits })
        .ok_or(Failure::NoColour)?;
    if colour.wb[..3] != wb[..3] {
        return Err(Failure::Replaced);
    }
    // The camera's raw response to a daylight grey (about 5500 K) through
    // the D65 calibration; the ramp's middle step is mid grey.
    let white = [0.9560, 1.0, 0.9209];
    let raw: [f64; 3] = std::array::from_fn(|r| {
        (0..3)
            .map(|c| camera.d65[r * 3 + c] as f64 * white[c])
            .sum()
    });
    let mut out = [[0.0; 3]; 3];
    for (level, lab) in [0.05, 0.18, 0.5].into_iter().zip(out.iter_mut()) {
        let balanced: [f64; 3] = std::array::from_fn(|i| raw[i] * wb[i] as f64 * level);
        let rgb: [f64; 3] = std::array::from_fn(|r| {
            (0..3)
                .map(|c| colour.camera_to_srgb[r][c] as f64 * balanced[c])
                .sum()
        });
        *lab = lab_of_linear_srgb(rgb);
        if !lab.iter().all(|v| v.is_finite()) {
            return Err(Failure::NotFinite);
        }
    }
    Ok(out)
}

fn lab_of_linear_srgb(rgb: [f64; 3]) -> [f64; 3] {
    const M: [[f64; 3]; 3] = [
        [0.4124, 0.3576, 0.1805],
        [0.2126, 0.7152, 0.0722],
        [0.0193, 0.1192, 0.9505],
    ];
    const WHITE: [f64; 3] = [0.95047, 1.0, 1.08883];
    let xyz: [f64; 3] = std::array::from_fn(|r| (0..3).map(|c| M[r][c] * rgb[c]).sum());
    let f = |t: f64| {
        if t > 216.0 / 24389.0 {
            t.cbrt()
        } else {
            (24389.0 / 27.0 * t + 16.0) / 116.0
        }
    };
    let [fx, fy, fz] = std::array::from_fn(|i| f(xyz[i] / WHITE[i]));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn delta_e(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The ramp's largest colour difference between two settings.
fn ramp_difference(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> f64 {
    (0..3).map(|i| delta_e(a[i], b[i])).fold(0.0, f64::max)
}

/// A grid of Temp (rows) × Tint (columns) and the ramp at each point.
struct Grid {
    temperatures: Vec<f64>,
    tints: Vec<f64>,
    ramps: Vec<Vec<Result<[[f64; 3]; 3], Failure>>>,
}

fn grid(camera: &Camera, temperatures: Vec<f64>, tints: Vec<f64>, limits: WhiteLimits) -> Grid {
    let ramps = temperatures
        .iter()
        .map(|t| {
            tints
                .iter()
                .map(|tint| grey_ramp(camera, *t, *tint, limits))
                .collect()
        })
        .collect();
    Grid {
        temperatures,
        tints,
        ramps,
    }
}

fn steps(from: f64, to: f64, step: f64) -> Vec<f64> {
    let n = ((to - from) / step).round() as usize;
    (0..=n).map(|i| from + step * i as f64).collect()
}

/// A jump: a neighbour step more than `ALLOWED_JUMP` ΔE and half again
/// larger than the larger step beside it along the same slider. Steps
/// themselves exceed 2 ΔE wherever the response is steep (2000 K, Tint 0
/// to +6 moves the grey 8 ΔE per step, in every version), but a smooth
/// response changes its step size gradually; a pole, a sign flip or a
/// fallback makes one step stand out hundreds of times. Returns the worst
/// such step's excess over its neighbours with its place.
fn worst_jump(grid: &Grid) -> Option<(f64, String)> {
    let mut worst: Option<(f64, String)> = None;
    let mut consider = |line: Vec<(&[[f64; 3]; 3], String)>| {
        let step: Vec<f64> = line
            .windows(2)
            .map(|w| ramp_difference(w[0].0, w[1].0))
            .collect();
        for i in 0..step.len() {
            // The step's excess over the larger of the steps beside it: a
            // second difference, so a slider with large but even steps
            // (strong low-Kelvin change) is not a jump.
            let around = [i.checked_sub(1), (i + 1 < step.len()).then_some(i + 1)]
                .into_iter()
                .flatten()
                .map(|j| step[j])
                .fold(0.0, f64::max);
            let excess = step[i] - around;
            let jump = excess > ALLOWED_JUMP && step[i] > 1.5 * around;
            if jump && worst.as_ref().is_none_or(|(w, _)| excess > *w) {
                worst = Some((excess, format!("{} → {}", line[i].1, line[i + 1].1)));
            }
        }
    };
    let ok = |r: usize, c: usize| grid.ramps[r][c].as_ref().ok();
    for r in 0..grid.temperatures.len() {
        let line = (0..grid.tints.len())
            .filter_map(|c| {
                ok(r, c).map(|v| (v, format!("{} K / {}", grid.temperatures[r], grid.tints[c])))
            })
            .collect();
        consider(line);
    }
    for c in 0..grid.tints.len() {
        let line = (0..grid.temperatures.len())
            .filter_map(|r| {
                ok(r, c).map(|v| (v, format!("{} K / {}", grid.temperatures[r], grid.tints[c])))
            })
            .collect();
        consider(line);
    }
    worst
}

/// Settings where the grey moves visibly the wrong way: higher Temp must
/// not make it bluer (b* down), higher Tint must not make it greener (a*
/// down), by more than `ALLOWED_REVERSAL` ΔE. Where the limited adaptation
/// settles (2000 K, Tint above +40) b* turns back by up to 0.6.
fn non_monotonic(grid: &Grid) -> Vec<String> {
    let mut found = Vec::new();
    for r in 0..grid.temperatures.len() {
        for c in 0..grid.tints.len() {
            let Ok(here) = &grid.ramps[r][c] else {
                continue;
            };
            if let Some(Ok(next)) = grid.ramps.get(r + 1).map(|row| &row[c])
                && next[1][2] < here[1][2] - ALLOWED_REVERSAL
            {
                found.push(format!(
                    "b* falls {:.2} → {:.2} from {} to {} K at Tint {}",
                    here[1][2],
                    next[1][2],
                    grid.temperatures[r],
                    grid.temperatures[r + 1],
                    grid.tints[c]
                ));
            }
            if let Some(Ok(next)) = grid.ramps[r].get(c + 1)
                && next[1][1] < here[1][1] - ALLOWED_REVERSAL
            {
                found.push(format!(
                    "a* falls {:.2} → {:.2} from Tint {} to {} at {} K",
                    here[1][1],
                    next[1][1],
                    grid.tints[c],
                    grid.tints[c + 1],
                    grid.temperatures[r]
                ));
            }
        }
    }
    found
}

fn failures(grid: &Grid) -> Vec<String> {
    let mut found = Vec::new();
    for (r, row) in grid.ramps.iter().enumerate() {
        for (c, ramp) in row.iter().enumerate() {
            if let Err(failure) = ramp {
                found.push(format!(
                    "{} K / {}: {failure:?}",
                    grid.temperatures[r], grid.tints[c]
                ));
            }
        }
    }
    found
}

/// Largest ramp step a jump may exceed its neighbours by (ΔE76).
const ALLOWED_JUMP: f64 = 2.0;
/// Largest movement of the grey against the slider's direction (ΔE76).
const ALLOWED_REVERSAL: f64 = 1.0;

#[test]
fn low_kelvin_grid_is_smooth_and_never_falls_back() {
    let mut problems = Vec::new();
    for camera in &CAMERAS {
        let grid = grid(
            camera,
            steps(2000.0, 3000.0, 50.0),
            steps(-60.0, 60.0, 2.0),
            WhiteLimits::DngSdk,
        );
        for failure in failures(&grid) {
            problems.push(format!("{}: {failure}", camera.name));
        }
        if let Some((excess, place)) = worst_jump(&grid) {
            problems.push(format!(
                "{}: jump {excess:.2} ΔE beyond its neighbours at {place}",
                camera.name
            ));
        }
        for wrong in non_monotonic(&grid) {
            problems.push(format!("{}: {wrong}", camera.name));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn whole_slider_range_has_no_nan_or_fallback() {
    let mut temperatures = steps(2000.0, 10_000.0, 250.0);
    temperatures.extend(steps(12_000.0, 50_000.0, 2000.0));
    let mut problems = Vec::new();
    for camera in &CAMERAS {
        let grid = grid(
            camera,
            temperatures.clone(),
            steps(-150.0, 150.0, 10.0),
            WhiteLimits::DngSdk,
        );
        for failure in failures(&grid) {
            problems.push(format!("{}: {failure}", camera.name));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// Settings the limits do not reach render exactly as before: cone gains
/// within 0.1–10, a camera neutral above 0.001 of its largest channel and
/// multipliers within 12× (beyond that the old solve's daylight fallback,
/// which this colour path does not run, differs).
#[test]
fn whites_within_the_limits_render_as_before() {
    for camera in &CAMERAS {
        for (t, tint) in [
            (2000.0, 0.0),
            (2500.0, 20.0),
            (3200.0, -40.0),
            (5500.0, 10.0),
            (12_000.0, -60.0),
        ] {
            assert_eq!(
                grey_ramp(camera, t, tint, WhiteLimits::Unlimited),
                grey_ramp(camera, t, tint, WhiteLimits::DngSdk),
                "{} at {t} K / {tint}",
                camera.name
            );
        }
    }
}

/// Report tool: writes the low-Kelvin grid's largest neighbour step and the
/// failures per point as CSV to `$KELVIN_GRID_CSV` (`$KELVIN_GRID_LIMITS`
/// `unlimited` for the response before `renderVersion` 23).
#[test]
#[ignore = "tool: needs KELVIN_GRID_CSV"]
fn write_low_kelvin_grid() {
    let path = std::env::var("KELVIN_GRID_CSV").unwrap();
    let limits = match std::env::var("KELVIN_GRID_LIMITS").as_deref() {
        Ok("unlimited") => WhiteLimits::Unlimited,
        _ => WhiteLimits::DngSdk,
    };
    let mut csv = String::from("camera,temperature,tint,state,step,a,b\n");
    for camera in &CAMERAS {
        let grid = grid(
            camera,
            steps(2000.0, 3000.0, 50.0),
            steps(-60.0, 60.0, 2.0),
            limits,
        );
        for (r, row) in grid.ramps.iter().enumerate() {
            for (c, ramp) in row.iter().enumerate() {
                let (t, tint) = (grid.temperatures[r], grid.tints[c]);
                match ramp {
                    Ok(here) => {
                        // Largest step to the next setting along either slider.
                        let step = [grid.ramps.get(r + 1).map(|row| &row[c]), row.get(c + 1)]
                            .into_iter()
                            .flatten()
                            .filter_map(|n| n.as_ref().ok())
                            .map(|n| ramp_difference(here, n))
                            .fold(0.0, f64::max);
                        csv.push_str(&format!(
                            "{},{t},{tint},ok,{step:.3},{:.3},{:.3}\n",
                            camera.name, here[1][1], here[1][2]
                        ));
                    }
                    Err(failure) => {
                        csv.push_str(&format!("{},{t},{tint},{failure:?},,,\n", camera.name))
                    }
                }
            }
        }
    }
    // A new file only: never truncate or follow an existing name.
    use std::io::Write;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap_or_else(|e| panic!("{path} exists or cannot be created: {e}"))
        .write_all(csv.as_bytes())
        .unwrap();
}
