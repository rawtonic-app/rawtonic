import { afterEach, expect, it } from 'vitest';
import {
  MAX_SAMPLE_POINTS,
  hsl,
  placeLabels,
  pointsOf,
  sampleFormat,
  sampleLabels,
  useSamplePointsStore
} from './samplePoints';

afterEach(() => useSamplePointsStore.setState(useSamplePointsStore.getInitialState()));

it('numbers points with the lowest free number, up to twenty per photo', () => {
  const store = useSamplePointsStore.getState();
  expect(store.add('/a.raw', 0.2, 0.3)).toBe(1);
  expect(store.add('/a.raw', 0.4, 0.5)).toBe(2);
  expect(store.add('/a.raw', 0.6, 0.7)).toBe(3);
  useSamplePointsStore.getState().remove('/a.raw', 2);
  // The gap is filled first; numbers of the others stay.
  expect(useSamplePointsStore.getState().add('/a.raw', 1.4, -0.2)).toBe(2);
  const points = pointsOf(useSamplePointsStore.getState(), '/a.raw');
  expect(points.map((p) => p.id)).toEqual([1, 3, 2]);
  // Clamped to the photo.
  expect(points[2]).toEqual({ id: 2, x: 1, y: 0 });
  for (let i = points.length; i < MAX_SAMPLE_POINTS; i += 1) useSamplePointsStore.getState().add('/a.raw', 0.5, 0.5);
  expect(pointsOf(useSamplePointsStore.getState(), '/a.raw')).toHaveLength(20);
  expect(useSamplePointsStore.getState().add('/a.raw', 0.5, 0.5)).toBeNull();
  // Another photo has its own.
  expect(useSamplePointsStore.getState().add('/b.raw', 0.5, 0.5)).toBe(1);
  expect(pointsOf(useSamplePointsStore.getState(), '/c.raw')).toEqual([]);
});

it('moves, selects, removes and clears', () => {
  const store = useSamplePointsStore.getState();
  store.add('/a.raw', 0.2, 0.3);
  store.add('/a.raw', 0.4, 0.5);
  useSamplePointsStore.getState().move('/a.raw', 1, 0.25, 0.35);
  expect(useSamplePointsStore.getState().selected).toEqual({ path: '/a.raw', id: 1 });
  expect(pointsOf(useSamplePointsStore.getState(), '/a.raw')[0]).toEqual({ id: 1, x: 0.25, y: 0.35 });
  useSamplePointsStore.getState().remove('/a.raw', 1);
  expect(useSamplePointsStore.getState().selected).toBeNull();
  useSamplePointsStore.getState().add('/b.raw', 0.5, 0.5);
  useSamplePointsStore.getState().clear('/a.raw');
  expect(pointsOf(useSamplePointsStore.getState(), '/a.raw')).toEqual([]);
  expect(pointsOf(useSamplePointsStore.getState(), '/b.raw')).toHaveLength(1);
});

it('gives hue, saturation and lightness of sRGB codes', () => {
  expect(hsl([255, 0, 0])).toEqual([0, 100, 50]);
  expect(hsl([0, 0, 255])).toEqual([240, 100, 50]);
  expect(hsl([128, 128, 128])).toEqual([0, 0, (128 / 255) * 100]);
  const [h, s, l] = hsl([214, 160, 128]);
  expect(h).toBeCloseTo(22.33, 1);
  expect(s).toBeCloseTo(51.19, 1);
  expect(l).toBeCloseTo(67.1, 1);
  expect(sampleFormat('lab')).toBe('lab');
  expect(sampleFormat('cmyk')).toBe('rgb');
});

it('gives points on the same place one label naming all of them', () => {
  // Two grey patches of different brightness share the vectorscope's centre.
  const labels = sampleLabels([
    { id: 1, x: 128, y: 128 },
    { id: 2, x: 160, y: 90 },
    { id: 3, x: 129, y: 130 }
  ]);
  expect(labels).toEqual([
    { ids: [1, 3], x: 128, y: 128 },
    { ids: [2], x: 160, y: 90 }
  ]);
});

it('places labels beside their marks without overlapping or leaving the plot', () => {
  // Three neutral patches share one label near a faint blue patch, and a
  // saturated blue sits at the right edge of a 2× view.
  const boxes = placeLabels([
    { id: 1, x: 128, y: 128 },
    { id: 2, x: 128.5, y: 128 },
    { id: 3, x: 129, y: 127 },
    { id: 4, x: 136, y: 126 },
    { id: 5, x: 254.5, y: 120 }
  ]);
  expect(boxes.map((b) => b.lines.join('/'))).toEqual(['1·2·3', '4', '5']);
  for (const [i, a] of boxes.entries()) {
    expect(a.left).toBeGreaterThanOrEqual(0);
    expect(a.left + a.width).toBeLessThanOrEqual(256);
    expect(a.top).toBeGreaterThanOrEqual(0);
    expect(a.top + a.height).toBeLessThanOrEqual(256);
    for (const b of boxes.slice(i + 1)) {
      const apart =
        a.left + a.width <= b.left ||
        b.left + b.width <= a.left ||
        a.top + a.height <= b.top ||
        b.top + b.height <= a.top;
      expect(apart).toBe(true);
    }
  }
  // The edge label flips to the left of its mark.
  expect(boxes[2].left + boxes[2].width).toBeLessThanOrEqual(254.5);
});

it('places nothing while another canvas tool has the photo', () => {
  const store = useSamplePointsStore.getState();
  store.setPlacing(true);
  store.setBlocked(true);
  expect(useSamplePointsStore.getState().placing).toBe(false);
  useSamplePointsStore.getState().setPlacing(true);
  expect(useSamplePointsStore.getState().placing).toBe(false);
  useSamplePointsStore.getState().setBlocked(false);
  useSamplePointsStore.getState().setPlacing(true);
  expect(useSamplePointsStore.getState().placing).toBe(true);
});

it('wraps a large group and keeps it inside the plot; a full plot joins labels instead of stacking over them', () => {
  // Twenty neutral patches of a grey chart share the vectorscope's centre.
  const grey = Array.from({ length: 20 }, (_, i) => ({ id: i + 1, x: 128, y: 128 }));
  const [wrapped] = placeLabels(grey);
  expect(wrapped.ids).toHaveLength(20);
  expect(wrapped.lines.length).toBeGreaterThan(1);
  expect(wrapped.left).toBeGreaterThanOrEqual(0);
  expect(wrapped.left + wrapped.width).toBeLessThanOrEqual(256);
  expect(wrapped.width).toBeLessThanOrEqual(256 * 0.4);
  // The histogram: ticks from luma 223 down to 185 in steps of 2, labels
  // within 44 px above their row.
  const ticks = Array.from({ length: 20 }, (_, i) => ({ id: i + 1, x: ((223 - 2 * i) * 256) / 255, y: 0 }));
  const boxes = placeLabels(ticks, { charWidth: 4.5, height: 44, lineHeight: 9 });
  expect(boxes.flatMap((b) => b.ids).sort((a, b) => a - b)).toEqual(ticks.map((t) => t.id));
  for (const [i, a] of boxes.entries()) {
    expect(a.top).toBeGreaterThanOrEqual(0);
    expect(a.top + a.height).toBeLessThanOrEqual(44);
    for (const b of boxes.slice(i + 1)) {
      const apart =
        a.left + a.width <= b.left ||
        b.left + b.width <= a.left ||
        a.top + a.height <= b.top ||
        b.top + b.height <= a.top;
      expect(apart).toBe(true);
    }
  }
});

it('keeps a joined label clear of the others (a rising gray gradient in a short window)', () => {
  const ticks = Array.from({ length: 20 }, (_, i) => ({ id: i + 1, x: ((182 + 3 * i) * 256) / 255, y: 0 }));
  for (const height of [44, 27, 18]) {
    const boxes = placeLabels(ticks, { charWidth: 4.5, height, lineHeight: 9 });
    expect(boxes.flatMap((b) => b.ids).sort((a, b) => a - b)).toEqual(ticks.map((t) => t.id));
    for (const [i, a] of boxes.entries()) {
      for (const b of boxes.slice(i + 1)) {
        const apart =
          a.left + a.width <= b.left ||
          b.left + b.width <= a.left ||
          a.top + a.height <= b.top ||
          b.top + b.height <= a.top;
        expect(apart, `${a.lines} / ${b.lines} at ${height}`).toBe(true);
      }
    }
  }
});
