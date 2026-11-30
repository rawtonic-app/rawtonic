// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { useRegionBackdrop } from './useRegionBackdrop';
import { Invokes } from '../components/ui/AppProperties';
import { INITIAL_ADJUSTMENTS, type Adjustments } from '../utils/adjustments';
import { placementSignature } from '../utils/beforeAfter';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
let complete: ((value: ArrayBuffer) => void)[];
/** A whole browser view: size, geometry key, token, then a few bytes. */
const whole = () => {
  const buffer = new ArrayBuffer(28);
  const view = new DataView(buffer);
  view.setUint32(0, 4000, true);
  view.setUint32(4, 6000, true);
  view.setBigUint64(8, 3n, true);
  view.setBigUint64(16, 7n, true);
  return buffer;
};
beforeEach(() => {
  vi.useFakeTimers();
  complete = [];
  vi.mocked(invoke).mockImplementation(() => new Promise((resolve) => complete.push(resolve)));
  vi.stubGlobal('URL', { createObjectURL: vi.fn(() => 'blob:backdrop'), revokeObjectURL: vi.fn() });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

const level = { ...INITIAL_ADJUSTMENTS, exposure: 0.5 } as Adjustments;
const turned = { ...level, orientationSteps: 1 } as Adjustments;
const asked = () => vi.mocked(invoke).mock.calls.filter(([command]) => command === Invokes.RenderBrowserView);

function mount(adjustments: Adjustments, regionFraming: string | undefined, baseFraming: string | undefined) {
  return renderHook((props) => useRegionBackdrop({ path: '/a.CR3', generation: 'true', resolution: 1536, ...props }), {
    initialProps: { adjustments, regionFraming, baseFraming } as {
      adjustments: Adjustments;
      regionFraming: string | undefined;
      baseFraming: string | undefined;
      resolution?: number;
    }
  });
}

it('keeps the last whole frame beneath a region of its placement and develops nothing', () => {
  const placed = placementSignature(level);
  const { result } = mount(level, placed, placed);
  act(() => vi.advanceTimersByTime(200));
  expect(result.current).toEqual({ baseBeneath: true, backdrop: null });
  expect(asked()).toHaveLength(0);
  // Vignetting is brightness: the same placement, the whole frame stays.
  const vignetted = { ...level, lensManualVignetteAmount: -40 } as Adjustments;
  const second = mount(vignetted, placementSignature(vignetted), placed);
  expect(second.result.current.baseBeneath).toBe(true);
});

it('after Rotate Right at 100 % draws no old whole frame and develops one of the new placement', async () => {
  const { result, rerender } = mount(turned, placementSignature(turned), placementSignature(level));
  expect(result.current).toEqual({ baseBeneath: false, backdrop: null });
  act(() => vi.advanceTimersByTime(100));
  expect(asked()).toHaveLength(1);
  const args = asked()[0][1] as { path: string; jsAdjustments: Adjustments; targetResolution: number; region: null };
  expect(args).toMatchObject({ path: '/a.CR3', targetResolution: 1536, region: null });
  expect(args.jsAdjustments.orientationSteps).toBe(1);
  await act(async () => complete[0](whole()));
  expect(result.current.backdrop).toMatchObject({ url: 'blob:backdrop', region: null });
  // A tone edit afterwards develops no new backdrop (it lags in tone only).
  rerender({
    adjustments: { ...turned, exposure: 1 },
    regionFraming: placementSignature(turned),
    baseFraming: undefined
  });
  act(() => vi.advanceTimersByTime(200));
  expect(asked()).toHaveLength(1);
  expect(result.current.backdrop).not.toBeNull();
  // Zoomed out: a whole frame of the new placement is the base again.
  rerender({
    adjustments: turned,
    regionFraming: placementSignature(turned),
    baseFraming: placementSignature(turned)
  });
  expect(result.current).toEqual({ baseBeneath: true, backdrop: null });
});

it('zoomed out, keeps the new placement until a whole frame of it is decoded, never the old one', async () => {
  const { result, rerender } = mount(turned, placementSignature(turned), placementSignature(level));
  act(() => vi.advanceTimersByTime(100));
  await act(async () => complete[0](whole()));
  expect(result.current.backdrop).not.toBeNull();
  // Fit: the region goes at once, the new whole frame still decodes.
  rerender({ adjustments: turned, regionFraming: undefined, baseFraming: placementSignature(level) });
  expect(result.current.baseBeneath).toBe(false);
  expect(result.current.backdrop).not.toBeNull();
  expect(asked()).toHaveLength(1);
  rerender({ adjustments: turned, regionFraming: undefined, baseFraming: placementSignature(turned) });
  expect(result.current).toEqual({ baseBeneath: true, backdrop: null });
  // With clipping marks, as the frames beside it.
  expect(asked()[0][1]).toMatchObject({ marks: true });
});

it('forgets the backdrop when the photo is turned back at 100 %', async () => {
  const { result, rerender } = mount(turned, placementSignature(turned), placementSignature(level));
  act(() => vi.advanceTimersByTime(100));
  await act(async () => complete[0](whole()));
  rerender({ adjustments: level, regionFraming: placementSignature(level), baseFraming: placementSignature(level) });
  expect(result.current).toEqual({ baseBeneath: true, backdrop: null });
  // Zoomed out later: the old base is right, no stale backdrop.
  rerender({ adjustments: level, regionFraming: undefined, baseFraming: placementSignature(level) });
  expect(result.current).toEqual({ baseBeneath: true, backdrop: null });
});

it('shows no backdrop of an older placement after a second turn', async () => {
  const { result, rerender } = mount(turned, placementSignature(turned), undefined);
  act(() => vi.advanceTimersByTime(100));
  await act(async () => complete[0](whole()));
  expect(result.current.backdrop).not.toBeNull();
  const flipped = { ...turned, flipHorizontal: true } as Adjustments;
  // The edit is made; its region has not arrived yet: the backdrop of the
  // region shown stays.
  rerender({ adjustments: flipped, regionFraming: placementSignature(turned), baseFraming: undefined });
  expect(result.current.backdrop).not.toBeNull();
  // Nor is it developed again at the fit's new size meanwhile.
  rerender({
    adjustments: flipped,
    regionFraming: placementSignature(turned),
    baseFraming: undefined,
    resolution: 1024
  });
  act(() => vi.advanceTimersByTime(200));
  expect(asked()).toHaveLength(1);
  // The flipped region arrives: the turned backdrop goes at once.
  rerender({ adjustments: flipped, regionFraming: placementSignature(flipped), baseFraming: undefined });
  expect(result.current.backdrop).toBeNull();
  act(() => vi.advanceTimersByTime(100));
  expect(asked()).toHaveLength(2);
  expect((asked()[1][1] as { jsAdjustments: Adjustments }).jsAdjustments.flipHorizontal).toBe(true);
});
