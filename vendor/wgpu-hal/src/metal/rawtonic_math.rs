// Rawtonic patch (RAWTONIC_PATCH.md, part 3): Metal compiles every shader
// that naga translates in relaxed math mode instead of fast math (BUG46E).
//
// Fast math lets the compiler assume no value is NaN or infinite. Measured
// on an M4 Pro, it then folds `x / x` to 1 and `x - x` to 0 even where `x`
// is 0 or infinite at run time, and `max`, `min` and `clamp` with a NaN
// operand have no defined result. Whether a 0 / 0 reaches a pixel as NaN
// (black in an 8-bit frame) or as a harmless number thus depends on how the
// compiler arranged the code, which can differ between GPU families
// (problem reports of black blocks from one 8 GB M1 Mac only, BUG46).
// Relaxed keeps fast math's other freedoms but, as Apple documents it,
// preserves NaN and infinity; on the M4 Pro `0 / 0` then stayed NaN and
// `clamp(0 / 0, 0, 1)` was 0. Not verified on an M1.
//
// Safe math (no fast-math freedom at all) cost 22 to 115 % more time per
// preview frame on the M4 Pro (median 63 %); relaxed about 1.5 % (notes
// `benchmark-results/bug46e-2026-12-18`).

use objc2::available;
use objc2_metal::{MTLCompileOptions, MTLMathMode};

/// Sets relaxed math on `options`. `mathMode` exists from macOS 15 and
/// iOS 18; earlier systems keep fast math (their only other choice,
/// `fastMathEnabled = NO`, is safe math and too slow).
pub(super) fn relax(options: &MTLCompileOptions) {
    if available!(macos = 15.0, ios = 18.0, tvos = 18.0, visionos = 2.0) {
        options.setMathMode(MTLMathMode::Relaxed);
    }
}
