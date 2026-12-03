import type { Coord } from './adjustments';

/**
 * The point curve copied in the curve's context menu (Copy Curve / Paste
 * Curve, G53): one clipboard for the app, as the system's clipboard is. A
 * curve copied on one channel or photograph pastes onto another, so it is
 * kept outside the stores: it is not part of an edit, a session or the
 * settings. `null` clears it (a test's cleanup).
 */
let copied: Coord[] | null = null;

export function copyCurve(points: Coord[] | null): void {
  copied = points ? points.map((point) => ({ ...point })) : null;
}

/** The copied curve as a copy of it, so a paste cannot edit the clipboard. */
export function copiedCurve(): Coord[] | null {
  return copied ? copied.map((point) => ({ ...point })) : null;
}
