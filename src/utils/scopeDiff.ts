import type { VectorscopeTarget } from '../components/ui/AppProperties';
import { VECTOR_CENTER, type ScopeSample } from './scopeSamples';
import { hsl } from './samplePoints';

/** Primary/secondary hue directions named beside a signed hue difference (VSC2). */
export type HueDirection = 'red' | 'orange' | 'yellow' | 'green' | 'cyan' | 'blue' | 'magenta';

/** Minimum vectorscope radius (scope pixels at 1×, ~1 % of scale) below which
 * a sample is treated as neutral and carries no hue difference or skin-line
 * distance. */
export const MIN_HUE_CHROMA = 2.0;

/** Maximum angular distance from the skin line (degrees) for which a single
 * edit point shows its distance from the skin line. */
export const SKIN_LINE_MAX_DEGREES = 45;

/** Default Rec.709 / sRGB hue landmarks (degrees counter-clockwise from +Cb),
 * used when a scope update has not provided space-specific targets yet. */
const DEFAULT_LANDMARKS: readonly { name: HueDirection; degrees: number }[] = [
  { name: 'magenta', degrees: 60.7 },
  { name: 'red', degrees: 102.9 },
  { name: 'orange', degrees: 135.0 },
  { name: 'yellow', degrees: 167.1 },
  { name: 'green', degrees: 240.7 },
  { name: 'cyan', degrees: 282.9 },
  { name: 'blue', degrees: 347.1 }
];

const TARGET_TO_DIRECTION: Record<string, HueDirection> = {
  R: 'red',
  Yl: 'yellow',
  G: 'green',
  Cy: 'cyan',
  B: 'blue',
  Mg: 'magenta'
};

/** Vectorscope hue angle (0–360°, counter-clockwise from +Cb) and chroma radius
 * (scope pixels at 1×) of a 1× vectorscope coordinate. */
export function vectorHueDegrees([x, y]: readonly [number, number]): { degrees: number; chroma: number } {
  const cb = x - VECTOR_CENTER;
  const cr = VECTOR_CENTER - y;
  const chroma = Math.hypot(cb, cr);
  const degrees = ((Math.atan2(cr, cb) * 180) / Math.PI + 360) % 360;
  return { degrees, chroma };
}

/** Shortest signed angle `toDeg - fromDeg` in (-180°, +180°]. */
export function signedAngleDiff(fromDeg: number, toDeg: number): number {
  const raw = ((((toDeg - fromDeg) % 360) + 540) % 360) - 180;
  return raw === -180 ? 180 : raw;
}

/** Hue landmarks in the shown output colour space (the six 100 % vectorscope
 * targets plus orange midway between red and yellow), falling back to Rec.709. */
export function hueLandmarks(targets?: readonly VectorscopeTarget[]): { name: HueDirection; degrees: number }[] {
  if (!targets?.length) return [...DEFAULT_LANDMARKS];
  const byName = new Map<HueDirection, number>();
  for (const t of targets) {
    if (t.percent !== 100) continue;
    const dir = TARGET_TO_DIRECTION[t.name];
    if (dir) byName.set(dir, vectorHueDegrees([t.x, t.y]).degrees);
  }
  const red = byName.get('red');
  const yellow = byName.get('yellow');
  if (byName.size < 6 || red === undefined || yellow === undefined) return [...DEFAULT_LANDMARKS];
  const ccwToYellow = (yellow - red + 360) % 360;
  byName.set('orange', (red + ccwToYellow / 2) % 360);
  return Array.from(byName, ([name, degrees]) => ({ name, degrees }));
}

/** The primary or secondary colour `fromDeg + deltaDeg` moves toward relative
 * to `fromDeg`. Returns `null` when the move rounds to 0°. */
export function hueDirection(
  fromDeg: number,
  deltaDeg: number,
  targets?: readonly VectorscopeTarget[]
): HueDirection | null {
  if (Math.abs(deltaDeg) < 0.5) return null;
  const landmarks = hueLandmarks(targets);
  const mid = (fromDeg + deltaDeg * 0.5 + 360) % 360;
  const forward = deltaDeg > 0;
  let best: HueDirection | null = null;
  let bestDist = Infinity;
  for (const mark of landmarks) {
    const dist = forward ? (mark.degrees - mid + 360) % 360 : (mid - mark.degrees + 360) % 360;
    // Strictly ahead along the movement direction (skip landmarks right on mid).
    const ahead = dist < 1e-6 ? 360 : dist;
    if (ahead < bestDist) {
      bestDist = ahead;
      best = mark.name;
    }
  }
  return best;
}

/** Signed difference `edit − reference` between an edit sample point and a
 * reference sample point (`×`). */
export interface SampleDifference {
  /** Signed luma difference in points (0–100 scale, matching `Y`). */
  deltaLuma: number;
  /** Signed HSL saturation difference in points (0–100 scale, matching `S`). */
  deltaSaturation: number;
  /** Signed vectorscope hue difference in degrees (-180..+180], null if either sample is neutral. */
  deltaHue: number | null;
  /** Colour direction of `deltaHue` ('toward orange', etc.), null if neutral or 0°. */
  direction: HueDirection | null;
}

/** Computes the signed difference `edit − reference`. */
export function sampleDifference(
  edit: ScopeSample,
  reference: ScopeSample,
  targets?: readonly VectorscopeTarget[]
): SampleDifference {
  const deltaLuma = ((edit.luma - reference.luma) / 255) * 100;
  const deltaSaturation = hsl(edit.srgb)[1] - hsl(reference.srgb)[1];
  const editHue = vectorHueDegrees(edit.vector);
  const refHue = vectorHueDegrees(reference.vector);
  if (editHue.chroma < MIN_HUE_CHROMA || refHue.chroma < MIN_HUE_CHROMA) {
    return { deltaLuma, deltaSaturation, deltaHue: null, direction: null };
  }
  const deltaHue = signedAngleDiff(refHue.degrees, editHue.degrees);
  const direction = hueDirection(refHue.degrees, deltaHue, targets);
  return { deltaLuma, deltaSaturation, deltaHue, direction };
}

/** Distance of a single edit point from the vectorscope's skin line when
 * within `SKIN_LINE_MAX_DEGREES` (45°). */
export interface SkinLineDistance {
  /** Signed `editHue − skinLineDegrees` in [-45°, +45°]. */
  deltaDegrees: number;
  /** Colour direction away from the skin line, null when on the line (0°). */
  direction: HueDirection | null;
}

/** Distance of `sample` from `skinLineDegrees` when non-neutral and within 45°;
 * otherwise `null`. */
export function skinLineDistance(
  sample: ScopeSample,
  skinLineDegrees: number,
  targets?: readonly VectorscopeTarget[]
): SkinLineDistance | null {
  const { degrees, chroma } = vectorHueDegrees(sample.vector);
  if (chroma < MIN_HUE_CHROMA) return null;
  const deltaDegrees = signedAngleDiff(skinLineDegrees, degrees);
  if (Math.abs(deltaDegrees) > SKIN_LINE_MAX_DEGREES) return null;
  const direction = hueDirection(skinLineDegrees, deltaDegrees, targets);
  return { deltaDegrees, direction };
}

/** Formats a signed integer difference (`+4`, `−3`, `0`) with a proper minus
 * sign and never `−0`. */
export function formatSigned(value: number): string {
  const rounded = Math.round(value);
  if (rounded === 0) return '0';
  return rounded > 0 ? `+${rounded}` : `\u2212${Math.abs(rounded)}`;
}
