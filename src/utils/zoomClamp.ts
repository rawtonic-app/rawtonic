/** The viewer's position and magnification: a screen point `pointer` maps to
 * the photograph's basis point `(pointer - position) / scale`. Acts for the
 * transform the Viewer applies (Editor, SecondView in device px). */
export interface ViewTransform {
  positionX: number;
  positionY: number;
  scale: number;
}

/** The photograph's displayed rectangle after its crop, in basis
 * coordinates (mirrors `RenderSize` from useImageRenderSize). */
export interface PhotoRect {
  offsetX: number;
  offsetY: number;
  width: number;
  height: number;
}

/**
 * The photograph's basis point under a pointer in the viewer, pressed to the
 * nearest point inside its displayed rectangle after the crop. A zoom about a
 * pointer on the empty canvas beside the photograph would otherwise centre
 * the view on that empty space (ZOOM1, Lightroom's click rule): a view zoomed
 * by wheel, pinch or click keeps the photograph's point nearest to the
 * pointer fixed instead, and so never pans into the letterbox around it.
 */
export function clampPointerToPhoto(
  pointerX: number,
  pointerY: number,
  transform: ViewTransform,
  photo: PhotoRect
): { x: number; y: number } {
  // No photograph (or a degenerate transform): nothing to press into; the
  // caller leaves the pointer's basis point untouched (the old behaviour).
  const sx = transform.scale;
  if (!(sx > 0) || !(photo.width > 0) || !(photo.height > 0)) {
    return {
      x: (pointerX - transform.positionX) / sx,
      y: (pointerY - transform.positionY) / sx
    };
  }
  const clamp = (v: number, lo: number, hi: number): number => Math.min(Math.max(v, lo), hi);
  return {
    x: clamp((pointerX - transform.positionX) / sx, photo.offsetX, photo.offsetX + photo.width),
    y: clamp((pointerY - transform.positionY) / sx, photo.offsetY, photo.offsetY + photo.height)
  };
}

/**
 * Per-axis transform bounds for an anchored zoom: the zoomed photograph must
 * still cover its fitted interval `[offset, offset + size]` (and stays centred
 * below Fit), so zooming about any point inside the photograph never slams a
 * Fit/letterbox/proof margin to zero or forces a portrait photo back to centre
 * mid-zoom, while returning to exact centred Fit at scale 1.
 */
export function zoomAxisBounds(
  viewer: number,
  offset: number,
  size: number,
  scale: number
): { min: number; max: number } {
  const scaled = size * scale;
  const fitLeft = Math.max(0, offset);
  const fitRight = Math.min(viewer, offset + size);
  const min = fitRight - scale * (offset + size);
  const max = fitLeft - scale * offset;
  if (min > max) {
    const centred = (viewer - scaled) / 2 - scale * offset;
    return { min: centred, max: centred };
  }
  return { min, max };
}

/**
 * Interpolates a zoom animation between `start` and `target` at `easeProgress`
 * in `[0, 1]`: scale progresses geometrically (constant perceived zoom rate)
 * while translation follows `(scale - start.scale) / (target.scale - start.scale)`.
 * That keeps any shared anchor (cursor or centre) stationary on every frame and
 * moves every edge monotonically when start and target have different anchors
 * (such as returning from an off-centre 100 % view to Fit).
 */
export function interpolateZoomTransform(
  start: ViewTransform,
  target: ViewTransform,
  easeProgress: number
): ViewTransform {
  const scale =
    start.scale > 0 && target.scale > 0
      ? start.scale * Math.pow(target.scale / start.scale, easeProgress)
      : start.scale + (target.scale - start.scale) * easeProgress;
  const scaleDelta = target.scale - start.scale;
  const posProgress = Math.abs(scaleDelta) > 1e-9 ? (scale - start.scale) / scaleDelta : easeProgress;
  return {
    scale,
    positionX: start.positionX + (target.positionX - start.positionX) * posProgress,
    positionY: start.positionY + (target.positionY - start.positionY) * posProgress
  };
}
