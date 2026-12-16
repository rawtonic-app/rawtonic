import { describe, expect, it } from 'vitest';
import { clampPointerToPhoto, interpolateZoomTransform, zoomAxisBounds } from './zoomClamp';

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

describe('zoomAxisBounds', () => {
  it('collapses to exact Fit at scale 1 and centres below Fit', () => {
    expect(zoomAxisBounds(1100, 288, 524, 1)).toEqual({ min: 0, max: 0 });
    expect(zoomAxisBounds(1100, 288, 524, 0.5)).toEqual({
      min: (1100 - 262) / 2 - 0.5 * 288,
      max: (1100 - 262) / 2 - 0.5 * 288
    });
  });

  it('keeps any cursor anchor inside a portrait or proof-margin photo unclamped at every zoom >= 1', () => {
    // Portrait 524 px photo centred in 1100 px viewer (288 px margin each side).
    const viewer = 1100;
    const offset = 288;
    const size = 524;
    for (const u of [0, 0.12, 0.28, 0.5, 0.85, 1]) {
      const cursor = offset + u * size;
      for (const scale of [1, 1.17, 1.5, 2.0, 2.5, 3.81]) {
        const pos = cursor - cursor * scale;
        const { min, max } = zoomAxisBounds(viewer, offset, size, scale);
        expect(pos).toBeGreaterThanOrEqual(min - 1e-9);
        expect(pos).toBeLessThanOrEqual(max + 1e-9);
      }
    }
  });
});

describe('interpolateZoomTransform', () => {
  it('uses geometric scale while keeping a shared anchor stationary on every frame', () => {
    const anchor = { x: 320, y: 240 };
    const start = { scale: 1, positionX: 0, positionY: 0 };
    const target = { scale: 4, positionX: anchor.x - anchor.x * 4, positionY: anchor.y - anchor.y * 4 };
    const mid = interpolateZoomTransform(start, target, 0.5);
    // Geometric midpoint between 1x and 4x is 2x, not linear 2.5x.
    expect(mid.scale).toBeCloseTo(2, 9);
    for (const t of [0, 0.1, 0.25, 0.5, 0.75, 0.9, 1]) {
      const f = interpolateZoomTransform(start, target, t);
      expect(f.positionX + anchor.x * f.scale).toBeCloseTo(anchor.x, 9);
      expect(f.positionY + anchor.y * f.scale).toBeCloseTo(anchor.y, 9);
    }
  });

  it('moves edges monotonically when returning from an off-centre view to Fit', () => {
    const start = { scale: 4, positionX: -900, positionY: -600 };
    const target = { scale: 1, positionX: 0, positionY: 0 };
    const offsetX = 288;
    const edge = (v: { scale: number; positionX: number }) => v.positionX + offsetX * v.scale;
    let prev = edge(start);
    for (const t of [0.1, 0.25, 0.5, 0.75, 0.9, 1]) {
      const next = edge(interpolateZoomTransform(start, target, t));
      expect(next).toBeGreaterThanOrEqual(prev - 1e-9);
      expect(next).toBeLessThanOrEqual(edge(target) + 1e-9);
      prev = next;
    }
  });
});
