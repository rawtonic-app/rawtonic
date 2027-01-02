// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { nextAnalyticsTime, useImageProcessing, withViewStates } from './useImageProcessing';
import browserFullZoomArgs from '../contracts/browserFullZoom.json';
import sharpenViewPayloads from '../../crates/engine/tests/fixtures/sharpen-view-payloads.json';
import clippingViewPayloads from '../../crates/engine/tests/fixtures/clipping-view-payloads.json';
import { useEditorStore } from '../store/useEditorStore';
import { useUIStore } from '../store/useUIStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { useLibraryStore } from '../store/useLibraryStore';
import { useMultiViewStore } from '../store/useMultiViewStore';
import { useSecondWindowStore } from '../store/useSecondWindowStore';
import { INITIAL_ADJUSTMENTS, INITIAL_MASK_CONTAINER } from '../utils/adjustments';
import { Invokes, Panel } from '../components/ui/AppProperties';
import { debouncedSave } from './useEditorActions';
import { notify as toast } from '../activity/notify';
import { flushSliderDraft, renderDraft } from '../utils/sliderDraft';
import { forgetLiveStroke } from '../utils/liveMaskRender';
import { markLoadedRecipe } from '../utils/shownNotEdited';
import { placementSignature } from '../utils/beforeAfter';
import { cachedBitmapRef } from '../utils/bitmapIds';
import type { SubMask } from '../components/panel/right/Masks';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/plugin-os', () => ({ platform: () => useSettingsStore.getState().osPlatform }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));
vi.mock('./useEditorActions', () => ({ debouncedSave: vi.fn(), registerScheduledRecipe: vi.fn(() => () => {}) }));
vi.mock('../activity/notify', () => ({ notify: { error: vi.fn() } }));
vi.mock('../utils/liveMaskRender', async (actual) => {
  const module = await actual<typeof import('../utils/liveMaskRender')>();
  return { ...module, forgetLiveStroke: vi.fn(module.forgetLiveStroke) };
});

const photo = (path: string, isReady = true) => ({
  path,
  isReady,
  isRaw: true,
  width: 4000,
  height: 3000,
  exif: {},
  thumbnailUrl: ''
});
let complete: ((value: ArrayBuffer) => void)[];
let fail: ((reason: unknown) => void)[];
const calls = () => vi.mocked(invoke).mock.calls.filter(([name]) => name === Invokes.ApplyAdjustments);
const args = (index: number) =>
  calls()[index][1] as { sequence: number; roi?: number[]; jsAdjustments: { exposure: number } };
const finish = async () => {
  await act(async () => {
    complete.shift()!(new ArrayBuffer(0));
  });
};
const mount = () => {
  const refs = {
    previewJobIdRef: { current: 0 },
    latestRenderedJobIdRef: { current: 0 },
    currentResRef: { current: 1920 }
  };
  const previous = { current: null };
  return renderHook(() => useImageProcessing({ current: null }, previous, refs));
};

beforeEach(() => {
  vi.useFakeTimers();
  complete = [];
  fail = [];
  vi.mocked(invoke).mockImplementation(
    () =>
      new Promise((resolve, reject) => {
        complete.push(resolve);
        fail.push(reject);
      })
  );
  useEditorStore.setState({
    selectedImage: photo('/first.dng'),
    adjustments: structuredClone(INITIAL_ADJUSTMENTS),
    previewOverride: null,
    isSliderDragging: false,
    isWaveformVisible: false,
    displaySize: { width: 0, height: 0 },
    browserFullZoom: false,
    originalSize: { width: 4000, height: 3000 },
    interactivePatch: null,
    patchesSentToBackend: new Set(),
    clipHighlights: false,
    clipShadows: false,
    softProof: false,
    softProofSpace: 'srgb',
    softProofWarning: false,
    colorRangeShow: null,
    layerSolo: null,
    nativeMaskOverlay: null
  });
  useUIStore.setState({ activeView: 'editor' });
  useSettingsStore.setState({ appSettings: null, osPlatform: '' });
  useLibraryStore.setState({ multiSelectedPaths: [] });
  useMultiViewStore.setState({ active: false, editAll: false });
});

it('rerenders browser previews when clipping and soft proof change without saving the recipe', async () => {
  mount();
  await finish(); // Browser response, not WGPU_RENDER.
  const recipe = useEditorStore.getState().adjustments;
  act(() => useEditorStore.setState({ clipHighlights: true, clipShadows: true }));
  expect(calls()).toHaveLength(2);
  expect(calls()[1][1]).toMatchObject({ jsAdjustments: { showClipping: 1 }, isInteractive: false });
  await finish();
  // Each warning alone has its own value.
  act(() => useEditorStore.setState({ clipHighlights: true, clipShadows: false }));
  expect(calls()[2][1]).toMatchObject({ jsAdjustments: { showClipping: 0x40000001 } });
  await finish();
  act(() => useEditorStore.setState({ clipHighlights: false, clipShadows: true }));
  expect(calls()[3][1]).toMatchObject({ jsAdjustments: { showClipping: 0x40000002 } });
  await finish();
  act(() => useEditorStore.setState({ softProof: true, softProofSpace: 'adobeRgb', softProofWarning: true }));
  expect(calls()).toHaveLength(5);
  expect(calls()[4][1]).toMatchObject({ jsAdjustments: { softProof: 'adobeRgb', softProofWarning: true } });
  await finish();
  act(() =>
    useEditorStore.setState({ softProof: false, clipHighlights: false, clipShadows: false, colorRangeShow: 'red' })
  );
  expect(calls()).toHaveLength(6);
  expect(calls()[5][1]).toMatchObject({ jsAdjustments: { showClipping: 0, colorRangeShow: 'red' } });
  expect(useEditorStore.getState().adjustments).toBe(recipe);
  expect(debouncedSave).not.toHaveBeenCalled();
});

it("gives the crop panel's uncropped photo its own tone measures once a drag has ended", async () => {
  const asked = () => vi.mocked(invoke).mock.calls.filter(([name]) => name === Invokes.GenerateUncroppedPreview);
  const answers: ((value: unknown) => void)[] = [];
  vi.mocked(invoke).mockImplementation(
    (name) =>
      new Promise((resolve) => {
        if (name === Invokes.GenerateUncroppedPreview) answers.push(resolve);
      })
  );
  const answer = (url: string, borrowedMeasures: boolean) =>
    act(async () => answers.shift()!({ url, borrowedMeasures }));
  const rest = (ms: number) => act(async () => void vi.advanceTimersByTime(ms));
  useUIStore.setState({ activePanel: Panel.Crop });
  mount();
  expect(asked()[0][1]).toMatchObject({ ownMeasures: false });
  await answer('opened', false);
  await rest(2000);
  // Its own already: no second request.
  expect(asked()).toHaveLength(1);

  act(() =>
    useEditorStore.setState({
      isSliderDragging: true,
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), rotation: 2 }
    })
  );
  await rest(50);
  await answer('dragged', true);
  // Held still, still dragging: no measurement.
  await rest(3000);
  expect(asked()).toHaveLength(2);
  act(() => useEditorStore.setState({ isSliderDragging: false }));
  await rest(1000);
  expect(asked()).toHaveLength(3);
  expect(asked()[2][1]).toMatchObject({ ownMeasures: true, jsAdjustments: { rotation: 2 } });
  await answer('own', false);
  expect(useEditorStore.getState().uncroppedAdjustedPreviewUrl).toBe('own');
  await rest(3000);
  expect(asked()).toHaveLength(3);

  // The next photo is selected while this one is measured: its late picture
  // never shows under the other's crop.
  act(() => useEditorStore.setState({ adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), rotation: 3 } }));
  await rest(50);
  await answer('released', true);
  await rest(1000);
  expect(asked()[4][1]).toMatchObject({ ownMeasures: true, jsAdjustments: { rotation: 3 } });
  const { selectedImage } = useEditorStore.getState();
  act(() =>
    useEditorStore.setState({
      selectedImage: { ...selectedImage!, path: '/photos/next.nef', isReady: false },
      uncroppedAdjustedPreviewUrl: null
    })
  );
  await answer('left', false);
  expect(useEditorStore.getState().uncroppedAdjustedPreviewUrl).toBeNull();
  useUIStore.setState({ activePanel: Panel.Adjustments });
});

it('asks for a released frame again, in its latest state, once its tone measures are in', async () => {
  let ready = (_path: string) => {};
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    if (event === 'settled-frame-measures-ready')
      ready = (path) => handler({ event, id: 0, payload: { path } } as never);
    return () => {};
  });
  mount();
  await finish(); // Browser response, not WGPU_RENDER.
  const released = { ...structuredClone(INITIAL_ADJUSTMENTS), exposure: 1 };
  act(() => useEditorStore.setState({ adjustments: released }));
  await finish();
  expect(calls()).toHaveLength(2);
  act(() => ready('/first.dng'));
  expect(calls()).toHaveLength(3);
  expect(calls()[2][1]).toMatchObject({ jsAdjustments: { exposure: 1 }, isInteractive: false });
  expect(args(2).sequence).toBeGreaterThan(args(1).sequence);
  await finish();
  // Another photo's: nothing. A drag began: its release renders anyway.
  act(() => ready('/other.dng'));
  act(() => useEditorStore.setState({ isSliderDragging: true }));
  const before = calls().length;
  act(() => ready('/first.dng'));
  expect(calls()).toHaveLength(before);
  vi.mocked(listen).mockImplementation(() => Promise.resolve(() => {}));
});

it('renders a layer solo without changing or saving the recipe', async () => {
  const layer = (id: string) => ({ ...structuredClone(INITIAL_MASK_CONTAINER), id, name: id, subMasks: [] });
  useEditorStore.setState({
    adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [layer('a'), layer('b')] }
  });
  mount();
  await finish();
  const recipe = useEditorStore.getState().adjustments;
  act(() => useEditorStore.setState({ layerSolo: { layerId: 'b', componentId: null } }));
  expect(calls()).toHaveLength(2);
  const sent = (calls()[1][1] as { jsAdjustments: { masks: { id: string; visible: boolean }[] } }).jsAdjustments;
  expect(sent.masks.map((m) => [m.id, m.visible])).toEqual([
    ['a', false],
    ['b', true]
  ]);
  await finish();
  act(() => useEditorStore.setState({ layerSolo: null }));
  expect(calls()).toHaveLength(3);
  const shown = (calls()[2][1] as { jsAdjustments: { masks: { visible: boolean }[] } }).jsAdjustments;
  expect(shown.masks.map((m) => m.visible)).toEqual([true, true]);
  expect(useEditorStore.getState().adjustments).toBe(recipe);
  expect(recipe.masks.every((m) => m.visible)).toBe(true);
  expect(debouncedSave).not.toHaveBeenCalled();
});

it('sends a cached mask bitmap reference without changing the editor recipe', () => {
  const bitmap = 'data:image/png;base64,mask';
  const sub = {
    id: 'preview-subject',
    type: 'ai-subject',
    visible: true,
    mode: 'additive',
    parameters: { maskDataBase64: bitmap }
  } as SubMask;
  const layer = { ...INITIAL_MASK_CONTAINER, id: 'layer', subMasks: [sub] };
  const recipe = { ...INITIAL_ADJUSTMENTS, masks: [layer] };
  useEditorStore.setState({ adjustments: recipe, patchesSentToBackend: new Set([sub.id]) });

  mount();

  expect(calls()[0][1]).toMatchObject({
    jsAdjustments: { masks: [{ subMasks: [{ parameters: { maskDataBase64: cachedBitmapRef(bitmap) } }] }] }
  });
  expect(recipe.masks[0].subMasks[0].parameters.maskDataBase64).toBe(bitmap);
});

it('does not reencode a browser preview for native-only mask overlay changes', async () => {
  mount();
  await finish();
  act(() =>
    useEditorStore.setState({
      nativeMaskOverlay: { maskId: 'layer', opacity: 100, color: [1, 0, 0], grayscale: false }
    })
  );
  expect(calls()).toHaveLength(1);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.clearAllMocks();
});

it('renders immediately and retains the released slider value under a slow native render', async () => {
  mount();
  expect(calls()).toHaveLength(1); // No initial 50-ms timer.
  await finish();
  act(() =>
    useEditorStore.setState({
      isSliderDragging: true,
      adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 1 }
    })
  );
  act(() =>
    useEditorStore.setState({
      adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 2 }
    })
  );
  act(() =>
    useEditorStore.setState({
      isSliderDragging: false,
      adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 3 }
    })
  );
  // Sent at once; the native worker keeps submission order by sequence.
  expect(calls()).toHaveLength(4);
  const sequences = [0, 1, 2, 3].map((index) => args(index).sequence);
  expect(sequences.map((sequence) => sequence - sequences[0])).toEqual([0, 1, 2, 3]);
  expect(sequences[0]).toBeGreaterThan(Date.UTC(2026, 0) * 1000);
  expect(calls()[3][1]).toMatchObject({
    isInteractive: false,
    jsAdjustments: { exposure: 3 },
    requestAnalytics: true
  });
  expect(debouncedSave).toHaveBeenCalledExactlyOnceWith('/first.dng', expect.objectContaining({ exposure: 3 }));
  await finish();
  await finish();
  await finish();
  act(() => vi.advanceTimersByTime(1000));
  expect(calls()).toHaveLength(4);
});

/** WQA7: a rated, never-edited photograph beside a linked original got its
 * full recipe written into its sidecars when it loaded again (selected
 * again, back after an undone Move): the new recipe object equals the saved
 * one and is no edit. */
it('does not save the recipe a load publishes again for the open photograph', async () => {
  mount();
  await finish();
  const loaded = structuredClone(INITIAL_ADJUSTMENTS);
  markLoadedRecipe(loaded);
  act(() => useEditorStore.setState({ selectedImage: photo('/first.dng', false) }));
  act(() => useEditorStore.setState({ selectedImage: photo('/first.dng'), adjustments: loaded }));
  await finish();
  act(() => vi.advanceTimersByTime(1000));
  expect(debouncedSave).not.toHaveBeenCalled();
  // An edit, and the Undo back to that very recipe, are saved.
  act(() => useEditorStore.setState({ adjustments: { ...loaded, exposure: 1 } }));
  await finish();
  act(() => useEditorStore.setState({ adjustments: loaded }));
  expect(vi.mocked(debouncedSave).mock.calls.map(([, recipe]) => recipe)).toEqual([
    expect.objectContaining({ exposure: 1 }),
    loaded
  ]);
});

it('discards queued adjustments from the previous photograph while waiting for the new source', async () => {
  mount();
  act(() =>
    useEditorStore.setState({
      isSliderDragging: true,
      adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 4 }
    })
  );
  act(() =>
    useEditorStore.setState({
      adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 5 }
    })
  );
  act(() =>
    useEditorStore.setState({
      adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 6 }
    })
  );
  // All four render slots are taken; exposure 7 stays pending.
  act(() =>
    useEditorStore.setState({
      adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 7 }
    })
  );
  expect(calls()).toHaveLength(4);
  act(() =>
    useEditorStore.setState({
      selectedImage: photo('/second.dng', false),
      isSliderDragging: false,
      adjustments: { ...INITIAL_ADJUSTMENTS, exposure: -1 }
    })
  );
  for (let index = 0; index < 4; index++) await finish();
  expect(calls()).toHaveLength(4);
  act(() => useEditorStore.setState({ selectedImage: photo('/second.dng') }));
  expect(calls()).toHaveLength(5);
  expect(calls()[4][1]).toMatchObject({
    isInteractive: false,
    jsAdjustments: { exposure: -1 }
  });
  expect([0, 1, 2, 3, 4].some((index) => args(index).jsAdjustments.exposure === 7)).toBe(false);
  expect(debouncedSave).not.toHaveBeenCalled();
  await finish();
});

it('keeps original-preview overrides out of saved adjustments', async () => {
  mount();
  await finish();
  act(() =>
    useEditorStore.setState({
      previewOverride: { ...INITIAL_ADJUSTMENTS, exposure: -2 }
    })
  );
  expect(calls()[1][1]).toMatchObject({ jsAdjustments: { exposure: -2 } });
  // At fit there is no region to show first.
  expect(calls()[1][1]).not.toHaveProperty('regionFirst');
  expect(debouncedSave).not.toHaveBeenCalled();
  await finish();
});

it('asks for the visible region first for every settled frame zoomed in', async () => {
  useEditorStore.setState({
    baseRenderSize: { width: 1000, height: 600, offsetX: 0, offsetY: 0, containerWidth: 1000, containerHeight: 600 }
  } as never);
  const zoomed = { current: { instance: { targetTransformState: { scale: 4, positionX: -1500, positionY: -900 } } } };
  renderHook(() =>
    useImageProcessing(
      zoomed as never,
      { current: null },
      {
        previewJobIdRef: { current: 0 },
        latestRenderedJobIdRef: { current: 0 },
        currentResRef: { current: 1920 }
      }
    )
  );
  await finish();
  expect(calls()[0][1]).toMatchObject({ regionFirst: true, roi: expect.any(Array) });
  // The per-tool before held, then let go.
  act(() =>
    useEditorStore.setState({ toolBefore: 'exposure', previewOverride: { ...INITIAL_ADJUSTMENTS, exposure: -2 } })
  );
  expect(calls()[1][1]).toMatchObject({ regionFirst: true, isInteractive: false, roi: expect.any(Array) });
  await finish();
  act(() => useEditorStore.setState({ toolBefore: null, previewOverride: null }));
  expect(calls()[2][1]).toMatchObject({ regionFirst: true, jsAdjustments: { exposure: 0 } });
  await finish();
  // An edit, or a hovered preset shown in place of the edit, too.
  act(() => useEditorStore.setState({ adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 1 } }));
  expect(calls()[3][1]).toMatchObject({ regionFirst: true, jsAdjustments: { exposure: 1 } });
  await finish();
  act(() => useEditorStore.setState({ previewOverride: { ...INITIAL_ADJUSTMENTS, exposure: 3 } }));
  expect(calls()[4][1]).toMatchObject({ regionFirst: true });
  await finish();
  act(() => useEditorStore.setState({ previewOverride: null }));
  expect(calls()[5][1]).toMatchObject({ regionFirst: true });
  await finish();
  // The whole photograph's before held (the peek).
  act(() => useEditorStore.setState({ showOriginal: true, previewOverride: { ...INITIAL_ADJUSTMENTS } }));
  expect(calls()[6][1]).toMatchObject({ regionFirst: true });
  await finish();
  act(() => useEditorStore.setState({ showOriginal: false, previewOverride: null }));
  expect(calls()[7][1]).toMatchObject({ regionFirst: true });
  await finish();
});

it('gives the scopes the before while a before is shown, and the edit again after it', async () => {
  // Least surprise (notes: parity-gaps/G23-analysis.md, SCP6): the
  // histogram and the scopes describe the image on screen, so a held or
  // toggled before (and a per-tool before) asks for its own analytics, and
  // its end asks for the edit's again.
  useEditorStore.setState({
    adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), exposure: 2 },
    isWaveformVisible: true,
    activeWaveformChannel: 'rgb'
  } as never);
  mount();
  await finish();
  const scopes = { requestAnalytics: true, computeWaveform: true, activeWaveformChannel: 'rgb', isInteractive: false };
  act(() => useEditorStore.setState({ showOriginal: true, previewOverride: { ...INITIAL_ADJUSTMENTS } }));
  expect(calls()[1][1]).toMatchObject({ ...scopes, jsAdjustments: { exposure: 0 } });
  await finish();
  act(() => useEditorStore.setState({ showOriginal: false, previewOverride: null }));
  expect(calls()[2][1]).toMatchObject({ ...scopes, jsAdjustments: { exposure: 2 } });
  await finish();
  act(() =>
    useEditorStore.setState({ toolBefore: 'exposure', previewOverride: { ...INITIAL_ADJUSTMENTS, exposure: 0 } })
  );
  expect(calls()[3][1]).toMatchObject({ ...scopes, jsAdjustments: { exposure: 0 } });
  await finish();
  act(() => useEditorStore.setState({ toolBefore: null, previewOverride: null }));
  expect(calls()[4][1]).toMatchObject({ ...scopes, jsAdjustments: { exposure: 2 } });
  await finish();
});

/** A Linux settled region frame's reply: its magic, the drag frames' six
 * dimensions (x, y, w, h of 1000 × 1000) and a PNG signature. */
function regionReply([x, y, w, h]: number[]) {
  const magic = new TextEncoder().encode('REGION_____');
  const bytes = new Uint8Array(11 + 24 + 8);
  bytes.set(magic);
  const view = new DataView(bytes.buffer, 11);
  [x, y, w, h, 1000, 1000].forEach((v, i) => view.setUint32(i * 4, v, true));
  bytes.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], 35);
  return bytes.buffer;
}

describe('Linux region frames at 100 %', () => {
  const transform = { scale: 4, positionX: -1500, positionY: -900 };
  const mountZoomed = () =>
    renderHook(() =>
      useImageProcessing(
        { current: { instance: { targetTransformState: transform } } } as never,
        { current: null },
        { previewJobIdRef: { current: 0 }, latestRenderedJobIdRef: { current: 0 }, currentResRef: { current: 4000 } }
      )
    );
  beforeEach(() => {
    transform.positionX = -1500;
    useSettingsStore.setState({ osPlatform: 'linux' });
    vi.stubGlobal('URL', { createObjectURL: vi.fn(() => 'blob:region'), revokeObjectURL: vi.fn() });
    useEditorStore.setState({
      browserFullZoom: true,
      finalPreview: { url: 'blob:whole', lossless: true, fullZoom: false },
      finalRegion: null,
      viewSettled: 0,
      baseRenderSize: { width: 1000, height: 600, offsetX: 0, offsetY: 0, containerWidth: 1000, containerHeight: 600 }
    } as never);
  });
  afterEach(() => vi.unstubAllGlobals());

  it('shows the settled region over the whole frame and asks again only when a pan leaves it', async () => {
    mountZoomed();
    expect(calls()[0][1]).toMatchObject({ isInteractive: false, browserFullZoom: true, roi: expect.any(Array) });
    await act(async () => {
      complete.shift()!(regionReply([300, 300, 400, 400]));
    });
    const state = useEditorStore.getState();
    expect(state.finalRegion).toMatchObject({ path: '/first.dng', normX: 0.3, normY: 0.3, normW: 0.4, normH: 0.4 });
    // The whole frame stays under it (the backdrop of a pan).
    expect(state.finalPreview?.url).toBe('blob:whole');
    // A small pan within the region: nothing to render.
    transform.positionX = -1600;
    act(() => useEditorStore.setState((s) => ({ viewSettled: s.viewSettled + 1 })));
    expect(calls()).toHaveLength(1);
    // A pan out of it: the new visible region.
    transform.positionX = -2600;
    act(() => useEditorStore.setState((s) => ({ viewSettled: s.viewSettled + 1 })));
    expect(calls()).toHaveLength(2);
    expect((calls()[1][1] as { roi: number[] }).roi[0]).toBeGreaterThan(0.6);
    // A whole frame (zoomed out again) replaces the region.
    await act(async () => {
      complete.shift()!(new Uint8Array([0xff, 0xd8, 0xff, 0xd9]).buffer);
    });
    expect(useEditorStore.getState().finalRegion).toBeNull();
  });

  it('names what is on screen of a native region with its pan margin, and only there', () => {
    const args = (index: number) => calls()[index][1] as { roi: number[]; visibleRoi?: number[] };
    mountZoomed();
    // Linux: the region is what is on screen.
    expect(args(0).visibleRoi).toBeUndefined();
    cleanup();
    vi.mocked(invoke).mockClear();
    useSettingsStore.setState({ osPlatform: 'macos' });
    mountZoomed();
    const { roi, visibleRoi } = args(0);
    const [x, y, w, h] = visibleRoi!;
    expect(roi[0]).toBeCloseTo(x - w / 8);
    expect(roi[1]).toBeCloseTo(y - h / 8);
    expect(roi[2]).toBeCloseTo(w * 1.25);
    expect(roi[3]).toBeCloseTo(h * 1.25);
  });

  it('asks for the visible region again when the viewer grows past it', async () => {
    mountZoomed();
    await act(async () => {
      complete.shift()!(regionReply([300, 300, 400, 400]));
    });
    expect(calls()).toHaveLength(1);
    // A maximised window: the same zoom now shows more than the region.
    act(() =>
      useEditorStore.setState({
        baseRenderSize: {
          width: 1000,
          height: 600,
          offsetX: 0,
          offsetY: 0,
          containerWidth: 2000,
          containerHeight: 1200
        }
      } as never)
    );
    expect(calls()).toHaveLength(2);
    expect(calls()[1][1]).toMatchObject({ isInteractive: false, roi: expect.any(Array) });
  });

  it('keeps the 100 % region when the second window opens or closes', async () => {
    // The second window develops its own frames (second_window.rs
    // `on_browser_region`): the main window's region frame stays as it is.
    mountZoomed();
    await act(async () => {
      complete.shift()!(regionReply([300, 300, 400, 400]));
    });
    expect(calls()).toHaveLength(1);
    act(() => useSecondWindowStore.setState((s) => ({ state: { ...s.state, open: true } })));
    act(() => useSecondWindowStore.setState((s) => ({ state: { ...s.state, open: false } })));
    expect(calls()).toHaveLength(1);
  });

  it('asks again when a region arrives for a view a pan already left', async () => {
    mountZoomed();
    expect(calls()).toHaveLength(1);
    // The pan settles while the first region renders: nothing to compare yet.
    transform.positionX = -2600;
    act(() => useEditorStore.setState((s) => ({ viewSettled: s.viewSettled + 1 })));
    expect(calls()).toHaveLength(1);
    await act(async () => {
      complete.shift()!(regionReply([300, 300, 400, 400]));
    });
    expect(calls()).toHaveLength(2);
    expect((calls()[1][1] as { roi: number[] }).roi[0]).toBeGreaterThan(0.6);
    // A region covering the view asks for nothing more.
    await act(async () => {
      complete.shift()!(regionReply([600, 300, 400, 400]));
    });
    expect(calls()).toHaveLength(2);
  });

  it('names the placement each frame was developed with, so a turned region never pairs with the old whole frame', async () => {
    mountZoomed();
    const before = placementSignature(useEditorStore.getState().adjustments);
    await act(async () => {
      complete.shift()!(regionReply([300, 300, 400, 400]));
    });
    expect(useEditorStore.getState().finalRegion?.framing).toBe(before);
    // Rotate Right at 100 %: the new region names the new placement; the
    // whole frame beneath was developed before it (unknown here).
    const turned = { ...useEditorStore.getState().adjustments, orientationSteps: 1 };
    act(() => useEditorStore.setState({ adjustments: turned }));
    await act(async () => {
      complete.shift()!(regionReply([300, 300, 400, 400]));
    });
    const state = useEditorStore.getState();
    expect(state.finalRegion?.framing).toBe(placementSignature(turned));
    expect(state.finalRegion?.framing).not.toBe(before);
    expect(state.finalPreview?.framing).toBeUndefined();
    // A whole frame (zoomed out) names its placement too.
    transform.positionX = -2600;
    act(() => useEditorStore.setState((s) => ({ viewSettled: s.viewSettled + 1 })));
    await act(async () => {
      complete.shift()!(new Uint8Array([0xff, 0xd8, 0xff, 0xd9]).buffer);
    });
    expect(useEditorStore.getState().finalPreview?.framing).toBe(placementSignature(turned));
  });

  it("drops another photograph's region frame", async () => {
    mountZoomed();
    await act(async () => {
      complete.shift()!(regionReply([300, 300, 400, 400]));
    });
    act(() => useEditorStore.setState({ selectedImage: photo('/second.dng') }));
    expect(useEditorStore.getState().finalRegion).toBeNull();
  });
});

it('retries an interim loading response when the full source arrives without showing a failure', async () => {
  useEditorStore.setState({ selectedImage: { ...photo('/first.dng', false), isPreviewReady: true } });
  mount();
  expect(calls()).toHaveLength(1);
  await act(async () => fail.shift()!({ code: 'internal', message: 'The photograph is still loading' }));
  expect(toast.error).not.toHaveBeenCalled();
  act(() => useEditorStore.setState({ selectedImage: photo('/first.dng') }));
  expect(calls()).toHaveLength(2);
  await finish();
  expect(toast.error).not.toHaveBeenCalled();
});

it('reports a native render failure but not a superseded preview', async () => {
  mount();
  await act(async () => {
    fail.shift()!({ code: 'cancelled', message: 'Superseded or worker failed' });
  });
  expect(toast.error).not.toHaveBeenCalled();
  act(() =>
    useEditorStore.setState({
      adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 1 }
    })
  );
  const error = "Preview rendering failed: GPU shader 'Image Processing Shader' could not be created";
  await act(async () => {
    fail.shift()!({ code: 'render_failed', message: error });
  });
  expect(toast.error).toHaveBeenCalledExactlyOnceWith(error, {
    toastId: 'Preview rendering failed'
  });
});

// DEVLOSS2: after a lost graphics device the newest state renders once more
// by itself, and the lost frame is no error of the photo.
it('renders the newest state again on the new graphics device', async () => {
  let recovered = () => {};
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    if (event === 'gpu-device-recovered')
      recovered = () => handler({ event, id: 0, payload: { lost: 1, reason: 'lost', tookMs: 2300 } } as never);
    return () => {};
  });
  mount();
  await finish();
  act(() => useEditorStore.setState({ adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 1 } }));
  await act(async () => {
    fail.at(-1)!({ code: 'device_lost', message: 'Preview rendering failed: lost' });
  });
  expect(toast.error).not.toHaveBeenCalled();
  const before = calls().length;
  act(() => recovered());
  expect(calls()).toHaveLength(before + 1);
  expect(calls().at(-1)![1]).toMatchObject({ jsAdjustments: { exposure: 1 }, isInteractive: false });
  vi.mocked(listen).mockImplementation(() => Promise.resolve(() => {}));
});

it('reports only a render failure by its code, not by its text', async () => {
  mount();
  await act(async () => {
    fail.shift()!({ code: 'internal', message: 'Preview rendering failed: in the text only' });
  });
  expect(toast.error).not.toHaveBeenCalled();
});

it('sends the strokes in full again when the backend lost their parameters', async () => {
  mount();
  expect(calls()).toHaveLength(1);
  await act(async () => {
    fail.shift()!({ code: 'mask_parameters_missing', message: 'MASK_PARAMETERS_MISSING: t1' });
  });
  expect(calls()).toHaveLength(2);
  expect(toast.error).not.toHaveBeenCalled();
  // The text alone is an ordinary failure: no second request.
  await act(async () => {
    fail.shift()!('MASK_PARAMETERS_MISSING: t1');
  });
  expect(calls()).toHaveLength(2);
});

it('starts a live stroke over when the backend cannot append its points', async () => {
  mount();
  const forgotten = () => vi.mocked(forgetLiveStroke).mock.calls.length;
  const before = forgotten();
  await act(async () => {
    fail.shift()!({ code: 'live_stroke_resync', message: 'Live stroke out of sync' });
  });
  expect(forgotten()).toBe(before + 1);
});

it('renders the uncropped, unrotated crop-editing frame natively while cropping', async () => {
  const wgpuReply = () => new TextEncoder().encode('WGPU_RENDER').buffer as ArrayBuffer;
  useEditorStore.setState({
    hasRenderedFirstFrame: true,
    nativeCropFrame: false,
    adjustments: {
      ...structuredClone(INITIAL_ADJUSTMENTS),
      rotation: 3,
      spots: [{ id: 'dust', x: 150, y: 60, sourceX: 110, sourceY: 60, radius: 10 } as never],
      crop: { x: 10, y: 10, width: 300, height: 200, unit: 'px' }
    }
  });
  useUIStore.setState({ activePanel: Panel.Adjustments });
  mount();
  expect(calls()[0][1]).toMatchObject({ cropEdit: false, jsAdjustments: { rotation: 3 } });
  await act(async () => complete.shift()!(wgpuReply()));
  act(() => useUIStore.setState({ activePanel: Panel.Crop }));
  expect(calls()).toHaveLength(2);
  expect(calls()[1][1]).toMatchObject({
    cropEdit: true,
    roi: null,
    maskOverlay: null,
    jsAdjustments: { rotation: 0, crop: null, spots: [{ x: 150, frame: { rotation: 3 } }] }
  });
  // The CPU crop preview is not requested with the native display.
  expect(vi.mocked(invoke).mock.calls.some(([name]) => name === Invokes.GenerateUncroppedPreview)).toBe(false);
  await act(async () => complete.shift()!(wgpuReply()));
  expect(useEditorStore.getState().nativeCropFrame).toBe(true);
  act(() => useUIStore.setState({ activePanel: Panel.Adjustments }));
  expect(calls()[2][1]).toMatchObject({ cropEdit: false, jsAdjustments: { rotation: 3 } });
  await act(async () => complete.shift()!(wgpuReply()));
  expect(useEditorStore.getState().nativeCropFrame).toBe(false);
});

it("asks for the split view's before after finished native frames, one request at a time", async () => {
  const nativeFrame = () => new TextEncoder().encode('WGPU_RENDER').buffer as ArrayBuffer;
  const befores = () => vi.mocked(invoke).mock.calls.filter(([name]) => name === Invokes.RenderSplitBefore);
  useEditorStore.setState({
    splitView: true,
    hasRenderedFirstFrame: true,
    clipHighlights: true,
    clipShadows: true,
    adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), exposure: 2, rotation: 3 }
  });
  useUIStore.setState({ activePanel: Panel.Adjustments });
  mount();
  expect(befores()).toHaveLength(0);
  await act(async () => complete.shift()!(nativeFrame()));
  expect(befores()).toHaveLength(1);
  // The unedited recipe with the edit's framing and the view states.
  expect(befores()[0][1]).toMatchObject({
    path: '/first.dng',
    targetResolution: 1920,
    jsAdjustments: { exposure: INITIAL_ADJUSTMENTS.exposure, rotation: 3, showClipping: 1 }
  });

  // A frame finished while the before renders: one more request, afterwards.
  act(() =>
    useEditorStore.setState({
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), exposure: 4, rotation: 3 }
    })
  );
  await act(async () => complete.splice(1, 1)[0](nativeFrame()));
  expect(befores()).toHaveLength(1);
  await act(async () => (complete.shift() as unknown as (value: boolean) => void)(true));
  expect(befores()).toHaveLength(2);
  await act(async () => (complete.shift() as unknown as (value: boolean) => void)(true));

  // Without the split, frames ask for nothing.
  act(() => useEditorStore.setState({ splitView: false }));
  act(() =>
    useEditorStore.setState({
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), exposure: 5 }
    })
  );
  await act(async () => complete.shift()!(nativeFrame()));
  expect(befores()).toHaveLength(2);
  useEditorStore.setState({ clipHighlights: false, clipShadows: false, hasRenderedFirstFrame: false });
});

it("renders the split view's before again when a view state changes on live frames", async () => {
  const nativeFrame = () => new TextEncoder().encode('WGPU_RENDER').buffer as ArrayBuffer;
  const befores = () => vi.mocked(invoke).mock.calls.filter(([name]) => name === Invokes.RenderSplitBefore);
  useEditorStore.setState({ splitView: true, hasRenderedFirstFrame: true });
  useUIStore.setState({ activePanel: Panel.Adjustments });
  mount();
  await act(async () => complete.shift()!(nativeFrame()));
  expect(befores()).toHaveLength(1);
  await act(async () => (complete.shift() as unknown as (value: boolean) => void)(true));
  act(() => useEditorStore.setState({ clipShadows: true }));
  expect(befores()).toHaveLength(2);
  expect(befores()[1][1]).toMatchObject({ jsAdjustments: { showClipping: 0x40000002 } });
  await act(async () => (complete.pop() as unknown as (value: boolean) => void)(true));
  act(() => useEditorStore.setState({ softProof: true, softProofSpace: 'adobeRgb' }));
  expect(befores()).toHaveLength(3);
  expect(befores()[2][1]).toMatchObject({ jsAdjustments: { softProof: 'adobeRgb' } });
  await act(async () => (complete.pop() as unknown as (value: boolean) => void)(true));
  useEditorStore.setState({ splitView: false, hasRenderedFirstFrame: false });
});

it('reports a split view before the renderer could not make, by its code', async () => {
  const nativeFrame = () => new TextEncoder().encode('WGPU_RENDER').buffer as ArrayBuffer;
  const befores = () => vi.mocked(invoke).mock.calls.filter(([name]) => name === Invokes.RenderSplitBefore);
  useEditorStore.setState({ splitView: true, hasRenderedFirstFrame: true });
  useUIStore.setState({ activePanel: Panel.Adjustments });
  mount();
  await act(async () => complete.shift()!(nativeFrame()));
  expect(befores()).toHaveLength(1);
  const error = 'Preview rendering failed: out of memory';
  const index = vi.mocked(invoke).mock.calls.findIndex(([name]) => name === Invokes.RenderSplitBefore);
  await act(async () => fail[index]({ code: 'render_failed', message: error }));
  expect(toast.error).toHaveBeenCalledExactlyOnceWith(error, { toastId: 'Preview rendering failed' });
  useEditorStore.setState({ splitView: false, hasRenderedFirstFrame: false });
});

it('clears held Before state and shows a toast when Before preview fails with render_failed', async () => {
  const nativeFrame = () => new TextEncoder().encode('WGPU_RENDER').buffer as ArrayBuffer;
  useEditorStore.setState({
    showOriginal: true,
    previewOverride: { ...structuredClone(INITIAL_ADJUSTMENTS) }
  });
  useUIStore.setState({ activePanel: Panel.Adjustments });
  mount();
  const error = 'Preview rendering failed: Before comparison is unavailable while this RAW file is offline';
  await act(async () => fail.shift()!({ code: 'render_failed', message: error }));
  expect(toast.error).toHaveBeenCalledExactlyOnceWith(error, { toastId: 'Preview rendering failed' });
  expect(useEditorStore.getState()).toMatchObject({
    showOriginal: false,
    toolBefore: null,
    previewOverride: null
  });
  // Recovery frame renders the edited photo again.
  if (complete.length > 0) {
    await act(async () => complete.shift()!(nativeFrame()));
  }
  // Working held Before keeps showOriginal and previewOverride active.
  act(() => {
    useEditorStore.setState({
      showOriginal: true,
      previewOverride: { ...structuredClone(INITIAL_ADJUSTMENTS) }
    });
  });
  await act(async () => complete.shift()!(nativeFrame()));
  expect(useEditorStore.getState().showOriginal).toBe(true);
  expect(useEditorStore.getState().previewOverride).not.toBeNull();
  useEditorStore.setState({ showOriginal: false, previewOverride: null });
});

it('develops an open TIFF again under new preferences and renders with its current recipe', async () => {
  const adjustments = { ...structuredClone(INITIAL_ADJUSTMENTS), exposure: 0.7, aiDenoise: 50 };
  useEditorStore.setState({
    selectedImage: { ...photo('/first.tiff'), isRaw: false, isDecoded: true },
    adjustments,
    aiDenoiseBusy: false
  });
  mount();
  await finish();
  act(() => {
    const { selectedImage } = useEditorStore.getState();
    useEditorStore.setState({ selectedImage: { ...selectedImage!, decoderStale: 1 } });
  });
  const invocations = vi.mocked(invoke).mock.calls;
  expect(invocations).toContainEqual([
    Invokes.ApplyAiDenoise,
    expect.objectContaining({ path: '/first.tiff', amount: 0 })
  ]);
  expect(useEditorStore.getState().aiDenoiseBusy).toBe(false);
  await act(async () => (complete.shift() as unknown as (value: number) => void)(0));
  expect(useEditorStore.getState().selectedImage?.decoderStale).toBe(0);
  expect(useEditorStore.getState().adjustments).toBe(adjustments);
  expect(invocations.filter(([name]) => name === Invokes.ApplyAiDenoise)).toHaveLength(1);
  expect(calls()).toHaveLength(2);
  expect(args(1).jsAdjustments.exposure).toBe(0.7);
});

describe('AI Denoise busy note', () => {
  const decoded = (path: string) => ({ ...photo(path), isDecoded: true });
  /** Starts a develop request for AI Denoise and returns how to end it. */
  const startDenoise = () => {
    useEditorStore.setState({
      selectedImage: decoded('/first.dng'),
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), aiDenoise: 50 },
      aiDenoiseBusy: false
    });
    mount();
    const index = vi.mocked(invoke).mock.calls.findIndex(([name]) => name === Invokes.ApplyAiDenoise);
    expect(index).toBeGreaterThanOrEqual(0);
    expect(useEditorStore.getState().aiDenoiseBusy).toBe(true);
    return { resolve: complete[index] as unknown as (value: number) => void, reject: fail[index] };
  };

  it('clears when the request ends after another photograph opened', async () => {
    const request = startDenoise();
    act(() => useEditorStore.setState({ selectedImage: photo('/second.dng', false) }));
    await act(async () => request.resolve(50));
    expect(useEditorStore.getState().aiDenoiseBusy).toBe(false);
  });

  it('clears when the request is cancelled', async () => {
    const request = startDenoise();
    await act(async () => request.reject({ code: 'cancelled', message: 'Load cancelled' }));
    expect(useEditorStore.getState().aiDenoiseBusy).toBe(false);
    expect(toast.error).not.toHaveBeenCalled();
  });

  it('cancels silently a develop that a newer load superseded', async () => {
    // The rejection `apply_ai_denoise` gives when publish_loaded_image finds a
    // newer load: no error, and the amount is not marked as failed.
    const request = startDenoise().reject;
    await act(async () => request({ code: 'cancelled', message: 'Load cancelled' }));
    expect(toast.error).not.toHaveBeenCalled();
    expect(useEditorStore.getState().selectedImage).not.toHaveProperty('aiDenoiseFailed');
    expect(useEditorStore.getState().aiDenoiseBusy).toBe(false);
  });

  it('a failed develop frees Develop and the next amount runs, without retrying the failed one', async () => {
    const request = startDenoise();
    await act(async () => request.reject({ code: 'failed', message: 'model could not run' }));
    const state = useEditorStore.getState();
    expect(state.aiDenoiseBusy).toBe(false);
    expect(state.selectedImage).toMatchObject({ aiDenoiseFailed: 50, aiDenoiseFailedVersion: 1 });
    const denoiseCalls = () => vi.mocked(invoke).mock.calls.filter(([name]) => name === Invokes.ApplyAiDenoise).length;
    // The failed amount is not asked for again (no loop) ...
    expect(denoiseCalls()).toBe(1);
    // ... and another amount is: nothing is left waiting on the failed request.
    act(() => useEditorStore.setState({ adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), aiDenoise: 70 } }));
    expect(denoiseCalls()).toBe(2);
    expect(useEditorStore.getState().aiDenoiseBusy).toBe(true);
  });

  it('keeps the AI bitmaps sent once the source is developed again', async () => {
    const before = new Set(['subject']);
    useEditorStore.setState({ patchesSentToBackend: before });
    const request = startDenoise();
    await act(async () => request.resolve(50));
    // The native side's patch cache belongs to the photograph, not its decode.
    expect(useEditorStore.getState().patchesSentToBackend).toBe(before);
    expect(before.has('subject')).toBe(true);
  });

  it('stays while a newer request runs', async () => {
    const first = startDenoise();
    act(() => useEditorStore.setState({ adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), aiDenoise: 70 } }));
    await act(async () => first.reject({ code: 'cancelled', message: 'Load cancelled' }));
    expect(useEditorStore.getState().aiDenoiseBusy).toBe(true);
  });
});

describe('slider drafts with many photographs selected', () => {
  const selectAll = () => {
    useLibraryStore.setState({
      multiSelectedPaths: Array.from({ length: 200 }, (_, i) => (i ? `/p${i}.dng` : '/first.dng'))
    });
    useMultiViewStore.setState({ active: true });
  };
  const drag = () => {
    const commit = vi.fn();
    const rendered = [1, 2].map((exposure) => renderDraft('/first.dng', { ...INITIAL_ADJUSTMENTS, exposure }, commit));
    flushSliderDraft();
    return { rendered, commit };
  };

  it("renders a drag's moves as drafts in the multi view", async () => {
    selectAll();
    mount();
    await finish();
    const { rendered, commit } = drag();
    // Rendered without a store commit per move: the commit takes the last.
    expect(rendered).toEqual([true, true]);
    expect(
      calls()
        .slice(1)
        .map(([, a]) => (a as { jsAdjustments: { exposure: number } }).jsAdjustments.exposure)
    ).toEqual([1, 2]);
    expect(commit).toHaveBeenCalledExactlyOnceWith('/first.dng', expect.objectContaining({ exposure: 2 }));
  });

  it('commits every move while Edit all selected is on', async () => {
    selectAll();
    useMultiViewStore.setState({ editAll: true });
    mount();
    await finish();
    const { rendered, commit } = drag();
    expect(rendered).toEqual([false, false]);
    expect(calls()).toHaveLength(1);
    expect(commit).not.toHaveBeenCalled();
  });
});

describe('detail on zoom outside Develop', () => {
  const zoomIn = async () => {
    mount();
    await finish();
    act(() => useEditorStore.setState({ displaySize: { width: 3000, height: 2250 } }));
    act(() => vi.advanceTimersByTime(60));
    return calls().length;
  };

  it("renders more detail when the Library's loupe zooms in", async () => {
    useUIStore.setState({ activeView: 'library', libraryLoupe: true, isFullScreen: false });
    expect(await zoomIn()).toBe(2);
  });

  it('renders more detail when the full screen opened from the Library zooms in', async () => {
    useUIStore.setState({ activeView: 'library', libraryLoupe: false, isFullScreen: true });
    expect(await zoomIn()).toBe(2);
  });

  it('asks for no detail while the Library shows its grid', async () => {
    useUIStore.setState({ activeView: 'library', libraryLoupe: false, isFullScreen: false });
    expect(await zoomIn()).toBe(1);
  });
});

describe("grain at the viewer's size", () => {
  const target = (index: number) => (calls()[index][1] as { targetResolution: number }).targetResolution;

  it.each([0, 40])('holds the Grain Amount drag size from pointer down (starting at %i)', async (grainAmount) => {
    const adjustments = { ...structuredClone(INITIAL_ADJUSTMENTS), grainAmount };
    useEditorStore.setState({ adjustments, displaySize: { width: 1000, height: 750 } });
    mount();
    await finish();

    // The press and the store-committed move use the same size as draft moves.
    act(() => useEditorStore.setState({ isSliderDragging: true, grainSliderDrag: 'amount' }));
    expect(target(1)).toBe(1000);
    // From the press on, the drag's frames show the grain exactly (G76/GRN3).
    expect(calls()[1][1]).toMatchObject({ isInteractive: true, grainDrag: true });
    await finish();
    const commit = vi.fn();
    act(() => {
      expect(renderDraft('/first.dng', { ...adjustments, grainAmount: 40 }, commit)).toBe(true);
      expect(renderDraft('/first.dng', { ...adjustments, grainAmount: 0 }, commit)).toBe(true);
      flushSliderDraft();
    });
    expect([target(2), target(3)]).toEqual([1000, 1000]);
    expect([calls()[2][1], calls()[3][1]]).toMatchObject([{ grainDrag: true }, { grainDrag: true }]);
    await finish();
    await finish();
    act(() => useEditorStore.setState({ adjustments: { ...adjustments, grainAmount: 20 } }));
    expect(target(4)).toBe(1000);
    await finish();
    act(() =>
      useEditorStore.setState({
        isSliderDragging: false,
        grainSliderDrag: null,
        adjustments: { ...adjustments, grainAmount: 0 }
      })
    );
    expect(target(5)).toBe(1280);
    expect(calls()[5][1]).not.toHaveProperty('grainDrag');
    await finish();
  });

  it('renders grain once per 2 x 2 pixels while another control is dragged', async () => {
    const adjustments = { ...structuredClone(INITIAL_ADJUSTMENTS), grainAmount: 40 };
    useEditorStore.setState({ adjustments, displaySize: { width: 1000, height: 750 } });
    mount();
    await finish();
    act(() => useEditorStore.setState({ isSliderDragging: true, grainSliderDrag: null }));
    await finish();
    act(() => {
      expect(renderDraft('/first.dng', { ...adjustments, exposure: 0.5 }, vi.fn())).toBe(true);
      flushSliderDraft();
    });
    const drags = calls().filter(([, args]) => (args as { isInteractive: boolean }).isInteractive);
    expect(drags.length).toBeGreaterThan(0);
    for (const [, args] of drags) expect(args).not.toHaveProperty('grainDrag');
  });

  it('renders a smaller frame again when the view zooms back out', async () => {
    useEditorStore.setState({
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), grainAmount: 50 },
      displaySize: { width: 1000, height: 750 }
    });
    mount();
    await finish();
    act(() => useEditorStore.setState({ displaySize: { width: 3000, height: 2250 } }));
    act(() => vi.advanceTimersByTime(60));
    await finish();
    act(() => useEditorStore.setState({ displaySize: { width: 1000, height: 750 } }));
    act(() => vi.advanceTimersByTime(60));
    // One rendered pixel per screen pixel (jsdom: 1 device px per CSS px).
    expect(calls().map((_, i) => target(i))).toEqual([1000, 3000, 1000]);
  });

  it('keeps a larger frame without grain', async () => {
    useEditorStore.setState({ displaySize: { width: 3000, height: 2250 } });
    mount();
    await finish();
    act(() => useEditorStore.setState({ displaySize: { width: 1000, height: 750 } }));
    act(() => vi.advanceTimersByTime(60));
    expect(calls()).toHaveLength(1);
  });

  it("sizes a hovered grain preset's frame as the applied preset's", async () => {
    useEditorStore.setState({
      displaySize: { width: 1000, height: 750 },
      previewOverride: { ...structuredClone(INITIAL_ADJUSTMENTS), grainAmount: 50 }
    });
    mount();
    expect(target(0)).toBe(1000);
  });
});

describe('nextAnalyticsTime', () => {
  it('asks ten times a second on a fixed cadence while frames come every 16.7 ms', () => {
    let last = 0;
    let asked = 0;
    for (let i = 1; i <= 600; i++) {
      const now = 1000 + i * (1000 / 60);
      const next = nextAnalyticsTime(last, now);
      if (next !== null) {
        asked++;
        last = next;
      }
    }
    // 10 s of frames: ten a second (the first starts the cadence).
    expect(asked).toBeGreaterThanOrEqual(99);
    expect(asked).toBeLessThanOrEqual(101);
  });

  it('never asks twice within 100 ms and restarts after a pause', () => {
    expect(nextAnalyticsTime(1000, 1099)).toBeNull();
    expect(nextAnalyticsTime(1000, 1117)).toBe(1100);
    expect(nextAnalyticsTime(1000, 1500)).toBe(1500);
    expect(nextAnalyticsTime(0, 5000)).toBe(5000);
  });
});

describe('sharpening view payload', () => {
  afterEach(() => useEditorStore.getState().setEditor({ sharpenView: null }));
  it('sends the view as the engine reads it (crates/engine view_value) and nothing without it', () => {
    for (const view of ['mask', 'grey'] as const) {
      useEditorStore.getState().setEditor({ sharpenView: view, clipHighlights: false, clipShadows: false });
      const payload = withViewStates(INITIAL_ADJUSTMENTS) as unknown as Record<string, unknown>;
      expect({ sharpenView: payload.sharpenView, showClipping: payload.showClipping }).toEqual(
        sharpenViewPayloads[view]
      );
    }
    useEditorStore.getState().setEditor({ sharpenView: null });
    expect('sharpenView' in withViewStates(INITIAL_ADJUSTMENTS)).toBe(false);
    // The recipe itself never carries it.
    expect('sharpenView' in useEditorStore.getState().adjustments).toBe(false);
  });
});

describe('clipping view payload', () => {
  afterEach(() =>
    useEditorStore.getState().setEditor({ clippingView: null, clipHighlights: false, clipShadows: false })
  );
  it('sends the view as the engine reads it (crates/engine view_value) and nothing without it', () => {
    const sent = () => {
      const payload = withViewStates(INITIAL_ADJUSTMENTS) as unknown as Record<string, unknown>;
      return { clippingView: payload.clippingView, showClipping: payload.showClipping };
    };
    for (const view of ['highlights', 'shadows'] as const) {
      useEditorStore.getState().setEditor({ clippingView: view, clipHighlights: false, clipShadows: false });
      expect(sent()).toEqual(clippingViewPayloads[view]);
    }
    // With the J warnings on, the warnings stay as they are: the engine
    // shows the view instead and the warnings again once it ends.
    useEditorStore.getState().setEditor({ clippingView: 'highlights', clipHighlights: true, clipShadows: true });
    expect(sent()).toEqual(clippingViewPayloads.highlightsWithWarnings);
    useEditorStore.getState().setEditor({ clippingView: null });
    expect('clippingView' in withViewStates(INITIAL_ADJUSTMENTS)).toBe(false);
    expect(sent().showClipping).toBe(1);
    expect('clippingView' in useEditorStore.getState().adjustments).toBe(false);
  });
});

it('requests JPEG at the Linux full zoom target even when no larger frame is needed', async () => {
  useSettingsStore.setState({ osPlatform: 'linux' });
  useEditorStore.setState({ displaySize: { width: 4000, height: 3000 } });
  mount();
  await finish();
  expect(calls()[0][1]).not.toHaveProperty('browserFullZoom');
  act(() => useEditorStore.setState({ browserFullZoom: true }));
  act(() => vi.advanceTimersByTime(60));
  expect(calls()[1][1]).toMatchObject(browserFullZoomArgs);
  await finish();
  act(() => useEditorStore.setState({ browserFullZoom: false }));
  act(() => vi.advanceTimersByTime(60));
  expect(calls()[2][1]).not.toHaveProperty('browserFullZoom');
});

it.each([true, false])('requests the full visible region on zoom and slider release (dynamic %s)', async (dynamic) => {
  vi.stubGlobal('devicePixelRatio', 2);
  try {
    useSettingsStore.setState({ appSettings: { enableZoomHifi: dynamic, useFullDpiRendering: false } } as never);
    const fit = { width: 1200, height: 800 };
    const actual = { width: 3000, height: 2000 };
    useEditorStore.setState({
      originalSize: { width: 6000, height: 4000 },
      displaySize: fit,
      baseRenderSize: { ...fit, offsetX: 0, offsetY: 0, containerWidth: 1200, containerHeight: 800, margin: 0 }
    });
    const transform = { scale: 1, positionX: 0, positionY: 0 };
    const viewer = { current: { instance: { targetTransformState: transform } } };
    const refs = {
      previewJobIdRef: { current: 0 },
      latestRenderedJobIdRef: { current: 0 },
      currentResRef: { current: 0 }
    };
    renderHook(() => useImageProcessing(viewer as never, { current: null }, refs));
    expect(calls()[0][1]).toMatchObject({ targetResolution: dynamic ? 1536 : 1920, roi: null });
    await finish();
    transform.scale = 2.5;
    act(() => useEditorStore.setState({ displaySize: actual, browserFullZoom: true }));
    act(() => vi.advanceTimersByTime(60));
    const settled = { targetResolution: 6000, isInteractive: false, browserFullZoom: true, roi: expect.any(Array) };
    expect(calls()[1][1]).toMatchObject(settled);
    await finish();
    act(() => useEditorStore.setState({ isSliderDragging: true }));
    expect(calls()[2][1]).toMatchObject({ targetResolution: dynamic ? 3840 : 1920, isInteractive: true });
    act(() => useEditorStore.setState({ isSliderDragging: false }));
    expect(calls()[3][1]).toMatchObject(settled);
    expect(args(3).sequence).toBeGreaterThan(args(2).sequence);
    // A delayed error from the draft must not resubmit it with a newer sequence.
    await act(async () => fail[2]({ code: 'mask_parameters_missing' }));
    act(() => vi.advanceTimersByTime(100));
    expect(calls()).toHaveLength(4);
  } finally {
    vi.unstubAllGlobals();
  }
});

it('refreshes a native region after a pan beyond its margin even before the previous reply', async () => {
  useEditorStore.setState({
    originalSize: { width: 6000, height: 4000 },
    displaySize: { width: 6000, height: 4000 },
    browserFullZoom: true,
    baseRenderSize: {
      width: 1200,
      height: 800,
      offsetX: 0,
      offsetY: 0,
      containerWidth: 1200,
      containerHeight: 800,
      margin: 0
    }
  });
  const transform = { scale: 5, positionX: -2000, positionY: -1500 };
  const viewer = { current: { instance: { targetTransformState: transform } } };
  const refs = {
    previewJobIdRef: { current: 0 },
    latestRenderedJobIdRef: { current: 0 },
    currentResRef: { current: 0 }
  };
  renderHook(() => useImageProcessing(viewer as never, { current: null }, refs));
  const settle = () => act(() => useEditorStore.setState((s) => ({ viewSettled: s.viewSettled + 1 })));
  expect(calls()).toHaveLength(1);
  transform.positionX -= 50;
  settle();
  expect(calls()).toHaveLength(1);
  transform.positionX -= 400;
  settle();
  expect(calls()).toHaveLength(2);
  expect(calls()[1][1]).toMatchObject({ targetResolution: 6000, browserFullZoom: true });
  expect(args(1).roi).not.toEqual(args(0).roi);
  settle();
  expect(calls()).toHaveLength(2);
});

it('supersedes an outstanding native pan immediately on return to Fit', async () => {
  vi.stubGlobal('devicePixelRatio', 2);
  try {
    useSettingsStore.setState({ osPlatform: 'windows' });
    const fit = { width: 800, height: 533 };
    useEditorStore.setState({
      originalSize: { width: 6000, height: 4000 },
      displaySize: { width: 3000, height: 2000 },
      browserFullZoom: true,
      baseRenderSize: { ...fit, offsetX: 0, offsetY: 0, containerWidth: 800, containerHeight: 533, margin: 0 }
    });
    const transform = { scale: 3.75, positionX: -800, positionY: -500 };
    const viewer = { current: { instance: { targetTransformState: transform } } };
    const refs = {
      previewJobIdRef: { current: 0 },
      latestRenderedJobIdRef: { current: 0 },
      currentResRef: { current: 0 }
    };
    renderHook(() => useImageProcessing(viewer as never, { current: null }, refs));
    await finish();
    transform.positionX -= 400;
    act(() => useEditorStore.setState((s) => ({ viewSettled: s.viewSettled + 1 })));
    expect(calls()[1][1]).toMatchObject({ browserFullZoom: true, targetResolution: 6000 });
    Object.assign(transform, { scale: 1, positionX: 0, positionY: 0 });
    act(() => useEditorStore.setState({ displaySize: fit, browserFullZoom: false }));
    // No debounce or pan reply before the worker can discard the region.
    expect(calls()).toHaveLength(3);
    expect(calls()[2][1]).toMatchObject({ targetResolution: 1024, roi: null, isInteractive: false });
    expect(args(2)).not.toHaveProperty('browserFullZoom');
    expect(args(2).sequence).toBeGreaterThan(args(1).sequence);
    await finish();
    act(() => vi.advanceTimersByTime(500));
    expect(calls()).toHaveLength(3);
  } finally {
    vi.unstubAllGlobals();
  }
});

it('uses the crop as the source size at actual pixels', () => {
  vi.stubGlobal('devicePixelRatio', 2);
  try {
    useUIStore.setState({ activePanel: Panel.Adjustments });
    useEditorStore.setState({
      originalSize: { width: 6000, height: 4000 },
      displaySize: { width: 1500, height: 1000 },
      adjustments: { ...INITIAL_ADJUSTMENTS, crop: { x: 40, y: 20, width: 3000, height: 2000, unit: 'px' } }
    });
    mount();
    expect(calls()[0][1]).toMatchObject({ targetResolution: 3000 });
  } finally {
    vi.unstubAllGlobals();
  }
});
