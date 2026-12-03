// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import {
  frameWidth,
  parseBrowserView,
  sameFraming,
  useBrowserViewPreview,
  type BrowserViewFrame
} from './useBrowserViewPreview';
import { Invokes } from '../components/ui/AppProperties';
import { loadProbeFrame } from './edaRgbaProbe';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('./edaRgbaProbe', () => ({ loadProbeFrame: vi.fn() }));
let complete: ((value: ArrayBuffer) => void)[];
let tokens = 0;
/** A whole frame's answer: size, geometry key, token, then a few frame bytes. */
const jpeg = (token = ++tokens, geometry = 5n) => {
  const buffer = new ArrayBuffer(28);
  const view = new DataView(buffer);
  view.setUint32(0, 6000, true);
  view.setUint32(4, 4000, true);
  view.setBigUint64(8, geometry, true);
  view.setBigUint64(16, BigInt(token), true);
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
  vi.unstubAllEnvs();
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
    cell: null,
    have: null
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
  const buffer = new ArrayBuffer(44);
  const view = new DataView(buffer);
  view.setUint32(0, 6000, true);
  view.setUint32(4, 4000, true);
  [2700, 1800, 600, 400].forEach((v, i) => view.setFloat32(8 + 4 * i, v, true));
  view.setBigUint64(24, 3n, true);
  view.setBigUint64(32, 7n, true);
  await act(async () => {
    complete[0](buffer);
  });
  expect(result.current.frame).toMatchObject({
    width: 6000,
    height: 4000,
    region: [0.45, 0.45, 0.1, 0.1],
    geometry: '3',
    token: '7'
  });
});

it('discards an RGBA fetch superseded by a new display generation', async () => {
  vi.stubEnv('VITE_RAWTONIC_EDA_RGBA', '1');
  let finishFetch!: (image: ImageData) => void;
  const pixels = { width: 1, height: 1 } as ImageData;
  vi.mocked(loadProbeFrame)
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finishFetch = resolve;
        })
    )
    .mockResolvedValueOnce(pixels);
  const cell = { zoom: { scale: 1, center: [0.5, 0.5] as const }, width: 1, height: 1 };
  const { result, rerender } = renderHook(
    ({ generation }) => useBrowserViewPreview('/photo.raw', null, 64, '', null, null, cell, { generation }),
    { initialProps: { generation: 'old' } }
  );
  const buffer = new ArrayBuffer(68);
  const header = new DataView(buffer);
  header.setUint32(0, 6000, true);
  header.setUint32(4, 4000, true);
  header.setFloat32(16, 1, true);
  header.setFloat32(20, 1, true);
  header.setUint32(40, 0x52474241);
  tick();
  await act(async () => complete[0](buffer));
  rerender({ generation: 'new' });
  tick();
  expect(complete).toHaveLength(1);
  await act(async () => finishFetch(pixels));
  expect(result.current.frame).toBeNull();
  expect(complete).toHaveLength(2);
  await act(async () => complete[1](buffer));
  expect(result.current.frame).toMatchObject({ generation: 'new', rgba: pixels });
});

it('reads a whole frame header without a region', () => {
  const parsed = parseBrowserView(jpeg(9), false);
  expect(parsed).toEqual({ headerBytes: 24, width: 6000, height: 4000, region: null, geometry: '5', token: '9' });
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

describe('a new revision of the same frame (an edit)', () => {
  const asked = () => vi.mocked(invoke).mock.calls.map(([, args]) => args as { have: string | null });

  it('keeps the frame shown and asks at once, with the token of the frame held', async () => {
    const { result, rerender } = renderHook(({ revision }) => useBrowserViewPreview('/a.raw', null, 1024, revision), {
      initialProps: { revision: '1' }
    });
    tick();
    await finish(0);
    const shown = result.current.frame!;
    rerender({ revision: '2' });
    // Not hidden while the edit is developed, and asked without waiting.
    expect(result.current.frame?.url).toBe(shown.url);
    await act(async () => vi.advanceTimersByTime(0));
    expect(asked()[1].have).toBe(shown.token);
    // The same frame (a write of what was shown live): nothing changes.
    await act(async () => complete[1](new ArrayBuffer(0)));
    expect(result.current.frame).toBe(shown);
    expect(URL.createObjectURL).toHaveBeenCalledTimes(1);
  });

  it('sends one at a time and the newest next, showing each that arrives', async () => {
    const { result, rerender } = renderHook(({ revision }) => useBrowserViewPreview('/a.raw', null, 1024, revision), {
      initialProps: { revision: '1' }
    });
    tick();
    await finish(0);
    rerender({ revision: '2' });
    await act(async () => vi.advanceTimersByTime(0));
    // A drag goes on while revision 2 is developed: only the newest waits.
    rerender({ revision: '3' });
    rerender({ revision: '4' });
    await act(async () => vi.advanceTimersByTime(0));
    expect(invoke).toHaveBeenCalledTimes(2);
    await finish(1);
    expect(result.current.frame?.url).toBe('blob:cell-2');
    expect(invoke).toHaveBeenCalledTimes(3);
    await finish(2);
    expect(result.current.frame?.url).toBe('blob:cell-3');
    expect(invoke).toHaveBeenCalledTimes(3);
  });

  it('asks in full when the frame it named was replaced before the answer (a quick zoom out and back)', async () => {
    const { result, rerender } = renderHook(({ resolution }) => useBrowserViewPreview('/a.raw', null, resolution), {
      initialProps: { resolution: 1024 }
    });
    tick();
    await finish(0);
    const first = result.current.frame!;
    // Another size, then back before it arrives: both are asked.
    rerender({ resolution: 2048 });
    tick();
    rerender({ resolution: 1024 });
    tick();
    expect(asked()[2].have).toBe(first.token);
    // The other size arrives and is shown; then "you hold it" for the first.
    await finish(1);
    expect(result.current.frame?.url).not.toBe(first.url);
    await act(async () => complete[2](new ArrayBuffer(0)));
    // The frame shown is not the one named: asked again without its token.
    expect(asked()).toHaveLength(4);
    expect(asked()[3].have).toBeNull();
  });

  it('develops the frame anew in a new generation (a new display)', async () => {
    const { rerender } = renderHook(
      ({ generation }) => useBrowserViewPreview('/a.raw', null, 1024, '1', null, null, null, { generation }),
      { initialProps: { generation: '0' } }
    );
    tick();
    await finish(0);
    rerender({ generation: '1' });
    await act(async () => vi.advanceTimersByTime(0));
    expect(asked()[1].have).toBeNull();
  });
});

it('never draws a whole frame of another framing beneath a region (a live flip keeps the size)', () => {
  const frame = (geometry: string, region: BrowserViewFrame['region'] = null): BrowserViewFrame => ({
    contentKey: 'k',
    url: 'blob:x',
    width: 6000,
    height: 4000,
    pixelWidth: 6000,
    region,
    token: '1',
    geometry,
    generation: ''
  });
  const flipped = frame('2', [0.45, 0.45, 0.1, 0.1]);
  expect(sameFraming(frame('1'), flipped)).toBe(false);
  expect(sameFraming(frame('2'), flipped)).toBe(true);
  expect(sameFraming({ ...frame('2'), width: 4000, height: 6000 }, flipped)).toBe(false);
});
