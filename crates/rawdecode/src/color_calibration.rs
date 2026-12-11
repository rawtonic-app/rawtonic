//! Camera colour matrix selection for the raw decode.
//!
//! Cameras are calibrated at two illuminants (usually Standard Light A and
//! D65). As the DNG specification (chapter 6, "Mapping Camera Color Space
//! to CIE XYZ Space") prescribes, the matrix used for a photograph is
//! interpolated between the two by inverse correlated colour temperature of
//! the white balance, found iteratively from the camera neutral.

use rawler::imgop::xyz::{FlatColorMatrix, Illuminant};
use std::collections::HashMap;

/// Correlated colour temperature of an EXIF/DNG calibration illuminant, as
/// the DNG SDK assigns them (`dng_camera_profile.cpp`).
fn illuminant_temperature(illuminant: Illuminant) -> Option<f64> {
    Some(match illuminant {
        Illuminant::A | Illuminant::Tungsten => 2850.0,
        Illuminant::IsoStudioTungsten => 3200.0,
        Illuminant::D50 => 5000.0,
        Illuminant::D55
        | Illuminant::Daylight
        | Illuminant::FineWeather
        | Illuminant::Flash
        | Illuminant::B => 5500.0,
        Illuminant::D65 | Illuminant::CloudyWeather | Illuminant::C => 6500.0,
        Illuminant::D75 | Illuminant::Shade => 7500.0,
        Illuminant::DaylightFluorescent => 6400.0,
        Illuminant::DaylightWhiteFluorescent => 5000.0,
        Illuminant::CoolWhiteFluorescent | Illuminant::Fluorescent => 4150.0,
        Illuminant::WhiteFluorescent => 3525.0,
        Illuminant::Unknown => return None,
    })
}

pub type Matrix3 = [[f64; 3]; 3];

/// Per-unit camera calibration (DNG CameraCalibration, diagonal: red,
/// green, blue gains) for the lower- and the higher-temperature calibration
/// illuminant; see `unit_calibration.rs`.
pub type CameraCalibration = [[f64; 3]; 2];

pub fn matrix3(flat: &FlatColorMatrix) -> Option<Matrix3> {
    (flat.len() == 9)
        .then(|| std::array::from_fn(|r| std::array::from_fn(|c| flat[r * 3 + c] as f64)))
}

pub fn invert(m: &Matrix3) -> Option<Matrix3> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 {
        return None;
    }
    let cof =
        |r0: usize, r1: usize, c0: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    Some([
        [
            cof(1, 2, 1, 2) / det,
            -cof(0, 2, 1, 2) / det,
            cof(0, 1, 1, 2) / det,
        ],
        [
            -cof(1, 2, 0, 2) / det,
            cof(0, 2, 0, 2) / det,
            -cof(0, 1, 0, 2) / det,
        ],
        [
            cof(1, 2, 0, 1) / det,
            -cof(0, 2, 0, 1) / det,
            cof(0, 1, 0, 1) / det,
        ],
    ])
}

/// The DNG SDK's NormalizeColorMatrix: scales a colour matrix so that its
/// largest response to D50 white is 1 (left alone within 1 %). Matrices of
/// different scale would otherwise not blend by the interpolation weight:
/// the Olympus SP570UZ's D65 matrix is stored ×250 (350 −63 −30 …).
pub fn normalize_color_matrix(m: Matrix3) -> Matrix3 {
    const D50: [f64; 3] = [0.9642, 1.0, 0.8249];
    let max = m
        .iter()
        .map(|row| row.iter().zip(D50).map(|(v, w)| v * w).sum::<f64>())
        .fold(f64::NEG_INFINITY, f64::max);
    if max.is_finite() && max > 0.0 && !(0.99..=1.01).contains(&max) {
        m.map(|row| row.map(|v| v / max))
    } else {
        m
    }
}

pub fn blend(a: &Matrix3, b: &Matrix3, weight_a: f64) -> Matrix3 {
    std::array::from_fn(|r| {
        std::array::from_fn(|c| a[r][c] * weight_a + b[r][c] * (1.0 - weight_a))
    })
}

/// McCamy's approximation, within a few kelvin of Robertson's method along
/// the daylight/Planckian locus between 2000 K and 10 000 K. The weight is
/// linear in inverse temperature, so that error is negligible here.
fn xy_to_temperature(x: f64, y: f64) -> f64 {
    let n = (x - 0.3320) / (0.1858 - y);
    (449.0 * n.powi(3) + 3525.0 * n.powi(2) + 6823.3 * n + 5520.33).clamp(1000.0, 50_000.0)
}

/// Matrix weight of the lower-temperature calibration, as in the DNG SDK.
fn low_temperature_weight(temperature: f64, low: f64, high: f64) -> f64 {
    if temperature <= low {
        1.0
    } else if temperature >= high {
        0.0
    } else {
        (1.0 / temperature - 1.0 / high) / (1.0 / low - 1.0 / high)
    }
}

/// Experiment hook for colour studies (CLI `export --calibration-weight` /
/// `--calibration-temperature`, never the app or a recipe): forces how the
/// two calibrations blend for rendering (colour matrix, DNG forward
/// matrices and camera calibrations, camera-profile matrices and tables).
/// Kelvin ↔ multiplier conversions keep the DNG rule, so a white balance
/// set in Kelvin stays the same white.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalibrationOverride {
    /// Weight of the lower-temperature calibration (outside 0–1
    /// extrapolates).
    LowWeight(f64),
    /// Blend as for a white balance of this temperature (K).
    Temperature(f64),
}

static CALIBRATION_OVERRIDE: std::sync::OnceLock<CalibrationOverride> = std::sync::OnceLock::new();

/// Sets the process-wide `CalibrationOverride` once; false when one was set.
pub fn set_calibration_override(value: CalibrationOverride) -> bool {
    CALIBRATION_OVERRIDE.set(value).is_ok()
}

/// The rendering weight of the lower-temperature calibration for a white
/// balance of `temperature`: the DNG rule unless `forced` says otherwise.
fn rendering_weight(
    temperature: f64,
    low: f64,
    high: f64,
    forced: Option<CalibrationOverride>,
) -> f64 {
    match forced {
        None => low_temperature_weight(temperature, low, high),
        Some(CalibrationOverride::LowWeight(weight)) => weight,
        Some(CalibrationOverride::Temperature(t)) => low_temperature_weight(t, low, high),
    }
}

/// Matrix, temperature and — when the search did not converge — the xy of
/// the white it settled on.
type WhiteSolution = (Matrix3, f64, Option<(f64, f64)>);

/// Interpolates the XYZ→camera matrix for the white balance whose camera
/// neutral is `neutral` (camera RGB of a grey, normalised to green).
/// Returns the matrix and the white-balance temperature it was solved for,
/// plus the white's xy when the iteration did not converge.
fn interpolate_xyz_to_camera(
    low: (f64, &Matrix3),
    high: (f64, &Matrix3),
    neutral: [f64; 3],
) -> Option<WhiteSolution> {
    interpolate_calibrated(low, high, None, neutral)
}

/// `blend` of the two matrices, then (DNG SDK `FindXYZtoCamera`) the
/// camera calibration blended by the same weight in front of them.
fn blend_calibrated(
    low: &Matrix3,
    high: &Matrix3,
    weight_low: f64,
    calibration: Option<&CameraCalibration>,
) -> Matrix3 {
    let mut matrix = blend(low, high, weight_low);
    if let Some([cal_low, cal_high]) = calibration {
        for (r, row) in matrix.iter_mut().enumerate() {
            let gain = cal_low[r] * weight_low + cal_high[r] * (1.0 - weight_low);
            row.iter_mut().for_each(|v| *v *= gain);
        }
    }
    matrix
}

fn interpolate_calibrated(
    low: (f64, &Matrix3),
    high: (f64, &Matrix3),
    calibration: Option<&CameraCalibration>,
    neutral: [f64; 3],
) -> Option<WhiteSolution> {
    let (low_temperature, low_matrix) = low;
    let (high_temperature, high_matrix) = high;
    // D50 start, as the DNG SDK.
    let mut temperature = 5000.0;
    let mut matrix = blend_calibrated(
        low_matrix,
        high_matrix,
        low_temperature_weight(temperature, low_temperature, high_temperature),
        calibration,
    );
    let mut xy = (0.3457, 0.3585);
    for pass in 0..30 {
        let camera_to_xyz = invert(&matrix)?;
        let xyz: [f64; 3] =
            std::array::from_fn(|r| (0..3).map(|c| camera_to_xyz[r][c] * neutral[c]).sum());
        let sum = xyz[0] + xyz[1] + xyz[2];
        if !(sum.is_finite() && sum > 0.0 && xyz[1] > 0.0) {
            return None;
        }
        let mut next_xy = (xyz[0] / sum, xyz[1] / sum);
        // Still not converged after 30 passes: most likely a two-value
        // oscillation, which the DNG SDK ends with the mean of the last two
        // estimates (Realme RMX1851: 4904 K / 1944 K).
        if pass == 29 {
            next_xy = ((xy.0 + next_xy.0) * 0.5, (xy.1 + next_xy.1) * 0.5);
        }
        xy = next_xy;
        let next = xy_to_temperature(next_xy.0, next_xy.1);
        matrix = blend_calibrated(
            low_matrix,
            high_matrix,
            low_temperature_weight(next, low_temperature, high_temperature),
            calibration,
        );
        let converged = (next - temperature).abs() < 0.5;
        temperature = next;
        if converged {
            return Some((matrix, temperature, None));
        }
    }
    Some((matrix, temperature, Some(xy)))
}

/// Weight of the lower-temperature calibration for a white balance whose
/// camera neutral is `neutral`, found as for the camera's matrices (DNG SDK
/// search); a camera profile's matrices and tables blend by it.
pub fn calibration_weight(
    low: (f64, &Matrix3),
    high: (f64, &Matrix3),
    neutral: [f64; 3],
) -> Option<f64> {
    let (low_matrix, high_matrix) = (
        normalize_color_matrix(*low.1),
        normalize_color_matrix(*high.1),
    );
    let (_, temperature, _) =
        interpolate_xyz_to_camera((low.0, &low_matrix), (high.0, &high_matrix), neutral)?;
    Some(rendering_weight(
        temperature,
        low.0,
        high.0,
        CALIBRATION_OVERRIDE.get().copied(),
    ))
}

/// Replaces a camera's calibration matrices by the single matrix for its
/// as-shot white balance. Profiles with one usable matrix, four-colour
/// matrices or no valid white balance keep the matrix closest to daylight.
pub fn select_color_matrix(
    color_matrix: &mut HashMap<Illuminant, FlatColorMatrix>,
    wb_coeffs: [f32; 4],
) {
    if let Some((matrix, temperature)) =
        interpolated_matrix(color_matrix, wb_coeffs, CALIBRATION_OVERRIDE.get().copied())
    {
        log::info!("Colour matrix interpolated for {temperature:.0} K");
        color_matrix.clear();
        color_matrix.insert(
            Illuminant::D65,
            matrix.iter().flatten().map(|v| *v as f32).collect(),
        );
        return;
    }
    if color_matrix.len() < 2 {
        return;
    }
    if let Some(best) = daylight_illuminant(color_matrix.keys().copied()) {
        color_matrix.retain(|illuminant, _| *illuminant == best);
    }
}

/// How the two calibrations of a profile mix for a white balance: the
/// lower- and higher-temperature illuminants and the weight of the lower.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CalibrationBlend {
    pub low: Illuminant,
    pub high: Illuminant,
    pub low_weight: f64,
}

/// The blend the DNG SDK uses for every per-illuminant profile part
/// (forward matrices, camera calibrations) at this white balance.
pub fn calibration_blend(
    color_matrix: &HashMap<Illuminant, FlatColorMatrix>,
    wb_coeffs: [f32; 4],
) -> Option<CalibrationBlend> {
    let (calibrations, neutral) = calibrations_and_neutral(color_matrix, wb_coeffs)?;
    let (low, high) = (calibrations.first()?, calibrations.last()?);
    let (_, temperature, _) =
        interpolate_xyz_to_camera((low.0, &low.2), (high.0, &high.2), neutral)?;
    Some(CalibrationBlend {
        low: low.1,
        high: high.1,
        low_weight: rendering_weight(
            temperature,
            low.0,
            high.0,
            CALIBRATION_OVERRIDE.get().copied(),
        ),
    })
}

/// The white-balance temperature the DNG search finds for these
/// calibrations and multipliers (the one the matrices blend for).
pub fn calibration_temperature(
    color_matrix: &HashMap<Illuminant, FlatColorMatrix>,
    wb_coeffs: [f32; 4],
) -> Option<f64> {
    interpolated_matrix(color_matrix, wb_coeffs, None).map(|(_, temperature)| temperature)
}

fn interpolated_matrix(
    color_matrix: &HashMap<Illuminant, FlatColorMatrix>,
    wb_coeffs: [f32; 4],
    forced: Option<CalibrationOverride>,
) -> Option<(Matrix3, f64)> {
    let (calibrations, neutral) = calibrations_and_neutral(color_matrix, wb_coeffs)?;
    let (low, high) = (calibrations.first()?, calibrations.last()?);
    let (matrix, temperature, _) =
        interpolate_xyz_to_camera((low.0, &low.2), (high.0, &high.2), neutral)?;
    match forced {
        None => Some((matrix, temperature)),
        Some(_) => {
            let weight = rendering_weight(temperature, low.0, high.0, forced);
            Some((blend(&low.2, &high.2, weight), temperature))
        }
    }
}

/// The white balance Camera Raw renders when the DNG SDK's search for the
/// as-shot white does not converge: it keeps the mean of the last two
/// estimates and derives the camera neutral back from that white, which
/// differs from the as-shot neutral (Realme RMX1851). `None` when the search
/// converges (the as-shot balance stands).
pub fn unconverged_white_balance(
    color_matrix: &HashMap<Illuminant, FlatColorMatrix>,
    wb_coeffs: [f32; 4],
) -> Option<[f32; 4]> {
    let (calibrations, neutral) = calibrations_and_neutral(color_matrix, wb_coeffs)?;
    let (low, high) = (calibrations.first()?, calibrations.last()?);
    let (matrix, _, xy) = interpolate_xyz_to_camera((low.0, &low.2), (high.0, &high.2), neutral)?;
    let (x, y) = xy?;
    let white = [x / y, 1.0, (1.0 - x - y) / y];
    let camera: [f64; 3] = std::array::from_fn(|r| (0..3).map(|c| matrix[r][c] * white[c]).sum());
    if !camera.iter().all(|v| v.is_finite() && *v > 0.0) {
        return None;
    }
    let green = wb_coeffs[1];
    Some([
        (camera[1] / camera[0]) as f32 * green,
        green,
        (camera[1] / camera[2]) as f32 * green,
        wb_coeffs[3],
    ])
}

/// Calibrations with known temperatures sorted by temperature, and the
/// camera neutral of the white balance; `None` for single-illuminant
/// profiles or unusable balances.
#[allow(clippy::type_complexity)]
fn calibrations_and_neutral(
    color_matrix: &HashMap<Illuminant, FlatColorMatrix>,
    wb_coeffs: [f32; 4],
) -> Option<(Vec<(f64, Illuminant, Matrix3)>, [f64; 3])> {
    let mut calibrations: Vec<(f64, Illuminant, Matrix3)> = color_matrix
        .iter()
        .filter_map(|(illuminant, flat)| {
            Some((
                illuminant_temperature(*illuminant)?,
                *illuminant,
                normalize_color_matrix(matrix3(flat)?),
            ))
        })
        .collect();
    // Deterministic order: rawler stores the matrices in a HashMap.
    calibrations.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let (low, high) = (calibrations.first()?, calibrations.last()?);
    if high.0 - low.0 < 1.0 {
        return None;
    }
    let wb: [f64; 3] = std::array::from_fn(|i| wb_coeffs[i] as f64);
    if wb.iter().any(|v| !v.is_finite() || *v <= 0.0) {
        return None;
    }
    let neutral = [wb[1] / wb[0], 1.0, wb[1] / wb[2]];
    Some((calibrations, neutral))
}

/// The illuminant closest to daylight (ties broken by enum order).
fn daylight_illuminant(illuminants: impl Iterator<Item = Illuminant>) -> Option<Illuminant> {
    let rank = |illuminant: &Illuminant| match illuminant {
        Illuminant::D65 => 0,
        Illuminant::D55 => 1,
        Illuminant::D75 => 2,
        Illuminant::D50 => 3,
        Illuminant::Daylight | Illuminant::FineWeather => 4,
        Illuminant::CloudyWeather | Illuminant::Shade | Illuminant::Flash => 5,
        Illuminant::C => 6,
        Illuminant::B => 7,
        Illuminant::Unknown => 8,
        Illuminant::DaylightFluorescent
        | Illuminant::DaylightWhiteFluorescent
        | Illuminant::CoolWhiteFluorescent
        | Illuminant::WhiteFluorescent
        | Illuminant::Fluorescent => 9,
        Illuminant::A | Illuminant::Tungsten | Illuminant::IsoStudioTungsten => 10,
    };
    illuminants.min_by_key(|illuminant| (rank(illuminant), *illuminant))
}

// ---------------------------------------------------------------------
// White balance in Kelvin and tint, as the DNG SDK (`dng_temperature`):
// Robertson's isotemperature lines in CIE 1960 uv, tint = offset along the
// line's normal × −3000.

/// Robertson's table: reciprocal megakelvin, u, v, isotherm slope.
const ROBERTSON: [[f64; 4]; 31] = [
    [0.0, 0.18006, 0.26352, -0.24341],
    [10.0, 0.18066, 0.26589, -0.25479],
    [20.0, 0.18133, 0.26846, -0.26876],
    [30.0, 0.18208, 0.27119, -0.28539],
    [40.0, 0.18293, 0.27407, -0.30470],
    [50.0, 0.18388, 0.27709, -0.32675],
    [60.0, 0.18494, 0.28021, -0.35156],
    [70.0, 0.18611, 0.28342, -0.37915],
    [80.0, 0.18740, 0.28668, -0.40955],
    [90.0, 0.18880, 0.28997, -0.44278],
    [100.0, 0.19032, 0.29326, -0.47888],
    [125.0, 0.19462, 0.30141, -0.58204],
    [150.0, 0.19962, 0.30921, -0.70471],
    [175.0, 0.20525, 0.31647, -0.84901],
    [200.0, 0.21142, 0.32312, -1.0182],
    [225.0, 0.21807, 0.32909, -1.2168],
    [250.0, 0.22511, 0.33439, -1.4512],
    [275.0, 0.23247, 0.33904, -1.7298],
    [300.0, 0.24010, 0.34308, -2.0637],
    [325.0, 0.24792, 0.34655, -2.4681],
    [350.0, 0.25591, 0.34951, -2.9641],
    [375.0, 0.26400, 0.35200, -3.5814],
    [400.0, 0.27218, 0.35407, -4.3633],
    [425.0, 0.28039, 0.35577, -5.3762],
    [450.0, 0.28863, 0.35714, -6.7262],
    [475.0, 0.29685, 0.35823, -8.5955],
    [500.0, 0.30505, 0.35907, -11.324],
    [525.0, 0.31320, 0.35968, -15.628],
    [550.0, 0.32129, 0.36011, -23.325],
    [575.0, 0.32931, 0.36038, -40.770],
    [600.0, 0.33724, 0.36051, -116.45],
];
const TINT_SCALE: f64 = -3000.0;

/// Temperature (K) and tint of a white given as CIE xy.
pub fn temperature_tint_from_xy(x: f64, y: f64) -> (f64, f64) {
    let denominator = 1.5 - x + 6.0 * y;
    let (u, v) = (2.0 * x / denominator, 3.0 * y / denominator);
    let (mut last_dt, mut last_du, mut last_dv) = (0.0, 0.0, 0.0);
    for index in 1..ROBERTSON.len() {
        let mut du: f64 = 1.0;
        let mut dv = ROBERTSON[index][3];
        let len = du.hypot(dv);
        du /= len;
        dv /= len;
        let uu = u - ROBERTSON[index][1];
        let vv = v - ROBERTSON[index][2];
        let mut dt = -uu * dv + vv * du;
        if dt <= 0.0 || index == ROBERTSON.len() - 1 {
            if dt > 0.0 {
                dt = 0.0;
            }
            dt = -dt;
            let f = if index == 1 { 0.0 } else { dt / (last_dt + dt) };
            let temperature =
                1.0e6 / (ROBERTSON[index - 1][0] * f + ROBERTSON[index][0] * (1.0 - f)).max(1e-6);
            let uu = u - (ROBERTSON[index - 1][1] * f + ROBERTSON[index][1] * (1.0 - f));
            let vv = v - (ROBERTSON[index - 1][2] * f + ROBERTSON[index][2] * (1.0 - f));
            let mut du = du * (1.0 - f) + last_du * f;
            let mut dv = dv * (1.0 - f) + last_dv * f;
            let len = du.hypot(dv);
            du /= len;
            dv /= len;
            return (temperature, (uu * du + vv * dv) * TINT_SCALE);
        }
        last_dt = dt;
        last_du = du;
        last_dv = dv;
    }
    (50_000.0, 0.0)
}

/// CIE xy of a white given as temperature (K) and tint.
pub fn xy_from_temperature_tint(temperature: f64, tint: f64) -> (f64, f64) {
    let r = 1.0e6 / temperature.clamp(1000.0, 1.0e6);
    let offset = tint / TINT_SCALE;
    for index in 0..ROBERTSON.len() - 1 {
        if r < ROBERTSON[index + 1][0] || index == ROBERTSON.len() - 2 {
            let f = (ROBERTSON[index + 1][0] - r) / (ROBERTSON[index + 1][0] - ROBERTSON[index][0]);
            let mut u = ROBERTSON[index][1] * f + ROBERTSON[index + 1][1] * (1.0 - f);
            let mut v = ROBERTSON[index][2] * f + ROBERTSON[index + 1][2] * (1.0 - f);
            let normal = |slope: f64| {
                let len = 1.0f64.hypot(slope);
                (1.0 / len, slope / len)
            };
            let (u1, v1) = normal(ROBERTSON[index][3]);
            let (u2, v2) = normal(ROBERTSON[index + 1][3]);
            let (mut u3, mut v3) = (u1 * f + u2 * (1.0 - f), v1 * f + v2 * (1.0 - f));
            let len = u3.hypot(v3);
            u3 /= len;
            v3 /= len;
            u += u3 * offset;
            v += v3 * offset;
            let d = u - 4.0 * v + 2.0;
            return (1.5 * u / d, v / d);
        }
    }
    (0.3127, 0.3290)
}

/// Temperature and tint of a camera's white balance (its multipliers), as
/// Camera Raw shows "As Shot": the white those multipliers balance.
pub fn white_balance_temperature(
    color_matrix: &HashMap<Illuminant, FlatColorMatrix>,
    calibration: Option<&CameraCalibration>,
    wb_coeffs: [f32; 4],
) -> Option<(f64, f64)> {
    white_balance_setting(color_matrix, calibration, wb_coeffs, WhiteLimits::Unlimited)
}

/// The Temp and Tint that `white_balance_multipliers` with `limits` turns
/// into these multipliers (the eyedropper: the setting that renders the
/// sampled colour neutral). With `WhiteLimits::DngSdk` the balanced white is
/// the one the limited adaptation reaches, so the setting is the white
/// asked for (`dng_color::requested_white`); within the limits both are
/// `white_balance_temperature`.
pub fn white_balance_setting(
    color_matrix: &HashMap<Illuminant, FlatColorMatrix>,
    calibration: Option<&CameraCalibration>,
    wb_coeffs: [f32; 4],
    limits: WhiteLimits,
) -> Option<(f64, f64)> {
    KelvinMatrices::camera(color_matrix)?.setting(calibration, wb_coeffs, limits)
}

/// The colour matrices that turn a Temp and Tint into white-balance
/// multipliers and back: a camera's two calibrations, or a camera
/// profile's one or two colour matrices (the DNG SDK solves a custom
/// balance with the matrices of the profile that renders it, WBLK2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KelvinMatrices {
    /// The lower- and higher-temperature matrix (XYZ → camera, normalised)
    /// with their illuminants' temperatures; one matrix is both.
    low: (f64, Matrix3),
    high: (f64, Matrix3),
}

/// The ends of the Temp and Tint sliders (Camera Raw's).
pub const TEMPERATURE_RANGE: (f64, f64) = (2000.0, 50_000.0);
pub const TINT_RANGE: (f64, f64) = (-150.0, 150.0);

impl KelvinMatrices {
    /// A camera's calibrations: two matrices at different temperatures.
    pub fn camera(color_matrix: &HashMap<Illuminant, FlatColorMatrix>) -> Option<Self> {
        let (calibrations, _) = calibrations_and_neutral(color_matrix, [1.0, 1.0, 1.0, 1.0])?;
        let (low, high) = (calibrations.first()?, calibrations.last()?);
        Some(Self {
            low: (low.0, low.2),
            high: (high.0, high.2),
        })
    }

    /// One colour matrix, used at every temperature.
    pub fn single(matrix: Matrix3) -> Option<Self> {
        let matrix = normalize_color_matrix(matrix);
        invert(&matrix)?;
        Some(Self {
            low: (5000.0, matrix),
            high: (5000.0, matrix),
        })
    }

    /// Two colour matrices with their illuminants' temperatures, blended by
    /// the white's temperature as a camera's are.
    pub fn pair(a: (f64, Matrix3), b: (f64, Matrix3)) -> Option<Self> {
        let (low, high) = if a.0 <= b.0 { (a, b) } else { (b, a) };
        if !(low.0 > 0.0 && high.0 - low.0 >= 1.0) {
            return None;
        }
        let (l, h) = (
            normalize_color_matrix(low.1),
            normalize_color_matrix(high.1),
        );
        invert(&l)?;
        invert(&h)?;
        Some(Self {
            low: (low.0, l),
            high: (high.0, h),
        })
    }

    /// `white_balance_setting` with these matrices.
    pub fn setting(
        &self,
        calibration: Option<&CameraCalibration>,
        wb_coeffs: [f32; 4],
        limits: WhiteLimits,
    ) -> Option<(f64, f64)> {
        let wb: [f64; 3] = std::array::from_fn(|i| wb_coeffs[i] as f64);
        if wb.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return None;
        }
        let neutral = [wb[1] / wb[0], 1.0, wb[1] / wb[2]];
        let (low, high) = (&self.low, &self.high);
        let (matrix, _, _) =
            interpolate_calibrated((low.0, &low.1), (high.0, &high.1), calibration, neutral)?;
        let camera_to_xyz = invert(&matrix)?;
        let mut xyz: [f64; 3] =
            std::array::from_fn(|r| (0..3).map(|c| camera_to_xyz[r][c] * neutral[c]).sum());
        if limits == WhiteLimits::DngSdk && xyz[1] > 0.0 {
            xyz = crate::dng_color::requested_white(xyz.map(|v| v / xyz[1]))?;
        }
        let sum = xyz[0] + xyz[1] + xyz[2];
        (sum > 0.0).then(|| temperature_tint_from_xy(xyz[0] / sum, xyz[1] / sum))
    }

    /// `setting` within the sliders' range (`TEMPERATURE_RANGE`,
    /// `TINT_RANGE`; the eyedropper). A setting beyond it becomes the one
    /// on the range's edge whose multipliers come closest to `wb_coeffs`
    /// (log red and blue gain), never further than clamping Temp and Tint
    /// each on its own: deep in the limited zone settings far apart render
    /// alike, so a picked neutral beyond the Tint end often has an in-range
    /// setting that keeps it neutral (WBLK1 r3: EOS R5 2550 K / +150 came
    /// back as 2512 K / +150, red 2 % off).
    pub fn setting_in_range(
        &self,
        calibration: Option<&CameraCalibration>,
        wb_coeffs: [f32; 4],
        limits: WhiteLimits,
    ) -> Option<(f64, f64)> {
        let (t, tint) = self.setting(calibration, wb_coeffs, limits)?;
        let inside = |v: f64, (low, high): (f64, f64)| (low..=high).contains(&v);
        if inside(t, TEMPERATURE_RANGE) && inside(tint, TINT_RANGE) {
            return Some((t, tint));
        }
        let error = |t: f64, tint: f64| {
            self.multipliers(calibration, t, tint, wb_coeffs[1], limits)
                .map_or(f64::INFINITY, |m| {
                    [0, 2]
                        .iter()
                        .map(|&c| (f64::from(m[c]) / f64::from(wb_coeffs[c])).ln().powi(2))
                        .sum()
                })
        };
        // The edge as one closed path: Temp in mired along the Tint ends,
        // Tint along the Temp ends.
        let (warm, cool) = (1e6 / TEMPERATURE_RANGE.0, 1e6 / TEMPERATURE_RANGE.1);
        let along_tint_end: fn(f64, f64) -> (f64, f64) = |mired, tint| (1e6 / mired, tint);
        let along_temp_end: fn(f64, f64) -> (f64, f64) = |tint, mired| (1e6 / mired, tint);
        let edges = [
            (along_tint_end, cool, warm, TINT_RANGE.1),
            (along_tint_end, cool, warm, TINT_RANGE.0),
            (along_temp_end, TINT_RANGE.0, TINT_RANGE.1, warm),
            (along_temp_end, TINT_RANGE.0, TINT_RANGE.1, cool),
        ];
        let clamped = (
            t.clamp(TEMPERATURE_RANGE.0, TEMPERATURE_RANGE.1),
            tint.clamp(TINT_RANGE.0, TINT_RANGE.1),
        );
        let mut best = (error(clamped.0, clamped.1), clamped);
        const STEPS: usize = 240;
        for (point, from, to, fixed) in edges {
            let at = |s: f64| point(s, fixed);
            let step = (to - from) / STEPS as f64;
            let mut best_i = 0;
            let mut best_e = f64::INFINITY;
            for i in 0..=STEPS {
                let (t, tint) = at(from + step * i as f64);
                let e = error(t, tint);
                if e < best_e {
                    (best_i, best_e) = (i, e);
                }
            }
            // Golden-section refinement around the best sample.
            let (mut a, mut b) = (
                from + step * (best_i as f64 - 1.0).max(0.0),
                from + step * (best_i as f64 + 1.0).min(STEPS as f64),
            );
            const PHI: f64 = 0.618_033_988_749_894_9;
            for _ in 0..60 {
                let (c, d) = (b - PHI * (b - a), a + PHI * (b - a));
                let (pc, pd) = (at(c), at(d));
                if error(pc.0, pc.1) < error(pd.0, pd.1) {
                    b = d;
                } else {
                    a = c;
                }
            }
            for s in [0.5 * (a + b), from + step * best_i as f64] {
                let (t, tint) = at(s);
                let e = error(t, tint);
                if e < best.0 {
                    best = (e, (t, tint));
                }
            }
        }
        let (t, tint) = best.1;
        Some((
            t.clamp(TEMPERATURE_RANGE.0, TEMPERATURE_RANGE.1),
            tint.clamp(TINT_RANGE.0, TINT_RANGE.1),
        ))
    }

    /// `white_balance_multipliers` with these matrices.
    pub fn multipliers(
        &self,
        calibration: Option<&CameraCalibration>,
        temperature: f64,
        tint: f64,
        green: f32,
        limits: WhiteLimits,
    ) -> Option<[f32; 4]> {
        let (low, high) = (&self.low, &self.high);
        let (mut x, mut y) = xy_from_temperature_tint(temperature, tint);
        let mut white = [x / y, 1.0, (1.0 - x - y) / y];
        if limits == WhiteLimits::DngSdk {
            // Balance on the white the limited adaptation reaches: the camera
            // value the DNG SDK renders as white. The decode renders its
            // neutral as white, so this keeps it on the SDK's render; its
            // matrices blend by that white's temperature as the decode's do.
            white = crate::dng_color::reached_white(white)?;
            let sum = white[0] + white[1] + white[2];
            (x, y) = (white[0] / sum, white[1] / sum);
        }
        let (t, _) = temperature_tint_from_xy(x, y);
        let matrix = blend_calibrated(
            &low.1,
            &high.1,
            low_temperature_weight(t, low.0, high.0),
            calibration,
        );
        let mut camera: [f64; 3] =
            std::array::from_fn(|r| (0..3).map(|c| matrix[r][c] * white[c]).sum());
        if limits == WhiteLimits::DngSdk {
            let largest = camera.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            if !(largest.is_finite() && largest > 0.0) {
                return None;
            }
            camera = camera.map(|v| (v / largest).clamp(0.001, 1.0));
        }
        if !camera.iter().all(|v| v.is_finite() && *v > 0.0) {
            return None;
        }
        let g = green as f64;
        Some([
            (camera[1] / camera[0] * g) as f32,
            green,
            (camera[1] / camera[2] * g) as f32,
            f32::NAN,
        ])
    }
}

/// How a white balance set in Kelvin and tint is solved (`renderVersion`
/// 23, engine `recipe_versions::RenderVersion::limited_white`).
///
/// Very warm whites with a strong magenta correction (2000 K with Tint
/// above about +10, warmer limits further out) lie where the linear camera
/// and cone models stop describing light: Bradford's sharpened short-wave
/// response, and further out the camera's own blue response, cross zero.
/// Unlimited, the white adaptation exploded there (green, black or blown
/// renders from about +25 at 2000 K) and a camera neutral at or below zero
/// dropped the balance (WBLK1, notes:
/// benchmark-results/wblk1-2026-11-29/REPORT.md).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WhiteLimits {
    /// As up to `renderVersion` 22 (saved edits keep their pixels).
    #[default]
    Unlimited,
    /// As the DNG SDK (`dng_color_spec::SetWhiteXY`, `MapWhiteMatrix`) and
    /// Camera Raw: the camera neutral stays within 0.001–1 of its largest
    /// channel and each cone gain of the white adaptation within 0.1–10,
    /// so the render follows Temp and Tint smoothly to the slider's ends
    /// and settles where the models end (`dng_color::bradford_limited`).
    DngSdk,
}

/// White-balance multipliers (green = `green`) for a temperature and tint:
/// the white's XYZ through the camera matrix interpolated at that
/// temperature gives the camera neutral (DNG SDK `NeutralToXY` inverse).
/// With `WhiteLimits::DngSdk` a neutral channel at or below 0.001 of the
/// largest is held there instead of giving no balance.
pub fn white_balance_multipliers(
    color_matrix: &HashMap<Illuminant, FlatColorMatrix>,
    calibration: Option<&CameraCalibration>,
    temperature: f64,
    tint: f64,
    green: f32,
    limits: WhiteLimits,
) -> Option<[f32; 4]> {
    KelvinMatrices::camera(color_matrix)?.multipliers(calibration, temperature, tint, green, limits)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Sony ILCE-7M3 calibrations (Adobe DNG Converter).
    const A: [f32; 9] = [
        0.8664, -0.4056, 0.0403, -0.4565, 1.2378, 0.2453, -0.0301, 0.0889, 0.7157,
    ];
    const D65: [f32; 9] = [
        0.7374, -0.2389, -0.0551, -0.5435, 1.3162, 0.2519, -0.1006, 0.1795, 0.6552,
    ];

    fn sony() -> HashMap<Illuminant, FlatColorMatrix> {
        HashMap::from([(Illuminant::A, A.to_vec()), (Illuminant::D65, D65.to_vec())])
    }

    /// White-balance multipliers that neutralise the given XYZ white.
    fn wb_for_white(matrix: &[f32; 9], xyz: [f64; 3]) -> [f32; 4] {
        let m = matrix3(&matrix.to_vec()).unwrap();
        let camera: [f64; 3] = std::array::from_fn(|r| (0..3).map(|c| m[r][c] * xyz[c]).sum());
        [
            (camera[1] / camera[0]) as f32,
            1.0,
            (camera[1] / camera[2]) as f32,
            f32::NAN,
        ]
    }

    #[test]
    fn forced_calibration_blend_replaces_only_the_weight() {
        // Daylight-ish balance: the DNG rule blends both matrices.
        let wb = wb_for_white(&D65, [0.9642, 1.0, 0.8249]);
        let (rule, t) = interpolated_matrix(&sony(), wb, None).unwrap();
        assert!((2850.0..6500.0).contains(&t), "{t}");
        let close = |a: &Matrix3, b: &Matrix3| {
            a.iter()
                .flatten()
                .zip(b.iter().flatten())
                .all(|(x, y)| (x - y).abs() < 1e-9)
        };
        // Forcing the temperature the search found changes nothing.
        let (same, _) =
            interpolated_matrix(&sony(), wb, Some(CalibrationOverride::Temperature(t))).unwrap();
        assert!(close(&same, &rule));
        // Weight 1 is the A matrix, 0 the D65 one, whatever the balance.
        let a = normalize_color_matrix(matrix3(&A.to_vec()).unwrap());
        let d65 = normalize_color_matrix(matrix3(&D65.to_vec()).unwrap());
        let (low, t_low) =
            interpolated_matrix(&sony(), wb, Some(CalibrationOverride::LowWeight(1.0))).unwrap();
        assert!(close(&low, &a));
        assert_eq!(t_low, t, "the reported temperature stays the search's");
        let (high, _) =
            interpolated_matrix(&sony(), wb, Some(CalibrationOverride::LowWeight(0.0))).unwrap();
        assert!(close(&high, &d65));
        let (warm, _) =
            interpolated_matrix(&sony(), wb, Some(CalibrationOverride::Temperature(2000.0)))
                .unwrap();
        assert!(close(&warm, &a));
    }

    #[test]
    fn unit_calibration_gives_camera_raws_kelvin_readout() {
        // A public ILCE-7M3 frame: camera multipliers from SR2 0x7313
        // (2340 / 1024 / 1664) and Adobe DNG Converter's CameraCalibration
        // (red 1.0476, blue 0.9106). Camera Raw shows 5450 K / +6; the
        // converter's DNG computes to 5439 K / +6.
        let wb = [2340.0 / 1024.0, 1.0, 1664.0 / 1024.0, f32::NAN];
        let (t, tint) = white_balance_temperature(&sony(), None, wb).unwrap();
        assert!(
            (t - 4909.0).abs() < 15.0 && (tint - 12.0).abs() < 1.0,
            "{t} {tint}"
        );
        let calibration = [[1.0476, 1.0, 0.9106]; 2];
        let (t, tint) = white_balance_temperature(&sony(), Some(&calibration), wb).unwrap();
        assert!(
            (t - 5439.0).abs() < 15.0 && (tint - 6.0).abs() < 1.0,
            "{t} {tint}"
        );
        // The inverse maps back to the camera's multipliers.
        let m = white_balance_multipliers(
            &sony(),
            Some(&calibration),
            t,
            tint,
            1.0,
            WhiteLimits::Unlimited,
        )
        .unwrap();
        assert!(
            (m[0] - wb[0]).abs() < 2e-3 && (m[2] - wb[2]).abs() < 2e-3,
            "{m:?}"
        );
    }

    #[test]
    fn calibration_whites_select_their_own_matrix() {
        // White points of illuminant A and D65 (Y = 1).
        let a_white = [1.09850, 1.0, 0.35585];
        let d65_white = [0.95047, 1.0, 1.08883];

        let mut tungsten = sony();
        select_color_matrix(&mut tungsten, wb_for_white(&A, a_white));
        let picked = &tungsten[&Illuminant::D65];
        for (got, want) in picked.iter().zip(A) {
            assert!((got - want).abs() < 2e-3, "{picked:?}");
        }

        let mut daylight = sony();
        select_color_matrix(&mut daylight, wb_for_white(&D65, d65_white));
        let picked = &daylight[&Illuminant::D65];
        for (got, want) in picked.iter().zip(D65) {
            assert!((got - want).abs() < 2e-3, "{picked:?}");
        }
    }

    #[test]
    fn daylight_white_balance_blends_mostly_d65() {
        let d55_white = [0.95682, 1.0, 0.92149];
        let mut matrices = sony();
        let wb = wb_for_white(&D65, d55_white);
        let (_, temperature) = interpolated_matrix(&matrices, wb, None).unwrap();
        assert!((5200.0..5900.0).contains(&temperature), "{temperature}");
        select_color_matrix(&mut matrices, wb);
        assert_eq!(matrices.len(), 1);
        let weight = low_temperature_weight(temperature, 2850.0, 6500.0);
        assert!((0.05..0.25).contains(&weight), "{weight}");
    }

    #[test]
    fn oscillating_white_search_ends_on_the_mean_like_the_dng_sdk() {
        // Realme RMX1851: D55 and A matrices whose white search alternates
        // between about 4900 K and 1950 K.
        let d55 = [
            0.3515625, -0.09375, -0.0625, -0.328125, 1.3125, 0.0, -0.140625, 0.4765625, 0.5546875,
        ];
        let a = [
            0.890625, -0.2265625, -0.1640625, -0.328125, 1.3125, 0.0, -0.1015625, 0.328125,
            0.3828125,
        ];
        let matrices =
            HashMap::from([(Illuminant::D55, d55.to_vec()), (Illuminant::A, a.to_vec())]);
        // As-shot neutral 0.4990 1 0.5342.
        let wb = [1.0 / 0.4990234, 1.0, 1.0 / 0.5341797, f32::NAN];
        let (_, temperature) = interpolated_matrix(&matrices, wb, None).unwrap();
        assert!((2750.0..3050.0).contains(&temperature), "{temperature}");
        let balanced = unconverged_white_balance(&matrices, wb).unwrap();
        // The derived neutral is bluer than the as-shot one.
        assert!(balanced[2] / balanced[0] > wb[2] / wb[0], "{balanced:?}");
        // A converging search keeps the as-shot balance.
        let sony_wb = wb_for_white(&D65, [0.95682, 1.0, 0.92149]);
        assert!(unconverged_white_balance(&sony(), sony_wb).is_none());
    }

    #[test]
    fn matrices_are_normalised_before_blending() {
        let scaled: Matrix3 = matrix3(&D65.to_vec())
            .unwrap()
            .map(|row| row.map(|v| v * 250.0));
        let normal = normalize_color_matrix(matrix3(&D65.to_vec()).unwrap());
        let rescaled = normalize_color_matrix(scaled);
        // Within the SDK's 1 % band the unscaled matrix is kept as it is.
        for (a, b) in normal.iter().flatten().zip(rescaled.iter().flatten()) {
            assert!((a - b).abs() <= 0.011 * a.abs().max(0.01), "{a} {b}");
        }
        // A ×250 D65 matrix and the A matrix blend like the unscaled pair.
        let flat_scaled: Vec<f32> = D65.iter().map(|v| v * 250.0).collect();
        let wb = wb_for_white(&D65, [0.95682, 1.0, 0.92149]);
        let plain = interpolated_matrix(&sony(), wb, None).unwrap().1;
        let big = HashMap::from([(Illuminant::A, A.to_vec()), (Illuminant::D65, flat_scaled)]);
        let scaled_t = interpolated_matrix(&big, wb, None).unwrap().1;
        assert!((plain - scaled_t).abs() < 1.0, "{plain} {scaled_t}");
    }

    #[test]
    fn missing_white_balance_keeps_daylight_matrix() {
        let mut matrices = sony();
        select_color_matrix(&mut matrices, [f32::NAN; 4]);
        assert_eq!(matrices.len(), 1);
        assert_eq!(matrices[&Illuminant::D65], D65.to_vec());
    }

    #[test]
    fn daylight_illuminant_prefers_d65_then_d50() {
        use Illuminant::{A, D50, D65, Tungsten};
        assert_eq!(daylight_illuminant([A, D65].into_iter()), Some(D65));
        assert_eq!(daylight_illuminant([A, D50].into_iter()), Some(D50));
        assert_eq!(daylight_illuminant([D50, A].into_iter()), Some(D50));
        // Equal rank: the enum order decides, whatever the map order.
        assert_eq!(
            daylight_illuminant([A, Tungsten].into_iter()),
            Some(Tungsten)
        );
        assert_eq!(
            daylight_illuminant([Tungsten, A].into_iter()),
            Some(Tungsten)
        );
        assert_eq!(daylight_illuminant(std::iter::empty()), None);
    }

    #[test]
    fn kelvin_and_tint_round_trip_like_the_dng_sdk() {
        for (t, tint) in [
            (2850.0, 0.0),
            (5500.0, 10.0),
            (6500.0, -20.0),
            (7500.0, 35.0),
            (3800.0, 21.0),
        ] {
            let (x, y) = xy_from_temperature_tint(t, tint);
            let (t2, tint2) = temperature_tint_from_xy(x, y);
            assert!((t2 - t).abs() / t < 0.002, "{t} -> {t2}");
            assert!((tint2 - tint).abs() < 0.5, "{tint} -> {tint2}");
        }
        // D65 lies near 6500 K with a small green-magenta offset.
        let (t, tint) = temperature_tint_from_xy(0.3127, 0.3290);
        assert!((6400.0..6600.0).contains(&t), "{t}");
        assert!(tint.abs() < 15.0, "{tint}");
    }

    #[test]
    fn multipliers_follow_the_temperature() {
        let matrices = sony();
        let warm =
            white_balance_multipliers(&matrices, None, 3000.0, 0.0, 1.0, WhiteLimits::Unlimited)
                .unwrap();
        let cool =
            white_balance_multipliers(&matrices, None, 7500.0, 0.0, 1.0, WhiteLimits::Unlimited)
                .unwrap();
        // A warm light needs less red gain and more blue gain.
        assert!(warm[0] < cool[0] && warm[2] > cool[2]);
        // As-shot readout round-trips.
        let (t, tint) = white_balance_temperature(&matrices, None, cool).unwrap();
        assert!((t - 7500.0).abs() < 60.0, "{t}");
        assert!(tint.abs() < 2.0, "{tint}");
    }

    /// The eyedropper's inverse undoes the limited solve: a colour balanced
    /// by a Temp/Tint gives that Temp/Tint back, also beyond the limits
    /// (review WBLK1 r1: 2000 K / +20 came back as about 2009 K / +16).
    #[test]
    fn a_limited_kelvin_balance_survives_the_eyedropper_round_trip() {
        let calibration = [[1.0476, 1.0, 0.9106], [1.0476, 1.0, 0.9106]];
        for (t, tint) in [
            (2000.0, 0.0),
            (2000.0, 20.0),
            (2000.0, 28.0),
            (2000.0, 60.0),
            (2500.0, 60.0),
            (3000.0, 150.0),
            (5000.0, -20.0),
            (12_000.0, -60.0),
        ] {
            let wb = white_balance_multipliers(
                &sony(),
                Some(&calibration),
                t,
                tint,
                1.0,
                WhiteLimits::DngSdk,
            )
            .unwrap();
            let (back, back_tint) =
                white_balance_setting(&sony(), Some(&calibration), wb, WhiteLimits::DngSdk)
                    .unwrap();
            // The picked setting balances the patch as the original did.
            let again = white_balance_multipliers(
                &sony(),
                Some(&calibration),
                back,
                back_tint,
                1.0,
                WhiteLimits::DngSdk,
            )
            .unwrap();
            for c in [0, 2] {
                assert!(
                    (again[c] / wb[c] - 1.0).abs() < 2e-3,
                    "{t} K / {tint}: {back:.1} K / {back_tint:.2} balances {again:?}, not {wb:?}"
                );
            }
            // Where the limit has not settled, the setting itself comes back;
            // deep in it (3000 K / +150) settings far apart render alike.
            if tint.abs() <= 60.0 {
                assert!(
                    (back - t).abs() < 2.0 && (back_tint - tint).abs() < 0.2,
                    "{t} K / {tint} came back as {back:.1} K / {back_tint:.2}"
                );
            }
        }
    }

    // Canon EOS R5 calibrations (the decoder's data).
    const R5_A: [f32; 9] = [
        1.16, -0.6048, 0.0405, -0.3331, 1.0643, 0.3113, -0.0007, 0.0513, 0.6109,
    ];
    const R5_D65: [f32; 9] = [
        0.9766, -0.2953, -0.1254, -0.4276, 1.2116, 0.2433, -0.0437, 0.1336, 0.5131,
    ];

    fn r5() -> HashMap<Illuminant, FlatColorMatrix> {
        HashMap::from([
            (Illuminant::A, R5_A.to_vec()),
            (Illuminant::D65, R5_D65.to_vec()),
        ])
    }

    /// Largest red or blue multiplier ratio away from 1.
    fn multiplier_error(a: [f32; 4], b: [f32; 4]) -> f64 {
        [0, 2]
            .iter()
            .map(|&c| (f64::from(a[c]) / f64::from(b[c]) - 1.0).abs())
            .fold(0.0, f64::max)
    }

    /// The eyedropper at the sliders' ends: a colour balanced by a setting
    /// on or near the range's edge comes back as an in-range setting that
    /// balances it as well, Temp and Tint limited together (WBLK1 r3: EOS
    /// R5 2550 K / +150 came back as 2512 K / +150, red 2 % off, when each
    /// was clamped on its own).
    #[test]
    fn the_eyedropper_keeps_a_neutral_at_the_slider_ends() {
        for matrices in [r5(), sony()] {
            let kelvin = KelvinMatrices::camera(&matrices).unwrap();
            for (t, tint) in [
                (2000.0, 150.0),
                (2550.0, 150.0),
                (3000.0, 150.0),
                (2000.0, -150.0),
                (2000.0, 100.0),
                (50_000.0, 150.0),
                (50_000.0, -150.0),
                (12_000.0, 150.0),
            ] {
                let wb = kelvin
                    .multipliers(None, t, tint, 1.0, WhiteLimits::DngSdk)
                    .unwrap();
                let (pt, ptint) = kelvin
                    .setting_in_range(None, wb, WhiteLimits::DngSdk)
                    .unwrap();
                assert!(
                    (TEMPERATURE_RANGE.0..=TEMPERATURE_RANGE.1).contains(&pt)
                        && (TINT_RANGE.0..=TINT_RANGE.1).contains(&ptint),
                    "{t} K / {tint}: {pt} / {ptint}"
                );
                let again = kelvin
                    .multipliers(None, pt, ptint, 1.0, WhiteLimits::DngSdk)
                    .unwrap();
                // The separate clamp of each slider, as before.
                let (st, stint) = kelvin.setting(None, wb, WhiteLimits::DngSdk).unwrap();
                let separate = kelvin
                    .multipliers(
                        None,
                        st.clamp(TEMPERATURE_RANGE.0, TEMPERATURE_RANGE.1),
                        stint.clamp(TINT_RANGE.0, TINT_RANGE.1),
                        1.0,
                        WhiteLimits::DngSdk,
                    )
                    .unwrap();
                println!(
                    "{t} K / {tint:+}: inverse {st:.0} / {stint:+.1}, separate clamp error {:.4}, joint {pt:.0} / {ptint:+.1} error {:.4}",
                    multiplier_error(separate, wb),
                    multiplier_error(again, wb)
                );
                assert!(
                    multiplier_error(again, wb) < 2e-3,
                    "{t} K / {tint}: {pt:.1} K / {ptint:.2} balances {again:?}, not {wb:?}"
                );
                assert!(log_error(again, wb) <= log_error(separate, wb) + 1e-12);
            }
        }
    }

    /// Squared log red and blue multiplier ratios (`setting_in_range`'s
    /// measure of how far a setting is from balancing a pick).
    fn log_error(a: [f32; 4], b: [f32; 4]) -> f64 {
        [0, 2]
            .iter()
            .map(|&c| (f64::from(a[c]) / f64::from(b[c])).ln().powi(2))
            .sum()
    }

    /// A pick beyond what the range reaches lands on the edge setting
    /// closest to it, never worse than clamping each slider.
    #[test]
    fn a_pick_beyond_the_range_takes_the_closest_edge_setting() {
        let kelvin = KelvinMatrices::camera(&r5()).unwrap();
        // A very green neutral (beyond Tint −150) and a very warm one.
        for (t, tint) in [(5000.0, -150.0), (2000.0, 0.0)] {
            let mut wb = kelvin
                .multipliers(None, t, tint, 1.0, WhiteLimits::DngSdk)
                .unwrap();
            if tint < 0.0 {
                wb[0] *= 0.8;
                wb[2] *= 0.8;
            } else {
                wb[0] *= 0.7;
                wb[2] *= 1.6;
            }
            let (pt, ptint) = kelvin
                .setting_in_range(None, wb, WhiteLimits::DngSdk)
                .unwrap();
            let (st, stint) = kelvin.setting(None, wb, WhiteLimits::DngSdk).unwrap();
            let at = |t: f64, tint: f64| {
                log_error(
                    kelvin
                        .multipliers(None, t, tint, 1.0, WhiteLimits::DngSdk)
                        .unwrap(),
                    wb,
                )
            };
            let separate = at(
                st.clamp(TEMPERATURE_RANGE.0, TEMPERATURE_RANGE.1),
                stint.clamp(TINT_RANGE.0, TINT_RANGE.1),
            );
            assert!(at(pt, ptint) <= separate + 1e-9, "{pt} {ptint}");
            assert!(
                pt == TEMPERATURE_RANGE.0
                    || pt == TEMPERATURE_RANGE.1
                    || ptint == TINT_RANGE.0
                    || ptint == TINT_RANGE.1,
                "{pt} {ptint}"
            );
        }
    }

    /// One colour matrix (a single-illuminant camera profile) solves Kelvin
    /// at every temperature with that matrix, and the inverse round-trips.
    #[test]
    fn a_single_matrix_solves_kelvin_and_back() {
        let m = matrix3(&R5_D65.to_vec()).unwrap();
        let single = KelvinMatrices::single(m).unwrap();
        for limits in [WhiteLimits::Unlimited, WhiteLimits::DngSdk] {
            for (t, tint) in [
                (2000.0, 0.0),
                (3200.0, 10.0),
                (5500.0, -5.0),
                (9000.0, 20.0),
            ] {
                let wb = single.multipliers(None, t, tint, 1.0, limits).unwrap();
                // The neutral is the white through that one matrix.
                let (x, y) = xy_from_temperature_tint(t, tint);
                let white = [x / y, 1.0, (1.0 - x - y) / y];
                let n = normalize_color_matrix(m);
                let camera: [f64; 3] =
                    std::array::from_fn(|r| (0..3).map(|c| n[r][c] * white[c]).sum());
                assert!(
                    (f64::from(wb[0]) - camera[1] / camera[0]).abs() < 1e-4
                        && (f64::from(wb[2]) - camera[1] / camera[2]).abs() < 1e-4,
                    "{t} {tint}: {wb:?}"
                );
                let (back, back_tint) = single.setting(None, wb, limits).unwrap();
                assert!(
                    (back - t).abs() / t < 1e-3 && (back_tint - tint).abs() < 0.1,
                    "{t} K / {tint} came back as {back} / {back_tint}"
                );
            }
        }
        // Warm and magenta beyond the limits (review WBLK2 r1: the As Shot
        // readout inverted unlimited and read 2563 K / +47 for 2500 K / +65):
        // the inverse with the solve's limits gives the setting back.
        let wb = single
            .multipliers(None, 2500.0, 65.0, 1.0, WhiteLimits::DngSdk)
            .unwrap();
        let (back, back_tint) = single.setting(None, wb, WhiteLimits::DngSdk).unwrap();
        assert!(
            (back - 2500.0).abs() < 3.0 && (back_tint - 65.0).abs() < 0.3,
            "{back} / {back_tint}"
        );
        // The camera's own pair through `KelvinMatrices` is the camera solve.
        let pair =
            KelvinMatrices::pair((2850.0, matrix3(&R5_A.to_vec()).unwrap()), (6500.0, m)).unwrap();
        for (t, tint) in [(2000.0, 30.0), (4000.0, 0.0), (7000.0, -20.0)] {
            let (a, b) = (
                pair.multipliers(None, t, tint, 1.0, WhiteLimits::DngSdk)
                    .unwrap(),
                white_balance_multipliers(&r5(), None, t, tint, 1.0, WhiteLimits::DngSdk).unwrap(),
            );
            assert_eq!(a[..3], b[..3]);
        }
    }
}
