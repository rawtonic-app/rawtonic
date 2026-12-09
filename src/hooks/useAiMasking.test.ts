// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { invoke, listen, listeners } = vi.hoisted(() => {
  const listeners = new Map<string, (event: { payload: unknown }) => void>();
  return {
    invoke: vi.fn(),
    listeners,
    listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
      listeners.set(name, handler);
      return () => listeners.delete(name);
    })
  };
});
vi.mock('@tauri-apps/api/core', () => ({ invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen }));
const { toast } = vi.hoisted(() => ({ toast: { error: vi.fn(), info: vi.fn(), warn: vi.fn(), dismiss: vi.fn() } }));
vi.mock('../activity/notify', () => ({ notify: toast }));

import '../i18n';
import {
  noteLandscapeModelReady,
  AI_MASKING_RECENT_MS,
  AI_MASKS_AHEAD_DELAY_MS,
  AI_MASK_FIRST_USE_END_EVENT,
  AI_MASK_FIRST_USE_EVENT,
  AI_MASK_MEMORY_WAIT_END_EVENT,
  AI_MASK_MEMORY_WAIT_EVENT,
  AI_MASK_SLOW_MODE_END_EVENT,
  AI_MASK_SLOW_MODE_EVENT,
  AI_MODELS_UNLOADED_EVENT,
  AI_WARM_UP_AT_LAUNCH_MS,
  AI_WARM_UP_DELAY_MS,
  handleAiModelsUnloaded,
  objectSelectionBusy,
  openMaskingTools,
  pointAtMaskingTools,
  resetAiMaskSession,
  useAiMasking,
  useAiModelLifecycle,
  warmUpAiMaskModelsAtLaunch
} from './useAiMasking';
import { aiMaskModeOf, computingLabelKey } from '../utils/aiMaskMode';
import { debouncedSetHistory, useEditorStore } from '../store/useEditorStore';
import { aiMaskModeKey, useProcessStore } from '../store/useProcessStore';
import { useUIStore } from '../store/useUIStore';
import { Panel } from '../components/ui/AppProperties';
import { INITIAL_ADJUSTMENTS, INITIAL_MASK_ADJUSTMENTS } from '../utils/adjustments';
import { updateAdjustments, useEditorActions } from './useEditorActions';
import { flushSliderDraft, registerSliderDraftRenderer } from '../utils/sliderDraft';

const layer = (type: string, parameters: Record<string, unknown>) => ({
  id: `layer-${type}`,
  name: 'Imported',
  visible: true,
  invert: false,
  opacity: 100,
  adjustments: {},
  subMasks: [
    {
      id: `sub-${type}`,
      type,
      visible: true,
      invert: false,
      opacity: 100,
      mode: 'additive',
      parameters
    }
  ]
});

beforeEach(() => {
  resetAiMaskSession();
  localStorage.clear();
  invoke.mockReset();
  invoke.mockResolvedValue({ maskDataBase64: 'data:image/png;base64,AAAA' });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('automatic AI masks from imported presets', () => {
  it('computes sky, subject and depth masks that have no data yet, once each', async () => {
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [
          layer('ai-sky', { maskDataBase64: null, grow: 0, feather: 0 }),
          layer('ai-foreground', { maskDataBase64: null, grow: 0, feather: 0 }),
          layer('ai-depth', { maskDataBase64: null })
        ] as never
      }
    });
    const generated = () => invoke.mock.calls.map((c) => c[0]).filter((c) => String(c).startsWith('generate_'));
    const { rerender } = renderHook(() => useAiMasking());
    await waitFor(() => expect(generated()).toHaveLength(3));
    expect(generated()).toContain('generate_ai_sky_mask');
    expect(generated()).toContain('generate_ai_foreground_mask');
    expect(generated()).toContain('generate_ai_depth_mask');
    await waitFor(() => {
      const subs = useEditorStore.getState().adjustments.masks.flatMap((m) => m.subMasks);
      expect(subs.find((s) => s.id === 'sub-ai-sky')?.parameters).toMatchObject({
        maskDataBase64: 'data:image/png;base64,AAAA'
      });
    });
    rerender();
    expect(generated()).toHaveLength(3);
  });

  it('asks for the layers a photo opens with as pending, a layer added later as a click (memory budget)', async () => {
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [
          layer('ai-foreground', { maskDataBase64: null, grow: 0, feather: 0 }),
          layer('ai-sky', { maskDataBase64: null, grow: 0, feather: 0 })
        ] as never
      }
    });
    const calls = (command: string) => invoke.mock.calls.filter((c) => c[0] === command).map((c) => c[1]);
    renderHook(() => useAiMasking());
    await waitFor(() => expect(calls('generate_ai_foreground_mask')).toHaveLength(1));
    await waitFor(() => expect(calls('generate_ai_sky_mask')).toHaveLength(1));
    expect(calls('generate_ai_foreground_mask')[0]).toMatchObject({ pending: true, taskId: 'sub-ai-foreground' });
    expect(calls('generate_ai_sky_mask')[0]).toMatchObject({ pending: true });
    // A new Subject layer while the photo is open: the photographer's click.
    act(() =>
      useEditorStore.setState((state) => ({
        adjustments: {
          ...state.adjustments,
          masks: [
            ...state.adjustments.masks,
            {
              ...layer('ai-foreground', { maskDataBase64: null }),
              id: 'layer-new',
              subMasks: [{ ...layer('ai-foreground', {}).subMasks[0], id: 'sub-new' }]
            }
          ] as never
        }
      }))
    );
    await waitFor(() => expect(calls('generate_ai_foreground_mask')).toHaveLength(2));
    expect(calls('generate_ai_foreground_mask')[1]).toMatchObject({ pending: false, taskId: 'sub-new' });
  });

  it.each(['preset', 'paste', 'sync'] as const)(
    'asks for Sky from a %s as pending on an open photo, and a direct Sky selection as a click',
    async (source) => {
      const path = '/s/a.NEF';
      useUIStore.setState({ activeView: 'editor' });
      useEditorStore.setState({
        selectedImage: { path, isReady: true, isRaw: true } as never,
        adjustments: structuredClone(INITIAL_ADJUSTMENTS)
      });
      const calls = () => invoke.mock.calls.filter(([command]) => command === 'generate_ai_sky_mask');
      const sky = layer('ai-sky', { maskDataBase64: null });
      const { result } = renderHook(() => {
        useAiMasking();
        return useEditorActions();
      });

      await act(async () => {
        await result.current.applyAdjustmentsToPaths(
          { masks: [sky] as never },
          [path],
          source === 'preset' ? {} : { pasteFrom: '/s/b.NEF', asChosen: true, label: source }
        );
      });
      expect(calls()).toHaveLength(1);
      expect(calls()[0][1]).toMatchObject({ path, pending: true });

      act(() =>
        updateAdjustments((current) => ({
          ...current,
          masks: [
            ...current.masks,
            { ...sky, id: 'direct', subMasks: [{ ...sky.subMasks[0], id: 'direct-sky' }] } as never
          ]
        }))
      );
      await waitFor(() => expect(calls()).toHaveLength(2));
      expect(calls()[1][1]).toMatchObject({ path, taskId: 'direct-sky', pending: false });
    }
  );

  it('tells the photographer when a pending Subject layer waits for memory, and settles it when the mask comes', async () => {
    // G74/BRK2: the backend does not start a run no plan of which fits; the
    // layer stays pending, the notice says why, and the run starts by
    // itself when memory is free (the same invoke answers then).
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-foreground', { maskDataBase64: null, grow: 0, feather: 0 })] as never
      }
    });
    let answer: (value: unknown) => void = () => {};
    invoke.mockImplementation((command: string) =>
      command === 'generate_ai_foreground_mask' ? new Promise((resolve) => (answer = resolve)) : Promise.resolve(null)
    );
    toast.warn.mockClear();
    toast.dismiss.mockClear();
    renderHook(() => useAiModelLifecycle(true));
    renderHook(() => useAiMasking());
    await waitFor(() => expect(listeners.has(AI_MASK_MEMORY_WAIT_EVENT)).toBe(true));
    await waitFor(() =>
      expect(invoke.mock.calls.filter((c) => c[0] === 'generate_ai_foreground_mask')).toHaveLength(1)
    );
    // Another photo's wait says nothing here.
    act(() => listeners.get(AI_MASK_MEMORY_WAIT_EVENT)?.({ payload: { path: '/s/b.NEF', kind: 'subject' } }));
    expect(toast.warn).not.toHaveBeenCalled();
    act(() => listeners.get(AI_MASK_MEMORY_WAIT_EVENT)?.({ payload: { path: '/s/a.NEF', kind: 'subject' } }));
    expect(toast.warn).toHaveBeenCalledTimes(1);
    expect(toast.warn.mock.calls[0][0]).toMatch(/Not enough memory to compute the Subject mask/);
    expect(toast.warn.mock.calls[0][1]).toMatchObject({ toastId: 'ai-mask-memory-wait-subject' });
    expect(subOf('sub-ai-foreground')?.parameters).toMatchObject({ maskDataBase64: null });
    // The other photo's wait ends: it showed no notice, this one's stays.
    act(() => listeners.get(AI_MASK_MEMORY_WAIT_END_EVENT)?.({ payload: { path: '/s/b.NEF', kind: 'subject' } }));
    expect(toast.dismiss).not.toHaveBeenCalled();
    // Memory freed: this photo's wait ends, its notice goes; the run
    // answers, the layer gets its mask.
    act(() => listeners.get(AI_MASK_MEMORY_WAIT_END_EVENT)?.({ payload: { path: '/s/a.NEF', kind: 'subject' } }));
    expect(toast.dismiss).toHaveBeenCalledWith('ai-mask-memory-wait-subject');
    await act(async () => answer({ maskDataBase64: 'data:image/png;base64,AAAA' }));
    await waitFor(() =>
      expect(subOf('sub-ai-foreground')?.parameters).toMatchObject({ maskDataBase64: 'data:image/png;base64,AAAA' })
    );
  });

  it('keeps why a Subject mask takes longer: waiting for memory, then the slower plan, then done', async () => {
    // G74/BRK3: on a machine short of memory the run waits, then runs the
    // reduced plan (36–42 s for 51 MP); the computing layer says which.
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-foreground', { maskDataBase64: null, grow: 0, feather: 0 })] as never
      }
    });
    let answer: (value: unknown) => void = () => {};
    invoke.mockImplementation((command: string) =>
      command === 'generate_ai_foreground_mask' ? new Promise((resolve) => (answer = resolve)) : Promise.resolve(null)
    );
    renderHook(() => useAiModelLifecycle(true));
    renderHook(() => useAiMasking());
    await waitFor(() => expect(listeners.has(AI_MASK_SLOW_MODE_EVENT)).toBe(true));
    await waitFor(() => expect(useProcessStore.getState().activeAiTasks['sub-ai-foreground']).toBeTruthy());
    const mode = () => useProcessStore.getState().aiMaskModes[aiMaskModeKey('subject', '/s/a.NEF')];
    const wait = { payload: { path: '/s/a.NEF', kind: 'subject' } };
    act(() => listeners.get(AI_MASK_MEMORY_WAIT_EVENT)?.(wait));
    expect(mode()).toBe('waitingMemory');
    // Another photo's run says nothing about this one.
    act(() => listeners.get(AI_MASK_SLOW_MODE_EVENT)?.({ payload: { path: '/s/b.NEF', kind: 'subject' } }));
    expect(mode()).toBe('waitingMemory');
    // Memory freed for the reduced plan: the wait ends, the slower run starts.
    act(() => listeners.get(AI_MASK_MEMORY_WAIT_END_EVENT)?.(wait));
    expect(mode()).toBeUndefined();
    act(() => listeners.get(AI_MASK_SLOW_MODE_EVENT)?.(wait));
    expect(mode()).toBe('slow');
    // A late wait end (another request's) does not end the slower run.
    act(() => listeners.get(AI_MASK_MEMORY_WAIT_END_EVENT)?.(wait));
    expect(mode()).toBe('slow');
    act(() => listeners.get(AI_MASK_SLOW_MODE_END_EVENT)?.(wait));
    expect(mode()).toBeUndefined();
    // The model's first run on this computer (AIMF1): the layer says it
    // prepares the model, until that run ends.
    act(() => listeners.get(AI_MASK_FIRST_USE_EVENT)?.(wait));
    expect(mode()).toBe('firstUse');
    expect(computingLabelKey(mode())).toBe('studio.masks.preparingFirstUse');
    act(() => listeners.get(AI_MASK_SLOW_MODE_END_EVENT)?.(wait));
    expect(mode()).toBe('firstUse');
    act(() => listeners.get(AI_MASK_FIRST_USE_END_EVENT)?.(wait));
    expect(mode()).toBeUndefined();
    await act(async () => answer({ maskDataBase64: 'data:image/png;base64,AAAA' }));
    await waitFor(() => expect(useProcessStore.getState().activeAiTasks['sub-ai-foreground']).toBeUndefined());
  });

  /** Answers `generate_*` calls only when the test resolves them. */
  function deferredMasks() {
    const pending: ((value: unknown) => void)[] = [];
    invoke.mockImplementation((command: string) =>
      String(command).startsWith('generate_') ? new Promise((resolve) => pending.push(resolve)) : Promise.resolve(null)
    );
    return pending;
  }
  const subOf = (id: string) =>
    useEditorStore
      .getState()
      .adjustments.masks.flatMap((m) => m.subMasks)
      .find((s) => s.id === id);

  it('keeps settings changed while a mask computes', async () => {
    const pending = deferredMasks();
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-sky', { maskDataBase64: null, grow: 0, feather: 0 })] as never
      }
    });
    renderHook(() => useAiMasking());
    await waitFor(() => expect(pending).toHaveLength(1));
    act(() =>
      useEditorStore.setState((state) => ({
        adjustments: {
          ...state.adjustments,
          masks: state.adjustments.masks.map((m) => ({
            ...m,
            subMasks: m.subMasks.map((s) => ({ ...s, parameters: { ...s.parameters, grow: 30, feather: 20 } }))
          }))
        }
      }))
    );
    await act(async () => pending[0]({ maskDataBase64: 'data:image/png;base64,AAAA', rotation: 0 }));
    expect(subOf('sub-ai-sky')?.parameters).toMatchObject({
      maskDataBase64: 'data:image/png;base64,AAAA',
      grow: 30,
      feather: 20
    });
  });

  it("keeps a depth range's limits changed while its depth map computes", async () => {
    const pending = deferredMasks();
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-depth', { maskDataBase64: null, minDepth: 20, maxDepth: 100 })] as never
      }
    });
    renderHook(() => useAiMasking());
    await waitFor(() => expect(pending).toHaveLength(1));
    act(() =>
      useEditorStore.setState((state) => ({
        adjustments: {
          ...state.adjustments,
          masks: state.adjustments.masks.map((m) => ({
            ...m,
            subMasks: m.subMasks.map((s) => ({ ...s, parameters: { ...s.parameters, minDepth: 45 } }))
          }))
        }
      }))
    );
    await act(async () =>
      pending[0]({ maskDataBase64: 'data:image/png;base64,AAAA', minDepth: 20, maxDepth: 100, feather: 10 })
    );
    expect(subOf('sub-ai-depth')?.parameters).toMatchObject({
      maskDataBase64: 'data:image/png;base64,AAAA',
      minDepth: 45,
      maxDepth: 100,
      feather: 10
    });
  });

  it('keeps a depth limit dragged on a slider while the depth map computes', async () => {
    const pending = deferredMasks();
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true, width: 4000, height: 3000 } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-depth', { maskDataBase64: null, minDepth: 20, maxDepth: 100 })] as never
      }
    });
    renderHook(() => useAiMasking());
    await waitFor(() => expect(pending).toHaveLength(1));
    // The drag's moves stay a draft until it ends (sliderDraft.ts).
    const unregister = registerSliderDraftRenderer(() => true);
    act(() => {
      useEditorStore.setState({ isSliderDragging: true });
      updateAdjustments((prev) => ({
        ...prev,
        masks: prev.masks.map((m) => ({
          ...m,
          subMasks: m.subMasks.map((s) => ({ ...s, parameters: { ...s.parameters, minDepth: 45 } }))
        }))
      }));
    });
    expect(subOf('sub-ai-depth')?.parameters).toMatchObject({ minDepth: 20 });
    await act(async () => pending[0]({ maskDataBase64: 'data:image/png;base64,AAAA', minDepth: 20, maxDepth: 100 }));
    act(() => useEditorStore.setState({ isSliderDragging: false }));
    unregister();
    expect(subOf('sub-ai-depth')?.parameters).toMatchObject({
      maskDataBase64: 'data:image/png;base64,AAAA',
      minDepth: 45
    });
  });

  it("leaves another photo's component alone when a mask finishes after the photo changed", async () => {
    const pending = deferredMasks();
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-sky', { maskDataBase64: null, grow: 0, feather: 0 })] as never
      }
    });
    renderHook(() => useAiMasking());
    await waitFor(() => expect(pending).toHaveLength(1));
    // Settings pasted from the first photo keep its component ids.
    act(() =>
      useEditorStore.setState({
        selectedImage: { path: '/s/b.NEF', isReady: true, isRaw: true } as never,
        adjustments: {
          ...structuredClone(INITIAL_ADJUSTMENTS),
          masks: [layer('ai-sky', { maskDataBase64: 'data:image/png;base64,BBBB', grow: 0, feather: 0 })] as never
        }
      })
    );
    await act(async () => pending[0]({ maskDataBase64: 'data:image/png;base64,AAAA' }));
    expect(subOf('sub-ai-sky')?.parameters).toMatchObject({ maskDataBase64: 'data:image/png;base64,BBBB' });
  });

  it('computes a mask again on returning to its photo when the first result came after leaving it', async () => {
    const pending = deferredMasks();
    const photoA = {
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-sky', { maskDataBase64: null, grow: 0, feather: 0 })] as never
      }
    };
    useEditorStore.setState(photoA);
    renderHook(() => useAiMasking());
    await waitFor(() => expect(pending).toHaveLength(1));
    act(() =>
      useEditorStore.setState({
        selectedImage: { path: '/s/b.NEF', isReady: true, isRaw: true } as never,
        adjustments: structuredClone(INITIAL_ADJUSTMENTS)
      })
    );
    await act(async () => pending[0]({ maskDataBase64: 'data:image/png;base64,AAAA' }));
    act(() => useEditorStore.setState(structuredClone(photoA)));
    await waitFor(() => expect(pending).toHaveLength(2));
    await act(async () => pending[1]({ maskDataBase64: 'data:image/png;base64,CCCC' }));
    expect(subOf('sub-ai-sky')?.parameters).toMatchObject({ maskDataBase64: 'data:image/png;base64,CCCC' });
  });

  it('computes a mask again when its result came while its photo was opening again', async () => {
    const pending = deferredMasks();
    const photoA = (isReady: boolean) => ({
      selectedImage: { path: '/s/a.NEF', isReady, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-sky', { maskDataBase64: null, grow: 0, feather: 0 })] as never
      }
    });
    useEditorStore.setState(photoA(true));
    renderHook(() => useAiMasking());
    await waitFor(() => expect(pending).toHaveLength(1));
    act(() => useEditorStore.setState(photoA(false)));
    await act(async () => pending[0]({ maskDataBase64: 'data:image/png;base64,AAAA' }));
    expect(subOf('sub-ai-sky')?.parameters).toMatchObject({ maskDataBase64: null });
    act(() => useEditorStore.setState({ selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never }));
    await waitFor(() => expect(pending).toHaveLength(2));
  });

  it('asks again, without a toast, when the backend had another photo loaded (A, B, back to A)', async () => {
    const asked: { path?: string; reject: (error: unknown) => void; resolve: (value: unknown) => void }[] = [];
    invoke.mockImplementation((command: string, args?: { path?: string }) =>
      String(command).startsWith('generate_')
        ? new Promise((resolve, reject) => asked.push({ path: args?.path, resolve, reject }))
        : Promise.resolve(null)
    );
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-sky', { maskDataBase64: null, grow: 0, feather: 0 })] as never
      }
    });
    renderHook(() => useAiMasking());
    await waitFor(() => expect(asked).toHaveLength(1));
    expect(asked[0].path).toBe('/s/a.NEF');
    // Meanwhile B was opened and A again; the backend computed on B.
    await act(async () =>
      asked[0].reject({ code: 'stale', message: 'The photo changed while its mask was asked for' })
    );
    await waitFor(() => expect(asked).toHaveLength(2));
    expect(toast.error).not.toHaveBeenCalled();
    await act(async () => asked[1].resolve({ maskDataBase64: 'data:image/png;base64,DDDD' }));
    expect(subOf('sub-ai-sky')?.parameters).toMatchObject({ maskDataBase64: 'data:image/png;base64,DDDD' });
  });

  it('stays busy until the last of two requests under one component id ends', () => {
    const { registerAiTask, unregisterAiTask, isAiTaskRunning } = useProcessStore.getState();
    useProcessStore.setState({ activeAiTasks: {} });
    registerAiTask('sub-ai-sky', 'sky');
    registerAiTask('sub-ai-sky', 'sky');
    unregisterAiTask('sub-ai-sky');
    expect(isAiTaskRunning('sub-ai-sky')).toBe(true);
    unregisterAiTask('sub-ai-sky');
    expect(isAiTaskRunning('sub-ai-sky')).toBe(false);
  });

  it("computes a copied component's mask on another photo too", async () => {
    const pending = deferredMasks();
    const on = (path: string) => ({
      selectedImage: { path, isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-sky', { maskDataBase64: null, grow: 0, feather: 0 })] as never
      }
    });
    useEditorStore.setState(on('/s/a.NEF'));
    renderHook(() => useAiMasking());
    await waitFor(() => expect(pending).toHaveLength(1));
    await act(async () => pending[0]({ maskDataBase64: 'data:image/png;base64,AAAA' }));
    act(() => useEditorStore.setState(on('/s/b.NEF')));
    await waitFor(() => expect(pending).toHaveLength(2));
  });

  it('computes a pasted component again when a later paste clears its data', async () => {
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-sky', { maskDataBase64: null, detectPending: true })] as never
      }
    });
    const generated = () => invoke.mock.calls.filter((c) => c[0] === 'generate_ai_sky_mask');
    renderHook(() => useAiMasking());
    await waitFor(() =>
      expect(subOf('sub-ai-sky')?.parameters).toMatchObject({ maskDataBase64: 'data:image/png;base64,AAAA' })
    );
    // Detected here: no longer waiting.
    expect(subOf('sub-ai-sky')?.parameters).not.toHaveProperty('detectPending');
    // The same layer pasted again: the data is cleared, it is detected again.
    act(() =>
      useEditorStore.setState({
        adjustments: {
          ...structuredClone(INITIAL_ADJUSTMENTS),
          masks: [layer('ai-sky', { maskDataBase64: null, detectPending: true })] as never
        }
      })
    );
    await waitFor(() => expect(generated()).toHaveLength(2));
  });

  it('leaves a pasted Object selection to be pointed at again, and ends its wait when it is', async () => {
    const object = layer('ai-subject', {
      startX: 600,
      startY: 400,
      endX: 1200,
      endY: 800,
      maskDataBase64: null,
      detectPending: true
    });
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true, width: 3000, height: 2000 } as never,
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [object] as never }
    });
    const { result } = renderHook(() => useAiMasking());
    await act(async () => {});
    expect(invoke.mock.calls.some((c) => c[0] === 'generate_ai_subject_mask')).toBe(false);
    // The user points at the object again.
    invoke.mockResolvedValue({
      maskDataBase64: 'data:image/png;base64,BBBB',
      startX: 10,
      startY: 10,
      endX: 50,
      endY: 50
    });
    await act(() => result.current.handleGenerateAiMask('sub-ai-subject', { x: 10, y: 10 }, { x: 50, y: 50 }));
    expect(subOf('sub-ai-subject')?.parameters).toMatchObject({ maskDataBase64: 'data:image/png;base64,BBBB' });
    expect(subOf('sub-ai-subject')?.parameters).not.toHaveProperty('detectPending');
  });

  it('writes each Object prompt with its mask as one history step; busy while it computes, per photo', async () => {
    const pending = deferredMasks();
    const object = layer('ai-subject', { maskDataBase64: null, grow: 0, feather: 0 });
    const initial = { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [object] as never };
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true, width: 3000, height: 2000 } as never,
      adjustments: initial,
      history: [initial],
      historyIndex: 0
    });
    const { result } = renderHook(() => useAiMasking());
    const a = { type: 'point' as const, x: 10, y: 10 };
    const b = { type: 'point' as const, x: 900, y: 500 };
    let first!: Promise<boolean>;
    act(() => {
      first = result.current.handleGenerateAiMask('sub-ai-subject', a, a, [a]);
    });
    await waitFor(() => expect(pending).toHaveLength(1));
    // A press waits while the mask computes; a virtual copy sharing the
    // component id is another photo and is not held up.
    expect(objectSelectionBusy('/s/a.NEF', 'sub-ai-subject')).toBe(true);
    expect(objectSelectionBusy('/s/a-copy.NEF', 'sub-ai-subject')).toBe(false);
    await act(async () => {
      pending[0]({ maskDataBase64: 'data:image/png;base64,AAAA' });
      await first;
    });
    expect(objectSelectionBusy('/s/a.NEF', 'sub-ai-subject')).toBe(false);
    let second!: Promise<boolean>;
    act(() => {
      second = result.current.handleGenerateAiMask('sub-ai-subject', a, a, [a, b]);
    });
    await waitFor(() => expect(pending).toHaveLength(2));
    await act(async () => {
      pending[1]({ maskDataBase64: 'data:image/png;base64,BBBB' });
      await second;
    });
    const promptsOf = (adjustments: { masks: { subMasks: { parameters: Record<string, unknown> }[] }[] }) =>
      adjustments.masks[0].subMasks[0].parameters.prompts;
    expect(useEditorStore.getState().history.map(promptsOf)).toEqual([undefined, [a], [a, b]]);
    act(() => useEditorStore.getState().undo());
    expect(promptsOf(useEditorStore.getState().adjustments)).toEqual([a]);
    expect(subOf('sub-ai-subject')?.parameters.maskDataBase64).toBe('data:image/png;base64,AAAA');
  });

  it('tells the photographer when an Object click waits for memory, on the layer too, and ends it when it starts', async () => {
    // G74 OBJW1: a click or box on an object starts only when it fits, as
    // Subject and Sky; the backend says so with kind "object".
    const pending = deferredMasks();
    const object = layer('ai-subject', { maskDataBase64: null, grow: 0, feather: 0 });
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true, width: 3000, height: 2000 } as never,
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [object] as never }
    });
    toast.warn.mockClear();
    toast.dismiss.mockClear();
    renderHook(() => useAiModelLifecycle(true));
    const { result } = renderHook(() => useAiMasking());
    await waitFor(() => expect(listeners.has(AI_MASK_MEMORY_WAIT_EVENT)).toBe(true));
    const a = { type: 'point' as const, x: 10, y: 10 };
    let click!: Promise<boolean>;
    act(() => {
      click = result.current.handleGenerateAiMask('sub-ai-subject', a, a, [a]);
    });
    await waitFor(() => expect(pending).toHaveLength(1));
    const wait = { payload: { path: '/s/a.NEF', kind: 'object' } };
    act(() => listeners.get(AI_MASK_MEMORY_WAIT_EVENT)?.(wait));
    expect(toast.warn).toHaveBeenCalledTimes(1);
    expect(toast.warn.mock.calls[0][0]).toMatch(/Not enough memory to select the object/);
    expect(toast.warn.mock.calls[0][1]).toMatchObject({ toastId: 'ai-mask-memory-wait-object' });
    // The layer computing says it waits for memory.
    const modes = useProcessStore.getState().aiMaskModes;
    expect(computingLabelKey(aiMaskModeOf('ai-subject', '/s/a.NEF', modes))).toBe('studio.masks.waitingForMemory');
    // A Subject layer of the photo does not wait because the object does.
    expect(aiMaskModeOf('ai-foreground', '/s/a.NEF', modes)).toBeUndefined();
    act(() => listeners.get(AI_MASK_MEMORY_WAIT_END_EVENT)?.(wait));
    expect(toast.dismiss).toHaveBeenCalledWith('ai-mask-memory-wait-object');
    expect(aiMaskModeOf('ai-subject', '/s/a.NEF', useProcessStore.getState().aiMaskModes)).toBeUndefined();
    await act(async () => {
      pending[0]({ maskDataBase64: 'data:image/png;base64,AAAA' });
      await click;
    });
    expect(subOf('sub-ai-subject')?.parameters.maskDataBase64).toBe('data:image/png;base64,AAAA');
  });

  it('stops an Object click waiting for memory when its layer is deleted', async () => {
    // G74 OBJW1 review r1: the backend waits until memory is free; a layer
    // deleted meanwhile cancels the request instead of leaving it queued.
    const pending = deferredMasks();
    const object = layer('ai-subject', { maskDataBase64: null, grow: 0, feather: 0 });
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true, width: 3000, height: 2000 } as never,
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [object] as never }
    });
    const { result } = renderHook(() => useAiMasking());
    const a = { type: 'point' as const, x: 10, y: 10 };
    let click!: Promise<boolean>;
    act(() => {
      click = result.current.handleGenerateAiMask('sub-ai-subject', a, a, [a]);
    });
    await waitFor(() => expect(pending).toHaveLength(1));
    const cancels = () => invoke.mock.calls.filter((c) => c[0] === 'cancel_ai_task');
    // Another edit keeps it.
    act(() => useEditorStore.setState({ adjustments: { ...useEditorStore.getState().adjustments, exposure: 1 } }));
    expect(cancels()).toHaveLength(0);
    act(() => useEditorStore.setState({ adjustments: { ...useEditorStore.getState().adjustments, masks: [] } }));
    expect(cancels()).toEqual([['cancel_ai_task', { taskId: 'sub-ai-subject' }]]);
    await act(async () => {
      pending[0]({ maskDataBase64: 'data:image/png;base64,AAAA' });
      await click;
    });
    // Watching ends with the request: a later change cancels nothing.
    act(() => useEditorStore.setState({ adjustments: { ...useEditorStore.getState().adjustments, exposure: 2 } }));
    expect(cancels()).toHaveLength(1);
  });

  it('computes migrated thumbnail selections again on the full frame as one undo step', async () => {
    const pending: ((value: unknown) => void)[] = [];
    invoke.mockImplementation((command: string) =>
      String(command).startsWith('generate_')
        ? new Promise((resolve) => pending.push(resolve))
        : Promise.resolve(command === 'installed_selection_models' ? ['ai-sky', 'ai-foreground'] : null)
    );
    const stand_in = { maskDataBase64: 'data:thumb', bitmapFrame: { width: 288, height: 192 }, detectAgain: true };
    const initial = {
      ...structuredClone(INITIAL_ADJUSTMENTS),
      masks: [
        layer('ai-sky', { ...stand_in, grow: 7 }),
        layer('ai-foreground', { ...stand_in, subjectVersion: 2 }),
        layer('ai-subject', { maskDataBase64: 'data:thumb', bitmapFrame: { width: 288, height: 192 } })
      ] as never
    };
    useEditorStore.setState({
      selectedImage: { path: '/s/a.tif', isReady: true, isRaw: true } as never,
      adjustments: initial,
      history: [initial],
      historyIndex: 0
    });
    const generated = () => invoke.mock.calls.map((c) => c[0]).filter((c) => String(c).startsWith('generate_'));
    const { rerender } = renderHook(() => useAiMasking());
    await waitFor(() => expect(pending).toHaveLength(2));
    expect(generated()).toEqual(['generate_ai_sky_mask', 'generate_ai_foreground_mask']);
    // Never a download: only installed models are asked.
    expect(invoke.mock.calls.find((c) => c[0] === 'generate_ai_foreground_mask')?.[1]).toMatchObject({
      subjectVersion: 2,
      download: false
    });
    // A Sky saved before version 2 (no `skyVersion`) computes at version 1.
    expect(invoke.mock.calls.find((c) => c[0] === 'generate_ai_sky_mask')?.[1]).toMatchObject({
      skyVersion: 1,
      download: false
    });
    // Nothing changes until every selection is back.
    await act(async () => pending[0]({ maskDataBase64: 'data:sky' }));
    expect(useEditorStore.getState().history).toHaveLength(1);
    await act(async () => pending[1]({ maskDataBase64: 'data:subject' }));
    await waitFor(() => expect(useEditorStore.getState().history).toHaveLength(2));
    // Under their ids (the preview sends a bitmap changed under its id again).
    const subs = () => useEditorStore.getState().adjustments.masks.map((m) => m.subMasks[0]);
    expect(subs()[0].id).toBe('sub-ai-sky');
    expect(subs()[0].parameters).toEqual({ maskDataBase64: 'data:sky', grow: 7 });
    expect(subs()[1].parameters).toEqual({ maskDataBase64: 'data:subject', subjectVersion: 2 });
    expect(subOf('sub-ai-subject')?.parameters.maskDataBase64).toBe('data:thumb');
    expect(toast.info).toHaveBeenCalledWith(expect.stringContaining('2 layers'));
    // One undo: the stretched thumbnail bitmaps, no longer waiting.
    act(() => useEditorStore.getState().undo());
    expect(subOf('sub-ai-sky')?.parameters).toEqual({
      maskDataBase64: 'data:thumb',
      bitmapFrame: { width: 288, height: 192 },
      grow: 7
    });
    rerender();
    expect(generated()).toHaveLength(2);
  });

  it('leaves migrated selections whose model is not installed as they are, downloading nothing', async () => {
    invoke.mockImplementation((command: string) =>
      Promise.resolve(command === 'installed_selection_models' ? [] : { maskDataBase64: 'data:x' })
    );
    const initial = {
      ...structuredClone(INITIAL_ADJUSTMENTS),
      masks: [
        layer('ai-sky', { maskDataBase64: 'data:thumb', bitmapFrame: { width: 2, height: 1 }, detectAgain: true })
      ] as never
    };
    useEditorStore.setState({
      selectedImage: { path: '/s/b.tif', isReady: true, isRaw: true } as never,
      adjustments: initial,
      history: [initial],
      historyIndex: 0
    });
    renderHook(() => useAiMasking());
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('installed_selection_models'));
    await act(async () => {});
    expect(invoke.mock.calls.filter((c) => String(c[0]).startsWith('generate_'))).toEqual([]);
    expect(subOf('sub-ai-sky')?.parameters.maskDataBase64).toBe('data:thumb');
  });

  it('applies an Object answer after a slider draft commits, as its own undo step', async () => {
    const pending = deferredMasks();
    const initial = {
      ...structuredClone(INITIAL_ADJUSTMENTS),
      masks: [layer('ai-subject', { maskDataBase64: null })] as never
    };
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true, width: 3000, height: 2000 } as never,
      adjustments: initial,
      history: [initial],
      historyIndex: 0,
      isSliderDragging: false
    });
    const { result } = renderHook(() => useAiMasking());
    const point = { type: 'point' as const, x: 10, y: 10 };
    let answer!: Promise<boolean>;
    act(() => {
      answer = result.current.handleGenerateAiMask('sub-ai-subject', point, point, [point]);
    });
    await waitFor(() => expect(pending).toHaveLength(1));
    const unregister = registerSliderDraftRenderer(() => true);
    try {
      act(() => {
        useEditorStore.setState({ isSliderDragging: true });
        updateAdjustments({ exposure: 1 });
      });
      await act(async () => {
        pending[0]({ maskDataBase64: 'data:image/png;base64,AAAA' });
      });
      expect(objectSelectionBusy('/s/a.NEF', 'sub-ai-subject')).toBe(true);
      act(() => {
        updateAdjustments({ exposure: 2 });
        useEditorStore.setState({ isSliderDragging: false });
      });
      await act(async () => {
        await answer;
      });
      debouncedSetHistory.flush();
      expect(
        useEditorStore.getState().history.map((a) => [a.exposure, a.masks[0].subMasks[0].parameters.maskDataBase64])
      ).toEqual([
        [0, null],
        [2, null],
        [2, 'data:image/png;base64,AAAA']
      ]);
      act(() => useEditorStore.getState().undo());
      expect(useEditorStore.getState().adjustments.exposure).toBe(2);
      expect(subOf('sub-ai-subject')?.parameters.maskDataBase64).toBeNull();
      act(() => useEditorStore.getState().undo());
      expect(useEditorStore.getState().adjustments.exposure).toBe(0);
    } finally {
      act(() => useEditorStore.setState({ isSliderDragging: false }));
      unregister();
      debouncedSetHistory.cancel();
    }
  });

  it.each(['photo switch', 'undo'])(
    'drops an Object answer invalidated by %s while waiting for a drag',
    async (change) => {
      const pending = deferredMasks();
      const empty = { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [] };
      const initial = { ...empty, masks: [layer('ai-subject', { maskDataBase64: null })] as never };
      useEditorStore.setState({
        selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true, width: 3000, height: 2000 } as never,
        adjustments: initial,
        history: [empty, initial],
        historyIndex: 1,
        isSliderDragging: false
      });
      const { result } = renderHook(() => useAiMasking());
      const point = { type: 'point' as const, x: 10, y: 10 };
      let answer!: Promise<boolean>;
      act(() => {
        answer = result.current.handleGenerateAiMask('sub-ai-subject', point, point, [point]);
      });
      await waitFor(() => expect(pending).toHaveLength(1));
      act(() => useEditorStore.setState({ isSliderDragging: true }));
      await act(async () => {
        pending[0]({ maskDataBase64: 'data:image/png;base64,AAAA' });
      });
      expect(objectSelectionBusy('/s/a.NEF', 'sub-ai-subject')).toBe(true);
      await act(async () => {
        if (change === 'undo') useEditorStore.getState().undo();
        else
          useEditorStore.setState({ selectedImage: { path: '/s/b.NEF', isReady: true } as never, adjustments: empty });
        useEditorStore.setState({ isSliderDragging: false });
        await answer;
      });
      expect(useEditorStore.getState().adjustments).toBe(empty);
      expect(objectSelectionBusy('/s/a.NEF', 'sub-ai-subject')).toBe(false);
      debouncedSetHistory.cancel();
    }
  );

  it('drops a pending Object prompt when an undo changed the selection it was pressed on', async () => {
    const pending = deferredMasks();
    const a = { type: 'point' as const, x: 10, y: 10 };
    const b = { type: 'point' as const, x: 900, y: 500 };
    const empty = {
      ...structuredClone(INITIAL_ADJUSTMENTS),
      masks: [layer('ai-subject', { maskDataBase64: null })] as never
    };
    const withA = {
      ...structuredClone(INITIAL_ADJUSTMENTS),
      masks: [layer('ai-subject', { maskDataBase64: 'data:image/png;base64,AAAA', prompts: [a] })] as never
    };
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true, width: 3000, height: 2000 } as never,
      adjustments: withA,
      history: [empty, withA],
      historyIndex: 1
    });
    const { result } = renderHook(() => useAiMasking());
    let added!: Promise<boolean>;
    act(() => {
      added = result.current.handleGenerateAiMask('sub-ai-subject', a, a, [a, b]);
    });
    await waitFor(() => expect(pending).toHaveLength(1));
    // A is undone before B is in.
    act(() => useEditorStore.getState().undo());
    await act(async () => {
      pending[0]({ maskDataBase64: 'data:image/png;base64,BBBB' });
      await added;
    });
    const state = useEditorStore.getState();
    expect(state.adjustments).toBe(empty);
    // The redo step is kept.
    expect(state.history).toEqual([empty, withA]);
    expect(state.historyIndex).toBe(0);
  });

  it("drops a pending prompt on a recipe's one box when an undo brought back another box", async () => {
    const pending = deferredMasks();
    const b = { type: 'point' as const, x: 900, y: 500 };
    const box = (startX: number, mask: string) => ({
      ...structuredClone(INITIAL_ADJUSTMENTS),
      masks: [layer('ai-subject', { maskDataBase64: mask, startX, startY: 10, endX: 300, endY: 200 })] as never
    });
    const older = box(5, 'data:image/png;base64,OLD0');
    const now = box(50, 'data:image/png;base64,NOW0');
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true, width: 3000, height: 2000 } as never,
      adjustments: now,
      history: [older, now],
      historyIndex: 1
    });
    const { result } = renderHook(() => useAiMasking());
    const legacy = { type: 'box' as const, startX: 50, startY: 10, endX: 300, endY: 200 };
    let added!: Promise<boolean>;
    act(() => {
      added = result.current.handleGenerateAiMask('sub-ai-subject', { x: 50, y: 10 }, { x: 300, y: 200 }, [legacy, b]);
    });
    await waitFor(() => expect(pending).toHaveLength(1));
    act(() => useEditorStore.getState().undo());
    await act(async () => {
      pending[0]({ maskDataBase64: 'data:image/png;base64,BBBB' });
      await added;
    });
    expect(useEditorStore.getState().adjustments).toBe(older);
    expect(useEditorStore.getState().history).toEqual([older, now]);
  });

  it("shows another failure's message as the detail of the tool's own title", async () => {
    toast.error.mockReset();
    useProcessStore.setState({ activeAiTasks: {} });
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-sky', { maskDataBase64: null, grow: 0, feather: 0, skyVersion: 2 })] as never
      }
    });
    invoke.mockImplementation((command: string) =>
      command.startsWith('generate_')
        ? Promise.reject({ code: 'internal', message: 'The sky model is not available' })
        : new Promise(() => {})
    );
    renderHook(() => useAiMasking());
    await waitFor(() => expect(toast.error).toHaveBeenCalledTimes(1));
    // At the component's own Select Sky version.
    expect(invoke.mock.calls.find((c) => c[0] === 'generate_ai_sky_mask')?.[1]).toMatchObject({ skyVersion: 2 });
    expect(toast.error).toHaveBeenCalledWith('The sky mask could not be computed.', {
      source: 'ai',
      detail: 'The sky model is not available'
    });
  });

  it('clears the busy state and says so in a toast when the AI runtime cannot be loaded', async () => {
    toast.error.mockReset();
    useProcessStore.setState({ activeAiTasks: {} });
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [
          layer('ai-foreground', { maskDataBase64: null, grow: 0, feather: 0 }),
          layer('ai-sky', { maskDataBase64: null, grow: 0, feather: 0 })
        ] as never
      }
    });
    const failures: ((error: unknown) => void)[] = [];
    invoke.mockImplementation(
      (command: string) =>
        new Promise((_, reject) => {
          if (command.startsWith('generate_')) failures.push(reject);
        })
    );
    renderHook(() => useAiMasking());
    // Both components are computing ("computing…" on their rows).
    await waitFor(() => expect(failures).toHaveLength(2));
    expect(Object.keys(useProcessStore.getState().activeAiTasks).sort()).toEqual(['sub-ai-foreground', 'sub-ai-sky']);
    // The backend's error for a missing or broken ONNX Runtime.
    const error = {
      code: 'ai_runtime_unavailable',
      message: 'AI runtime unavailable: /app/resources/libonnxruntime.dylib could not be loaded: not a library'
    };
    act(() => failures.forEach((reject) => reject(error)));
    await waitFor(() => expect(useProcessStore.getState().activeAiTasks).toEqual({}));
    expect(toast.error).toHaveBeenCalledTimes(2);
    for (const [text, options] of toast.error.mock.calls) {
      expect(text).toBe(
        'The AI runtime could not be loaded. Tools that use it are unavailable; other tools may still work. Reinstall Rawtonic and, if the problem remains, choose Report a problem in Help or the … menu.'
      );
      // One toast on screen for both.
      expect(options).toEqual({ toastId: 'ai-runtime-unavailable', source: 'ai' });
    }
  });

  it('computes a People mask again when its parts or person change', async () => {
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-people', { maskDataBase64: null, parts: ['faceSkin'], person: 1 })] as never
      }
    });
    const { rerender } = renderHook(() => useAiMasking());
    await waitFor(() => expect(invoke).toHaveBeenCalledTimes(1));
    expect(invoke.mock.calls[0][0]).toBe('generate_ai_people_mask');
    expect(invoke.mock.calls[0][1]).toMatchObject({ path: '/s/a.NEF', parts: ['faceSkin'], person: 1 });
    await waitFor(() =>
      expect(useEditorStore.getState().adjustments.masks[0].subMasks[0].parameters).toMatchObject({
        maskDataBase64: 'data:image/png;base64,AAAA',
        parts: ['faceSkin']
      })
    );
    rerender();
    expect(invoke).toHaveBeenCalledTimes(1);
    // The panel clears the data with a new choice.
    useEditorStore.setState((state) => ({
      adjustments: {
        ...state.adjustments,
        masks: [layer('ai-people', { maskDataBase64: null, parts: ['faceSkin', 'lips'], person: 1 })] as never
      }
    }));
    await waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
    expect(invoke.mock.calls[1][1]).toMatchObject({ parts: ['faceSkin', 'lips'], person: 1 });
  });

  it('fills a Landscape mask into the step that chose its parts, and waits while it is hidden', async () => {
    let answer: (value: unknown) => void = () => {};
    invoke.mockImplementation(
      (command: string) =>
        new Promise((resolve) => (command === 'generate_ai_landscape_mask' ? (answer = resolve) : resolve(null)))
    );
    // An edit an earlier test left waiting settles before this history.
    debouncedSetHistory.flush();
    const before = { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [] as never };
    const hidden = { ...layer('ai-landscape', { maskDataBase64: null, parts: ['water'] }), visible: false };
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: { ...before, masks: [hidden] as never },
      history: [before, { ...before, masks: [hidden] as never }],
      historyIndex: 1
    });
    const generated = () => invoke.mock.calls.filter((c) => c[0] === 'generate_ai_landscape_mask');
    renderHook(() => useAiMasking());
    // Hidden: no detection, so no model download for it.
    await new Promise((r) => setTimeout(r, 20));
    expect(generated()).toHaveLength(0);
    // Shown with Mountains ticked: the edit is a step of its own.
    const ticked = {
      ...before,
      masks: [layer('ai-landscape', { maskDataBase64: null, parts: ['mountains'] })] as never
    };
    useEditorStore.setState((state) => ({
      adjustments: ticked,
      history: [...state.history, ticked],
      historyIndex: state.history.length
    }));
    await waitFor(() => expect(generated()).toHaveLength(1));
    // Without `landscapeVersion` (a selection saved before version 2): 1.
    expect(generated()[0][1]).toMatchObject({ path: '/s/a.NEF', parts: ['mountains'], version: 1, download: false });
    // A slow answer arrives after the edit settled: no step of its own.
    await act(async () => answer({ maskDataBase64: 'data:image/png;base64,MMMM' }));
    const state = useEditorStore.getState();
    const bitmap = (a: { masks: { subMasks: { parameters: { maskDataBase64?: string } }[] }[] }) =>
      a.masks[0]?.subMasks[0].parameters.maskDataBase64;
    expect(bitmap(state.adjustments as never)).toBe('data:image/png;base64,MMMM');
    expect(state.history).toHaveLength(3);
    expect(bitmap(state.history[2] as never)).toBe('data:image/png;base64,MMMM');
    expect(state.historyIndex).toBe(2);
    // Undo goes back to before the tick, and Redo brings the mask with it.
    act(() => useEditorStore.getState().undo());
    expect(useEditorStore.getState().historyIndex).toBe(1);
    act(() => useEditorStore.getState().redo());
    expect(bitmap(useEditorStore.getState().adjustments as never)).toBe('data:image/png;base64,MMMM');
    expect(generated()).toHaveLength(1);
  });

  it('a Landscape mask waits for its model, and a failed one is asked again when its parts are ticked again', async () => {
    debouncedSetHistory.flush();
    const outcomes: unknown[] = [
      { code: 'models_missing', message: 'not installed' },
      { maskDataBase64: 'data:image/png;base64,WWWW' },
      { code: 'internal', message: 'offline' },
      { maskDataBase64: 'data:image/png;base64,MMMM' }
    ];
    invoke.mockImplementation(async (command: string) => {
      if (command !== 'generate_ai_landscape_mask') return null;
      const next = outcomes.shift();
      if (next && typeof next === 'object' && 'code' in next) throw next;
      return next;
    });
    const recipe = (parts: string[]) => ({
      ...structuredClone(INITIAL_ADJUSTMENTS),
      masks: [layer('ai-landscape', { maskDataBase64: null, parts, landscapeVersion: 2 })] as never
    });
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: recipe(['water'])
    });
    const generated = () => invoke.mock.calls.filter((c) => c[0] === 'generate_ai_landscape_mask');
    const bitmap = () =>
      (useEditorStore.getState().adjustments.masks[0].subMasks[0].parameters as { maskDataBase64?: string })
        .maskDataBase64;
    const { rerender } = renderHook(() => useAiMasking());
    await waitFor(() => expect(generated()).toHaveLength(1));
    // At the component's own Landscape version.
    expect(generated()[0][1]).toMatchObject({ parts: ['water'], version: 2 });
    // Not installed: quiet, and not asked again by other edits.
    act(() => useEditorStore.setState({ adjustments: { ...recipe(['water']), exposure: 0.5 } }));
    rerender();
    await new Promise((r) => setTimeout(r, 20));
    expect(generated()).toHaveLength(1);
    expect(toast.error).not.toHaveBeenCalled();
    // A Landscape mask's settings installed the model: asked again.
    act(() => noteLandscapeModelReady());
    await waitFor(() => expect(bitmap()).toBe('data:image/png;base64,WWWW'));
    expect(generated()).toHaveLength(2);
    // Mountains fails (offline): not retried by itself …
    act(() => useEditorStore.setState({ adjustments: recipe(['mountains']) }));
    await waitFor(() => expect(generated()).toHaveLength(3));
    act(() => useEditorStore.setState({ adjustments: { ...recipe(['mountains']), exposure: 1 } }));
    await new Promise((r) => setTimeout(r, 20));
    expect(generated()).toHaveLength(3);
    // … but unticked and ticked again, it is.
    act(() => useEditorStore.setState({ adjustments: recipe([]) }));
    act(() => useEditorStore.setState({ adjustments: recipe(['mountains']) }));
    await waitFor(() => expect(bitmap()).toBe('data:image/png;base64,MMMM'));
    expect(generated()).toHaveLength(4);
  });

  it('has the backend place imported Lightroom geometry once, on the full decode', async () => {
    const placed = {
      centerX: 3000,
      centerY: 1600,
      radiusX: 1200,
      radiusY: 800,
      rotation: 0,
      feather: 0.5
    };
    invoke.mockImplementation(
      async (command: string, args: { adjustments: { masks: { subMasks: { id: string }[] }[] } }) =>
        command === 'place_lightroom_masks'
          ? {
              masks: [
                {
                  subMasks: args.adjustments.masks[0].subMasks.map((sub) => ({
                    ...sub,
                    parameters: placed
                  }))
                }
              ]
            }
          : null
    );
    const pending = layer('radial', {
      lrNormalized: {
        top: 0.2,
        left: 0.3,
        bottom: 0.6,
        right: 0.7,
        angle: 0,
        feather: 50
      }
    });
    // Shown on a preview proxy first, whose size may be rounded: renders
    // place the geometry on the full decode's size, so the editor waits.
    useEditorStore.setState({
      selectedImage: {
        path: '/s/a.NEF',
        isReady: true,
        isRaw: true,
        width: 5999,
        height: 4000
      } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [pending] as never
      }
    });
    const { rerender } = renderHook(() => useAiMasking());
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(invoke).not.toHaveBeenCalled();
    useEditorStore.setState((state) => ({
      selectedImage: { ...state.selectedImage, isDecoded: true, width: 6000, height: 4000 } as never
    }));
    await waitFor(() => {
      const sub = useEditorStore.getState().adjustments.masks[0].subMasks[0];
      expect(sub.parameters).toEqual(placed);
    });
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke.mock.calls[0][0]).toBe('place_lightroom_masks');
    expect(invoke.mock.calls[0][1]).toMatchObject({
      path: '/s/a.NEF',
      width: 6000,
      height: 4000
    });
    rerender();
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it('places Lightroom geometry in every history step, adding none: undo and redo keep it placed', async () => {
    const placedParameters = { centerX: 1, centerY: 2, radiusX: 3, radiusY: 4, rotation: 0, feather: 0.5 };
    invoke.mockImplementation(
      async (command: string, args: { adjustments: { masks: { subMasks: { id: string }[] }[] } }) =>
        command === 'place_lightroom_masks'
          ? {
              masks: [
                {
                  subMasks: args.adjustments.masks[0].subMasks.map((sub) => ({ ...sub, parameters: placedParameters }))
                }
              ]
            }
          : null
    );
    const pending = layer('radial', { lrNormalized: { top: 0.2, left: 0.3, bottom: 0.6, right: 0.7 } });
    const initial = { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [pending] as never };
    // An edit made on the preview proxy before the decode came in.
    const edited = { ...initial, exposure: 0.5 };
    useEditorStore.setState({
      selectedImage: {
        path: '/s/a.NEF',
        isReady: true,
        isDecoded: true,
        isRaw: true,
        width: 6000,
        height: 4000
      } as never,
      adjustments: edited,
      history: [initial, edited],
      historyIndex: 1
    });
    renderHook(() => useAiMasking());
    const subOf = (adjustments: { masks: { subMasks: { parameters: unknown }[] }[] }) =>
      adjustments.masks[0].subMasks[0].parameters;
    await waitFor(() => expect(subOf(useEditorStore.getState().adjustments)).toEqual(placedParameters));
    const state = useEditorStore.getState();
    expect(state.adjustments.exposure).toBe(0.5);
    expect(state.history).toHaveLength(2);
    expect(state.historyIndex).toBe(1);
    expect(state.history.map(subOf)).toEqual([placedParameters, placedParameters]);
    // Undo reaches the step before the edit with the geometry placed (the
    // editing tools need the placed form), and redo the edit.
    act(() => useEditorStore.getState().undo());
    expect(useEditorStore.getState().adjustments.exposure).toBe(0);
    expect(subOf(useEditorStore.getState().adjustments)).toEqual(placedParameters);
    act(() => useEditorStore.getState().redo());
    expect(useEditorStore.getState().adjustments.exposure).toBe(0.5);
    await new Promise((resolve) => setTimeout(resolve, 600));
    expect(useEditorStore.getState().history).toHaveLength(2);
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it('asks again for Lightroom geometry whose placement came back for another photo', async () => {
    let answer: (value: unknown) => void = () => {};
    invoke.mockImplementation((command: string, args: { adjustments: { masks: { subMasks: { id: string }[] }[] } }) =>
      command === 'place_lightroom_masks'
        ? new Promise((resolve) => {
            answer = () =>
              resolve({
                masks: [
                  {
                    subMasks: args.adjustments.masks[0].subMasks.map((sub) => ({
                      ...sub,
                      parameters: { centerX: 1, centerY: 2, radiusX: 3, radiusY: 4, rotation: 0, feather: 0.5 }
                    }))
                  }
                ]
              });
          })
        : Promise.resolve(null)
    );
    const pending = layer('radial', { lrNormalized: { top: 0.2, left: 0.3, bottom: 0.6, right: 0.7 } });
    const photo = (path: string) =>
      ({ path, isReady: true, isDecoded: true, isRaw: true, width: 6000, height: 4000 }) as never;
    useEditorStore.setState({
      selectedImage: photo('/s/a.NEF'),
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [pending] as never }
    });
    renderHook(() => useAiMasking());
    await waitFor(() => expect(invoke).toHaveBeenCalledTimes(1));
    // A → B while A's placement is under way, then back to A.
    useEditorStore.setState({
      selectedImage: photo('/s/b.NEF'),
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [] as never }
    });
    answer(null);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(invoke).toHaveBeenCalledTimes(1);
    useEditorStore.setState({
      selectedImage: { ...(photo('/s/a.NEF') as object), isDecoded: false } as never,
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [pending] as never }
    });
    useEditorStore.setState({ selectedImage: photo('/s/a.NEF') });
    await waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
    expect(invoke.mock.calls[1][1]).toMatchObject({ path: '/s/a.NEF' });
  });

  const pendingSpot = { mode: 'heal', opacity: 100, feather: 0, lrNormalized: { x: 0.25, y: 0.5, radius: 0.01 } };
  const ownSpot = { id: 'own', mode: 'clone', x: 10, y: 10, radius: 5, sourceX: 30, sourceY: 10 };
  const pendingEye = { kind: 'red', lrNormalized: { x: 0.5, y: 0.5, width: 0.01, height: 0.01 } };
  const placeRetouch = async (_command: string, args: { jsAdjustments: { spots: object[]; redEyes: object[] } }) => ({
    spots: args.jsAdjustments.spots.map((spot) =>
      'lrNormalized' in spot ? { id: 'placed-spot', mode: 'heal', x: 1500, y: 2000, radius: 60 } : spot
    ),
    redEyes: args.jsAdjustments.redEyes.map(() => ({ id: 'placed-eye', kind: 'red', x: 0.5, y: 0.33 }))
  });

  it('has the backend place imported Lightroom spots and red eyes in the open photo, where they stand', async () => {
    invoke.mockImplementation(async (command: string, args: never) =>
      command === 'place_lightroom_retouch' ? placeRetouch(command, args) : null
    );
    useEditorStore.setState({
      selectedImage: {
        path: '/s/a.NEF',
        isReady: true,
        isDecoded: true,
        isRaw: true,
        width: 6000,
        height: 4000
      } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        spots: [pendingSpot, ownSpot] as never,
        redEyes: [pendingEye] as never
      }
    });
    const { rerender } = renderHook(() => useAiMasking());
    await waitFor(() => expect(useEditorStore.getState().adjustments.spots?.[0]).toMatchObject({ id: 'placed-spot' }));
    const { spots, redEyes } = useEditorStore.getState().adjustments;
    expect(spots?.[1]).toEqual(ownSpot);
    expect(redEyes?.[0]).toMatchObject({ id: 'placed-eye' });
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke.mock.calls[0][1]).toMatchObject({ path: '/s/a.NEF' });
    rerender();
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  /** Placement answers held until the test gives them, in order of asking. */
  const heldPlacements = () => {
    const answers: ((value: unknown) => void)[] = [];
    invoke.mockImplementation(
      (command: string) =>
        new Promise((resolve) => {
          if (command === 'place_lightroom_retouch') answers.push(resolve);
          else resolve(null);
        })
    );
    return answers;
  };
  const openWithPendingSpot = (path: string, isDecoded = true) =>
    useEditorStore.setState({
      selectedImage: { path, isReady: true, isDecoded, isRaw: true, width: 6000, height: 4000 } as never,
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), spots: [pendingSpot] as never }
    });
  const placeCalls = () => invoke.mock.calls.filter(([command]) => command === 'place_lightroom_retouch');

  it('asks again for a placement dropped because another photo opened, even when A is open again first', async () => {
    const answers = heldPlacements();
    openWithPendingSpot('/s/a.NEF');
    const { rerender } = renderHook(() => useAiMasking());
    await waitFor(() => expect(placeCalls()).toHaveLength(1));
    // B opens, then A again, all before A's first answer: the backend had B
    // loaded and says so only now.
    useEditorStore.setState({ selectedImage: { path: '/s/b.NEF', isReady: false } as never });
    rerender();
    openWithPendingSpot('/s/a.NEF', false);
    rerender();
    openWithPendingSpot('/s/a.NEF');
    rerender();
    expect(placeCalls()).toHaveLength(1);
    await act(async () => answers[0](null));
    await waitFor(() => expect(placeCalls()).toHaveLength(2));
    await act(async () => answers[1](await placeRetouch('', { jsAdjustments: { spots: [pendingSpot], redEyes: [] } })));
    await waitFor(() => expect(useEditorStore.getState().adjustments.spots?.[0]).toMatchObject({ id: 'placed-spot' }));
  });

  it('drops a placement made for a geometry the photo no longer has and asks again for the current one', async () => {
    const answers = heldPlacements();
    openWithPendingSpot('/s/a.NEF');
    renderHook(() => useAiMasking());
    await waitFor(() => expect(placeCalls()).toHaveLength(1));
    // Turned a quarter while the placement ran.
    act(() => {
      useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, orientationSteps: 1 } }));
    });
    await act(async () => answers[0](await placeRetouch('', { jsAdjustments: { spots: [pendingSpot], redEyes: [] } })));
    expect(useEditorStore.getState().adjustments.spots?.[0]).toEqual(pendingSpot);
    await waitFor(() => expect(placeCalls()).toHaveLength(2));
    expect(placeCalls()[1][1]).toMatchObject({ jsAdjustments: { orientationSteps: 1 } });
    await act(async () => answers[1](await placeRetouch('', { jsAdjustments: { spots: [pendingSpot], redEyes: [] } })));
    await waitFor(() => expect(useEditorStore.getState().adjustments.spots?.[0]).toMatchObject({ id: 'placed-spot' }));
  });

  it('places pending items again when an undo brings them back', async () => {
    invoke.mockImplementation(async (command: string, args: never) =>
      command === 'place_lightroom_retouch' ? placeRetouch(command, args) : null
    );
    openWithPendingSpot('/s/a.NEF');
    renderHook(() => useAiMasking());
    await waitFor(() => expect(useEditorStore.getState().adjustments.spots?.[0]).toMatchObject({ id: 'placed-spot' }));
    // An undo restores the recipe from before the placement.
    act(() => {
      useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, spots: [pendingSpot] as never } }));
    });
    await waitFor(() => expect(placeCalls()).toHaveLength(2));
    await waitFor(() => expect(useEditorStore.getState().adjustments.spots?.[0]).toMatchObject({ id: 'placed-spot' }));
  });

  it('asks again for items the geometry could not show once the geometry changes', async () => {
    // The backend keeps them pending (nothing it could show).
    invoke.mockImplementation(
      async (command: string, args: { jsAdjustments: { spots: object[]; redEyes: object[] } }) =>
        command === 'place_lightroom_retouch'
          ? { spots: args.jsAdjustments.spots, redEyes: args.jsAdjustments.redEyes }
          : null
    );
    openWithPendingSpot('/s/a.NEF');
    const { rerender } = renderHook(() => useAiMasking());
    await waitFor(() => expect(placeCalls()).toHaveLength(1));
    rerender();
    await act(async () => {});
    expect(placeCalls()).toHaveLength(1);
    expect(useEditorStore.getState().adjustments.spots?.[0]).toEqual(pendingSpot);
    act(() => {
      useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, transformDistortion: 10 } }));
    });
    await waitFor(() => expect(placeCalls()).toHaveLength(2));
  });

  it('places on the full decode: not from the preview proxy, at once when the decode is in', async () => {
    invoke.mockImplementation(async (command: string, args: never) =>
      command === 'place_lightroom_retouch' ? placeRetouch(command, args) : null
    );
    openWithPendingSpot('/s/a.NEF', false);
    renderHook(() => useAiMasking());
    await act(async () => {});
    expect(placeCalls()).toHaveLength(0);
    act(() => {
      useEditorStore.setState((state) => ({ selectedImage: { ...state.selectedImage!, isDecoded: true } }));
    });
    await waitFor(() => expect(useEditorStore.getState().adjustments.spots?.[0]).toMatchObject({ id: 'placed-spot' }));
  });

  it('leaves masks that already carry data alone', async () => {
    useEditorStore.setState({
      selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        masks: [layer('ai-sky', { maskDataBase64: 'data:x' })] as never
      }
    });
    renderHook(() => useAiMasking());
    await new Promise((r) => setTimeout(r, 20));
    expect(invoke).not.toHaveBeenCalled();
  });
});

const photo = (path: string) =>
  useEditorStore.setState({
    selectedImage: { path, isReady: true, isRaw: true } as never,
    adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [] }
  });
const calls = (command: string) => invoke.mock.calls.filter((c) => c[0] === command);
const pathsOf = (command: string) => calls(command).map((c) => (c[1] as { path: string }).path);
/** Moves the (fake) clock; the delays of the ahead-of-time work are product timings that tests must not sit out. */
const wait = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
beforeEach(() => {
  // `shouldAdvanceTime` keeps `waitFor`'s polling running.
  vi.useFakeTimers({ shouldAdvanceTime: true });
});
/** Past the delay after which an open photo gets its masks ahead. */
const AFTER_DELAY = AI_MASKS_AHEAD_DELAY_MS + 200;

describe('Subject computed ahead when the masking tools open', () => {
  afterEach(() => {
    resetAiMaskSession();
    localStorage.clear();
    act(() => useUIStore.setState({ activePanel: Panel.Adjustments }));
  });

  it.each([
    ['cancelled', 'The download was cancelled', 'info'],
    ['download_failed', 'Server unavailable', 'error']
  ] as const)('logs an object model download with code %s at the right level', async (code, message, level) => {
    const info = vi.spyOn(console, 'info').mockImplementation(() => {});
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});
    const failure = { code, message };
    invoke.mockImplementation((command: string) =>
      command === 'precompute_ai_subject_mask' ? Promise.reject(failure) : Promise.resolve('ready')
    );
    photo('/s/a.NEF');
    useEditorStore.setState((state) => ({
      isSpotToolActive: true,
      spotSettings: { ...state.spotSettings, mode: 'remove', detectObjects: true }
    }));
    try {
      renderHook(() => useAiMasking());
      if (level === 'info') {
        await waitFor(() => expect(info).toHaveBeenCalledWith('AI subject mask precompute cancelled:', message));
        expect(error).not.toHaveBeenCalledWith('Failed to precompute AI subject mask:', failure);
      } else {
        await waitFor(() => expect(error).toHaveBeenCalledWith('Failed to precompute AI subject mask:', failure));
      }
    } finally {
      cleanup();
      useEditorStore.setState({ isSpotToolActive: false });
    }
  });

  it('reports when the open masking tools are waiting for a photo', () => {
    const info = vi.spyOn(console, 'info').mockImplementation(() => {});
    useUIStore.setState({ activePanel: Panel.Masks });
    useEditorStore.setState({ selectedImage: { path: '/s/a.NEF', isReady: false } as never });
    renderHook(() => useAiMasking());
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(0);
    expect(info).toHaveBeenCalledWith('AI masks: not requested ahead, the photo is not ready');
  });

  it('requests the Subject upgrade only on explicit tool opening and keeps computing masks on failure', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const failure = new Error('offline');
    invoke.mockImplementation((command: string) =>
      command === 'prefetch_low_peak_subject' ? Promise.reject(failure) : Promise.resolve('ready')
    );
    photo('/s/a.NEF');
    useUIStore.setState({ activePanel: Panel.Masks });
    renderHook(() => useAiMasking());
    pointAtMaskingTools();
    await waitFor(() => expect(calls('precompute_ai_subject_mask')).toHaveLength(1));
    expect(calls('prefetch_low_peak_subject')).toHaveLength(0);

    act(() => photo('/s/b.NEF'));
    openMaskingTools();
    expect(calls('prefetch_low_peak_subject')).toEqual([['prefetch_low_peak_subject']]);
    await waitFor(() => expect(warn).toHaveBeenCalledWith('Subject model prefetch failed:', failure));
    await waitFor(() => expect(pathsOf('precompute_ai_subject_mask')).toContain('/s/b.NEF'));
    warn.mockRestore();
  });

  it('starts once the masking tools open, not on opening a photo', async () => {
    // The background run stays open until the photo changes.
    invoke.mockImplementation((command: string) =>
      command === 'precompute_ai_foreground_mask' ? new Promise(() => {}) : Promise.resolve(null)
    );
    useUIStore.setState({ activePanel: Panel.Adjustments });
    photo('/s/a.NEF');
    const { rerender } = renderHook(() => useAiMasking());
    await wait(20);
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(0);

    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    await wait(AI_MASKS_AHEAD_DELAY_MS + 1000);
    await waitFor(() => expect(calls('precompute_ai_foreground_mask')).toHaveLength(1));
    const first = calls('precompute_ai_foreground_mask')[0][1] as { path: string; taskId: string };
    expect(first.path).toBe('/s/a.NEF');
    // The layer panel's buttons ask again: the same photo is not run twice.
    openMaskingTools();
    rerender();
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(1);

    // Another photo: the running one is cancelled, the new one starts.
    act(() => photo('/s/b.NEF'));
    await waitFor(() => expect(calls('precompute_ai_foreground_mask')).toHaveLength(2));
    expect(calls('cancel_ai_task')).toEqual([['cancel_ai_task', { taskId: first.taskId }]]);
    expect((calls('precompute_ai_foreground_mask')[1][1] as { path: string }).path).toBe('/s/b.NEF');
  });

  it('asks for the masks of the photo the tools open on, and makes those of the next photo ahead', async () => {
    invoke.mockResolvedValue(null);
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    await waitFor(() => expect(calls('precompute_ai_subject_mask')).toHaveLength(1));
    // Opened by the photographer: nothing waits for the decodes or memory.
    for (const command of ['precompute_ai_foreground_mask', 'precompute_ai_sky_mask', 'precompute_ai_subject_mask']) {
      expect((calls(command)[0][1] as { asked: boolean }).asked).toBe(true);
    }
    // The next photo while the tools stay open: made ahead (G74/MEM18).
    act(() => photo('/s/b.NEF'));
    await waitFor(() => expect(calls('precompute_ai_subject_mask')).toHaveLength(2));
    for (const command of ['precompute_ai_foreground_mask', 'precompute_ai_sky_mask', 'precompute_ai_subject_mask']) {
      expect((calls(command)[1][1] as { asked: boolean; path: string }).asked).toBe(false);
      expect((calls(command)[1][1] as { path: string }).path).toBe('/s/b.NEF');
    }
  });

  it('starts masks waiting as work made ahead once the tools are opened', async () => {
    invoke.mockImplementation((command: string) =>
      command === 'precompute_ai_foreground_mask' ? new Promise(() => {}) : Promise.resolve(null)
    );
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    pointAtMaskingTools();
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(1);
    expect((calls('precompute_ai_foreground_mask')[0][1] as { asked: boolean }).asked).toBe(false);
    expect(calls('admit_ai_ahead_work')).toHaveLength(0);
    // Opening the tools: the run waiting in the backend starts, no second run.
    openMaskingTools();
    openMaskingTools();
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(1);
    expect(calls('admit_ai_ahead_work')).toEqual([
      ['admit_ai_ahead_work', { taskId: (calls('precompute_ai_foreground_mask')[0][1] as { taskId: string }).taskId }]
    ]);
  });

  it('goes on to Sky when Subject is unavailable (its model not installed)', async () => {
    invoke.mockImplementation((command: string) =>
      Promise.resolve(command === 'precompute_ai_foreground_mask' ? 'unavailable' : 'ready')
    );
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    pointAtMaskingTools();
    await waitFor(() => expect(calls('precompute_ai_subject_mask')).toHaveLength(1));
    expect(calls('precompute_ai_sky_mask')).toHaveLength(1);
    // Nothing to ask for again: the same photo is not run twice.
    openMaskingTools();
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(1);
  });

  it('asks again when the tools open after the backend dropped a mask made ahead', async () => {
    // Held too long for the decodes or memory: the backend answers 'dropped'.
    invoke.mockImplementation((command: string) =>
      Promise.resolve(command === 'precompute_ai_foreground_mask' ? 'dropped' : null)
    );
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    pointAtMaskingTools();
    await wait(20);
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(1);
    // Sky and the object encoding are left too.
    expect(calls('precompute_ai_sky_mask')).toHaveLength(0);
    expect(calls('precompute_ai_subject_mask')).toHaveLength(0);
    // Opening the tools asks for it again, at once.
    openMaskingTools();
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(2);
    expect((calls('precompute_ai_foreground_mask')[1][1] as { asked: boolean }).asked).toBe(true);
  });

  it('asks for the object encoding again when the backend found no room for it at the warning level', async () => {
    // Opening the tools at the warning memory level: Subject and Sky are
    // computed, the encoding answers 'dropped' (its estimate did not fit,
    // MEMOE1). Nothing else starts, and the next opening asks for it again.
    let encodingAnswer = 'dropped';
    invoke.mockImplementation((command: string) =>
      Promise.resolve(command === 'precompute_ai_subject_mask' ? encodingAnswer : 'ready')
    );
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    openMaskingTools();
    await waitFor(() => expect(calls('precompute_ai_subject_mask')).toHaveLength(1));
    const encoding = calls('precompute_ai_subject_mask')[0][1] as { asked: boolean; background: boolean };
    expect(encoding).toMatchObject({ asked: true, background: true });
    await wait(20);
    expect(calls('precompute_ai_subject_mask')).toHaveLength(1);
    // Asked again on the next opening, the masks before it included (they
    // answer from the backend's cache).
    encodingAnswer = 'ready';
    openMaskingTools();
    await waitFor(() => expect(calls('precompute_ai_subject_mask')).toHaveLength(2));
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(2);
    // Encoded now: the same photo is not asked for again.
    await wait(20);
    openMaskingTools();
    await wait(20);
    expect(calls('precompute_ai_subject_mask')).toHaveLength(2);
  });

  it('cancels the object-mask encoding ahead when the photo changes', async () => {
    invoke.mockImplementation((command: string) =>
      command === 'precompute_ai_subject_mask' ? new Promise(() => {}) : Promise.resolve(null)
    );
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    await waitFor(() => expect(calls('precompute_ai_subject_mask')).toHaveLength(1));
    const encoding = calls('precompute_ai_subject_mask')[0][1] as { taskId: string; background: boolean };
    expect(encoding.background).toBe(true);
    expect(encoding.taskId).toMatch(/^sam-precompute-/);
    act(() => photo('/s/b.NEF'));
    await waitFor(() => expect(calls('cancel_ai_task')).toEqual([['cancel_ai_task', { taskId: encoding.taskId }]]));
  });

  it('computes Sky after Subject, for the same photo', async () => {
    invoke.mockResolvedValue(null);
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    await waitFor(() => expect(calls('precompute_ai_sky_mask')).toHaveLength(1));
    const commands = invoke.mock.calls.map((c) => c[0]).filter((c) => String(c).startsWith('precompute_ai_'));
    expect(commands.indexOf('precompute_ai_foreground_mask')).toBeLessThan(commands.indexOf('precompute_ai_sky_mask'));
    expect((calls('precompute_ai_sky_mask')[0][1] as { path: string }).path).toBe('/s/a.NEF');
  });

  it('after the masking tools were used, computes ahead on opening a photo, with a short delay', async () => {
    invoke.mockResolvedValue(null);
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    await waitFor(() => expect(calls('precompute_ai_sky_mask')).toHaveLength(1));
    act(() => useUIStore.setState({ activePanel: Panel.Adjustments }));

    act(() => photo('/s/b.NEF'));
    await wait(20);
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(1);
    await waitFor(() => expect(calls('precompute_ai_foreground_mask')).toHaveLength(2));
    expect((calls('precompute_ai_foreground_mask')[1][1] as { path: string }).path).toBe('/s/b.NEF');
  });
});

describe('masking models loaded with Develop and dropped again', () => {
  afterEach(() => {
    resetAiMaskSession();
    localStorage.clear();
    act(() => useUIStore.setState({ activePanel: Panel.Adjustments }));
  });
  const usedBefore = () => localStorage.setItem('rawtonic.masks.used', '1');

  it('loads them with the first photo of a Develop visit when the masking tools were used before', async () => {
    usedBefore();
    invoke.mockResolvedValue(null);
    useUIStore.setState({ activePanel: Panel.Adjustments });
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    // The photo's own masks are the warm-up: loading, then Subject and Sky.
    await wait(AFTER_DELAY + 1000);
    await waitFor(() => expect(pathsOf('precompute_ai_sky_mask')).toEqual(['/s/a.NEF']));
    expect(pathsOf('precompute_ai_foreground_mask')).toEqual(['/s/a.NEF']);
    // Opening a photo is not masking use.
    expect(calls('note_ai_mask_use')).toHaveLength(0);
    // Later photos without masking use are not computed ahead.
    act(() => photo('/s/b.NEF'));
    await wait(AFTER_DELAY);
    expect(pathsOf('precompute_ai_foreground_mask')).toEqual(['/s/a.NEF']);
  });

  it("computes the visit's first photo at once; left before its run ends, the next photo that stays open gets it", async () => {
    usedBefore();
    // Subject runs until the photo changes.
    invoke.mockImplementation((command: string) =>
      command === 'precompute_ai_foreground_mask' ? new Promise(() => {}) : Promise.resolve(null)
    );
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    // At once, without the delay: that first run after loading is the slow one.
    await wait(20);
    expect(pathsOf('precompute_ai_foreground_mask')).toEqual(['/s/a.NEF']);
    // Stepped on: the run is cancelled, photos stepped through quickly are skipped.
    act(() => photo('/s/b.NEF'));
    expect(calls('cancel_ai_task')).toHaveLength(1);
    await wait(AI_MASKS_AHEAD_DELAY_MS / 5);
    act(() => photo('/s/c.NEF'));
    await wait(AFTER_DELAY);
    expect(pathsOf('precompute_ai_foreground_mask')).toEqual(['/s/a.NEF', '/s/c.NEF']);
  });
  it('loads nothing ahead when the masking tools were never used', async () => {
    invoke.mockResolvedValue(null);
    useUIStore.setState({ activePanel: Panel.Adjustments });
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    await wait(1700);
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(0);
    // Nor SAM's encoder for object masks.
    expect(calls('precompute_ai_subject_mask')).toHaveLength(0);
  });

  const decodedPhoto = (path: string) =>
    useEditorStore.setState({
      selectedImage: { path, isReady: true, isDecoded: true, isRaw: true } as never,
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [] }
    });

  const develop = () => {
    renderHook(() => useAiMasking());
    return renderHook(({ develop }) => useAiModelLifecycle(develop), { initialProps: { develop: true } });
  };

  it('asks for no model or mask in a whole Develop visit of someone who never masked (AIMF2)', async () => {
    vi.useFakeTimers();
    invoke.mockResolvedValue(null);
    useUIStore.setState({ activePanel: Panel.Adjustments });
    decodedPhoto('/s/a.NEF');
    const workspace = develop();
    // Launch, a photo open, the next ones, well past every delay.
    await act(async () => vi.advanceTimersByTimeAsync(AI_WARM_UP_AT_LAUNCH_MS + AI_WARM_UP_DELAY_MS));
    act(() => decodedPhoto('/s/b.NEF'));
    await act(async () => vi.advanceTimersByTimeAsync(AI_MASKS_AHEAD_DELAY_MS * 4 + AI_WARM_UP_DELAY_MS));
    act(() => decodedPhoto('/s/c.NEF'));
    await act(async () => vi.advanceTimersByTimeAsync(AI_MASKS_AHEAD_DELAY_MS * 4 + AI_WARM_UP_DELAY_MS));
    // Only the kernels' check (the backend loads nothing once they are
    // built, and drops what it built them with) and that the masking tools
    // are closed (WINMEM1); no model loaded for a photo, no mask computed,
    // no masking use reported or remembered.
    const asked = new Set(invoke.mock.calls.map(([command]) => command));
    expect(
      [...asked].filter((command) => command !== 'warm_up_ai_mask_models' && command !== 'note_ai_masking_tools')
    ).toEqual([]);
    expect(
      invoke.mock.calls.filter(([command]) => command === 'note_ai_masking_tools').map(([, args]) => args)
    ).toEqual([{ open: false }]);
    expect(localStorage.getItem('rawtonic.masks.used')).toBeNull();
    // The Library: nothing to unload but the call itself; nothing loaded again.
    workspace.rerender({ develop: false });
    expect(calls('preload_ai_mask_models')).toHaveLength(0);
  });

  it("starts the photo's Subject, then Sky and the object encoding, on intent alone (AIMF2)", async () => {
    invoke.mockResolvedValue(null);
    useUIStore.setState({ activePanel: Panel.Adjustments });
    decodedPhoto('/s/a.NEF');
    develop();
    await wait(20);
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(0);
    // Pointing at the selections (hover, focus): made ahead.
    pointAtMaskingTools();
    await waitFor(() => expect(calls('precompute_ai_subject_mask')).toHaveLength(1));
    expect(pathsOf('precompute_ai_foreground_mask')).toEqual(['/s/a.NEF']);
    expect(pathsOf('precompute_ai_sky_mask')).toEqual(['/s/a.NEF']);
    expect((calls('precompute_ai_foreground_mask')[0][1] as { asked: boolean }).asked).toBe(false);
    // Opening the tools (the Layers tab, the "+" menu, a component's
    // menu) on the next photo: asked for, started at once.
    act(() => decodedPhoto('/s/b.NEF'));
    openMaskingTools();
    await waitFor(() => expect(calls('precompute_ai_subject_mask')).toHaveLength(2));
    expect(calls('precompute_ai_foreground_mask')[1][1] as { asked: boolean; path: string }).toMatchObject({
      asked: true,
      path: '/s/b.NEF'
    });
  });

  it("builds the models' GPU kernels once in the background for someone who never masked", async () => {
    vi.useFakeTimers();
    invoke.mockResolvedValue(null);
    // This launch's own request is made (counted in the next test).
    warmUpAiMaskModelsAtLaunch();
    invoke.mockClear();
    useUIStore.setState({ activePanel: Panel.Adjustments });
    // Not before the photo is decoded: its frames come first.
    photo('/s/a.NEF');
    const workspace = develop();
    await act(async () => vi.advanceTimersByTimeAsync(AI_WARM_UP_DELAY_MS));
    expect(calls('warm_up_ai_mask_models')).toHaveLength(0);
    act(() => decodedPhoto('/s/a.NEF'));
    await act(async () => vi.advanceTimersByTimeAsync(AI_WARM_UP_DELAY_MS));
    expect(calls('warm_up_ai_mask_models')).toHaveLength(1);
    expect((calls('warm_up_ai_mask_models')[0][1] as { taskId: string }).taskId).toMatch(/^mask-warm-up-/);
    // Once per Develop visit; no masks are computed.
    act(() => decodedPhoto('/s/b.NEF'));
    await act(async () => vi.advanceTimersByTimeAsync(AI_WARM_UP_DELAY_MS));
    expect(calls('warm_up_ai_mask_models')).toHaveLength(1);
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(0);
    // The next visit asks again (the backend skips models that ran before).
    workspace.rerender({ develop: false });
    workspace.rerender({ develop: true });
    act(() => decodedPhoto('/s/c.NEF'));
    await act(async () => vi.advanceTimersByTimeAsync(AI_WARM_UP_DELAY_MS));
    expect(calls('warm_up_ai_mask_models')).toHaveLength(2);
  });

  it("asks once per launch, in the Library too, then the Library's loupe asks for nothing", async () => {
    vi.useFakeTimers();
    invoke.mockResolvedValue(null);
    renderHook(() => useAiMasking());
    const library = renderHook(({ develop }) => useAiModelLifecycle(develop), {
      initialProps: { develop: false }
    });
    await act(async () => vi.advanceTimersByTimeAsync(AI_WARM_UP_AT_LAUNCH_MS - 10));
    expect(calls('warm_up_ai_mask_models')).toHaveLength(0);
    await act(async () => vi.advanceTimersByTimeAsync(10));
    expect(calls('warm_up_ai_mask_models')).toHaveLength(1);
    expect((calls('warm_up_ai_mask_models')[0][1] as { taskId: string }).taskId).toMatch(/^mask-warm-up-/);
    // Once per launch, however often the workspace mounts.
    library.unmount();
    renderHook(() => useAiModelLifecycle(false));
    await act(async () => vi.advanceTimersByTimeAsync(AI_WARM_UP_AT_LAUNCH_MS * 2));
    expect(calls('warm_up_ai_mask_models')).toHaveLength(1);
  });

  it("builds nothing in the Library's loupe, only in Develop", async () => {
    vi.useFakeTimers();
    invoke.mockResolvedValue(null);
    warmUpAiMaskModelsAtLaunch();
    invoke.mockClear();
    decodedPhoto('/s/a.NEF');
    renderHook(() => useAiMasking());
    const workspace = renderHook(({ develop }) => useAiModelLifecycle(develop), {
      initialProps: { develop: false }
    });
    await act(async () => vi.advanceTimersByTimeAsync(AI_WARM_UP_DELAY_MS));
    expect(calls('warm_up_ai_mask_models')).toHaveLength(0);
    workspace.rerender({ develop: true });
    await act(async () => vi.advanceTimersByTimeAsync(AI_WARM_UP_DELAY_MS));
    expect(calls('warm_up_ai_mask_models')).toHaveLength(1);
    // Back in the Library (which no longer cancels it, AIMF1), the loupe asks for nothing.
    workspace.rerender({ develop: false });
    act(() => decodedPhoto('/s/b.NEF'));
    await act(async () => vi.advanceTimersByTimeAsync(AI_WARM_UP_DELAY_MS));
    expect(calls('warm_up_ai_mask_models')).toHaveLength(1);
  });

  it('waits for a photo that stays open before building them', async () => {
    invoke.mockResolvedValue(null);
    decodedPhoto('/s/a.NEF');
    develop();
    await wait(AI_WARM_UP_DELAY_MS / 2);
    act(() => decodedPhoto('/s/b.NEF'));
    await wait(AI_WARM_UP_DELAY_MS / 2 + 100);
    expect(calls('warm_up_ai_mask_models')).toHaveLength(0);
    // Stays short of the launch's own warm-up (AI_WARM_UP_AT_LAUNCH_MS).
    await wait(AI_WARM_UP_DELAY_MS);
    await waitFor(() => expect(calls('warm_up_ai_mask_models')).toHaveLength(1));
  });

  it("builds nothing separately for someone who masked before (the photo's masks do it)", async () => {
    usedBefore();
    invoke.mockResolvedValue(null);
    decodedPhoto('/s/a.NEF');
    develop();
    await waitFor(() => expect(pathsOf('precompute_ai_foreground_mask')).toEqual(['/s/a.NEF']));
    await wait(AI_WARM_UP_DELAY_MS + 200);
    expect(calls('warm_up_ai_mask_models')).toHaveLength(0);
  });

  it('encodes for object masks in the background after Subject and Sky, only where those go ahead', async () => {
    usedBefore();
    invoke.mockResolvedValue(null);
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    await wait(2500);
    await waitFor(() => expect(calls('precompute_ai_subject_mask')).toHaveLength(1));
    expect(calls('precompute_ai_subject_mask')[0][1]).toMatchObject({ path: '/s/a.NEF', background: true });
    // Last, so the three models' working memory does not add up.
    const order = invoke.mock.calls.map((c) => c[0]).filter((c) => String(c).startsWith('precompute_ai_'));
    expect(order).toEqual(['precompute_ai_foreground_mask', 'precompute_ai_sky_mask', 'precompute_ai_subject_mask']);
    act(() => photo('/s/b.NEF'));
    await wait(1700);
    expect(calls('precompute_ai_subject_mask')).toHaveLength(1);
  });

  it('stops computing ahead minutes after the last masking use', async () => {
    invoke.mockResolvedValue(null);
    const start = Date.now();
    const now = vi.spyOn(Date, 'now').mockReturnValue(start);
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    act(() => useUIStore.setState({ activePanel: Panel.Adjustments }));
    now.mockReturnValue(start + AI_MASKING_RECENT_MS - 1000);
    act(() => photo('/s/b.NEF'));
    await wait(AFTER_DELAY + 1000);
    await waitFor(() => expect(pathsOf('precompute_ai_foreground_mask')).toContain('/s/b.NEF'));
    now.mockReturnValue(start + AI_MASKING_RECENT_MS + 1000);
    act(() => photo('/s/c.NEF'));
    await wait(AFTER_DELAY);
    expect(pathsOf('precompute_ai_foreground_mask')).not.toContain('/s/c.NEF');
  });

  it('after an idle unload, recent masking use no longer computes ahead on the next photo (WINMEM1)', async () => {
    invoke.mockResolvedValue(null);
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    act(() => useUIStore.setState({ activePanel: Panel.Adjustments }));
    // The backend dropped the models a minute after the tools closed.
    act(() => handleAiModelsUnloaded('idle'));
    act(() => photo('/s/b.NEF'));
    await wait(AFTER_DELAY + 1000);
    expect(pathsOf('precompute_ai_foreground_mask')).not.toContain('/s/b.NEF');
  });

  it('stepping through photos after closing the masks computes ahead only briefly (WINMEM1 review r1)', async () => {
    invoke.mockResolvedValue(null);
    const start = Date.now();
    const now = vi.spyOn(Date, 'now').mockReturnValue(start);
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    // Masked for a while, then closed the tools three minutes in.
    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    now.mockReturnValue(start + 180_000);
    act(() => useUIStore.setState({ activePanel: Panel.Adjustments }));
    // A photo soon after closing still gets its masks ahead...
    now.mockReturnValue(start + 180_000 + AI_MASKING_RECENT_MS - 1000);
    act(() => photo('/s/b.NEF'));
    await wait(AFTER_DELAY + 1000);
    await waitFor(() => expect(pathsOf('precompute_ai_foreground_mask')).toContain('/s/b.NEF'));
    // ...later ones do not, so no run keeps the models loaded.
    now.mockReturnValue(start + 180_000 + AI_MASKING_RECENT_MS + 1000);
    act(() => photo('/s/c.NEF'));
    await wait(AFTER_DELAY);
    expect(pathsOf('precompute_ai_foreground_mask')).not.toContain('/s/c.NEF');
  });

  it('tells the backend when the masking tools open and close in Develop (WINMEM1)', () => {
    invoke.mockResolvedValue(null);
    useUIStore.setState({ activePanel: Panel.Adjustments });
    const workspace = renderHook(({ develop }) => useAiModelLifecycle(develop), { initialProps: { develop: true } });
    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    act(() => useUIStore.setState({ activePanel: Panel.Crop }));
    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    workspace.rerender({ develop: false });
    expect(calls('note_ai_masking_tools').map(([, args]) => args)).toEqual([
      { open: false },
      { open: true },
      { open: false },
      { open: true },
      { open: false }
    ]);
  });

  it('counts the Masks panel as closed on the tabs outside Adjust and Layers, where a selected layer keeps it (MASKUN1)', () => {
    invoke.mockResolvedValue(null);
    useUIStore.setState({ activePanel: Panel.Adjustments });
    useEditorStore.setState({ maskOverlayOutsideMaskTab: false });
    renderHook(() => useAiModelLifecycle(true));
    // The Layers tab with a selected layer: open.
    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    // Detail tab with the layer still selected: the panel stays Masks, the tab
    // is outside the mask tabs (StudioDevelop sets the flag).
    act(() => useEditorStore.setState({ maskOverlayOutsideMaskTab: true }));
    // Back to Layers: open again.
    act(() => useEditorStore.setState({ maskOverlayOutsideMaskTab: false }));
    expect(calls('note_ai_masking_tools').map(([, args]) => args)).toEqual([
      { open: false },
      { open: true },
      { open: false },
      { open: true }
    ]);
    useEditorStore.setState({ maskOverlayOutsideMaskTab: false });
  });

  it('keeps the masking tools open on Color only while an Object prompt can be edited (MASKUN2)', () => {
    invoke.mockResolvedValue(null);
    useUIStore.setState({ activePanel: Panel.Masks });
    decodedPhoto('/s/a.NEF');
    useEditorStore.setState((s) => ({
      maskOverlayOutsideMaskTab: true,
      activeMaskContainerId: 'layer-ai-foreground',
      activeMaskId: 'sub-ai-foreground',
      adjustments: {
        ...s.adjustments,
        masks: [layer('ai-foreground', {}), layer('ai-subject', {})] as never
      }
    }));
    const workspace = renderHook(({ develop }) => useAiModelLifecycle(develop), { initialProps: { develop: true } });
    const reported = () => calls('note_ai_masking_tools').at(-1)?.[1];
    const selectObject = () =>
      useEditorStore.setState({ activeMaskContainerId: 'layer-ai-subject', activeMaskId: 'sub-ai-subject' });

    try {
      expect(reported()).toEqual({ open: false });
      act(selectObject);
      expect(reported()).toEqual({ open: true });
      act(() => useEditorStore.setState({ activeMaskId: null }));
      expect(reported()).toEqual({ open: false });
      act(selectObject);
      act(() => decodedPhoto('/s/b.NEF'));
      expect(reported()).toEqual({ open: false });
      act(() => decodedPhoto('/s/a.NEF'));
      act(() =>
        useEditorStore.setState((s) => ({
          adjustments: { ...s.adjustments, masks: [layer('ai-subject', {})] as never }
        }))
      );
      expect(reported()).toEqual({ open: true });
      workspace.rerender({ develop: false });
      expect(reported()).toEqual({ open: false });
    } finally {
      workspace.unmount();
      useEditorStore.setState({ maskOverlayOutsideMaskTab: false, activeMaskContainerId: null, activeMaskId: null });
    }
  });

  it('reports masking use to the backend at most every half minute', () => {
    invoke.mockResolvedValue(null);
    const start = Date.now();
    const now = vi.spyOn(Date, 'now').mockReturnValue(start);
    openMaskingTools();
    openMaskingTools();
    expect(calls('note_ai_mask_use')).toHaveLength(1);
    now.mockReturnValue(start + 31_000);
    openMaskingTools();
    expect(calls('note_ai_mask_use')).toHaveLength(2);
  });

  it('showing the Library unloads them, and the next Develop visit loads them on its first photo', async () => {
    usedBefore();
    invoke.mockResolvedValue(null);
    photo('/s/a.NEF');
    const masking = renderHook(() => useAiMasking());
    const workspace = renderHook(({ develop }) => useAiModelLifecycle(develop), { initialProps: { develop: true } });
    await wait(AFTER_DELAY + 1000);
    await waitFor(() => expect(pathsOf('precompute_ai_foreground_mask')).toEqual(['/s/a.NEF']));
    expect(calls('unload_ai_models')).toHaveLength(0);

    // The Library: the editor goes, the models are dropped.
    masking.unmount();
    workspace.rerender({ develop: false });
    expect(calls('unload_ai_models')).toEqual([['unload_ai_models', { reason: 'library' }]]);

    // Back in Develop on another photo: loaded again with it.
    workspace.rerender({ develop: true });
    act(() => photo('/s/b.NEF'));
    renderHook(() => useAiMasking());
    await wait(AFTER_DELAY + 1000);
    await waitFor(() => expect(pathsOf('precompute_ai_foreground_mask')).toEqual(['/s/a.NEF', '/s/b.NEF']));
    expect(calls('unload_ai_models')).toHaveLength(1);
  });

  it('starts loading them on entering Develop, before the photo is ready, only for earlier users', () => {
    const info = vi.spyOn(console, 'info').mockImplementation(() => {});
    invoke.mockResolvedValue(null);
    // Never used: nothing, also not at launch in the Library.
    const workspace = renderHook(({ develop }) => useAiModelLifecycle(develop), { initialProps: { develop: false } });
    workspace.rerender({ develop: true });
    expect(calls('preload_ai_mask_models')).toHaveLength(0);
    expect(info).toHaveBeenCalledWith(
      'AI masks: models not requested ahead, masking is inactive for this Develop visit'
    );
    workspace.rerender({ develop: false });
    usedBefore();
    workspace.rerender({ develop: true });
    expect(calls('preload_ai_mask_models')).toHaveLength(1);
    // Library and back: loaded again.
    workspace.rerender({ develop: false });
    workspace.rerender({ develop: true });
    expect(calls('preload_ai_mask_models')).toHaveLength(2);
    expect(calls('unload_ai_models')).toHaveLength(2);
  });

  it('after an idle unload, opening photos does not load them again until masking is used', async () => {
    usedBefore();
    invoke.mockResolvedValue(null);
    renderHook(() => useAiModelLifecycle(true));
    await waitFor(() => expect(listeners.has(AI_MODELS_UNLOADED_EVENT)).toBe(true));
    act(() => listeners.get(AI_MODELS_UNLOADED_EVENT)!({ payload: 'idle' }));
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    await wait(AFTER_DELAY);
    expect(calls('precompute_ai_foreground_mask')).toHaveLength(0);
    // Masking use: computed ahead again.
    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    await waitFor(() => expect(pathsOf('precompute_ai_foreground_mask')).toEqual(['/s/a.NEF']));
  });

  it('under memory pressure, recent masking use no longer loads them on the next photo', async () => {
    invoke.mockResolvedValue(null);
    renderHook(() => useAiModelLifecycle(true));
    photo('/s/a.NEF');
    renderHook(() => useAiMasking());
    act(() => useUIStore.setState({ activePanel: Panel.Masks }));
    await waitFor(() => expect(pathsOf('precompute_ai_sky_mask')).toEqual(['/s/a.NEF']));
    act(() => useUIStore.setState({ activePanel: Panel.Adjustments }));
    await waitFor(() => expect(listeners.has(AI_MODELS_UNLOADED_EVENT)).toBe(true));
    act(() => listeners.get(AI_MODELS_UNLOADED_EVENT)!({ payload: 'memoryPressure' }));
    act(() => photo('/s/b.NEF'));
    await wait(AFTER_DELAY);
    expect(pathsOf('precompute_ai_foreground_mask')).toEqual(['/s/a.NEF']);
  });
});

describe('a failed AI mask leaves no layer and no undo step (AIERR1)', () => {
  const path = '/s/a.NEF';
  const fresh = (type: string, id: string) => ({
    ...layer(type, { maskDataBase64: null, grow: 0, feather: 0, parts: ['sky'], person: null }),
    id: `layer-${id}`,
    adjustments: structuredClone(INITIAL_MASK_ADJUSTMENTS),
    subMasks: [{ ...layer(type, {}).subMasks[0], id, parameters: { maskDataBase64: null, parts: ['sky'] } }]
  });
  // The photo with the layer as the user's click made it: one step before
  // (the plain photo), one step that added the layer.
  const open = (type: string, id: string) => {
    const before = structuredClone(INITIAL_ADJUSTMENTS);
    const added = { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [fresh(type, id)] as never };
    useEditorStore.setState({
      selectedImage: { path, isReady: true, isRaw: true } as never,
      adjustments: added,
      history: [before, added],
      historyIndex: 1,
      activeMaskId: id
    });
    return { before, added };
  };
  const commands: Record<string, string> = {
    'ai-sky': 'generate_ai_sky_mask',
    'ai-foreground': 'generate_ai_foreground_mask',
    'ai-depth': 'generate_ai_depth_mask',
    'ai-people': 'generate_ai_people_mask',
    'ai-landscape': 'generate_ai_landscape_mask'
  };
  const failWith = (type: string, error: unknown) =>
    invoke.mockImplementation(async (command: string) => {
      if (command === commands[type]) throw error;
      return { maskDataBase64: 'data:image/png;base64,AAAA' };
    });

  it.each(Object.keys(commands))('removes the empty %s layer and its step', async (type) => {
    const { before } = open(type, 'sub-x');
    failWith(type, { code: 'internal', message: 'model exploded' });
    renderHook(() => useAiMasking());
    await waitFor(() => expect(useEditorStore.getState().adjustments.masks).toHaveLength(0));
    const state = useEditorStore.getState();
    expect(state.history).toHaveLength(1);
    expect(state.history[0].masks ?? []).toHaveLength(0);
    expect(state.historyIndex).toBe(0);
    expect(state.history[0]).toEqual(before);
    expect(state.activeMaskId).toBeNull();
    expect(toast.error).toHaveBeenCalledTimes(1);
  });

  it('keeps a layer the user already adjusted, and its other components', async () => {
    const adjusted = fresh('ai-sky', 'sub-x');
    (adjusted.adjustments as Record<string, unknown>).exposure = 0.5;
    const added = { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [adjusted] as never };
    useEditorStore.setState({
      selectedImage: { path, isReady: true, isRaw: true } as never,
      adjustments: added,
      history: [structuredClone(INITIAL_ADJUSTMENTS), added],
      historyIndex: 1
    });
    failWith('ai-sky', { code: 'internal', message: 'nope' });
    renderHook(() => useAiMasking());
    await waitFor(() => expect(toast.error).toHaveBeenCalled());
    await waitFor(() => expect(useEditorStore.getState().adjustments.masks[0].subMasks).toHaveLength(0));
    expect(useEditorStore.getState().adjustments.masks).toHaveLength(1);
  });

  it('keeps a layer whose earlier mask worked when a recomputation fails', async () => {
    const { added } = open('ai-people', 'sub-x');
    const worked = structuredClone(added) as unknown as { masks: { subMasks: { parameters: object }[] }[] };
    (worked.masks[0].subMasks[0].parameters as Record<string, unknown>).maskDataBase64 = 'data:image/png;base64,OLD';
    const changed = structuredClone(added) as unknown as { masks: { subMasks: { parameters: object }[] }[] };
    (changed.masks[0].subMasks[0].parameters as Record<string, unknown>).person = 2;
    useEditorStore.setState({
      adjustments: changed as never,
      history: [worked, changed] as never,
      historyIndex: 1
    });
    failWith('ai-people', { code: 'internal', message: 'nope' });
    renderHook(() => useAiMasking());
    await waitFor(() => expect(toast.error).toHaveBeenCalled());
    await act(async () => {});
    expect(useEditorStore.getState().history).toHaveLength(2);
    expect(useEditorStore.getState().adjustments.masks).toHaveLength(1);
  });

  it('leaves the layer when the task was cancelled', async () => {
    open('ai-sky', 'sub-x');
    failWith('ai-sky', { code: 'cancelled', message: 'cancelled' });
    renderHook(() => useAiMasking());
    await waitFor(() => expect(invoke.mock.calls.some((c) => c[0] === 'generate_ai_sky_mask')).toBe(true));
    await act(async () => {});
    const state = useEditorStore.getState();
    expect(state.adjustments.masks).toHaveLength(1);
    expect(state.history).toHaveLength(2);
    expect(toast.error).not.toHaveBeenCalled();
  });

  it('leaves the layer when the photo changed meanwhile', async () => {
    open('ai-sky', 'sub-x');
    let asked = 0;
    // Dropped once; asked again by the hook, which then stays waiting.
    invoke.mockImplementation((command: string) => {
      if (command !== 'generate_ai_sky_mask') return Promise.resolve({});
      return ++asked === 1 ? Promise.reject({ code: 'stale', message: 'another photo' }) : new Promise(() => {});
    });
    renderHook(() => useAiMasking());
    await waitFor(() => expect(asked).toBe(2));
    await act(async () => {});
    expect(useEditorStore.getState().adjustments.masks).toHaveLength(1);
    expect(useEditorStore.getState().history).toHaveLength(2);
  });

  it('stays gone when a slider drag was running while the mask failed (draft, next move, drag end)', async () => {
    const { before } = open('ai-sky', 'sub-x');
    let fail: (error: unknown) => void = () => {};
    invoke.mockImplementation(
      (command: string) =>
        new Promise((_resolve, reject) => {
          if (command === 'generate_ai_sky_mask') fail = reject;
        })
    );
    renderHook(() => useAiMasking());
    await waitFor(() => expect(invoke.mock.calls.some((c) => c[0] === 'generate_ai_sky_mask')).toBe(true));
    const unregister = registerSliderDraftRenderer(() => true);
    const move = (exposure: number) =>
      act(() => {
        useEditorStore.setState({ isSliderDragging: true });
        updateAdjustments((prev) => ({ ...prev, exposure }));
      });
    // The drag's draft still holds the layer; the store has not committed it.
    move(0.2);
    expect(useEditorStore.getState().adjustments.exposure).not.toBe(0.2);
    // An interim commit while the pointer is still down (every 250 ms).
    act(() => flushSliderDraft());
    expect(useEditorStore.getState().adjustments.exposure).toBe(0.2);
    move(0.3);
    await act(async () => fail({ code: 'internal', message: 'model exploded' }));
    await waitFor(() => expect(toast.error).toHaveBeenCalledTimes(1));
    move(0.5);
    act(() => {
      useEditorStore.setState({ isSliderDragging: false });
      flushSliderDraft();
    });
    unregister();
    const state = useEditorStore.getState();
    expect(state.adjustments.masks ?? []).toHaveLength(0);
    expect(state.adjustments.exposure).toBe(0.5);
    // One step for the slider, none for the failed mask.
    debouncedSetHistory.flush();
    const after = useEditorStore.getState();
    expect(after.history.every((step) => (step.masks ?? []).length === 0)).toBe(true);
    expect(after.history).toHaveLength(2);
    expect(after.history[0]).toEqual(before);
    // One Undo undoes the whole drag.
    act(() => useEditorStore.getState().undo());
    expect(useEditorStore.getState().adjustments).toEqual(before);
  });

  it('keeps the layer and its step when the mask arrives', async () => {
    open('ai-sky', 'sub-x');
    renderHook(() => useAiMasking());
    await waitFor(() => {
      const sub = useEditorStore.getState().adjustments.masks[0]?.subMasks[0];
      expect((sub?.parameters as { maskDataBase64?: string }).maskDataBase64).toBe('data:image/png;base64,AAAA');
    });
    expect(useEditorStore.getState().history.length).toBeGreaterThanOrEqual(2);
    expect(toast.error).not.toHaveBeenCalled();
  });
});
