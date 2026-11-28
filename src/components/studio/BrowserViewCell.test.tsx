import { cleanup, render } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import BrowserViewCell, { cellFrameSource, cellRegionAsk, visibleRegion } from './BrowserViewCell';

const preview = vi.hoisted(() => ({ frame: { url: 'blob:cell', width: 600, height: 400 } }));
vi.mock('../../hooks/useBrowserViewPreview', () => ({ useBrowserViewPreview: () => preview }));
afterEach(cleanup);

// A cell's zoom is device px per photograph px; its levels are the zoom menu's.
it.each([
  { zoom: null, sharp: false },
  { zoom: 1, sharp: false },
  { zoom: 1.99, sharp: false },
  { zoom: 2, sharp: true },
  { zoom: 4, sharp: true },
  { zoom: 16, sharp: true }
])('draws a secondary cell zoomed to $zoom with sharp pixels: $sharp', ({ zoom, sharp }) => {
  const { container } = render(
    <BrowserViewCell
      path="/a.dng"
      width={300}
      height={200}
      revision="1"
      zoom={zoom === null ? null : { scale: zoom, center: [0.5, 0.5] }}
    />
  );
  expect(container.querySelector('img')!.style.imageRendering).toBe(sharp ? 'pixelated' : 'auto');
});

// From 100 % a cell is drawn from its visible region at full resolution.
it.each([
  { zoom: null, source: 'reduced' },
  { zoom: 0.5, source: 'reduced' },
  { zoom: 0.66, source: 'reduced' },
  { zoom: 0.99, source: 'reduced' },
  { zoom: 0.99995, source: 'region' },
  { zoom: 1, source: 'region' },
  { zoom: 4, source: 'region' },
  { zoom: 16, source: 'region' }
])('a secondary cell zoomed to $zoom is drawn from the $source frame', ({ zoom, source }) => {
  expect(cellFrameSource(zoom === null ? null : { scale: zoom, center: [0.5, 0.5] })).toBe(source);
});

it('takes the visible part of the photograph a cell shows at its zoom', () => {
  // 300 × 200 CSS px at dpr 2 and 100 %: 600 × 400 of a 6000 × 4000 photograph.
  const v = visibleRegion(
    { scale: 1, center: [0.5, 0.5] },
    { width: 300, height: 200 },
    { width: 6000, height: 4000 },
    2
  );
  expect(v.map((n) => +n.toFixed(4))).toEqual([0.45, 0.45, 0.1, 0.1]);
  // At the photograph's edge the part stops there.
  const e = visibleRegion({ scale: 4, center: [0, 1] }, { width: 300, height: 200 }, { width: 6000, height: 4000 }, 2);
  expect(e.map((n) => +n.toFixed(4))).toEqual([0, 0.9875, 0.0125, 0.0125]);
});

it('asks for a new region only when the shown one no longer covers the visible part', () => {
  const at = (scale: number, x: number) => ({ scale, center: [x, 0.5] as [number, number] });
  const shown = [0.4, 0.4, 0.2, 0.2] as const;
  const asked = at(1, 0.5);
  // A short pan inside the shown region's margin keeps the region asked.
  expect(cellRegionAsk(asked, at(1, 0.52), shown, [0.47, 0.45, 0.1, 0.1])).toBe(asked);
  // Past its edge, at another magnification, or before any region: the new zoom.
  expect(cellRegionAsk(asked, at(1, 0.6), shown, [0.55, 0.45, 0.1, 0.1])).toEqual(at(1, 0.6));
  expect(cellRegionAsk(asked, at(2, 0.5), shown, [0.475, 0.475, 0.05, 0.05])).toEqual(at(2, 0.5));
  expect(cellRegionAsk(null, at(1, 0.5), null, [0.45, 0.45, 0.1, 0.1])).toEqual(at(1, 0.5));
  // Below 100 % and at fit no region.
  expect(cellRegionAsk(asked, at(0.5, 0.5), shown, [0.4, 0.4, 0.2, 0.2])).toBeNull();
  expect(cellRegionAsk(asked, null, shown, null)).toBeNull();
});
