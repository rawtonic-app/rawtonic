import { cleanup, render } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import BrowserViewCell, { cellFrameSource, cellRegionAsk, visibleRegion } from './BrowserViewCell';
import { Invokes } from '../ui/AppProperties';

const preview = vi.hoisted(() => ({ frame: { url: 'blob:cell', width: 600, height: 400, geometry: '1' } }));
const hook = vi.hoisted(() => ({
  regionError: null as string | null,
  regionFrame: null as Record<string, unknown> | null,
  resolutions: [] as number[],
  revisions: { region: [] as string[], whole: [] as string[] }
}));
vi.mock('../../hooks/useBrowserViewPreview', async (actual) => ({
  ...(await actual<typeof import('../../hooks/useBrowserViewPreview')>()),
  useBrowserViewPreview: (...args: unknown[]) => {
    // The cell's region request carries its cell (7th argument).
    if (args[6]) {
      hook.revisions.region.push(args[3] as string);
      return { frame: hook.regionFrame, error: hook.regionError };
    }
    hook.resolutions.push(args[2] as number);
    hook.revisions.whole.push(args[3] as string);
    return { ...preview, error: null };
  }
}));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve()) }));
afterEach(() => {
  cleanup();
  vi.mocked(invoke).mockClear();
  hook.regionError = null;
  hook.regionFrame = null;
  hook.resolutions = [];
  hook.revisions = { region: [], whole: [] };
});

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

it('shows its reduced frame as large as shown when the region cannot be developed', () => {
  const cell = (scale: number) => (
    <BrowserViewCell path="/a.dng" width={300} height={200} revision="1" zoom={{ scale, center: [0.5, 0.5] }} />
  );
  // Region available: the whole frame beneath it is fit-sized (300 CSS px × dpr 1).
  const first = render(cell(1));
  expect(hook.resolutions.at(-1)).toBe(320);
  first.unmount();
  // Region failed (original offline, no 1:1 preview): the reduced frame grows with the zoom.
  hook.regionError = 'No full-resolution source';
  render(cell(1));
  expect(hook.resolutions.at(-1)).toBe(640);
});

it('follows a live edit with its region, the whole frame beneath only once it is written', () => {
  const cell = (zoom: number | null) => (
    <BrowserViewCell
      path="/a.dng"
      width={300}
      height={200}
      revision="written|live"
      settledRevision="written"
      zoom={zoom === null ? null : { scale: zoom, center: [0.5, 0.5] }}
    />
  );
  // At 100 %: the region follows each live change, the backdrop does not.
  const zoomed = render(cell(1));
  expect(hook.revisions.region.at(-1)).toBe('written|live');
  expect(hook.revisions.whole.at(-1)).toBe('written');
  zoomed.unmount();
  // At Fit the whole frame is what the cell shows: it follows live.
  render(cell(null));
  expect(hook.revisions.whole.at(-1)).toBe('written|live');
});

it('releases what it kept on the GPU when it closes, also at Fit', () => {
  const released = () =>
    vi.mocked(invoke).mock.calls.filter(([command]) => command === Invokes.ReleaseBrowserCellRegion);
  const fit = render(<BrowserViewCell path="/a.dng" width={300} height={200} revision="1" zoom={null} />);
  expect(released()).toHaveLength(0);
  fit.unmount();
  expect(released()).toEqual([[Invokes.ReleaseBrowserCellRegion, { path: '/a.dng' }]]);
});

it('never draws the old framing beneath a region after a live flip (same size, another geometry key)', () => {
  hook.regionFrame = { url: 'blob:region', width: 600, height: 400, geometry: '2', region: [0.25, 0.25, 0.5, 0.5] };
  const { container, rerender } = render(
    <BrowserViewCell path="/a.dng" width={300} height={200} revision="1" zoom={{ scale: 1, center: [0.5, 0.5] }} />
  );
  expect([...container.querySelectorAll('img')].map((image) => image.getAttribute('src'))).toEqual(['blob:region']);
  // Once the whole frame of the new framing is in, it is drawn beneath again.
  hook.regionFrame = { ...hook.regionFrame, geometry: '1' };
  rerender(
    <BrowserViewCell path="/a.dng" width={300} height={200} revision="2" zoom={{ scale: 1, center: [0.5, 0.5] }} />
  );
  expect([...container.querySelectorAll('img')].map((image) => image.getAttribute('src'))).toEqual([
    'blob:cell',
    'blob:region'
  ]);
});

it('places a region by its own size while the whole frame beneath still has another (a live rotation)', () => {
  // The whole frame (600×400) is from before the edit; the region already turned (400×600).
  hook.regionFrame = { url: 'blob:region', width: 400, height: 600, region: [0.25, 0.25, 0.5, 0.5] };
  const { container } = render(
    <BrowserViewCell path="/a.dng" width={300} height={200} revision="1" zoom={{ scale: 1, center: [0.5, 0.5] }} />
  );
  const images = [...container.querySelectorAll('img')];
  // Only the region: the stale whole frame is not drawn beneath it.
  expect(images.map((image) => image.getAttribute('src'))).toEqual(['blob:region']);
  // Half of a 400×600 photo at 100 % (dpr 1): 200×300 CSS px.
  expect(parseFloat(images[0].style.width)).toBeCloseTo(200);
  expect(parseFloat(images[0].style.height)).toBeCloseTo(300);
});
