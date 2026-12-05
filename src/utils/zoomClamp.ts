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
