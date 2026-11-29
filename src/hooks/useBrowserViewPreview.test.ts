// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { frameWidth, parseBrowserView, useBrowserViewPreview } from './useBrowserViewPreview';
import { Invokes } from '../components/ui/AppProperties';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
let complete: ((value: ArrayBuffer) => void)[];
const jpeg = () => {
  const buffer = new ArrayBuffer(12);
  const view = new DataView(buffer);
  view.setUint32(0, 6000, true);
  view.setUint32(4, 4000, true);
  return buffer;
};
beforeEach(() => {
  vi.useFakeTimers();
  complete = [];
  vi.mocked(invoke).mockImplementation(() => new Promise((resolve) => complete.push(resolve)));
  let sequence = 0;
  vi.stubGlobal('URL', {
    createObjectURL: vi.fn(() => `blob:cell-${++sequence}`),
    revokeObjectURL: vi.fn()
  });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});
const tick = () => act(() => vi.advanceTimersByTime(100));
const finish = (index: number) =>
  act(async () => {
    complete[index](jpeg());
  });

it('isolates secondary recipes, ignores a stale photo and releases its own URLs', async () => {
  const { result, rerender, unmount } = renderHook(({ path }) => useBrowserViewPreview(path, null, 1024), {
    initialProps: { path: '/first.raw' }
  });
  tick();
  expect(invoke).toHaveBeenCalledWith(Invokes.RenderBrowserView, {
    path: '/first.raw',
    jsAdjustments: null,
    targetResolution: 1024,
    lossless: null,
    region: null,
    cell: null
  });
  rerender({ path: '/next.raw' });
  tick();
  await finish(1);
  expect(result.current.frame).toMatchObject({
    url: 'blob:cell-1',
    width: 6000,
    height: 4000
  });
  await finish(0);
  expect(result.current.frame?.url).toBe('blob:cell-1');
  expect(URL.createObjectURL).toHaveBeenCalledTimes(1);
  unmount();
  expect(URL.revokeObjectURL).toHaveBeenCalledWith('blob:cell-1');
});

it('keeps a fit frame during zoom refinement but hides a superseded recipe', async () => {
  const { result, rerender } = renderHook(
    ({ recipe, resolution }) => useBrowserViewPreview('/photo.raw', recipe, resolution),
    { initialProps: { recipe: '{"exposure":0}', resolution: 1024 } }
  );
  tick();
  await finish(0);
  rerender({ recipe: '{"exposure":0}', resolution: 2048 });
  expect(result.current.frame?.url).toBe('blob:cell-1');
  tick();
  await finish(1);
  expect(result.current.frame?.url).toBe('blob:cell-2');
  expect(URL.revokeObjectURL).toHaveBeenCalledWith('blob:cell-1');
  rerender({ recipe: '{"exposure":1}', resolution: 2048 });
  expect(result.current.frame).toBeNull();
});

describe('frameWidth', () => {
  it('reads the width from the frame header after other segments', () => {
    // SOI, an APP0 of 4 bytes, SOF0 (precision 8, height 4000, width 6000).
    const bytes = new Uint8Array([
      0xff, 0xd8, 0xff, 0xe0, 0x00, 0x04, 0x00, 0x00, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x0f, 0xa0, 0x17, 0x70, 0x03
    ]);
    expect(frameWidth(bytes)).toBe(6000);
  });

  it('reads the width from a PNG header', () => {
    // Signature, IHDR length and type, width 2560, height 1707.
    const bytes = new Uint8Array([
      0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52, 0, 0, 0x0a, 0x00, 0, 0, 0x06,
      0xab
    ]);
    expect(frameWidth(bytes)).toBe(2560);
  });

  it('is 0 without a frame header', () => {
    expect(frameWidth(new Uint8Array([0xff, 0xd8, 0xff, 0xda, 0x00, 0x02, 0, 0, 0, 0]))).toBe(0);
    expect(frameWidth(new Uint8Array([1, 2, 3]))).toBe(0);
  });
});

it('immediately hides a frame encoded with the previous comparison codec', async () => {
  const { result, rerender } = renderHook(
    ({ lossless }) => useBrowserViewPreview('/photo.raw', null, 1024, '', lossless),
    { initialProps: { lossless: true } }
  );
  tick();
  await finish(0);
  expect(result.current.frame?.url).toBe('blob:cell-1');
  rerender({ lossless: false });
  expect(result.current.frame).toBeNull();
});

it("keeps a region frame at its own place while a pan's new region loads", async () => {
  const { result, rerender } = renderHook(
    ({ region }) => useBrowserViewPreview('/photo.raw', '{}', 6016, '', true, region),
    { initialProps: { region: [0.25, 0.25, 0.5, 0.5] as readonly [number, number, number, number] } }
  );
  tick();
  expect(invoke).toHaveBeenLastCalledWith(
    Invokes.RenderBrowserView,
    expect.objectContaining({ region: [0.25, 0.25, 0.5, 0.5] })
  );
  await finish(0);
  expect(result.current.frame).toMatchObject({ url: 'blob:cell-1', region: [0.25, 0.25, 0.5, 0.5] });
  rerender({ region: [0.5, 0.25, 0.5, 0.5] });
  // Until the new region arrives the old one stays where it belongs.
  expect(result.current.frame).toMatchObject({ url: 'blob:cell-1', region: [0.25, 0.25, 0.5, 0.5] });
  tick();
  await finish(1);
  expect(result.current.frame).toMatchObject({ url: 'blob:cell-2', region: [0.5, 0.25, 0.5, 0.5] });
});

it("asks for a zoomed cell's region and places it where the backend says it lies", async () => {
  const cell = { zoom: { scale: 1, center: [0.5, 0.5] as const }, width: 600, height: 400 };
  const { result } = renderHook(() => useBrowserViewPreview('/photo.raw', null, 64, '', null, null, cell));
  tick();
  expect(invoke).toHaveBeenLastCalledWith(Invokes.RenderBrowserView, expect.objectContaining({ cell }));
  const buffer = new ArrayBuffer(28);
  const view = new DataView(buffer);
  view.setUint32(0, 6000, true);
  view.setUint32(4, 4000, true);
  [2700, 1800, 600, 400].forEach((v, i) => view.setFloat32(8 + 4 * i, v, true));
  await act(async () => {
    complete[0](buffer);
  });
  expect(result.current.frame).toMatchObject({ width: 6000, height: 4000, region: [0.45, 0.45, 0.1, 0.1] });
});

it('reads a whole frame header without a region', () => {
  const parsed = parseBrowserView(jpeg(), false);
  expect(parsed).toEqual({ headerBytes: 8, width: 6000, height: 4000, region: null });
  expect(() => parseBrowserView(jpeg(), true)).toThrow('Empty browser view');
});

it('clears a failed request once the same request succeeds again', async () => {
  vi.mocked(invoke).mockImplementationOnce(() => Promise.reject(new Error('offline')));
  const { result, rerender } = renderHook(({ path }) => useBrowserViewPreview(path, null, 1024), {
    initialProps: { path: '/a.raw' as string | null }
  });
  tick();
  await act(async () => {});
  expect(result.current.error).toContain('offline');
  rerender({ path: null });
  rerender({ path: '/a.raw' });
  tick();
  await finish(0);
  expect(result.current.error).toBeNull();
  expect(result.current.frame).not.toBeNull();
});
