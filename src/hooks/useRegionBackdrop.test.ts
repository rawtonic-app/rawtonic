// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { useRegionBackdrop } from './useRegionBackdrop';
import { Invokes } from '../components/ui/AppProperties';
import { INITIAL_ADJUSTMENTS, type Adjustments } from '../utils/adjustments';
import { placementSignature } from '../utils/beforeAfter';
import { useEditorStore } from '../store/useEditorStore';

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

type Props = {
  region: { framing?: string; recipe?: Adjustments } | null;
  baseFraming: string | undefined;
  resolution?: number;
};
/** A region of `recipe` (null: none) over a whole frame placed as `base`. */
const at = (recipe: Adjustments | null, base: Adjustments | null, resolution?: number): Props => ({
  region: recipe ? { framing: placementSignature(recipe), recipe } : null,
  baseFraming: base ? placementSignature(base) : undefined,
  ...(resolution ? { resolution } : {})
});

function mount(props: Props) {
  return renderHook((p: Props) => useRegionBackdrop({ path: '/a.CR3', generation: 'true', resolution: 1536, ...p }), {
    initialProps: props
  });
}

it('keeps the last whole frame beneath a region of its placement and develops nothing', () => {
  const { result } = mount(at(level, level));
  act(() => vi.advanceTimersByTime(200));
  expect(result.current).toEqual({ baseBeneath: true, backdrop: null });
  expect(asked()).toHaveLength(0);
  // Vignetting is brightness: the same placement, the whole frame stays.
  const vignetted = { ...level, lensManualVignetteAmount: -40 } as Adjustments;
  expect(mount(at(vignetted, level)).result.current.baseBeneath).toBe(true);
});

it('after Rotate Right at 100 % draws no old whole frame and develops one of the new placement', async () => {
  const { result, rerender } = mount(at(turned, level));
  expect(result.current).toEqual({ baseBeneath: false, backdrop: null });
  act(() => vi.advanceTimersByTime(100));
  expect(asked()).toHaveLength(1);
  const args = asked()[0][1] as { path: string; jsAdjustments: Adjustments; targetResolution: number; region: null };
  expect(args).toMatchObject({ path: '/a.CR3', targetResolution: 1536, region: null, marks: true });
  expect(args.jsAdjustments.orientationSteps).toBe(1);
  await act(async () => complete[0](whole()));
  expect(result.current.backdrop).toMatchObject({ url: 'blob:backdrop', region: null });
  // A tone edit's region afterwards develops no new backdrop (it lags in tone only).
  rerender(at({ ...turned, exposure: 1 } as Adjustments, null));
  act(() => vi.advanceTimersByTime(200));
  expect(asked()).toHaveLength(1);
  expect(result.current.backdrop).not.toBeNull();
  // A whole frame of the new placement is the base again.
  rerender(at(turned, turned));
  expect(result.current).toEqual({ baseBeneath: true, backdrop: null });
});

it('follows the clipping marks the region shows', async () => {
  const { result } = mount(at(turned, level));
  act(() => vi.advanceTimersByTime(100));
  await act(async () => complete[0](whole()));
  act(() => useEditorStore.setState({ clipHighlights: !useEditorStore.getState().clipHighlights }));
  act(() => vi.advanceTimersByTime(100));
  expect(asked()).toHaveLength(2);
  expect(result.current.baseBeneath).toBe(false);
});

it('zoomed out, never shows the old placement: the new one until a whole frame of it is decoded', async () => {
  const { result, rerender } = mount(at(turned, level));
  // Fit before the backdrop is in: nothing rather than the old frame.
  rerender(at(null, level));
  expect(result.current).toEqual({ baseBeneath: false, backdrop: null });
  act(() => vi.advanceTimersByTime(100));
  await act(async () => complete[0](whole()));
  expect(result.current.backdrop).not.toBeNull();
  expect(result.current.baseBeneath).toBe(false);
  expect(asked()).toHaveLength(1);
  rerender(at(null, turned));
  expect(result.current).toEqual({ baseBeneath: true, backdrop: null });
});

it('forgets the backdrop when the photo is turned back at 100 %', async () => {
  const { result, rerender } = mount(at(turned, level));
  act(() => vi.advanceTimersByTime(100));
  await act(async () => complete[0](whole()));
  rerender(at(level, level));
  expect(result.current).toEqual({ baseBeneath: true, backdrop: null });
  // Zoomed out later: the old base is right, no stale backdrop.
  rerender(at(null, level));
  expect(result.current).toEqual({ baseBeneath: true, backdrop: null });
});

it('develops the backdrop of the region shown, a preview instead of the edit included', () => {
  // A held Geometry reset: its region is of the reset recipe.
  const held = { ...turned, orientationSteps: 2 } as Adjustments;
  mount(at(held, level));
  act(() => vi.advanceTimersByTime(100));
  expect((asked()[0][1] as { jsAdjustments: Adjustments }).jsAdjustments.orientationSteps).toBe(2);
});

it('shows no backdrop of an older placement after a second turn', async () => {
  const { result, rerender } = mount(at(turned, null));
  act(() => vi.advanceTimersByTime(100));
  await act(async () => complete[0](whole()));
  expect(result.current.backdrop).not.toBeNull();
  // The next turn is made, its region not in yet (the fit's size changes):
  // the backdrop of the region shown stays and is not developed again.
  rerender(at(turned, null, 1024));
  act(() => vi.advanceTimersByTime(200));
  expect(result.current.backdrop).not.toBeNull();
  expect(asked()).toHaveLength(1);
  // The flipped region arrives: the turned backdrop goes at once.
  const flipped = { ...turned, flipHorizontal: true } as Adjustments;
  rerender(at(flipped, null, 1024));
  expect(result.current.backdrop).toBeNull();
  act(() => vi.advanceTimersByTime(100));
  expect(asked()).toHaveLength(2);
  expect((asked()[1][1] as { jsAdjustments: Adjustments }).jsAdjustments.flipHorizontal).toBe(true);
});
