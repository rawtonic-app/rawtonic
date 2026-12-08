// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, renderHook } from '@testing-library/react';
import { createElement } from 'react';
import { notify as toast, type NotifyOptions } from '../activity/notify';
import { invoke } from '@tauri-apps/api/core';
import {
  EDIT_ALL_LIVE_MS,
  EDIT_ALL_SETTLE_MS,
  editAllNotSaved,
  livePatch,
  useEditAllSelected
} from './useEditAllSelected';
import { useEditorStore } from '../store/useEditorStore';
import { flushRecipeSaves, waitForPendingMetadataSave } from './useEditorActions';
import '../i18n';
import { useLibraryStore } from '../store/useLibraryStore';
import { useMultiViewStore } from '../store/useMultiViewStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { Invokes } from '../components/ui/AppProperties';
import { flushBeforeQuit, switchLibraryAfterSaves, type UnsavedChoice } from '../utils/quit';
import { INITIAL_ADJUSTMENTS, LUT_SELECTION_KEYS, LUT_VERSION, type Adjustments } from '../utils/adjustments';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve()) }));
vi.mock('../activity/notify', () => ({ notify: { error: vi.fn(), success: vi.fn(), dismiss: vi.fn() } }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: vi.fn() }));

const selection = ['/s/a.CR3', '/s/b.CR3', '/s/c.CR3'];
const pasted = () =>
  vi
    .mocked(invoke)
    .mock.calls.filter(([command]) => command === Invokes.ApplyAdjustmentsToPaths)
    .map(([, args]) => {
      const { paths, adjustments } = args as { paths: string[]; adjustments: Partial<Adjustments> };
      return { paths, adjustments };
    });
/** Where each write said its settings come from. */
const pastedFrom = () =>
  vi
    .mocked(invoke)
    .mock.calls.filter(([command]) => command === Invokes.ApplyAdjustmentsToPaths)
    .map(([, args]) => (args as { paste: unknown }).paste);

const live = () =>
  vi
    .mocked(invoke)
    .mock.calls.filter(([command]) => command === Invokes.SetMultiViewLive)
    .map(([, args]) => (args as { patch: Partial<Adjustments> | null }).patch);

function edit(change: Partial<Adjustments>) {
  act(() => useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, ...change } as Adjustments })));
}

/** The batch write as the backend answers it (`RecipeBatch`). */
const batchWritten = (command: string) =>
  Promise.resolve(command === Invokes.ApplyAdjustmentsToPaths ? { changes: [] } : undefined);

beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  vi.mocked(invoke).mockImplementation(batchWritten as never);
  useSettingsStore.setState({ osPlatform: 'macos' });
  useLibraryStore.setState({ multiSelectedPaths: selection });
  useEditorStore.setState({
    selectedImage: { path: '/s/b.CR3', isReady: true, width: 6000, height: 4000 } as never,
    adjustments: { ...INITIAL_ADJUSTMENTS } as Adjustments
  });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe('Edit all selected', () => {
  it('shows an edit on Linux browser cells at once, before their recipes are written', async () => {
    useSettingsStore.setState({ osPlatform: 'linux' });
    const before = useMultiViewStore.getState();
    renderHook(() => useEditAllSelected(true, selection));
    edit({ exposure: 0.5 });
    // Live at once: the backend has it, then the cells ask for their frames.
    expect(live()).toEqual([{ exposure: 0.5 }]);
    // For the other selected photographs only (a pinned reference keeps its own).
    const sent = vi.mocked(invoke).mock.calls.find(([command]) => command === Invokes.SetMultiViewLive)!;
    expect((sent[1] as { paths: string[] }).paths).toEqual(['/s/a.CR3', '/s/c.CR3']);
    await act(async () => {});
    expect(useMultiViewStore.getState().liveRevision).toBe(before.liveRevision + 1);
    expect(pasted()).toEqual([]);
    // Written once the edit settles, in the background.
    await act(async () => {
      vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
    });
    expect(pasted()).toEqual([{ paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { exposure: 0.5 } }]);
    expect(useMultiViewStore.getState().recipeRevision).toBe(before.recipeRevision + 1);
    expect(live().at(-1)).toBeNull();
  });

  it('writes an edit not settled yet when the app quits', async () => {
    renderHook(() => useEditAllSelected(true, selection));
    edit({ exposure: 0.5 });
    edit({ contrast: 12 });
    expect(pasted()).toEqual([]);
    // Quit within the settle time: written (and waited for) before it quits.
    await act(async () => {
      expect(await flushBeforeQuit()).toEqual([]);
    });
    expect(pasted()).toEqual([{ paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { exposure: 0.5, contrast: 12 } }]);
    // Written once: the settle timer has nothing left.
    act(() => vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10));
    expect(pasted()).toHaveLength(1);
  });

  it('writes a slider drag once it pauses, however many values it showed live', () => {
    renderHook(() => useEditAllSelected(true, selection));
    for (let i = 1; i <= 20; i++) {
      edit({ exposure: i / 20 });
      act(() => vi.advanceTimersByTime(EDIT_ALL_LIVE_MS));
    }
    expect(pasted()).toEqual([]);
    expect(live().length).toBeGreaterThan(10);
    act(() => vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10));
    expect(pasted()).toEqual([{ paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { exposure: 1 } }]);
  });

  it('applies what an edit of the primary changed to the other selected photographs', () => {
    renderHook(() => useEditAllSelected(true, selection));
    edit({ exposure: 0.5 });
    edit({ exposure: 0.8, contrast: 10 });
    expect(pasted()).toEqual([]);
    act(() => vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10));
    expect(pasted()).toEqual([{ paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { exposure: 0.8, contrast: 10 } }]);
    // The primary keeps its own edit (and its own history).
    expect(useEditorStore.getState().adjustments.exposure).toBe(0.8);
    // The others get its layers, their AI detections made on each of them.
    expect(pastedFrom()).toEqual([{ source: '/s/b.CR3', replaceLayers: true }]);
  });

  it('does not send an AI detection made on the primary to the others', () => {
    const sky = (data: string | null, pending: boolean) => ({
      id: 'l',
      name: 'Sky',
      visible: true,
      invert: false,
      opacity: 100,
      adjustments: {},
      subMasks: [
        {
          id: 's',
          type: 'ai-sky',
          visible: true,
          invert: false,
          opacity: 100,
          mode: 'additive',
          parameters: { maskDataBase64: data, ...(pending ? { detectPending: true } : {}) }
        }
      ]
    });
    act(() =>
      useEditorStore.setState({
        adjustments: { ...useEditorStore.getState().adjustments, masks: [sky(null, true)] as never }
      })
    );
    renderHook(() => useEditAllSelected(true, selection));
    edit({ masks: [sky('data:own', false)] as never });
    act(() => vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10));
    expect(pasted()).toEqual([]);
  });

  it('sends an AI detection made on the primary to its virtual copies, which share its pixels', () => {
    const sky = (data: string | null) => ({
      id: 'l',
      name: 'Sky',
      visible: true,
      invert: false,
      opacity: 100,
      adjustments: {},
      subMasks: [
        {
          id: 's',
          type: 'ai-sky',
          visible: true,
          invert: false,
          opacity: 100,
          mode: 'additive',
          parameters: { maskDataBase64: data }
        }
      ]
    });
    act(() =>
      useEditorStore.setState({
        adjustments: { ...useEditorStore.getState().adjustments, masks: [sky(null)] as never }
      })
    );
    renderHook(() => useEditAllSelected(true, [...selection, '/s/b.CR3?vc=c0ffee']));
    edit({ masks: [sky('data:own')] as never });
    act(() => vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10));
    expect(pasted()).toEqual([{ paths: ['/s/b.CR3?vc=c0ffee'], adjustments: { masks: [sky('data:own')] } }]);
  });

  it("carries layers' Whites as the amount they render with a detection sent to the primary's copies", () => {
    const sky = (data: string | null) => ({
      id: 'l',
      name: 'Sky',
      visible: true,
      invert: false,
      opacity: 100,
      adjustments: { whites: 50 },
      subMasks: [
        {
          id: 's',
          type: 'ai-sky',
          visible: true,
          invert: false,
          opacity: 100,
          mode: 'additive',
          parameters: { maskDataBase64: data }
        }
      ]
    });
    act(() =>
      useEditorStore.setState({
        adjustments: { ...useEditorStore.getState().adjustments, toneVersion: 17, masks: [sky(null)] as never }
      })
    );
    renderHook(() => useEditAllSelected(true, [...selection, '/s/b.CR3?vc=c0ffee']));
    edit({ masks: [sky('data:own')] as never });
    act(() => vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10));
    // Version 17's layer Whites +50 render the amount 74.
    expect(pasted()[0].adjustments.masks![0].adjustments.whites).toBe(74);
  });

  it('carries a Whites change as the amount it renders, without the tone version', () => {
    act(() => useEditorStore.setState({ adjustments: { ...useEditorStore.getState().adjustments, toneVersion: 17 } }));
    renderHook(() => useEditAllSelected(true, selection));
    edit({ whites: 50 });
    act(() => vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10));
    expect(pasted()[0].adjustments).toEqual({ whites: 74 });
  });

  it('takes away from the others a setting the primary no longer has', () => {
    act(() =>
      useEditorStore.setState({
        adjustments: { ...useEditorStore.getState().adjustments, whiteBalance: 'custom', wbTemperature: 2850 } as never
      })
    );
    renderHook(() => useEditAllSelected(true, selection));
    const asShot = { ...useEditorStore.getState().adjustments } as Record<string, unknown>;
    delete asShot.whiteBalance;
    delete asShot.wbTemperature;
    act(() => useEditorStore.setState({ adjustments: asShot as never }));
    act(() => vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10));
    expect(pasted()[0].adjustments).toMatchObject({ whiteBalance: null, wbTemperature: null });
  });

  it('has the other cells developed again once their recipes are written', async () => {
    const before = useMultiViewStore.getState().recipeRevision;
    renderHook(() => useEditAllSelected(true, selection));
    edit({ exposure: 0.3 });
    act(() => vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10));
    vi.useRealTimers();
    await vi.waitFor(() => expect(useMultiViewStore.getState().recipeRevision).toBe(before + 1));
  });

  it('does nothing while off (the default)', () => {
    renderHook(() => useEditAllSelected(false, selection));
    edit({ exposure: 0.5 });
    act(() => vi.advanceTimersByTime(1000));
    expect(pasted()).toEqual([]);
  });

  it('does not copy a photograph being opened or its recipe arriving', () => {
    renderHook(() => useEditAllSelected(true, selection));
    act(() =>
      useEditorStore.setState({
        selectedImage: { path: '/s/a.CR3', isReady: false } as never,
        adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 2 } as Adjustments
      })
    );
    act(() =>
      useEditorStore.setState({
        selectedImage: { path: '/s/a.CR3', isReady: true } as never,
        adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 1 } as Adjustments
      })
    );
    act(() => vi.advanceTimersByTime(1000));
    expect(pasted()).toEqual([]);
  });

  it('does not copy the default aspect ratio the full decode adapts on a ready photograph', () => {
    renderHook(() => useEditAllSelected(true, selection));
    act(() =>
      useEditorStore.setState((state) => ({
        selectedImage: { ...state.selectedImage!, width: 6024, height: 4020, isDecoded: true },
        adjustments: { ...state.adjustments, aspectRatio: 6024 / 4020 }
      }))
    );
    act(() => vi.advanceTimersByTime(1000));
    expect(pasted()).toEqual([]);
    expect(live()).toEqual([]);
  });

  it('leaves per-photograph retouching on the primary', () => {
    renderHook(() => useEditAllSelected(true, selection));
    edit({ spots: [{ id: 's' }] } as unknown as Partial<Adjustments>);
    act(() => vi.advanceTimersByTime(1000));
    expect(pasted()).toEqual([]);
  });

  it('writes what was gathered when it is switched off', () => {
    const { rerender } = renderHook(({ on }) => useEditAllSelected(on, selection), {
      initialProps: { on: true }
    });
    edit({ saturation: 20 });
    rerender({ on: false });
    expect(pasted()).toEqual([{ paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { saturation: 20 } }]);
  });

  it('writes a gathered edit to all the others when the primary switches to one of them', () => {
    renderHook(() => useEditAllSelected(true, selection));
    edit({ exposure: 0.5 });
    act(() => useEditorStore.setState({ selectedImage: { path: '/s/a.CR3', isReady: false } as never }));
    expect(pasted()).toEqual([{ paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { exposure: 0.5 } }]);
    // The new primary reads its recipe after that write.
    expect(waitForPendingMetadataSave('/s/a.CR3')).toBeDefined();
    act(() => vi.advanceTimersByTime(1000));
    expect(pasted()).toHaveLength(1);
  });

  it('writes to the photographs selected when the edit was made, though the selection changed', () => {
    const { rerender } = renderHook(({ on, paths }) => useEditAllSelected(on, paths), {
      initialProps: { on: true, paths: selection }
    });
    edit({ exposure: 0.5 });
    rerender({ on: false, paths: ['/s/b.CR3'] });
    expect(pasted()).toEqual([{ paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { exposure: 0.5 } }]);
  });

  it("sends the primary's AI Denoise version with an AI Denoise edit", async () => {
    useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, aiDenoiseVersion: 5 } as Adjustments }));
    renderHook(() => useEditAllSelected(true, selection));
    edit({ aiDenoise: 50 });
    await act(async () => {
      vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
    });
    expect(pasted()).toEqual([
      // The primary renders Full (no quality): so do the others.
      { paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { aiDenoise: 50, aiDenoiseVersion: 5, aiDenoiseQuality: 'full' } }
    ]);
  });

  it("sends the primary's AI Denoise quality with an AI Denoise edit", async () => {
    useEditorStore.setState((state) => ({
      adjustments: { ...state.adjustments, aiDenoiseVersion: 5, aiDenoiseQuality: 'fast' } as Adjustments
    }));
    renderHook(() => useEditAllSelected(true, selection));
    edit({ aiDenoise: 50 });
    await act(async () => {
      vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
    });
    expect(pasted()).toEqual([
      { paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { aiDenoise: 50, aiDenoiseVersion: 5, aiDenoiseQuality: 'fast' } }
    ]);
  });

  it("sends the primary's sharpening response with sharpening edits, and response 1 for an undo to none", async () => {
    useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, sharpenVersion: 2 } as Adjustments }));
    renderHook(() => useEditAllSelected(true, selection));
    edit({ sharpness: 80 });
    // Live and written alike, so cells of response-1 photographs do not jump.
    expect(live()).toEqual([{ sharpness: 80, sharpenVersion: 2 }]);
    await act(async () => {
      vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
    });
    expect(pasted()).toEqual([{ paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { sharpness: 80, sharpenVersion: 2 } }]);
    // Undo to a recipe from before the key: the others go back to response 1 too.
    edit({ sharpenVersion: undefined });
    await act(async () => {
      vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
    });
    await act(async () => {
      await Promise.resolve();
    });
    expect(pasted().at(-1)).toEqual({ paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { sharpenVersion: 1 } });
  });

  it("sends the primary's Clarity response with Clarity edits", async () => {
    useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, clarityVersion: 2 } as Adjustments }));
    renderHook(() => useEditAllSelected(true, selection));
    edit({ clarity: 30 });
    expect(live()).toEqual([{ clarity: 30, clarityVersion: 2 }]);
    await act(async () => {
      vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
    });
    expect(pasted()).toEqual([{ paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { clarity: 30, clarityVersion: 2 } }]);
  });

  it("sends the primary's B&W mix response with mix edits", async () => {
    useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, bwVersion: 2 } as Adjustments }));
    renderHook(() => useEditAllSelected(true, selection));
    const mix = { red: 0, orange: 0, yellow: 0, green: 0, aqua: 0, blue: -30, purple: 0, magenta: 0 };
    edit({ grayMixer: mix });
    expect(live()).toEqual([{ grayMixer: mix, bwVersion: 2 }]);
    await act(async () => {
      vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
    });
    expect(pasted()).toEqual([{ paths: ['/s/a.CR3', '/s/c.CR3'], adjustments: { grayMixer: mix, bwVersion: 2 } }]);
  });

  it("does not send the primary's look with a reading black and white moved it to", async () => {
    // A saved edit whose built-in look has an older reading (LOOKGR1).
    const look = { lutPath: '/res/Warm 200.cube', lutIsSceneReferred: true, lutVersion: 2 };
    useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, ...look } as Adjustments }));
    renderHook(() => useEditAllSelected(true, selection));
    // Black and white turned on: `updateAdjustments` moves the reading along.
    edit({ blackAndWhite: true, lutVersion: LUT_VERSION });
    await act(async () => {
      vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
    });
    const sent = (pasted() as { adjustments: Partial<Adjustments> }[]).map((p) => p.adjustments);
    expect(sent).toHaveLength(1);
    expect(sent[0].blackAndWhite).toBe(true);
    for (const key of LUT_SELECTION_KEYS) expect(key in sent[0]).toBe(false);
    // The same look picked again on an edit whose old reading hides a
    // vignette is a LUT choice: it goes whole.
    edit({ blackAndWhite: false, vignetteAmount: -30, lutVersion: 2 });
    edit({ lutVersion: LUT_VERSION });
    await act(async () => {
      vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
    });
    const again = (pasted() as { adjustments: Partial<Adjustments> }[]).at(-1)!.adjustments;
    expect(again).toMatchObject({ lutPath: '/res/Warm 200.cube', lutVersion: LUT_VERSION });
  });

  it('sends the same look chosen again on a primary whose reading could move, whole (review r2 of LOOKGR2)', async () => {
    // An old look that renders alike in the current reading, chosen again:
    // only its reading changes, and that is a LUT choice for all.
    const look = { lutPath: '/res/Warm 200.cube', lutIsSceneReferred: true, lutVersion: 3 };
    useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, ...look } as Adjustments }));
    renderHook(() => useEditAllSelected(true, selection));
    edit({ lutVersion: LUT_VERSION });
    await act(async () => {
      vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
    });
    const sent = (pasted() as { adjustments: Partial<Adjustments> }[]).at(-1)!.adjustments;
    expect(sent).toMatchObject({ lutPath: '/res/Warm 200.cube', lutVersion: LUT_VERSION });
  });

  it("does not send the primary's look with the undo of an edit that moved its reading (review r1 of LOOKGR1)", async () => {
    const look = { lutPath: '/res/Warm 200.cube', lutIsSceneReferred: true, lutVersion: 3 };
    useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, ...look } as Adjustments }));
    renderHook(() => useEditAllSelected(true, selection));
    // A vignette moved the primary's reading; its undo moves it back.
    edit({ vignetteAmount: -30, lutVersion: LUT_VERSION });
    await act(async () => {
      vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
    });
    edit({ vignetteAmount: 0, lutVersion: 3 });
    await act(async () => {
      vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
    });
    const sent = (pasted() as { adjustments: Partial<Adjustments> }[]).map((p) => p.adjustments);
    expect(sent.map((s) => s.vignetteAmount)).toEqual([-30, 0]);
    // Each other photograph keeps its own look; the backend moves its own
    // reading by the same rule (engine `move_look_reading`).
    for (const patch of sent) for (const key of LUT_SELECTION_KEYS) expect(key in patch).toBe(false);
  });

  it('does not send a sharpening response live for a mask-only edit', () => {
    renderHook(() => useEditAllSelected(true, selection));
    edit({ masks: [{ id: 'm', adjustments: { sharpness: 30 }, subMasks: [] }] } as unknown as Partial<Adjustments>);
    // Drawn masks are written framed, not shown live: nothing to send.
    expect(live().filter((patch) => patch && 'sharpenVersion' in patch)).toEqual([]);
  });

  describe('live on the other cells', () => {
    it('sends the changes not yet written while the primary is edited', () => {
      renderHook(() => useEditAllSelected(true, selection));
      edit({ exposure: 0.5 });
      expect(live()).toEqual([{ exposure: 0.5 }]);
      // At most one update per display frame; the newest values win.
      edit({ exposure: 0.6 });
      edit({ exposure: 0.7, contrast: 5 });
      expect(live()).toHaveLength(1);
      act(() => vi.advanceTimersByTime(EDIT_ALL_LIVE_MS));
      expect(live().at(-1)).toEqual({ exposure: 0.7, contrast: 5 });
    });

    it('keeps them live until they are written, then lets the recipes show them', async () => {
      let written!: () => void;
      vi.mocked(invoke).mockImplementation((command) =>
        command === Invokes.ApplyAdjustmentsToPaths
          ? new Promise((resolve) => {
              written = () => resolve({ changes: [] });
            })
          : Promise.resolve()
      );
      renderHook(() => useEditAllSelected(true, selection));
      edit({ exposure: 0.5 });
      act(() => vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10));
      expect(pasted()).toHaveLength(1);
      // Being written: still live, with the next edit added.
      edit({ contrast: 8 });
      act(() => vi.advanceTimersByTime(EDIT_ALL_LIVE_MS));
      expect(live().at(-1)).toEqual({ exposure: 0.5, contrast: 8 });
      vi.useRealTimers();
      await act(async () => written());
      await vi.waitFor(() => expect(live().at(-1)).toEqual({ contrast: 8 }));
      vi.mocked(invoke).mockImplementation(batchWritten as never);
    });

    it('clears the live changes when it is switched off and they are written', async () => {
      const { rerender } = renderHook(({ on }) => useEditAllSelected(on, selection), {
        initialProps: { on: true }
      });
      edit({ exposure: 0.4 });
      rerender({ on: false });
      vi.useRealTimers();
      await vi.waitFor(() => expect(live().at(-1)).toBeNull());
    });

    it('never shows drawn masks live (they are framed per photograph)', () => {
      expect(livePatch({ masks: [] } as Partial<Adjustments>)).toBeNull();
      expect(livePatch({ masks: [], exposure: 1 } as Partial<Adjustments>)).toEqual({ exposure: 1 });
    });
  });

  describe('at a library switch', () => {
    // The backend as the write command sees it: written into the library
    // open now.
    let active: string;
    let written: Record<string, string[]>;
    let failing: boolean;
    let opened: () => void;
    beforeEach(() => {
      active = 'A';
      written = { A: [], B: [] };
      failing = false;
      vi.mocked(invoke).mockImplementation(async (command, args) => {
        if (command === Invokes.ApplyAdjustmentsToPaths) {
          if (failing) throw new Error('database is locked');
          written[active].push(...(args as { paths: string[] }).paths);
          // (`RecipeBatch`: the recipes it changed.)
          return { changes: [] };
        }
        return undefined;
      });
    });
    const openB = () =>
      new Promise<string>((resolve) => {
        opened = () => {
          active = 'B';
          resolve('B');
        };
      });

    it('writes what was gathered into the library being left, and nothing made during the switch into the next', async () => {
      renderHook(() => useEditAllSelected(true, selection));
      edit({ exposure: 0.5 });
      // Switched within the settle time: the edit is written into A first.
      const switched = switchLibraryAfterSaves(openB, async () => 'cancel');
      await act(async () => {
        await vi.waitFor(() => expect(written.A).toEqual(['/s/a.CR3', '/s/c.CR3']));
      });
      // An edit of the photograph still shown while B opens belongs to A.
      edit({ exposure: 0.9 });
      await act(async () => {
        opened();
        expect(await switched).toBe('B');
        vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
      });
      expect(written.B).toEqual([]);
      expect(pasted()).toHaveLength(1);
    });

    /** The failure notice last shown, rendered (it carries Try again). */
    const failureNotice = () => {
      const [text, options] = vi.mocked(toast.error).mock.calls.at(-1)! as [string, NotifyOptions];
      return render(
        createElement(
          'div',
          null,
          createElement('p', null, text),
          ...(options.actions ?? []).map((action) =>
            createElement('button', { key: action.label, type: 'button', onClick: () => action.run() }, action.label)
          )
        )
      );
    };
    async function failedWrite() {
      renderHook(() => useEditAllSelected(true, selection));
      failing = true;
      edit({ exposure: 0.5 });
      await act(async () => {
        vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
      });
      failing = false;
    }

    it('is written before an export reads the recipes', async () => {
      renderHook(() => useEditAllSelected(true, selection));
      edit({ exposure: 0.5 });
      // Exported within the settle time: written first.
      await act(async () => {
        expect(await flushRecipeSaves()).toEqual([]);
      });
      expect(written.A).toEqual(['/s/a.CR3', '/s/c.CR3']);
    });

    it('shows a failed write with the photos not saved; Try again sends it to them once more', async () => {
      await failedWrite();
      expect(editAllNotSaved()).toEqual(['/s/a.CR3', '/s/c.CR3']);
      const notice = failureNotice();
      expect(notice.container.textContent).toContain('a.CR3, c.CR3');
      // An export is told, and nothing is sent again by itself.
      let unsaved: string[] = [];
      await act(async () => {
        unsaved = await flushRecipeSaves();
      });
      expect(unsaved).toEqual(['/s/a.CR3', '/s/c.CR3']);
      expect(pasted()).toHaveLength(1);
      await act(async () => {
        fireEvent.click(notice.getByRole('button', { name: 'Try again' }));
      });
      await act(async () => {
        unsaved = await flushRecipeSaves();
      });
      expect(unsaved).toEqual([]);
      expect(editAllNotSaved()).toEqual([]);
      expect(pasted().map(({ paths, adjustments }) => [paths, adjustments.exposure])).toEqual([
        [['/s/a.CR3', '/s/c.CR3'], 0.5],
        [['/s/a.CR3', '/s/c.CR3'], 0.5]
      ]);
      expect(written.A).toEqual(['/s/a.CR3', '/s/c.CR3']);
    });

    it('stops counting a photo as not saved once a newer write of those settings is saved', async () => {
      const { rerender } = renderHook(({ on }) => useEditAllSelected(on, selection), { initialProps: { on: true } });
      failing = true;
      edit({ exposure: 0.5 });
      await act(async () => {
        vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
      });
      failing = false;
      rerender({ on: false });
      rerender({ on: true });
      edit({ exposure: 0.9 });
      await act(async () => {
        vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
      });
      expect(editAllNotSaved()).toEqual([]);
      expect(vi.mocked(toast.dismiss)).toHaveBeenCalled();
    });

    it('Try again leaves out the settings a newer save has written since', async () => {
      const { rerender } = renderHook(({ on }) => useEditAllSelected(on, selection), { initialProps: { on: true } });
      failing = true;
      edit({ exposure: 0.5, contrast: 20 });
      await act(async () => {
        vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
      });
      const notice = failureNotice();
      failing = false;
      rerender({ on: false });
      rerender({ on: true });
      edit({ exposure: 0.9 });
      await act(async () => {
        vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
      });
      // Contrast is still not saved.
      expect(editAllNotSaved()).toEqual(['/s/a.CR3', '/s/c.CR3']);
      await act(async () => {
        fireEvent.click(notice.getByRole('button', { name: 'Try again' }));
      });
      const last = pasted().at(-1)!;
      expect(last.paths).toEqual(['/s/a.CR3', '/s/c.CR3']);
      expect(last.adjustments.contrast).toBe(20);
      expect('exposure' in last.adjustments).toBe(false);
      expect(editAllNotSaved()).toEqual([]);
    });

    it('Try again leaves out a LUT choice written since, its reading too', async () => {
      const { rerender } = renderHook(({ on }) => useEditAllSelected(on, selection), { initialProps: { on: true } });
      failing = true;
      edit({ exposure: 0.5, lutPath: '/old.cube', lutVersion: 1 } as Partial<Adjustments>);
      await act(async () => {
        vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
      });
      const notice = failureNotice();
      failing = false;
      rerender({ on: false });
      rerender({ on: true });
      edit({ lutPath: '/ranged.cube', lutVersion: 2 } as Partial<Adjustments>);
      await act(async () => {
        vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
      });
      await act(async () => {
        fireEvent.click(notice.getByRole('button', { name: 'Try again' }));
      });
      const retried = pasted().at(-1)!.adjustments;
      expect(retried.exposure).toBe(0.5);
      expect('lutPath' in retried || 'lutVersion' in retried).toBe(false);
    });

    it('Try again keeps the processing version the remaining settings were made with', async () => {
      act(() =>
        useEditorStore.setState((state) => ({
          adjustments: { ...state.adjustments, sharpenVersion: 6 } as Adjustments
        }))
      );
      const { rerender } = renderHook(({ on }) => useEditAllSelected(on, selection), { initialProps: { on: true } });
      failing = true;
      edit({ sharpness: 65 });
      await act(async () => {
        vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
      });
      const notice = failureNotice();
      failing = false;
      rerender({ on: false });
      rerender({ on: true });
      // A sharpening setting saved since carries the version too.
      edit({ sharpenRadius: 1.4 } as Partial<Adjustments>);
      await act(async () => {
        vi.advanceTimersByTime(EDIT_ALL_SETTLE_MS + 10);
      });
      expect(pasted().at(-1)!.adjustments.sharpenVersion).toBe(6);
      await act(async () => {
        fireEvent.click(notice.getByRole('button', { name: 'Try again' }));
      });
      const retried = pasted().at(-1)!.adjustments;
      expect(retried.sharpness).toBe(65);
      expect(retried.sharpenVersion).toBe(6);
      expect(editAllNotSaved()).toEqual([]);
    });

    it('Retry at a library switch sends a failed write again, into the library it was made in', async () => {
      await failedWrite();
      failing = true;
      const ask = vi.fn(async (): Promise<UnsavedChoice> => {
        failing = false;
        return 'retry';
      });
      const switched = switchLibraryAfterSaves(openB, ask);
      await act(async () => {
        await vi.waitFor(() => expect(written.A).toEqual(['/s/a.CR3', '/s/c.CR3']));
        opened();
        expect(await switched).toBe('B');
      });
      expect(ask).toHaveBeenCalledTimes(1);
      expect(written.B).toEqual([]);
      expect(editAllNotSaved()).toEqual([]);
    });

    it('warns at a library switch while a write failed; Discard leaves it unsent', async () => {
      await failedWrite();
      const ask = vi.fn(async (): Promise<UnsavedChoice> => 'discard');
      const switched = switchLibraryAfterSaves(openB, ask);
      await act(async () => {
        await vi.waitFor(() => expect(ask).toHaveBeenCalledTimes(1));
        opened();
        expect(await switched).toBe('B');
      });
      expect(ask).toHaveBeenCalledWith(['Edits of a.CR3', 'Edits of c.CR3']);
      expect(editAllNotSaved()).toEqual([]);
      expect(written).toEqual({ A: [], B: [] });
      expect(pasted()).toHaveLength(1);
    });
  });
});
