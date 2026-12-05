import { describe, expect, it } from 'vitest';
import { clampPointerToPhoto } from './zoomClamp';

describe('clampPointerToPhoto', () => {
  // The view at fit: a 400 x 300 photograph centred in an 800 x 300 viewer,
  // so the added 200 px on the left (and the equally sized one on the right)
  // are empty canvas.
  const viewer = { positionX: 0, positionY: 0, scale: 1 } as const;
  const photo = { offsetX: 200, offsetY: 0, width: 400, height: 300 } as const;

  it('leaves a pointer already inside the photograph', () => {
    expect(clampPointerToPhoto(400, 150, viewer, photo)).toEqual({ x: 400, y: 150 });
    expect(clampPointerToPhoto(210, 5, viewer, photo)).toEqual({ x: 210, y: 5 });
    expect(clampPointerToPhoto(599, 299, viewer, photo)).toEqual({ x: 599, y: 299 });
  });

  it('pulls a pointer left of the photograph to its left edge', () => {
    expect(clampPointerToPhoto(100, 150, viewer, photo)).toEqual({ x: 200, y: 150 });
  });

  it('pulls a pointer above the photograph to its top edge', () => {
    // The whole viewer's width is the photograph on this axis: only y moves.
    expect(clampPointerToPhoto(400, -50, viewer, photo)).toEqual({ x: 400, y: 0 });
  });

  it('pulls a pointer outside above-and-left to the near corner', () => {
    expect(clampPointerToPhoto(-20, -30, viewer, photo)).toEqual({ x: 200, y: 0 });
  });

  it('maps through a non-trivial view transform', () => {
    // Zoomed to 2x with the photograph panned off-stage to the right: a 400
    // wide viewer shows only basis x < 200, all empty letterbox.
    const zoomed = { positionX: 0, positionY: 0, scale: 2 } as const;
    // The pointer shows basis x = 100 / 2 = 50 (letterbox, left of the photo
    // edge at basis 200): clamped to the photograph's left edge.
    expect(clampPointerToPhoto(100, 150, zoomed, photo)).toEqual({ x: 200, y: 75 });
  });

  it('leaves a degenerate photo untouched', () => {
    const empty = { offsetX: 0, offsetY: 0, width: 0, height: 0 } as const;
    expect(clampPointerToPhoto(100, 50, viewer, empty)).toEqual({ x: 100, y: 50 });
  });
});
