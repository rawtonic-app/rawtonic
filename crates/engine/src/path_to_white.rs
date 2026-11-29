//! Path to white (`renderVersion` 25, `PATH_TO_WHITE_RENDER_VERSION`): in
//! the neutral RAW look, bright saturated warm colours bend towards yellow
//! on their way to white instead of fading to white at a constant hue.
//!
//! The look's RGB tone curve sets the largest and smallest channel of the
//! (ProPhoto) colour and keeps the middle channel's relative position, which
//! holds hue: a bright orange then loses chroma at CIELAB h ≈ 45–50° and
//! reads salmon or pink (VAUD1 class F2, notes:
//! benchmark-results/vaud1-2026-11-28). Film and per-channel curves instead
//! let green catch up with a red that is already near its top, so orange
//! light runs orange → yellow → white. From this version the shader
//! (`camera_raw_tonemap`, `PATH_TO_WHITE`) raises the middle channel's
//! position towards the largest, only where
//!
//! - red is the largest channel and green the middle one (warm colours from
//!   red-orange to yellow): blue is never raised, so reds never turn
//!   towards magenta;
//! - green already lies some way towards red (fades in from 0.15 to 0.35
//!   of the way from the smallest channel): pure reds such as a red LED keep
//!   their hue when brightened (the per-channel curve's red → orange twist,
//!   and the artefact gate's red-LED edges, ARTG1);
//! - the largest channel is in the curve's top (from 0.7 of white, linear),
//!   fully at white;
//! - the scene colour is saturated (fades in from 0.175 to 0.7 of the
//!   largest channel), so greys and near-neutral colours stay as they were.
//!
//! At most 0.5 of the remaining distance to the largest channel. One rule
//! for every photo, chosen by Rawtonic on VAUD1's F2 photos (ten photos, six
//! makers) against our own Camera Raw renders and checked on CORP1's 65
//! validation photos (mean ΔE00 to Camera Raw on any photo: whole frame at
//! most +0.001, greys +0.003, skin-tone range +0.051) and the artefact
//! gate (notes: benchmark-results/ptw1-2026-11-29). Only new edits of the neutral RAW
//! look; a recipe made before keeps its colour.

/// The render version from which the neutral RAW look's bright warm
/// colours bend towards yellow on their way to white.
pub const PATH_TO_WHITE_RENDER_VERSION: u64 = 25;

/// `profile_curve[15][1]` of a recipe with the base colour table and the
/// path to white (1 = the base colour table alone).
pub const FLAG: f32 = 2.0;
