import { afterEach, expect, it } from 'vitest';
import { MAX_SAMPLE_POINTS, hsl, pointsOf, sampleFormat, sampleLabels, useSamplePointsStore } from './samplePoints';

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
