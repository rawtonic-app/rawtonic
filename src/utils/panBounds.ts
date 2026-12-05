/** Positions the viewer may pan the photograph to, per axis. */
export interface PanBounds {
  minX: number;
  maxX: number;
  minY: number;
  maxY: number;
}

/** Axes on which the photograph fits the viewer and so cannot move (in the
 * fit view both: dragging there must not shift it, as in Lightroom and
 * Capture One). */
export function lockedAxes(bounds: PanBounds) {
  return { x: bounds.maxX - bounds.minX < 0.5, y: bounds.maxY - bounds.minY < 0.5 };
}

/** One pan step from (`x`, `y`) by the pointer's (`dx`, `dy`): a locked axis
 * ignores input and clamps back to center if off-center; a free axis clamps
 * hard to its edges. */
export function panStep(bounds: PanBounds, x: number, y: number, dx: number, dy: number) {
  const locked = lockedAxes(bounds);
  const clamp = (pos: number, d: number, min: number, max: number) => Math.min(max, Math.max(min, pos + d)) - pos;
  return {
    dx: clamp(x, locked.x ? 0 : dx, bounds.minX, bounds.maxX),
    dy: clamp(y, locked.y ? 0 : dy, bounds.minY, bounds.maxY)
  };
}
