// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react';
import { resetActivityBridges, startActivityBridges } from '../activity/bridges';
import { resetActivityStore, useActivityStore } from '../store/useActivityStore';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import {
  debouncedSave,
  debouncedSetHistory,
  endBeforePeek,
  flushRecipeSaves,
  recipeWrite,
  registerScheduledRecipe,
  pastedOpen,
  recipesChangedOutside,
  rememberOpenedRecipe,
  startBeforePeek,
  startToolBefore,
  endToolBefore,
  adjustmentsAfter,
  toggleBeforeView,
  updateAdjustments,
  useEditorActions,
  waitForPendingMetadataSave,
  writeRecipeRepair
} from './useEditorActions';
import { useUIStore } from '../store/useUIStore';
import { capturePendingSliderClick, useEditorStore } from '../store/useEditorStore';
import { useLibraryStore } from '../store/useLibraryStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { useMultiViewStore } from '../store/useMultiViewStore';
import { useLibraryActions } from './useLibraryActions';
import {
  INITIAL_ADJUSTMENTS,
  LUT_VERSION,
  PasteMode,
  TONE_VERSION,
  newNegative,
  normalizeLoadedAdjustments,
  whitesAmountV17,
  type Adjustments
} from '../utils/adjustments';
import { revertStyle, withStyleAmount } from '../utils/appliedStyle';
import { useCopySettingsDialog } from '../components/studio/CopySettingsDialog';
import { AppSettings, Invokes, Panel } from '../components/ui/AppProperties';
import { cropModeBox } from '../utils/viewerDisplay';
import { COMMIT_INTERVAL_MS, draftFor, flushSliderDraft, registerSliderDraftRenderer } from '../utils/sliderDraft';
import { cropEditCancelled, cropGestureEnded, cropGestureStarted } from '../utils/cropGesture';

import { PHOTO_WRITES_SETTLED } from '../utils/photoWrites';
import { adoptQueuedSelections } from '../utils/queuedSelections';
import { editsShown, readSavedEdits } from '../utils/unreadableEdits';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('../activity/notify', () => ({ notify: { error: vi.fn(), warning: vi.fn() } }));

type Pending = { command: string; resolve(value: unknown): void; settled?: boolean };
let pending: Pending[];
const photo = (path: string, isReady = true) => ({
  path,
  isReady,
  isRaw: true,
  width: 4000,
  height: 3000,
  exif: {},
  thumbnailUrl: ''
});
const select = (path: string, isReady = true) => {
  const adjustments = { ...INITIAL_ADJUSTMENTS, exposure: -2 };
  useEditorStore.setState({
    selectedImage: photo(path, isReady),
    adjustments,
    history: [adjustments],
    historyIndex: 0
  });
  useLibraryStore.setState({
    libraryActivePath: path,
    multiSelectedPaths: [path],
    libraryActiveAdjustments: adjustments
  });
};
const finish = async (command: string, value: unknown) => {
  await act(async () => {});
  const request = pending.find((request) => !request.settled && request.command === command)!;
  request.settled = true;
  await act(async () => request.resolve(value));
};
/** Reset's write, then the open photo's saved recipe and lens default
 * (none here), which it reads after the write. */
const finishReset = async () => {
  await finish(Invokes.ResetAdjustmentsForPaths, { changes: [] });
  await finish(Invokes.LoadMetadata, { adjustments: null });
  await finish(Invokes.GetCameraLensProfile, null);
};

beforeEach(() => {
  pending = [];
  vi.mocked(invoke).mockImplementation((command) => new Promise((resolve) => pending.push({ command, resolve })));
  select('/first.dng');
  useEditorStore.setState({ copiedAdjustments: { ...INITIAL_ADJUSTMENTS, exposure: 3 } });
  useSettingsStore.setState({
    appSettings: {
      copyPasteSettings: { mode: PasteMode.Replace, includedAdjustments: ['exposure'] }
    } as AppSettings
  });
});
afterEach(async () => {
  // Batch writes are queued per photo (appUndo): a test's unanswered one
  // must not hold the next test's writes to the same photographs.
  for (let round = 0; round < 10 && pending.some((request) => !request.settled); round++) {
    for (const request of pending) {
      if (request.settled) continue;
      request.settled = true;
      request.resolve({ changes: [] });
    }
    await act(async () => {});
  }
  cleanup();
  debouncedSave.cancel();
  debouncedSetHistory.cancel();
  vi.clearAllMocks();
});

it.each([
  ['auto', Invokes.CalculateAutoAdjustments, { ...INITIAL_ADJUSTMENTS, exposure: 4 }],
  ['lut', 'load_and_parse_lut', { size: 32 }],
  ['reset', Invokes.ResetAdjustmentsForPaths, { changes: [] }]
] as const)('ignores a completed %s edit after switching photographs', async (kind, command, payload) => {
  const { result } = renderHook(useEditorActions);
  act(() => {
    if (kind === 'auto') void result.current.handleAutoAdjustments();
    if (kind === 'lut') void result.current.handleLutSelect('/test.cube');
    if (kind === 'reset') result.current.handleResetAdjustments(['/first.dng']);
  });
  act(() => select('/second.dng'));
  const recipe = useEditorStore.getState().adjustments;
  await finish(command, payload);
  expect(useEditorStore.getState().adjustments).toBe(recipe);
  expect(useEditorStore.getState().history).toEqual([recipe]);
  expect(useLibraryStore.getState().libraryActiveAdjustments).toBe(recipe);
});

it('does not apply auto results to the same path while its source is loading', async () => {
  const { result } = renderHook(useEditorActions);
  act(() => {
    void result.current.handleAutoAdjustments();
  });
  act(() => select('/first.dng', false));
  const recipe = useEditorStore.getState().adjustments;
  await finish(Invokes.CalculateAutoAdjustments, { ...INITIAL_ADJUSTMENTS, exposure: 4 });
  expect(useEditorStore.getState().adjustments).toBe(recipe);
});

it.each(['lens', 'paste'] as const)(
  'ignores delayed %s metadata when the user switches during its reload',
  async (kind) => {
    const { result } = renderHook(useEditorActions);
    act(() => {
      if (kind === 'lens') result.current.handleAutoLensCorrection(['/first.dng']);
      else result.current.handlePasteAdjustments(['/first.dng']);
    });
    await finish(kind === 'lens' ? 'apply_auto_lens_correction_to_paths' : Invokes.ApplyAdjustmentsToPaths, {
      changes: []
    });
    expect(pending.at(-1)?.command).toBe(Invokes.LoadMetadata);
    act(() => select('/second.dng'));
    const recipe = useEditorStore.getState().adjustments;
    await finish(Invokes.LoadMetadata, {
      adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 4, lensMaker: 'old camera' }
    });
    expect(useEditorStore.getState().adjustments).toBe(recipe);
    expect(useEditorStore.getState().history).toEqual([recipe]);
    expect(useLibraryStore.getState().libraryActiveAdjustments).toBe(recipe);
  }
);

it('still applies an auto result when its photograph remains current and ready', async () => {
  const { result } = renderHook(useEditorActions);
  act(() => {
    void result.current.handleAutoAdjustments();
  });
  await finish(Invokes.CalculateAutoAdjustments, { ...INITIAL_ADJUSTMENTS, exposure: 4 });
  expect(useEditorStore.getState().adjustments.exposure).toBe(4);
});

it("asks for the auto method of the edit's base look", async () => {
  const { result } = renderHook(useEditorActions);
  act(() => {
    void result.current.handleAutoAdjustments();
  });
  await finish(Invokes.CalculateAutoAdjustments, { exposure: 0.5 });
  expect(invoke).toHaveBeenCalledWith(Invokes.CalculateAutoAdjustments, {
    toneMapper: 'standard',
    baseCurve: 'standard',
    renderVersion: INITIAL_ADJUSTMENTS.renderVersion ?? 1,
    jsAdjustments: null
  });
  useEditorStore.setState({
    adjustments: { ...INITIAL_ADJUSTMENTS, toneMapper: 'basic', baseCurve: 'linear', renderVersion: 8 }
  });
  act(() => {
    void result.current.handleAutoAdjustments();
  });
  await finish(Invokes.CalculateAutoAdjustments, { exposure: 0.5 });
  expect(invoke).toHaveBeenLastCalledWith(Invokes.CalculateAutoAdjustments, {
    toneMapper: 'basic',
    baseCurve: 'linear',
    renderVersion: 8,
    jsAdjustments: null
  });
  // A film negative's (or cropped photo's) Auto reads the positive inside the crop.
  const negative = { ...INITIAL_ADJUSTMENTS, negative: newNegative([0.7, 0.4, 0.2], [0.1, 0.05, 0.02]) };
  useEditorStore.setState({ adjustments: negative });
  act(() => {
    void result.current.handleAutoAdjustments();
  });
  await finish(Invokes.CalculateAutoAdjustments, { exposure: 0.5 });
  expect(invoke).toHaveBeenLastCalledWith(Invokes.CalculateAutoAdjustments, {
    toneMapper: 'standard',
    baseCurve: 'standard',
    renderVersion: INITIAL_ADJUSTMENTS.renderVersion ?? 1,
    jsAdjustments: negative
  });
});

it('puts the auto black point into an untouched luma curve only', async () => {
  const { result } = renderHook(useEditorActions);
  act(() => {
    void result.current.handleAutoAdjustments();
  });
  await finish(Invokes.CalculateAutoAdjustments, { exposure: 0.4, autoBlackPoint: 6.5 });
  const state = useEditorStore.getState().adjustments;
  expect(state.curves.luma).toEqual([
    { x: 6.5, y: 0 },
    { x: 255, y: 255 }
  ]);
  expect(state.autoBlackPoint).toBeUndefined();
  const userLuma = [
    { x: 0, y: 10 },
    { x: 128, y: 140 },
    { x: 255, y: 255 }
  ];
  useEditorStore.setState({
    adjustments: { ...INITIAL_ADJUSTMENTS, curves: { ...INITIAL_ADJUSTMENTS.curves, luma: userLuma } }
  });
  act(() => {
    void result.current.handleAutoAdjustments();
  });
  await finish(Invokes.CalculateAutoAdjustments, { exposure: 0.4, autoBlackPoint: 6.5 });
  expect(useEditorStore.getState().adjustments.curves.luma).toEqual(userLuma);
});

it('saves a failed-save overlay before resetting from Library so Undo can restore it', async () => {
  const errorLog = vi.spyOn(console, 'error').mockImplementation(() => {});
  vi.mocked(invoke).mockRejectedValueOnce(new Error('disk full'));
  const unsaved = { ...INITIAL_ADJUSTMENTS, exposure: 3.5 };
  debouncedSave('/failed-reset.dng', unsaved);
  await act(async () => {
    await debouncedSave.flush();
  });
  expect(await waitForPendingMetadataSave('/failed-reset.dng')).toBe(unsaved);
  const { result } = renderHook(useEditorActions);
  act(() => result.current.handleResetAdjustments(['/failed-reset.dng']));
  await finish(Invokes.SaveMetadataAndUpdateThumbnail, {});
  expect(invoke).toHaveBeenCalledWith(
    Invokes.SaveMetadataAndUpdateThumbnail,
    expect.objectContaining({ path: '/failed-reset.dng', adjustments: unsaved })
  );
  await finish(Invokes.ResetAdjustmentsForPaths, {
    changes: [{ path: '/failed-reset.dng', before: unsaved, after: null }]
  });
  expect(waitForPendingMetadataSave('/failed-reset.dng')).toBeUndefined();
  expect(useEditorStore.getState().selectedImage?.path).toBe('/first.dng');
  expect(useEditorStore.getState().adjustments.exposure).toBe(-2);
  errorLog.mockRestore();
});

it("tells the photographer when the editor's first edit of a photo in the cloud has no camera crop", async () => {
  resetActivityStore();
  const image = { ...photo('/evicted.RAF'), cameraCrops: [] };
  useEditorStore.setState({ selectedImage: image });
  const warnings = () => useActivityStore.getState().entries.filter((entry) => entry.id.startsWith('crop-missing'));
  debouncedSave('/evicted.RAF', { ...INITIAL_ADJUSTMENTS, exposure: 1 });
  // The editor left this photo before its pending save flushed.
  useEditorStore.setState({ selectedImage: photo('/first.dng') });
  void debouncedSave.flush();
  await finish(Invokes.SaveMetadataAndUpdateThumbnail, { cropMissing: true });
  expect(invoke).toHaveBeenCalledWith(
    Invokes.SaveMetadataAndUpdateThumbnail,
    expect.objectContaining({ path: image.path, cameraCropKnown: false })
  );
  expect(warnings()).toMatchObject([{ status: 'warning', paths: ['/evicted.RAF'] }]);
  // Later saves answer nothing to tell.
  debouncedSave('/evicted.RAF', { ...INITIAL_ADJUSTMENTS, exposure: 2 });
  void debouncedSave.flush();
  await finish(Invokes.SaveMetadataAndUpdateThumbnail, {});
  expect(warnings()).toHaveLength(1);
});

it('persists unrelated unsaved adjustments before applying a partial Library paste', async () => {
  const errorLog = vi.spyOn(console, 'error').mockImplementation(() => {});
  vi.mocked(invoke).mockRejectedValueOnce(new Error('disk full'));
  const unsaved = { ...INITIAL_ADJUSTMENTS, temperature: 42 };
  debouncedSave('/failed-paste.dng', unsaved);
  await act(async () => {
    await debouncedSave.flush();
  });
  const { result } = renderHook(useEditorActions);
  await act(async () => result.current.handlePasteAdjustments(['/failed-paste.dng']));
  expect(pending.map(({ command }) => command)).toEqual([Invokes.SaveMetadataAndUpdateThumbnail]);
  expect(vi.mocked(invoke).mock.calls.at(-1)?.[1]).toMatchObject({ adjustments: { temperature: 42 } });
  await finish(Invokes.SaveMetadataAndUpdateThumbnail, undefined);
  expect(pending.at(-1)?.command).toBe(Invokes.ApplyAdjustmentsToPaths);
  await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
  expect(waitForPendingMetadataSave('/failed-paste.dng')).toBeUndefined();
  errorLog.mockRestore();
});

it('writes a failed autosave before a long batch command changes that photograph', async () => {
  const errorLog = vi.spyOn(console, 'error').mockImplementation(() => {});
  vi.mocked(invoke).mockRejectedValueOnce(new Error('disk full'));
  const unsaved = { ...INITIAL_ADJUSTMENTS, exposure: 2 };
  debouncedSave('/failed-auto.dng', unsaved);
  await act(async () => {
    await debouncedSave.flush();
  });
  const command = vi.fn((tag: string) =>
    invoke(Invokes.ApplyAutoAdjustmentsToPaths, { paths: ['/failed-auto.dng'], batch: tag })
  );
  const written = recipeWrite(['/failed-auto.dng'], command, { kind: 'auto', failedOf: () => [], batch: true });
  await act(async () => {});
  // The whole recipe first: the batch then changes it, and no later flush
  // writes the older recipe over the batch's result.
  expect(pending.map(({ command: name }) => name)).toEqual([Invokes.SaveMetadataAndUpdateThumbnail]);
  expect(command).not.toHaveBeenCalled();
  await finish(Invokes.SaveMetadataAndUpdateThumbnail, undefined);
  expect(pending.at(-1)?.command).toBe(Invokes.ApplyAutoAdjustmentsToPaths);
  await finish(Invokes.ApplyAutoAdjustmentsToPaths, undefined);
  await written;
  expect(waitForPendingMetadataSave('/failed-auto.dng')).toBeUndefined();
  expect(await flushRecipeSaves()).toEqual([]);
  expect(vi.mocked(invoke).mock.calls.at(-1)?.[0]).toBe(Invokes.ApplyAutoAdjustmentsToPaths);
  errorLog.mockRestore();
});

describe('the session bar recounts the XMP sidecars after a batch recipe write', () => {
  const settled = vi.fn();
  beforeEach(() => window.addEventListener(PHOTO_WRITES_SETTLED, settled));
  afterEach(() => {
    window.removeEventListener(PHOTO_WRITES_SETTLED, settled);
    settled.mockReset();
  });

  it.each([
    ['paste', Invokes.ApplyAdjustmentsToPaths],
    ['reset', Invokes.ResetAdjustmentsForPaths]
  ] as const)('after a %s onto closed photographs', async (kind, command) => {
    const { result } = renderHook(useEditorActions);
    act(() => {
      if (kind === 'paste') result.current.handlePasteAdjustments(['/second.dng', '/third.dng']);
      else result.current.handleResetAdjustments(['/second.dng', '/third.dng']);
    });
    await act(async () => {});
    expect(settled).not.toHaveBeenCalled();
    await finish(command, undefined);
    expect(settled).toHaveBeenCalledTimes(1);
  });

  it('also when the write failed', async () => {
    const errorLog = vi.spyOn(console, 'error').mockImplementation(() => {});
    vi.mocked(invoke).mockRejectedValueOnce(new Error('disk full'));
    const { result } = renderHook(useEditorActions);
    await act(async () => result.current.applyAdjustmentsToPaths({ exposure: 1 }, ['/second.dng']));
    expect(invoke).toHaveBeenCalledWith(Invokes.ApplyAdjustmentsToPaths, expect.anything());
    expect(settled).toHaveBeenCalledTimes(1);
    errorLog.mockRestore();
  });
});

it.each([
  ['the open photograph', ['/first.dng'], -2],
  ['another photograph', ['/other.dng'], 0]
] as const)('reports a reset that %s did not save and resets only the saved ones', async (_, failed, exposure) => {
  const errorLog = vi.spyOn(console, 'error').mockImplementation(() => {});
  const message = `Could not save 1 of 2 photos: ${failed[0]}: disk full`;
  vi.mocked(invoke).mockRejectedValueOnce({ message, failed });
  resetActivityStore();
  resetActivityBridges();
  const stop = startActivityBridges();
  const { result } = renderHook(useEditorActions);
  act(() => result.current.handleResetAdjustments(['/first.dng', '/other.dng']));
  await act(async () => {});
  // The open photo, when reset: its saved recipe and lens default.
  if (exposure === 0) {
    await finish(Invokes.LoadMetadata, { adjustments: null });
    await finish(Invokes.GetCameraLensProfile, null);
  }
  // The write queue's failure, under the activity centre's Needs attention:
  // the photograph not saved and why.
  const failure = useActivityStore.getState().entries.find((entry) => entry.id === 'write:not-saved');
  expect(failure).toMatchObject({ status: 'failure', paths: failed });
  expect(failure?.detail).toContain(`Failed to reset adjustments: ${message}`);
  stop();
  expect(useEditorStore.getState().adjustments.exposure).toBe(exposure);
  errorLog.mockRestore();
});

it('uses the open photo as the Sync source and the rest of the selection as targets', async () => {
  const paths = ['/first.dng', '/second.dng', '/third.dng'];
  useLibraryStore.setState({ multiSelectedPaths: paths, libraryActivePath: paths[2] });
  const { result } = renderHook(useEditorActions);
  try {
    await act(async () => result.current.handleSyncSettings());
    expect(useCopySettingsDialog.getState().request).toMatchObject({
      mode: 'sync',
      source: { path: paths[0], adjustments: { exposure: -2 } },
      targets: paths.slice(1)
    });
  } finally {
    useCopySettingsDialog.getState().close();
  }
});

it('pastes onto the selected range even when it excludes the open photograph', async () => {
  const paths = ['/second.dng', '/third.dng'];
  useLibraryStore.setState({ multiSelectedPaths: paths, libraryActivePath: paths[1] });
  const { result } = renderHook(useEditorActions);
  act(() => result.current.handlePasteAdjustments());
  await act(async () => {});
  const call = vi.mocked(invoke).mock.calls.find(([command]) => command === Invokes.ApplyAdjustmentsToPaths);
  expect(call?.[1]).toMatchObject({ paths });
  expect(useEditorStore.getState().adjustments.exposure).toBe(-2);
});

it('names the open photograph to a paste batch it is part of (offered whole after a crash)', async () => {
  useEditorStore.setState({ copiedFrom: '/source.dng' });
  const { result } = renderHook(useEditorActions);
  act(() => {
    result.current.handlePasteAdjustments(['/first.dng', '/second.dng']);
  });
  await act(async () => {});
  const call = vi.mocked(invoke).mock.calls.find(([command]) => command === Invokes.ApplyAdjustmentsToPaths);
  expect(call?.[1]).toMatchObject({ paths: ['/second.dng'], open: '/first.dng' });
});

it('keeps an open photograph shown without its saved edits out of the undo of a paste', async () => {
  const errorLog = vi.spyOn(console, 'error').mockImplementation(() => {});
  const { undo, useCatalogUndoStore } = await import('../utils/appUndo');
  useCatalogUndoStore.setState(useCatalogUndoStore.getInitialState());
  vi.mocked(invoke).mockRejectedValueOnce('The saved edits cannot be read: /first.dng.rrdata');
  await readSavedEdits('/first.dng').catch(() => undefined);
  useEditorStore.setState({ copiedFrom: '/source.dng' });
  const { result } = renderHook(useEditorActions);
  act(() => {
    result.current.handlePasteAdjustments(['/first.dng', '/second.dng']);
  });
  await act(async () => {});
  const change = { path: '/second.dng', before: { exposure: 0 }, after: { exposure: 1 } };
  await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [change] });
  // Its edits can be read again by the time of the undo, from another photo.
  await act(async () => useEditorStore.setState({ selectedImage: null }));
  await act(async () => {
    void undo();
  });
  const call = vi.mocked(invoke).mock.calls.find(([command]) => command === Invokes.ReplaceRecipes);
  expect((call?.[1] as { changes: { path: string }[] }).changes.map(({ path }) => path)).toEqual(['/second.dng']);
  editsShown('/first.dng');
  errorLog.mockRestore();
});

it('edits a photo again once a batch has shown its saved edits, but never saves what was made without them', async () => {
  const errorLog = vi.spyOn(console, 'error').mockImplementation(() => {});
  const path = '/first.dng';
  vi.mocked(invoke).mockRejectedValueOnce('The saved edits cannot be read: /first.dng.rrdata');
  await readSavedEdits(path).catch(() => undefined);
  renderHook(useEditorActions);
  useEditorStore.getState().pushHistory({ ...INITIAL_ADJUSTMENTS, exposure: 2 });
  // Still waiting when the edits can be read again.
  debouncedSave(path, { ...INITIAL_ADJUSTMENTS, exposure: 2 });
  const saved = { ...INITIAL_ADJUSTMENTS, exposure: 1.5, contrast: 10 };
  const shown = recipesChangedOutside([path]);
  await finish(Invokes.LoadMetadata, { adjustments: saved });
  // (The Library's active photograph shows them too.)
  await finish(Invokes.LoadMetadata, { adjustments: saved });
  await act(() => shown);
  expect(useEditorStore.getState().adjustments.exposure).toBe(1.5);
  expect(useEditorStore.getState().history).toHaveLength(1);
  debouncedSave.flush();
  await act(async () => {});
  const saves = () => pending.filter(({ command }) => command === Invokes.SaveMetadataAndUpdateThumbnail);
  expect(saves()).toHaveLength(0);
  debouncedSave(path, { ...saved, exposure: 1.75 });
  debouncedSave.flush();
  await act(async () => {});
  expect(saves()).toHaveLength(1);
  await finish(Invokes.SaveMetadataAndUpdateThumbnail, undefined);
  errorLog.mockRestore();
});

it("writes the open photograph's waiting save before a paste batch that includes it", async () => {
  useEditorStore.setState({ copiedFrom: '/source.dng' });
  debouncedSave('/first.dng', { ...INITIAL_ADJUSTMENTS, exposure: -2 });
  const { result } = renderHook(useEditorActions);
  act(() => {
    result.current.handlePasteAdjustments(['/first.dng', '/second.dng']);
  });
  await act(async () => {});
  const commands = vi.mocked(invoke).mock.calls.map(([command]) => command);
  const saved = commands.indexOf(Invokes.SaveMetadataAndUpdateThumbnail);
  expect(saved).toBeGreaterThanOrEqual(0);
  // The batch waits in the photograph's queue for that save.
  expect(commands.indexOf(Invokes.ApplyAdjustmentsToPaths)).toBe(-1);
  await finish(Invokes.SaveMetadataAndUpdateThumbnail, undefined);
  expect(pending.some((request) => request.command === Invokes.ApplyAdjustmentsToPaths)).toBe(true);
});

it('writes two pastes onto the same photograph queued one after the other, neither waiting for the later', async () => {
  const { result } = renderHook(useEditorActions);
  act(() => {
    result.current.handlePasteAdjustments(['/second.dng']);
    result.current.handlePasteAdjustments(['/second.dng']);
  });
  await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
  await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
  expect(pending.filter((request) => request.command === Invokes.ApplyAdjustmentsToPaths)).toHaveLength(2);
  expect(waitForPendingMetadataSave('/second.dng')).toBeUndefined();
});

it('a Reset queued between two pastes onto the same photograph waits for neither later write', async () => {
  const { result } = renderHook(useEditorActions);
  act(() => result.current.handlePasteAdjustments(['/second.dng']));
  await act(async () => {});
  act(() => result.current.handleResetAdjustments(['/second.dng']));
  act(() => result.current.handlePasteAdjustments(['/second.dng']));
  await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
  await finish(Invokes.ResetAdjustmentsForPaths, { changes: [] });
  await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
  expect(waitForPendingMetadataSave('/second.dng')).toBeUndefined();
});

it('undoing a batch back to a never-edited recipe shows the never-edited editor recipe', async () => {
  const { recipeBatchAction, undo, useCatalogUndoStore } = await import('../utils/appUndo');
  const { useUIStore } = await import('../store/useUIStore');
  useUIStore.setState({ activeView: 'editor' });
  useCatalogUndoStore.setState(useCatalogUndoStore.getInitialState());
  renderHook(useEditorActions);
  let step!: Promise<string[]>;
  act(() => {
    step = recipeBatchAction(
      'paste',
      async () => ({
        failed: [],
        changes: [{ path: '/first.dng', before: null, after: { exposure: -2 } }]
      }),
      ['/first.dng']
    );
  });
  await act(() => step);
  act(() => {
    void undo();
  });
  await finish(Invokes.ReplaceRecipes, { changes: [{ path: '/first.dng', before: null, after: null }] });
  await finish(Invokes.LoadMetadata, { adjustments: null });
  await finish(Invokes.GetCameraLensProfile, null);
  await finish(Invokes.LoadMetadata, { adjustments: null });
  const { history, historyIndex, adjustments } = useEditorStore.getState();
  expect(adjustments.exposure).toBe(0);
  expect(history.map((entry) => entry.exposure)).toEqual([0, -2]);
  expect(historyIndex).toBe(0);
  expect(useLibraryStore.getState().libraryActiveAdjustments.exposure).toBe(0);
});

it('an undone batch step on a photograph opened after it goes under its current History entry', async () => {
  const { recipeBatchAction, undo, redo, canUndo, useCatalogUndoStore } = await import('../utils/appUndo');
  const { useUIStore } = await import('../store/useUIStore');
  useUIStore.setState({ activeView: 'editor' });
  useCatalogUndoStore.setState(useCatalogUndoStore.getInitialState());
  renderHook(useEditorActions);
  const synced = useEditorStore.getState().adjustments;
  // Written while another photograph was open; this one opened after it.
  let step!: Promise<string[]>;
  act(() => {
    step = recipeBatchAction(
      'sync',
      async () => ({
        failed: [],
        changes: [{ path: '/first.dng', before: { exposure: 1 }, after: { exposure: -2 } }]
      }),
      ['/first.dng']
    );
  });
  await act(() => step);
  act(() => {
    void undo();
  });
  await finish(Invokes.ReplaceRecipes, { changes: [{ path: '/first.dng', before: null, after: { exposure: 1 } }] });
  await finish(Invokes.LoadMetadata, { adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 1 } });
  // (The Library's active photograph shows it too.)
  await finish(Invokes.LoadMetadata, { adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 1 } });
  const { history, historyIndex, adjustments } = useEditorStore.getState();
  expect(adjustments.exposure).toBe(1);
  expect(history.map((entry) => entry.exposure)).toEqual([1, -2]);
  expect(historyIndex).toBe(0);
  expect(history[1]).toBe(synced);
  // Nothing older to undo here: Undo does not re-apply the step.
  expect(canUndo()).toBe(false);
  act(() => {
    void redo();
  });
  expect(useEditorStore.getState().adjustments.exposure).toBe(-2);
  await finish(Invokes.ReplaceRecipes, { changes: [{ path: '/first.dng', before: null, after: { exposure: -2 } }] });
});

/** The lensfun default `get_camera_lens_profile` answers for a never-edited
 * EOS R CR3 without camera data (`embedded_lens::never_edited_lens`). */
const RESET_LENSFUN = {
  lensCorrectionMode: 'auto',
  lensMaker: 'Canon',
  lensModel: 'Canon RF 24-105mm F4L IS USM',
  lensDistortionParams: { k1: 0.01 },
  lensProfileFor: 'stamp'
};

it('makes Reset one undoable step for the open photograph', async () => {
  const { result } = renderHook(useEditorActions);
  act(() => result.current.handleResetAdjustments(['/first.dng']));
  await finish(Invokes.ResetAdjustmentsForPaths, { changes: [] });
  expect(useEditorStore.getState().adjustments.exposure).toBe(0);
  // The reset recipe has no lens mode: it gets the never-edited lens
  // default, here a lensfun profile (an EOS R CR3 without camera data),
  // as opening it and its export do (G71, review round 1), in its step.
  await finish(Invokes.LoadMetadata, { adjustments: { sourceFrameVersion: 0 } });
  await finish(Invokes.GetCameraLensProfile, { params: { k1: 0.01 }, settings: RESET_LENSFUN });
  expect(useEditorStore.getState().adjustments).toMatchObject({ exposure: 0, ...RESET_LENSFUN });
  expect(useEditorStore.getState().history).toHaveLength(2);
  expect(useEditorStore.getState().history[1]).toBe(useEditorStore.getState().adjustments);
  act(() => useEditorStore.getState().undo());
  expect(useEditorStore.getState().adjustments.exposure).toBe(-2);
});

it('leaves an Undo made while Reset reads its lens default alone', async () => {
  const { result } = renderHook(useEditorActions);
  act(() => result.current.handleResetAdjustments(['/first.dng']));
  await finish(Invokes.ResetAdjustmentsForPaths, { changes: [] });
  act(() => useEditorStore.getState().undo());
  expect(useEditorStore.getState().adjustments.exposure).toBe(-2);
  // The late lens default does not publish the reset over it (review round 2).
  await finish(Invokes.LoadMetadata, { adjustments: { sourceFrameVersion: 0 } });
  await finish(Invokes.GetCameraLensProfile, { params: { k1: 0.01 }, settings: RESET_LENSFUN });
  expect(useEditorStore.getState().adjustments.exposure).toBe(-2);
  expect(useEditorStore.getState().adjustments.lensCorrectionMode).not.toBe('auto');
});

describe('canvas edits (crop, straighten, drawn masks) in the history', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("never land in the next photograph's history", () => {
    act(() => updateAdjustments((prev) => ({ ...prev, rotation: 3 })));
    expect(useEditorStore.getState().historyPending).toBe(true);
    act(() => select('/second.dng'));
    vi.advanceTimersByTime(1000);
    expect(useEditorStore.getState().history.map((r) => r.rotation)).toEqual([0]);
    expect(useEditorStore.getState().historyPending).toBe(false);
  });

  it('are settled by undo, so undo cannot write them back later', () => {
    act(() => updateAdjustments({ rotation: 3 }));
    act(() => useEditorStore.getState().undo());
    expect(useEditorStore.getState().adjustments.rotation).toBe(0);
    vi.advanceTimersByTime(1000);
    expect(useEditorStore.getState().adjustments.rotation).toBe(0);
    expect(useEditorStore.getState().history.map((r) => r.rotation)).toEqual([0, 3]);
  });

  it('wait for a ready photograph and skip updates that change nothing', () => {
    act(() => select('/first.dng', false));
    const before = useEditorStore.getState().adjustments;
    act(() => updateAdjustments({ rotation: 3 }));
    expect(useEditorStore.getState().adjustments).toBe(before);
    act(() => select('/first.dng'));
    act(() => updateAdjustments((prev) => prev));
    expect(useEditorStore.getState().historyPending).toBe(false);
  });
});

describe('heal spots follow a turn of the editor with the engine numbers (G50SP2)', () => {
  const spot = { x: 150, y: 60, radius: 10, sourceX: 110, sourceY: 60 };
  const exact = [{ ...spot, x: 61, y: 151, radius: 12.5 }];
  const withSpots = () => {
    const adjustments = { ...INITIAL_ADJUSTMENTS, transformAspect: 50, spots: [spot] } as never;
    useEditorStore.setState({ adjustments, history: [adjustments], historyIndex: 0 });
  };

  it('replaces the editor carry by the backend carry, in the recipe and its history step', async () => {
    withSpots();
    act(() => updateAdjustments({ orientationSteps: 1 }));
    // Carried at once as the editor can (no warp), the engine's answer follows.
    const carried = useEditorStore.getState().adjustments.spots;
    expect(carried).not.toEqual([spot]);
    act(() => debouncedSetHistory.flush());
    await act(async () => {});
    const call = vi.mocked(invoke).mock.calls.find(([command]) => command === Invokes.CarrySpotsForGeometry)!;
    expect(call[1]).toMatchObject({ width: 4000, height: 3000, next: { orientationSteps: 1 } });
    await finish(Invokes.CarrySpotsForGeometry, exact);
    expect(useEditorStore.getState().adjustments.spots).toEqual(exact);
    expect(useEditorStore.getState().history.at(-1)?.spots).toEqual(exact);
    expect(useEditorStore.getState().history).toHaveLength(2);
  });

  it('corrects the draft of a straighten drag when the answer comes before its commit', async () => {
    vi.useFakeTimers();
    const unregister = registerSliderDraftRenderer(() => true);
    withSpots();
    useEditorStore.setState({ isSliderDragging: true });
    act(() => updateAdjustments({ rotation: 5 }));
    const draft = draftFor('/first.dng')!;
    expect(draft.spots).not.toEqual([spot]);
    await act(async () => {});
    vi.useRealTimers();
    await finish(Invokes.CarrySpotsForGeometry, exact);
    expect(draftFor('/first.dng')?.spots).toEqual(exact);
    useEditorStore.setState({ isSliderDragging: false });
    act(() => flushSliderDraft());
    expect(useEditorStore.getState().adjustments.spots).toEqual(exact);
    unregister();
  });

  it('carries every move of a straighten drag from the recipe the drag started with', async () => {
    vi.useFakeTimers();
    const unregister = registerSliderDraftRenderer(() => true);
    withSpots();
    useEditorStore.setState({ isSliderDragging: true });
    act(() => updateAdjustments({ rotation: 5 }));
    act(() => updateAdjustments({ rotation: 10 }));
    await act(async () => {});
    vi.useRealTimers();
    const calls = vi
      .mocked(invoke)
      .mock.calls.filter(([command]) => command === Invokes.CarrySpotsForGeometry)
      .map(([, args]) => args as { previous: Adjustments; next: Adjustments });
    expect(calls).toHaveLength(2);
    // Both start from the pointer-down recipe (its own spots, no turn), so the
    // drag ends where one jump to 10 degrees would, not on the first draft's
    // inexact numbers.
    for (const call of calls) {
      expect(call.previous.spots).toEqual([spot]);
      expect(call.previous.rotation).toBe(0);
    }
    expect(calls.map((call) => call.next.rotation)).toEqual([5, 10]);
    const [, final] = pending.filter((request) => request.command === Invokes.CarrySpotsForGeometry);
    final.settled = true;
    await act(async () => final.resolve(exact));
    expect(draftFor('/first.dng')?.spots).toEqual(exact);
    useEditorStore.setState({ isSliderDragging: false });
    act(() => flushSliderDraft());
    expect(useEditorStore.getState().adjustments.spots).toEqual(exact);
    unregister();
  });

  it('drops an answer once the recipe has moved on', async () => {
    withSpots();
    act(() => updateAdjustments({ orientationSteps: 1 }));
    await act(async () => {});
    act(() => updateAdjustments({ orientationSteps: 2 }));
    const moved = useEditorStore.getState().adjustments.spots;
    await finish(Invokes.CarrySpotsForGeometry, exact);
    expect(useEditorStore.getState().adjustments.spots).toEqual(moved);
  });
});

it('moves a saved built-in look that renders alike to the current reading before an edit, undone with it (LOOKGR2)', () => {
  vi.useFakeTimers();
  try {
    // A saved edit whose look has lutVersion 2 and hides nothing.
    const saved = { lutPath: '/res/Warm 200.cube', lutIsSceneReferred: true, lutVersion: 2 };
    act(() =>
      useEditorStore.setState((s) => ({
        adjustments: { ...s.adjustments, ...saved },
        history: [{ ...s.adjustments, ...saved }],
        historyIndex: 0
      }))
    );
    act(() => updateAdjustments((prev) => ({ ...prev, blackAndWhite: true })));
    expect(useEditorStore.getState().adjustments).toMatchObject({ blackAndWhite: true, lutVersion: LUT_VERSION });
    vi.advanceTimersByTime(1000);
    act(() => useEditorStore.getState().undo());
    expect(useEditorStore.getState().adjustments).toMatchObject({ blackAndWhite: false, lutVersion: 2 });
    // An update that changes nothing stays no step, nor moves the reading.
    const before = useEditorStore.getState().adjustments;
    act(() => updateAdjustments((prev) => prev));
    expect(useEditorStore.getState().adjustments).toBe(before);
    // A saved vignette the old reading hides keeps it, also when B&W is
    // turned on (the known rest: choosing the look again moves it).
    act(() =>
      useEditorStore.setState((s) => ({ adjustments: { ...s.adjustments, vignetteAmount: -30, lutVersion: 3 } }))
    );
    act(() => updateAdjustments((prev) => ({ ...prev, blackAndWhite: true })));
    expect(useEditorStore.getState().adjustments.lutVersion).toBe(3);
  } finally {
    vi.useRealTimers();
  }
});

describe('a paste onto an open photograph whose built-in look has an older reading (LOOKGR2, review r1 of LOOKGR1)', () => {
  const look = { lutPath: '/res/Warm 200.cube', lutIsSceneReferred: true, lutVersion: 3 };
  const paste = async (copied: Partial<Adjustments>) => {
    act(() =>
      useEditorStore.setState((s) => ({
        adjustments: { ...s.adjustments, ...look },
        history: [{ ...s.adjustments, ...look }],
        copiedAdjustments: copied as Adjustments,
        copiedFrom: '/source.dng'
      }))
    );
    const { result } = renderHook(useEditorActions);
    act(() => result.current.handlePasteAdjustments(['/first.dng', '/second.dng']));
    await act(async () => {});
    const call = vi.mocked(invoke).mock.calls.find(([command]) => command === Invokes.ApplyAdjustmentsToPaths);
    return {
      open: useEditorStore.getState().adjustments,
      sent: (call?.[1] as { adjustments: Partial<Adjustments> }).adjustments
    };
  };

  it('keeps the reading of a pasted look, on the open photo as on the others', async () => {
    const { open, sent } = await paste({ ...look, vignetteAmount: -30 });
    expect(open).toMatchObject({ vignetteAmount: -30, lutVersion: 3 });
    // The others get the look's own reading; the backend keeps it too.
    expect(sent).toMatchObject({ lutVersion: 3 });
  });

  it('moves the open photo by its own look when black and white is pasted, as the backend does with the others', async () => {
    const { open, sent } = await paste({ blackAndWhite: true });
    expect(open).toMatchObject({ blackAndWhite: true, lutVersion: LUT_VERSION });
    expect('lutVersion' in sent).toBe(false);
  });
});

it('keeps the edit made just before Reset as its own undo step', async () => {
  const { result } = renderHook(useEditorActions);
  act(() => result.current.setAdjustments({ exposure: 1 }));
  act(() => result.current.handleResetAdjustments(['/first.dng']));
  await finishReset();
  expect(useEditorStore.getState().history.map((r) => r.exposure)).toEqual([-2, 1, 0]);
  act(() => useEditorStore.getState().undo());
  expect(useEditorStore.getState().adjustments.exposure).toBe(1);
});

it('writes a debounced recipe save at once before quitting and waits for it', async () => {
  const edited = { ...INITIAL_ADJUSTMENTS, exposure: 1.67 };
  debouncedSave('/quit.dng', edited);
  let flushed = false;
  const flushing = flushRecipeSaves().then((failed) => {
    flushed = true;
    return failed;
  });
  await act(async () => {});
  expect(pending.map(({ command }) => command)).toEqual([Invokes.SaveMetadataAndUpdateThumbnail]);
  expect(vi.mocked(invoke).mock.calls[0][1]).toEqual({ path: '/quit.dng', adjustments: edited });
  expect(flushed).toBe(false);
  await finish(Invokes.SaveMetadataAndUpdateThumbnail, undefined);
  expect(await flushing).toEqual([]);
});

it('saves the recipe of a slider still being dragged when quitting, never a half-loaded one', async () => {
  const taken = useEditorStore.getState().adjustments;
  const unregister = registerScheduledRecipe(() => ({ path: '/first.dng', adjustments: taken }));
  try {
    // Unchanged since the last scheduled save: nothing to write.
    expect(await flushRecipeSaves()).toEqual([]);
    expect(invoke).not.toHaveBeenCalled();
    // A drag in progress changed it; its save waits for the drag to end.
    const dragged = { ...taken, exposure: 1.2 };
    useEditorStore.setState({ adjustments: dragged, isSliderDragging: true });
    const flushing = flushRecipeSaves();
    await finish(Invokes.SaveMetadataAndUpdateThumbnail, undefined);
    expect(await flushing).toEqual([]);
    // Stamped with the size of the photo it was edited on (utils/frameSize.ts).
    expect(vi.mocked(invoke).mock.calls[0][1]).toEqual({
      path: '/first.dng',
      adjustments: { ...dragged, frameSize: { width: 4000, height: 3000 } }
    });
    // The next photograph is still loading: its recipe is not written.
    vi.mocked(invoke).mockClear();
    select('/second.dng', false);
    useEditorStore.setState({ adjustments: { ...taken, exposure: 3 } });
    expect(await flushRecipeSaves()).toEqual([]);
    expect(invoke).not.toHaveBeenCalled();
  } finally {
    unregister();
    useEditorStore.setState({ isSliderDragging: false });
  }
});

it("saves a drag's uncommitted draft before files move or the app quits", async () => {
  const taken = useEditorStore.getState().adjustments;
  const unregister = registerScheduledRecipe(() => ({ path: '/first.dng', adjustments: taken }));
  const stopDrafts = registerSliderDraftRenderer(() => true);
  try {
    useEditorStore.setState({ isSliderDragging: true });
    updateAdjustments({ exposure: 1.4 });
    // Within the commit interval the move is only a draft.
    expect(useEditorStore.getState().adjustments.exposure).toBe(taken.exposure);
    const flushing = flushRecipeSaves();
    await finish(Invokes.SaveMetadataAndUpdateThumbnail, undefined);
    expect(await flushing).toEqual([]);
    expect(vi.mocked(invoke).mock.calls[0][1]).toMatchObject({ path: '/first.dng', adjustments: { exposure: 1.4 } });
  } finally {
    stopDrafts();
    unregister();
    useEditorStore.setState({ isSliderDragging: false });
  }
});

it('retries a failed recipe save before quitting and reports it if it fails again', async () => {
  const errorLog = vi.spyOn(console, 'error').mockImplementation(() => {});
  vi.mocked(invoke).mockRejectedValueOnce(new Error('disk full')).mockRejectedValueOnce(new Error('disk full'));
  debouncedSave('/unsaved.dng', { ...INITIAL_ADJUSTMENTS, exposure: 2 });
  expect(await flushRecipeSaves()).toEqual(['/unsaved.dng']);
  expect(vi.mocked(invoke)).toHaveBeenCalledTimes(2);
  const retried = flushRecipeSaves();
  await finish(Invokes.SaveMetadataAndUpdateThumbnail, undefined);
  expect(await retried).toEqual([]);
  expect(waitForPendingMetadataSave('/unsaved.dng')).toBeUndefined();
  errorLog.mockRestore();
});

describe('before/after split', () => {
  beforeEach(() => {
    useEditorStore.setState({ splitView: false, splitPosition: 0.5, showOriginal: false, previewOverride: null });
    useSettingsStore.setState({ osPlatform: 'macos' });
  });

  it('turns the split on and off, ending a held peek', () => {
    const { result } = renderHook(useEditorActions);
    act(() => void startBeforePeek());
    expect(useEditorStore.getState().showOriginal).toBe(true);
    act(() => result.current.toggleSplitView());
    const state = useEditorStore.getState();
    expect(state.splitView).toBe(true);
    expect(state.showOriginal).toBe(false);
    expect(state.previewOverride).toBeNull();
    act(() => result.current.toggleSplitView());
    expect(useEditorStore.getState().splitView).toBe(false);
  });

  it('peeks at the whole photograph before over the split and returns to it', () => {
    const { result } = renderHook(useEditorActions);
    act(() => result.current.toggleSplitView());
    expect(startBeforePeek()).toBe(true);
    expect(useEditorStore.getState()).toMatchObject({ splitView: true, showOriginal: true });
    // Already showing: a second start changes nothing (no latched toggle).
    expect(startBeforePeek()).toBe(false);
    endBeforePeek();
    expect(useEditorStore.getState()).toMatchObject({ splitView: true, showOriginal: false, previewOverride: null });
  });

  it('leaves a preset hover preview alone when no peek is showing', () => {
    const hover = { ...INITIAL_ADJUSTMENTS, exposure: 1 };
    useEditorStore.setState({ previewOverride: hover });
    endBeforePeek();
    expect(useEditorStore.getState().previewOverride).toBe(hover);
  });

  it('does not peek before the photograph is ready', () => {
    select('/loading.dng', false);
    expect(startBeforePeek()).toBe(false);
    expect(useEditorStore.getState().showOriginal).toBe(false);
  });

  it('keeps the split and its divider from photograph to photograph', () => {
    const { result } = renderHook(useEditorActions);
    act(() => result.current.toggleSplitView());
    useEditorStore.setState({ splitPosition: 0.3 });
    select('/second.dng');
    expect(useEditorStore.getState().splitView).toBe(true);
    expect(useEditorStore.getState().splitPosition).toBe(0.3);
  });

  it('shows the peek framed like the edit', () => {
    useEditorStore.setState({
      adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 2, rotation: 3 }
    });
    startBeforePeek();
    const override = useEditorStore.getState().previewOverride!;
    expect(override.exposure).toBe(INITIAL_ADJUSTMENTS.exposure);
    expect(override.rotation).toBe(3);
  });

  it('allows Linux browser split, waits for a ready photograph, and always turns off', () => {
    const { result } = renderHook(useEditorActions);
    useSettingsStore.setState({ osPlatform: 'linux' });
    act(() => result.current.toggleSplitView());
    expect(useEditorStore.getState().splitView).toBe(true);
    act(() => result.current.toggleSplitView());
    useSettingsStore.setState({ osPlatform: 'macos' });
    select('/loading.dng', false);
    act(() => result.current.toggleSplitView());
    expect(useEditorStore.getState().splitView).toBe(false);
    useEditorStore.setState({ splitView: true });
    act(() => result.current.toggleSplitView());
    expect(useEditorStore.getState().splitView).toBe(false);
  });

  it('is single-view only: asking for it in the multi view turns the multi view off', () => {
    useMultiViewStore.setState({ enabled: true, active: true });
    const { result } = renderHook(useEditorActions);
    act(() => result.current.toggleSplitView());
    expect(useEditorStore.getState().splitView).toBe(true);
    expect(useMultiViewStore.getState().enabled).toBe(false);
    useMultiViewStore.setState({ enabled: true, active: false });
  });
});

it('never zooms out below fit from the keys, the zoom menu or the 100 % button', () => {
  // A 6000×4000 photograph fitted to 1500×1000: fit is 25 % on a 1× screen.
  useEditorStore.setState({
    originalSize: { width: 6000, height: 4000 },
    baseRenderSize: { width: 1500, height: 1000, offsetX: 0, offsetY: 0, containerWidth: 1500, containerHeight: 1000 },
    zoom: 2
  });
  const { result } = renderHook(useEditorActions);
  act(() => result.current.handleZoomChange(0.1));
  expect(useEditorStore.getState().zoom).toBe(1);
  act(() => result.current.handleZoomChange(1));
  expect(useEditorStore.getState().zoom).toBeCloseTo(4);
  act(() => result.current.handleZoomChange(0, true));
  expect(useEditorStore.getState().zoom).toBe(1);
});

it('shows a zoom menu level below fit smaller than fit, and goes up to 1600 % (ZOOM-Z)', () => {
  // Fit is 25 % (6000×4000 in 1500×1000 on a 1× screen).
  useEditorStore.setState({
    originalSize: { width: 6000, height: 4000 },
    baseRenderSize: { width: 1500, height: 1000, offsetX: 0, offsetY: 0, containerWidth: 1500, containerHeight: 1000 },
    zoom: 1
  });
  const { result } = renderHook(useEditorActions);
  act(() => result.current.handleZoomChange(0.125, false, true));
  expect(useEditorStore.getState().zoom).toBeCloseTo(0.5);
  // A level above fit is not changed by the flag.
  act(() => result.current.handleZoomChange(0.5, false, true));
  expect(useEditorStore.getState().zoom).toBeCloseTo(2);
  act(() => result.current.handleZoomChange(16, false, true));
  expect(useEditorStore.getState().zoom).toBeCloseTo(64);
  act(() => result.current.handleZoomChange(40));
  expect(useEditorStore.getState().zoom).toBeCloseTo(64);
});

it('zooms relative to the crop the viewer fits, and Zoom Out below fit never enlarges (ZOOM-Z)', () => {
  // 6000×4000 cropped to 3000×2000, fitted to 1500×1000 at 1×: fit is 50 %.
  useEditorStore.setState({
    originalSize: { width: 6000, height: 4000 },
    adjustments: {
      ...useEditorStore.getState().adjustments,
      crop: { unit: 'px', x: 0, y: 0, width: 3000, height: 2000 }
    },
    baseRenderSize: { width: 1500, height: 1000, offsetX: 0, offsetY: 0, containerWidth: 1500, containerHeight: 1000 },
    zoom: 1
  });
  const { result } = renderHook(useEditorActions);
  act(() => result.current.handleZoomChange(1, false, true));
  expect(useEditorStore.getState().zoom).toBeCloseTo(2);
  act(() => result.current.handleZoomChange(0.25, false, true));
  expect(useEditorStore.getState().zoom).toBeCloseTo(0.5);
  // Zoom Out from 25 % (below fit) asks for less: it stays, never jumps to fit.
  act(() => result.current.handleZoomChange(0.25 / 1.2));
  expect(useEditorStore.getState().zoom).toBeCloseTo(0.5);
  act(() => result.current.handleZoomChange(0, true));
  expect(useEditorStore.getState().zoom).toBe(1);
  useEditorStore.setState({ adjustments: { ...useEditorStore.getState().adjustments, crop: null } });
});

it('in the crop tool counts the whole frame in its box (ZOOM-Z)', () => {
  // 6000×4000 cropped to 3000×2000; the viewer is 1500×1000 at 1×. The crop
  // tool places the whole frame in its own box (cropModeBox, inside a margin).
  useUIStore.setState({ activePanel: Panel.Crop });
  useEditorStore.setState({
    originalSize: { width: 6000, height: 4000 },
    adjustments: {
      ...useEditorStore.getState().adjustments,
      crop: { unit: 'px', x: 0, y: 0, width: 3000, height: 2000 }
    },
    baseRenderSize: { width: 1500, height: 1000, offsetX: 0, offsetY: 0, containerWidth: 1500, containerHeight: 1000 },
    zoom: 1
  });
  const box = cropModeBox(1500, 1000, 6000, 4000);
  const { result } = renderHook(useEditorActions);
  act(() => result.current.handleZoomChange(1, false, true));
  expect(useEditorStore.getState().zoom).toBeCloseTo(6000 / box.width);
  useUIStore.setState({ activePanel: Panel.Adjustments });
  useEditorStore.setState({ adjustments: { ...useEditorStore.getState().adjustments, crop: null } });
});

it('fits a large photograph in a small view (a multi view cell) without zooming it in', () => {
  // 8192×5464 in a 268×179 cell: fit is about 3.3 % per CSS px, under the
  // old 10 % (5 % per CSS px at 2×) floor that zoomed the primary in to 1.5.
  vi.stubGlobal('devicePixelRatio', 2);
  useEditorStore.setState({
    originalSize: { width: 8192, height: 5464 },
    baseRenderSize: { width: 268.4, height: 179, offsetX: 0.3, offsetY: 0, containerWidth: 269, containerHeight: 179 },
    zoom: 1.53
  });
  const { result } = renderHook(useEditorActions);
  act(() => result.current.handleZoomChange(0, true));
  expect(useEditorStore.getState().zoom).toBeCloseTo(1);
  vi.unstubAllGlobals();
});

describe('slider drag drafts', () => {
  afterEach(() => {
    vi.useRealTimers();
    useEditorStore.setState({ isSliderDragging: false });
  });

  it('keeps two quick interactions (key taps, short drags) as two undo steps through their drafts', () => {
    vi.useFakeTimers();
    const unregister = registerSliderDraftRenderer(() => true);
    const tap = (exposure: number) => {
      useEditorStore.setState({ isSliderDragging: true });
      updateAdjustments({ exposure });
      useEditorStore.setState({ isSliderDragging: false });
    };
    tap(0.1);
    vi.advanceTimersByTime(200);
    tap(0.2);
    vi.advanceTimersByTime(600);
    expect(useEditorStore.getState().history.map((r) => r.exposure)).toEqual([-2, 0.1, 0.2]);
    useEditorStore.getState().undo();
    expect(useEditorStore.getState().adjustments.exposure).toBe(0.1);
    unregister();
  });

  it('joins a click reset in history after ending the renderer draft at each release', () => {
    vi.useFakeTimers();
    const unregister = registerSliderDraftRenderer(() => true);
    useEditorStore.setState({ isSliderDragging: true });
    updateAdjustments({ exposure: 3 });
    useEditorStore.setState({ isSliderDragging: false });
    expect(useEditorStore.getState().adjustments.exposure).toBe(3);
    const join = capturePendingSliderClick();
    vi.advanceTimersByTime(100);
    join();
    useEditorStore.setState({ isSliderDragging: true });
    updateAdjustments({ exposure: 0 });
    useEditorStore.setState({ isSliderDragging: false });
    expect(useEditorStore.getState().isSliderDragging).toBe(false);
    expect(useEditorStore.getState().adjustments.exposure).toBe(0);
    vi.advanceTimersByTime(600);
    expect(useEditorStore.getState().history.map((r) => r.exposure)).toEqual([-2, 0]);
    useEditorStore.getState().undo();
    expect(useEditorStore.getState().adjustments.exposure).toBe(-2);
    unregister();
  });

  it('renders every move but commits on the interval and when the drag ends', () => {
    vi.useFakeTimers();
    const rendered: number[] = [];
    const unregister = registerSliderDraftRenderer((_, adjustments) => {
      rendered.push(adjustments.exposure);
      return true;
    });
    useEditorStore.setState({ isSliderDragging: true });
    updateAdjustments({ exposure: 0.5 });
    updateAdjustments((prev) => ({ ...prev, exposure: prev.exposure + 0.25 }));
    expect(rendered).toEqual([0.5, 0.75]);
    // Nothing committed yet; the second move built on the first.
    expect(useEditorStore.getState().adjustments.exposure).toBe(-2);
    vi.advanceTimersByTime(COMMIT_INTERVAL_MS);
    expect(useEditorStore.getState().adjustments.exposure).toBe(0.75);
    updateAdjustments({ exposure: 1 });
    expect(useEditorStore.getState().adjustments.exposure).toBe(0.75);
    useEditorStore.setState({ isSliderDragging: false });
    expect(useEditorStore.getState().adjustments.exposure).toBe(1);
    unregister();
  });

  it('commits a 1 s drag at 60 Hz at most four times a second, renders every move and ends on the last', () => {
    vi.useFakeTimers();
    const rendered: number[] = [];
    const unregister = registerSliderDraftRenderer((_, adjustments) => {
      rendered.push(adjustments.exposure);
      return true;
    });
    // Distinct committed recipes (a commit nested in the release's own
    // store update reaches a listener twice).
    const committed = new Set<unknown>();
    useEditorStore.setState({ isSliderDragging: true });
    const before = useEditorStore.getState().adjustments;
    const unsubscribe = useEditorStore.subscribe(({ adjustments }) => {
      if (adjustments !== before) committed.add(adjustments);
    });
    const moves = Array.from({ length: 60 }, (_, i) => -2 + (i + 1) / 20);
    for (const exposure of moves) {
      updateAdjustments({ exposure });
      vi.advanceTimersByTime(1000 / 60);
    }
    expect(rendered).toEqual(moves);
    // Linked displays (wheel puck, region curve) follow at 4 Hz, not 10.
    expect(COMMIT_INTERVAL_MS).toBe(250);
    // The interval restarts at the first move after a commit: 3 in the second.
    expect(committed.size).toBe(3);
    useEditorStore.setState({ isSliderDragging: false });
    expect(committed.size).toBe(4);
    expect(useEditorStore.getState().adjustments.exposure).toBe(moves[59]);
    // One undo step for the whole drag, as before.
    act(() => debouncedSetHistory.flush());
    expect(useEditorStore.getState().history.map((r) => r.exposure)).toEqual([-2, moves[59]]);
    unsubscribe();
    unregister();
  });

  it('commits each move when no renderer takes the draft', () => {
    const unregister = registerSliderDraftRenderer(() => false);
    useEditorStore.setState({ isSliderDragging: true });
    updateAdjustments({ exposure: 0.5 });
    expect(useEditorStore.getState().adjustments.exposure).toBe(0.5);
    unregister();
  });

  it('commits a pending draft before an edit outside the drag', () => {
    vi.useFakeTimers();
    const unregister = registerSliderDraftRenderer(() => true);
    useEditorStore.setState({ isSliderDragging: true });
    updateAdjustments({ exposure: 0.5 });
    useEditorStore.setState({ showOriginal: true });
    updateAdjustments({ contrast: 10 });
    const { adjustments } = useEditorStore.getState();
    expect([adjustments.exposure, adjustments.contrast]).toEqual([0.5, 10]);
    unregister();
  });
});

describe('Auto straighten', () => {
  const answer = { rotation: -2.4, crop: { unit: 'px', x: 120, y: 80, width: 3760, height: 2840 }, support: 1.2 };

  it('applies the rotation and crop it was asked for', async () => {
    const { result } = renderHook(useEditorActions);
    let outcome: string | undefined;
    act(() => {
      void result.current.handleAutoStraighten().then((o) => {
        outcome = o;
      });
    });
    await finish(Invokes.CalculateAutoStraighten, answer);
    expect(outcome).toBe('done');
    expect(useEditorStore.getState().adjustments).toMatchObject({ rotation: -2.4, crop: answer.crop });
    // The crop tool keeps exactly this crop with this rotation (same object).
    const given = useEditorStore.getState().autoStraightened;
    expect(given?.rotation).toBe(-2.4);
    expect(given?.crop).toBe(useEditorStore.getState().adjustments.crop);
  });

  it('drops the answer when the crop changed meanwhile or the photograph is another', async () => {
    const { result } = renderHook(useEditorActions);
    const outcomes: string[] = [];
    act(() => {
      void result.current.handleAutoStraighten().then((o) => outcomes.push(o));
    });
    act(() =>
      useEditorStore.setState({
        adjustments: {
          ...useEditorStore.getState().adjustments,
          crop: { unit: 'px', x: 0, y: 0, width: 100, height: 100 }
        }
      })
    );
    await finish(Invokes.CalculateAutoStraighten, answer);
    act(() => {
      void result.current.handleAutoStraighten().then((o) => outcomes.push(o));
    });
    act(() => select('/second.dng'));
    await finish(Invokes.CalculateAutoStraighten, answer);
    expect(outcomes).toEqual(['stale', 'stale']);
    expect(useEditorStore.getState().adjustments.rotation).not.toBe(-2.4);
  });

  it('asks for the open photograph and drops an answer about another', async () => {
    const { result } = renderHook(useEditorActions);
    let outcome: string | undefined;
    act(() => {
      void result.current.handleAutoStraighten().then((o) => {
        outcome = o;
      });
    });
    await act(async () => {});
    expect(vi.mocked(invoke).mock.calls.at(-1)?.[1]).toMatchObject({ path: '/first.dng' });
    const request = pending.find((r) => r.command === Invokes.CalculateAutoStraighten)!;
    request.settled = true;
    await act(async () =>
      request.resolve(Promise.reject({ code: 'stale', message: 'auto straighten: another photograph is open' }))
    );
    await act(async () => {});
    expect(outcome).toBe('stale');
    expect(useEditorStore.getState().adjustments.rotation).not.toBe(-2.4);
  });

  it('drops the answer when a slider drag changed the frame in a draft meanwhile', async () => {
    const unregister = registerSliderDraftRenderer(() => true);
    try {
      const { result } = renderHook(useEditorActions);
      let outcome: string | undefined;
      act(() => {
        void result.current.handleAutoStraighten().then((o) => {
          outcome = o;
        });
      });
      // Scale dragged to 80 while Auto runs: a draft, not committed yet.
      act(() => useEditorStore.setState({ isSliderDragging: true }));
      act(() => updateAdjustments({ transformScale: 80 }));
      await finish(Invokes.CalculateAutoStraighten, answer);
      expect(outcome).toBe('stale');
      act(() => useEditorStore.setState({ isSliderDragging: false }));
      expect(useEditorStore.getState().adjustments).toMatchObject({ transformScale: 80 });
      expect(useEditorStore.getState().adjustments.rotation).not.toBe(-2.4);
    } finally {
      unregister();
    }
  });

  it('drops the answer when the crop is being rotated by hand meanwhile', async () => {
    const { result } = renderHook(useEditorActions);
    let outcome: string | undefined;
    act(() => {
      void result.current.handleAutoStraighten().then((o) => {
        outcome = o;
      });
    });
    // A rotation gesture: its angle is live, not in the recipe, until release.
    act(() => useEditorStore.setState({ isRotationActive: true, liveRotation: 4 }));
    await finish(Invokes.CalculateAutoStraighten, answer);
    expect(outcome).toBe('stale');
    expect(useEditorStore.getState().adjustments.rotation).not.toBe(-2.4);
    act(() => useEditorStore.setState({ isRotationActive: false, liveRotation: null }));
  });

  it('drops the answer when the crop was dragged meanwhile (its frame commits on release)', async () => {
    const { result } = renderHook(useEditorActions);
    let outcome: string | undefined;
    act(() => {
      void result.current.handleAutoStraighten().then((o) => {
        outcome = o;
      });
    });
    // A side-handle drag starts and ends before the answer.
    cropGestureStarted();
    cropGestureEnded();
    await finish(Invokes.CalculateAutoStraighten, answer);
    expect(outcome).toBe('stale');
    // During a drag nothing is asked.
    cropGestureStarted();
    let during: string | undefined;
    await act(async () => {
      during = await result.current.handleAutoStraighten();
    });
    expect(during).toBe('stale');
    cropGestureEnded();
  });

  it('drops the answer when the crop edit was cancelled meanwhile (Escape)', async () => {
    const { result } = renderHook(useEditorActions);
    let outcome: string | undefined;
    act(() => {
      void result.current.handleAutoStraighten().then((o) => {
        outcome = o;
      });
    });
    cropEditCancelled();
    await finish(Invokes.CalculateAutoStraighten, answer);
    expect(outcome).toBe('stale');
  });

  it('runs one analysis for requests made while one is running', async () => {
    const { result } = renderHook(useEditorActions);
    const outcomes: string[] = [];
    act(() => {
      void result.current.handleAutoStraighten().then((o) => outcomes.push(o));
    });
    act(() => {
      void result.current.handleAutoStraighten().then((o) => outcomes.push(o));
    });
    expect(vi.mocked(invoke).mock.calls.filter(([c]) => c === Invokes.CalculateAutoStraighten)).toHaveLength(1);
    await finish(Invokes.CalculateAutoStraighten, answer);
    expect(outcomes).toEqual(['done', 'done']);
  });

  it('reports a photograph without straight lines', async () => {
    const { result } = renderHook(useEditorActions);
    let outcome: string | undefined;
    act(() => {
      void result.current.handleAutoStraighten().then((o) => {
        outcome = o;
      });
    });
    await finish(Invokes.CalculateAutoStraighten, null);
    expect(outcome).toBe('none');
  });
});

describe('AI preset layers', () => {
  it.each(['ai-sky', 'ai-foreground', 'ai-depth', 'ai-people', 'ai-subject'])(
    'applies a legacy %s preset to the open photo as a fresh pending detection',
    async (type) => {
      const { result } = renderHook(useEditorActions);
      const parameters = {
        maskDataBase64: 'data:source',
        grow: 10,
        ...(type === 'ai-people' ? { parts: ['hair'], person: null } : {}),
        ...(type === 'ai-depth' ? { minDepth: 0.2, maxDepth: 0.6 } : {}),
        ...(type === 'ai-subject' ? { prompts: [{ type: 'point', x: 100, y: 200 }] } : {})
      };
      const masks = [
        {
          id: 'sky-layer',
          visible: true,
          subMasks: [
            {
              id: 'source-sky',
              type,
              parameters
            }
          ]
        }
      ] as never;
      act(() => {
        void result.current.applyAdjustmentsToPaths({ masks }, ['/first.dng', '/second.dng']);
      });
      const sub = useEditorStore.getState().adjustments.masks[0].subMasks[0];
      expect(sub.id).not.toBe('source-sky');
      expect(sub.parameters).toEqual({ ...parameters, maskDataBase64: null, detectPending: true });
      await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
      expect(invoke).toHaveBeenCalledWith(
        Invokes.ApplyAdjustmentsToPaths,
        expect.objectContaining({ paths: ['/second.dng'] })
      );
      expect(
        vi.mocked(invoke).mock.calls.filter(([command]) => command === Invokes.ApplyAdjustmentsToPaths)
      ).toHaveLength(1);
      expect(masks).toMatchObject([{ subMasks: [{ parameters: { maskDataBase64: 'data:source' } }] }]);
    }
  );

  it("queues the AI selections of the Library's active photo, which the batch leaves to the editor", async () => {
    useUIStore.setState({ activeView: 'library' });
    const { result } = renderHook(useEditorActions);
    const masks = [
      {
        id: 'sky-layer',
        visible: true,
        subMasks: [{ id: 'source-sky', type: 'ai-sky', parameters: { maskDataBase64: null } }]
      }
    ] as never;
    vi.useFakeTimers();
    try {
      act(() => {
        void result.current.applyAdjustmentsToPaths({ masks }, ['/first.dng', '/second.dng']);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(300);
      });
    } finally {
      vi.useRealTimers();
    }
    expect(invoke).toHaveBeenCalledWith(Invokes.QueueSelections, { paths: ['/first.dng'] });
  });

  it("keeps the active photo's computed selection through the next preset (G28)", async () => {
    useUIStore.setState({ activeView: 'library' });
    const { result } = renderHook(useEditorActions);
    const masks = [
      { id: 'sky-layer', visible: true, subMasks: [{ id: 's', type: 'ai-sky', parameters: { maskDataBase64: null } }] }
    ] as never;
    vi.useFakeTimers();
    try {
      act(() => {
        void result.current.applyAdjustmentsToPaths({ masks }, ['/first.dng']);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(100);
      });
      await finish(Invokes.QueueSelections, undefined);
      const sky = () => useEditorStore.getState().adjustments.masks[0].subMasks[0];
      const id = sky().id;
      // The queue computed it: the editor takes it into the recipe it holds.
      const adopting = adoptQueuedSelections('/first.dng');
      await finish(Invokes.AdoptSelections, [{ [id]: { maskDataBase64: 'data:sky' } }]);
      expect(await adopting).toBe(true);
      act(() => {
        void result.current.applyAdjustmentsToPaths({ exposure: 1 }, ['/first.dng']);
      });
      expect(useEditorStore.getState().adjustments.exposure).toBe(1);
      expect(sky().parameters).toEqual({ maskDataBase64: 'data:sky' });
    } finally {
      vi.useRealTimers();
    }
  });

  it('leaves the open photo in Develop to its own detection', async () => {
    useUIStore.setState({ activeView: 'editor' });
    const { result } = renderHook(useEditorActions);
    const masks = [
      { id: 'sky-layer', visible: true, subMasks: [{ id: 's', type: 'ai-sky', parameters: {} }] }
    ] as never;
    vi.useFakeTimers();
    try {
      act(() => {
        void result.current.applyAdjustmentsToPaths({ masks }, ['/first.dng']);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(300);
      });
    } finally {
      vi.useRealTimers();
    }
    expect(invoke).not.toHaveBeenCalledWith(Invokes.QueueSelections, expect.anything());
  });

  it('keeps explicit preset nulls on the open photo as on the closed targets', async () => {
    const { result } = renderHook(useEditorActions);
    act(() =>
      useEditorStore.setState({
        adjustments: {
          ...useEditorStore.getState().adjustments,
          lutPath: 'previous.cube'
        }
      })
    );
    const masks = [
      {
        id: 'sky',
        visible: true,
        subMasks: [
          {
            id: 'source',
            type: 'ai-sky',
            parameters: { maskDataBase64: 'data:source' }
          }
        ]
      }
    ] as never;
    const partial = { masks, lutPath: null, lutData: null, crop: null };
    act(() => {
      void result.current.applyAdjustmentsToPaths(partial, ['/first.dng', '/second.dng']);
    });
    expect(useEditorStore.getState().adjustments).toMatchObject({ lutPath: null, lutData: null, crop: null });
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
    expect(invoke).toHaveBeenCalledWith(
      Invokes.ApplyAdjustmentsToPaths,
      expect.objectContaining({
        paths: ['/second.dng'],
        adjustments: expect.objectContaining({ lutPath: null, lutData: null, crop: null })
      })
    );
  });
});

describe('styles', () => {
  const recipe = () => useEditorStore.getState().adjustments as unknown as Record<string, unknown>;
  const applyStyle = (
    result: { current: ReturnType<typeof useEditorActions> },
    values: object,
    id: string,
    remove = false
  ) =>
    act(() => {
      void result.current.applyAdjustmentsToPaths(values as never, ['/first.dng', '/second.dng'], {
        style: { id, remove }
      });
    });

  it("replaces the last applied style, keeping the user's own changes, one undo step per click", async () => {
    const { result } = renderHook(useEditorActions);
    applyStyle(result, { exposure: 1, saturation: 20 }, 'a');
    expect(recipe()).toMatchObject({ exposure: 1, saturation: 20, appliedStyle: { id: 'a', amount: 100 } });
    // The open photo is taken back by its editor; the others by the backend
    // (queued with the photographs' undo steps).
    await act(async () => {});
    expect(invoke).toHaveBeenCalledWith(
      Invokes.ApplyAdjustmentsToPaths,
      expect.objectContaining({
        paths: ['/second.dng'],
        adjustments: expect.objectContaining({ exposure: 1, saturation: 20 }),
        style: { id: 'a', remove: false }
      })
    );
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
    // The user changes saturation (a setting of A) and contrast after A.
    act(() => result.current.setAdjustments((current) => ({ ...current, saturation: 35, contrast: 12 })));
    act(() => debouncedSetHistory.flush());
    const steps = useEditorStore.getState().history.length;
    applyStyle(result, { contrast: 30 }, 'b');
    expect(recipe()).toMatchObject({ exposure: -2, saturation: 35, contrast: 30, appliedStyle: { id: 'b' } });
    expect(useEditorStore.getState().history).toHaveLength(steps + 1);
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
    // Clicking B again removes it: back to the photo without it.
    applyStyle(result, {}, 'b', true);
    expect(recipe()).toMatchObject({ exposure: -2, saturation: 35, contrast: 12 });
    expect(recipe().appliedStyle).toBeUndefined();
    expect(useEditorStore.getState().history).toHaveLength(steps + 2);
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
    act(() => useEditorStore.getState().undo());
    expect(recipe()).toMatchObject({ contrast: 30, appliedStyle: { id: 'b' } });
  });

  it("puts a style's carried Whites in the response of the photo without the style before", async () => {
    const { result } = renderHook(useEditorActions);
    const opened = { ...useEditorStore.getState().adjustments, toneVersion: TONE_VERSION, whites: 0 };
    useEditorStore.setState({ adjustments: opened, history: [opened], historyIndex: 0 });
    // A style naming tone version 2, then one carrying Whites 15 (amount) without it.
    // The edited photo keeps its tone version (it renders with it also
    // where no slider is moved: pastedVersions.ts).
    applyStyle(result, { toneVersion: 2, contrast: -18 }, 'soft');
    expect(recipe()).toMatchObject({ toneVersion: TONE_VERSION, contrast: -18 });
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
    applyStyle(result, { whites: 15, contrast: 25 }, 'hard');
    // Without the first style, the slider value that renders 15.
    expect(recipe()).toMatchObject({ toneVersion: TONE_VERSION, contrast: 25, appliedStyle: { id: 'hard' } });
    expect(whitesAmountV17(recipe().whites as number)).toBeCloseTo(15, 9);
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
  });

  it("applies a style to a never-edited open photo on its editor recipe, with a new edit's versions", async () => {
    const { result } = renderHook(useEditorActions);
    const shown = { ...useEditorStore.getState().adjustments, sharpenVersion: 6 };
    useEditorStore.setState({ adjustments: shown, history: [shown], historyIndex: 0 });
    rememberOpenedRecipe('/first.dng', { saved: null, camera: {} as never, width: 4000, height: 3000, shown });
    applyStyle(result, { exposure: 1 }, 'a');
    expect(recipe()).toMatchObject({ exposure: 1, sharpenVersion: 6, appliedStyle: { id: 'a' } });
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
  });

  it("leaves the lens a style set when it is taken back (the photo's own), without looking it up again", async () => {
    const { result } = renderHook(useEditorActions);
    const own = {
      ...useEditorStore.getState().adjustments,
      lensCorrectionMode: 'manual',
      lensMaker: 'Mine',
      lensModel: 'Own lens'
    };
    useEditorStore.setState({ adjustments: own as never, history: [own as never], historyIndex: 0 });
    applyStyle(result, { lensCorrectionMode: 'auto', exposure: 1 }, 'lens');
    expect(recipe()).toMatchObject({ lensCorrectionMode: 'auto', exposure: 1, lensProfileFor: 'unresolved' });
    await finish(Invokes.ResolvePastedLens, {
      lensMaker: 'Detected',
      lensModel: 'Its lens',
      lensDistortionParams: { k1: 0.1 },
      lensProfileFor: 'stamp'
    });
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
    applyStyle(result, {}, 'lens', true);
    expect(recipe()).toMatchObject({
      exposure: -2,
      lensCorrectionMode: 'auto',
      lensMaker: 'Detected',
      lensProfileFor: 'stamp'
    });
    await act(async () => {});
    expect(vi.mocked(invoke).mock.calls.filter(([c]) => c === Invokes.ResolvePastedLens)).toHaveLength(1);
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
  });

  it('keeps a pasted imported polynomial distortion on the open photo, resolved', async () => {
    const { result } = renderHook(useEditorActions);
    const own = {
      ...useEditorStore.getState().adjustments,
      lensCorrectionMode: 'auto',
      lensMaker: 'Mine',
      lensModel: 'Own lens'
    };
    useEditorStore.setState({ adjustments: own as never, history: [own as never], historyIndex: 0 });
    const polynomial = { model: 0, k1: -0.036, k2: 0, k3: 0, zoom: 1, exact_zoom: true };
    applyStyle(
      result,
      { lensCorrectionMode: 'manual', lensMaker: null, lensModel: null, lensDistortionParams: polynomial },
      'poly'
    );
    expect(recipe()).toMatchObject({ lensCorrectionMode: 'manual', lensDistortionParams: polynomial });
    expect(recipe().lensProfileFor).not.toBe('unresolved');
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
  });

  it("applies a partial curve with every channel, so it is still the style's after reopening", async () => {
    const { result } = renderHook(useEditorActions);
    applyStyle(
      result,
      {
        curves: {
          luma: [
            { x: 0, y: 0 },
            { x: 128, y: 150 },
            { x: 255, y: 255 }
          ]
        }
      },
      'curve'
    );
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
    const reopened = normalizeLoadedAdjustments(JSON.parse(JSON.stringify(recipe())));
    expect(revertStyle(reopened).kept).toEqual([]);
    expect(revertStyle(reopened).recipe.curves).toEqual(INITIAL_ADJUSTMENTS.curves);
  });

  it('leaves the open photo alone when the style taken back is not its own', async () => {
    const { result } = renderHook(useEditorActions);
    const before = useEditorStore.getState().adjustments;
    applyStyle(result, {}, 'a', true);
    expect(useEditorStore.getState().adjustments).toBe(before);
    await act(async () => {});
    expect(invoke).toHaveBeenCalledWith(
      Invokes.ApplyAdjustmentsToPaths,
      expect.objectContaining({
        paths: ['/second.dng'],
        style: { id: 'a', remove: true }
      })
    );
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
  });
});

describe('the frame of the RAW (ADR 0020, "new photos only")', () => {
  const frame = () => useEditorStore.getState().adjustments.sourceFrameVersion;
  const open = (sourceFrameVersion: number | undefined) => {
    const adjustments = { ...INITIAL_ADJUSTMENTS, exposure: -2, sourceFrameVersion };
    useEditorStore.setState({ adjustments, history: [adjustments], historyIndex: 0 });
  };

  it.each([0, 1, undefined])('a Reset keeps the frame the photo was edited in (%s)', async (version) => {
    open(version);
    const { result } = renderHook(useEditorActions);
    act(() => result.current.handleResetAdjustments(['/first.dng']));
    await finishReset();
    expect(useEditorStore.getState().adjustments.exposure).not.toBe(-2);
    expect(frame()).toBe(version);
    // Undo goes back to the edit, in the same frame.
    act(() => useEditorStore.getState().undo());
    expect(useEditorStore.getState().adjustments.exposure).toBe(-2);
    expect(frame()).toBe(version);
  });

  it.each([0, 1, undefined])('a paste and a preset keep it (%s)', async (version) => {
    open(version);
    const { result } = renderHook(useEditorActions);
    act(() =>
      useEditorStore.setState({ copiedAdjustments: { ...INITIAL_ADJUSTMENTS, exposure: 3, sourceFrameVersion: 1 } })
    );
    act(() => result.current.handlePasteAdjustments(['/first.dng']));
    await act(async () => {});
    expect(useEditorStore.getState().adjustments.exposure).toBe(3);
    expect(frame()).toBe(version);
    act(() => {
      void result.current.applyAdjustmentsToPaths({ exposure: 1, sourceFrameVersion: 1 }, [
        '/first.dng',
        '/second.dng'
      ]);
    });
    expect(useEditorStore.getState().adjustments.exposure).toBe(1);
    expect(frame()).toBe(version);
    await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [] });
  });

  it('a paste onto a never-edited photo shown on previews of an older frame edits it in that frame', async () => {
    // The loader gave its first recipe the previews' frame (offline,
    // image_loader.rs `new_edit_frame`); the paste starts the edit from
    // the saved (empty) recipe, as onto a closed photograph.
    const shown = { ...INITIAL_ADJUSTMENTS, sourceFrameVersion: 0 };
    useEditorStore.setState({ adjustments: shown, history: [shown], historyIndex: 0 });
    rememberOpenedRecipe('/first.dng', { saved: null, camera: null, width: 4000, height: 3000, shown });
    const { result } = renderHook(useEditorActions);
    act(() => result.current.handlePasteAdjustments(['/first.dng']));
    await act(async () => {});
    expect(useEditorStore.getState().adjustments.exposure).toBe(3);
    expect(frame()).toBe(0);
  });
});

it('closes a photograph a recipe repair writes, so no editor holds its old recipe, and shows the result', async () => {
  const { useUIStore } = await import('../store/useUIStore');
  useUIStore.setState({ activeView: 'editor' });
  renderHook(useEditorActions);
  const repaired = writeRecipeRepair(
    ['/first.dng'],
    Invokes.ReplaceRecipes,
    { changes: [{ path: '/first.dng', adjustments: { exposure: 1.5 } }] },
    { whole: true }
  );
  expect(useEditorStore.getState().selectedImage).toBeNull();
  expect(useUIStore.getState().activeView).toBe('library');
  await finish(Invokes.ReplaceRecipes, { changes: [{ path: '/first.dng', before: {}, after: { exposure: 1.5 } }] });
  await finish(Invokes.LoadMetadata, { adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 1.5 } });
  await expect(repaired).resolves.toEqual([]);
  expect(useLibraryStore.getState().libraryActiveAdjustments.exposure).toBe(1.5);
});

it('writes a failed earlier save before a partial repair applies onto it', async () => {
  const errorLog = vi.spyOn(console, 'error').mockImplementation(() => {});
  vi.mocked(invoke).mockRejectedValueOnce(new Error('disk full'));
  debouncedSave('/kept.dng', { ...INITIAL_ADJUSTMENTS, temperature: 42 });
  await act(async () => {
    await debouncedSave.flush();
  });
  const repaired = writeRecipeRepair(
    ['/kept.dng'],
    Invokes.ApplyAdjustmentsToPaths,
    { paths: ['/kept.dng'], adjustments: { exposure: 1 } },
    { whole: false }
  );
  await act(async () => {});
  expect(pending.at(-1)?.command).toBe(Invokes.SaveMetadataAndUpdateThumbnail);
  expect(vi.mocked(invoke).mock.calls.at(-1)?.[1]).toMatchObject({ adjustments: { temperature: 42 } });
  await finish(Invokes.SaveMetadataAndUpdateThumbnail, undefined);
  await finish(Invokes.ApplyAdjustmentsToPaths, { changes: [{ path: '/kept.dng', before: {}, after: {} }] });
  await expect(repaired).resolves.toEqual([]);
  errorLog.mockRestore();
});

describe('per-tool before and the whole-photo toggle', () => {
  beforeEach(() => {
    useEditorStore.setState({ showOriginal: false, toolBefore: null, previewOverride: null, isSliderDragging: false });
  });
  const resetExposure = () => updateAdjustments((prev) => ({ ...prev, exposure: 0 }));

  it('shows the photograph as the tool reset would leave it, writing nothing', () => {
    const before = useEditorStore.getState();
    expect(startToolBefore('Exposure', resetExposure)).toBe(true);
    const state = useEditorStore.getState();
    expect(state.toolBefore).toBe('Exposure');
    expect(state.previewOverride).toMatchObject({ exposure: 0 });
    // The recipe and its history are untouched; nothing is saved.
    expect(state.adjustments).toBe(before.adjustments);
    expect(state.adjustments.exposure).toBe(-2);
    expect(state.history).toBe(before.history);
    expect(state.historyIndex).toBe(before.historyIndex);
    endToolBefore();
    expect(useEditorStore.getState()).toMatchObject({ toolBefore: null, previewOverride: null });
    expect(useEditorStore.getState().adjustments).toBe(before.adjustments);
    expect(vi.mocked(invoke)).not.toHaveBeenCalled();
  });

  it('applies the tool reset to the recipe it is given (a layer reset changes that layer only)', () => {
    const layered = {
      ...INITIAL_ADJUSTMENTS,
      exposure: 1,
      masks: [
        { id: 'a', adjustments: { exposure: 2 } },
        { id: 'b', adjustments: { exposure: 3 } }
      ]
    } as never;
    useEditorStore.setState({ adjustments: layered });
    const without = adjustmentsAfter(() =>
      updateAdjustments((prev) => ({
        ...prev,
        masks: prev.masks.map((m) => (m.id === 'a' ? { ...m, adjustments: { ...m.adjustments, exposure: 0 } } : m))
      }))
    )!;
    expect(without.exposure).toBe(1);
    expect(without.masks.map((m) => m.adjustments.exposure)).toEqual([0, 3]);
    expect(useEditorStore.getState().adjustments).toBe(layered);
  });

  it('does not cover another preview, a drag or a photograph still loading', () => {
    useEditorStore.setState({ showOriginal: true });
    expect(startToolBefore('Exposure', resetExposure)).toBe(false);
    useEditorStore.setState({ showOriginal: false, isSliderDragging: true });
    expect(startToolBefore('Exposure', resetExposure)).toBe(false);
    useEditorStore.setState({ isSliderDragging: false });
    select('/loading.dng', false);
    expect(startToolBefore('Exposure', resetExposure)).toBe(false);
    expect(useEditorStore.getState().toolBefore).toBeNull();
  });

  it('is not offered for a tool that lives in the RAW decode (AI Denoise): it would need a new develop', () => {
    useEditorStore.setState({
      selectedImage: { ...photo('/denoised.dng'), isDecoded: true, aiDenoise: 50 } as never,
      adjustments: { ...INITIAL_ADJUSTMENTS, aiDenoise: 50 }
    });
    expect(startToolBefore('Noise reduction', () => updateAdjustments({ aiDenoise: 0 }))).toBe(false);
    expect(useEditorStore.getState()).toMatchObject({ toolBefore: null, previewOverride: null });
    // A tool rendered from the decode as it is still shows.
    expect(startToolBefore('Exposure', resetExposure)).toBe(true);
  });

  it('ends with an edit, which applies to the recipe, not the preview', () => {
    startToolBefore('Exposure', resetExposure);
    updateAdjustments({ contrast: 10 });
    const state = useEditorStore.getState();
    expect(state).toMatchObject({ toolBefore: null, previewOverride: null });
    expect(state.adjustments).toMatchObject({ exposure: -2, contrast: 10 });
  });

  it('toggles the whole photograph before on and off', () => {
    toggleBeforeView();
    expect(useEditorStore.getState().showOriginal).toBe(true);
    expect(useEditorStore.getState().previewOverride?.exposure).toBe(INITIAL_ADJUSTMENTS.exposure);
    toggleBeforeView();
    expect(useEditorStore.getState()).toMatchObject({ showOriginal: false, previewOverride: null });
  });
});

describe('pasted version keys', () => {
  const recipe = () => useEditorStore.getState().adjustments as unknown as Record<string, unknown>;
  const withLayer = (structure: number) => ({
    ...useEditorStore.getState().adjustments,
    structureVersion: 1,
    masks: [{ id: 'dodge', name: 'Dodge', visible: true, subMasks: [], adjustments: { structure } }]
  });
  const pasteStructure = (result: { current: ReturnType<typeof useEditorActions> }) =>
    act(() => {
      void result.current.applyAdjustmentsToPaths({ structure: 50, structureVersion: 3 } as never, ['/first.dng'], {
        pasteFrom: '/other.dng'
      });
    });

  it("keeps the open photo's Structure travel while a layer uses it, the pasted value as its amount", async () => {
    const { result } = renderHook(useEditorActions);
    const own = withLayer(40);
    useEditorStore.setState({ adjustments: own as never, history: [own as never], historyIndex: 0 });
    pasteStructure(result);
    // Version 2's amount at 50, which version 1 renders as its value.
    expect(recipe()).toMatchObject({ structureVersion: 1, structure: 0.45 * 50 - 0.00155 * 2500 });
    expect((recipe().masks as { adjustments: unknown }[])[0].adjustments).toEqual({ structure: 40 });
    await act(async () => {});
  });

  it('takes the source travel when nothing on the photo uses it', async () => {
    const { result } = renderHook(useEditorActions);
    const own = withLayer(0);
    useEditorStore.setState({ adjustments: own as never, history: [own as never], historyIndex: 0 });
    pasteStructure(result);
    expect(recipe()).toMatchObject({ structureVersion: 3, structure: 50 });
    await act(async () => {});
  });
});

describe('pasted version keys onto a never-edited open photo', () => {
  it("starts a RAW with a new edit's luminance noise reduction, a stored recipe without it keeps 15", async () => {
    const selected = useEditorStore.getState().selectedImage!;
    const paste = (saved: object | null, start: number) => {
      const shown = { ...useEditorStore.getState().adjustments, lumaNoiseReduction: start };
      useEditorStore.setState({
        selectedImage: { ...selected, isRaw: true },
        adjustments: shown,
        history: [shown],
        historyIndex: 0
      });
      rememberOpenedRecipe('/first.dng', { saved: saved as never, camera: null, width: 4000, height: 3000, shown });
      const { result } = renderHook(useEditorActions);
      act(() => {
        void result.current.applyAdjustmentsToPaths({ exposure: 1 } as never, ['/first.dng'], {
          pasteFrom: '/other.dng'
        });
      });
      const pasted = useEditorStore.getState().adjustments;
      expect(pasted.exposure).toBe(1);
      return pasted.lumaNoiseReduction;
    };
    expect(paste(null, 5)).toBe(5);
    // A Reset's recipe, with the label its library adds.
    expect(paste({ sourceFrameVersion: 3, colorLabel: '' }, 5)).toBe(5);
    expect(useEditorStore.getState().adjustments.toneVersion).toBe(TONE_VERSION);
    // The user's develop default, shown on the photo, wins (as on the closed photos).
    expect(paste(null, 22)).toBe(22);
    expect(paste({ renderVersion: 11, contrast: 10 }, 15)).toBe(15);
    await act(async () => {});
  });

  it('translates an old style as a never-edited closed photo does', async () => {
    const { result } = renderHook(useEditorActions);
    const shown = { ...useEditorStore.getState().adjustments, toneVersion: 17 };
    useEditorStore.setState({ adjustments: shown, history: [shown], historyIndex: 0 });
    rememberOpenedRecipe('/first.dng', { saved: null, camera: {} as never, width: 4000, height: 3000, shown });
    act(() => {
      void result.current.applyAdjustmentsToPaths({ toneVersion: 2, contrast: -18 } as never, ['/first.dng'], {
        style: { id: 'soft', remove: false }
      });
    });
    expect(useEditorStore.getState().adjustments).toMatchObject({ toneVersion: TONE_VERSION, contrast: -18 });
    await act(async () => {});
  });

  it("expresses carried Blacks of a Copy/Sync paste in a Reset photo's new edit, as the closed photos", async () => {
    const { result } = renderHook(useEditorActions);
    // A Reset RAW: its saved recipe keeps only its frame; the editor shows the new edit's versions.
    const shown = { ...useEditorStore.getState().adjustments, toneVersion: 18 };
    useEditorStore.setState({ adjustments: shown, history: [shown], historyIndex: 0 });
    rememberOpenedRecipe('/first.dng', {
      saved: { sourceFrameVersion: 3 },
      camera: {} as never,
      width: 4000,
      height: 3000,
      shown
    });
    // Blacks −100 from a version-17 RAW, carried as its amount (−100).
    act(() => {
      void result.current.applyAdjustmentsToPaths({ blacks: -100, whites: 74 } as never, ['/first.dng'], {
        pasteFrom: '/other.dng',
        asChosen: true
      });
    });
    const pasted = useEditorStore.getState().adjustments;
    // The new edit's version (Blacks travel as from version 18).
    expect(pasted.toneVersion).toBe(TONE_VERSION);
    // Version 18's slider value for version 16's −100, as the backend writes onto a closed Reset photo.
    expect(pasted.blacks).toBeCloseTo(-71.551724, 5);
    expect(whitesAmountV17(pasted.whites)).toBeCloseTo(74, 9);
    await act(async () => {});
  });

  it("takes a new edit's versions under a preset's carried Blacks on a Reset open photo (the backend's start_new_edit)", () => {
    // A Reset RAW: its saved recipe keeps only its frame; the editor shows the new edit's versions.
    const shown = { ...useEditorStore.getState().adjustments, toneVersion: 18 };
    useEditorStore.setState({ adjustments: shown, history: [shown], historyIndex: 0 });
    rememberOpenedRecipe('/first.dng', {
      saved: { sourceFrameVersion: 3 },
      camera: {} as never,
      width: 4000,
      height: 3000,
      shown
    });
    // A keyless preset (no paste source) with Blacks −100 (its amount) and an AI Sky layer.
    const sky = {
      id: 'sky',
      name: 'Sky',
      visible: true,
      invert: false,
      opacity: 100,
      adjustments: {},
      subMasks: [{ id: 's', type: 'sky', mode: 'additive', visible: true, invert: false, opacity: 100, parameters: {} }]
    };
    const applied = pastedOpen(
      { path: '/first.dng', isRaw: true },
      shown,
      { blacks: -100, masks: [sky] } as never,
      null
    )!;
    // The new edit's version and version 18's slider value for version 16's −100, as the backend
    // writes onto the closed photo.
    expect(applied.toneVersion).toBe(TONE_VERSION);
    expect(applied.blacks).toBeCloseTo(-71.551724, 5);
  });

  it('decides on the saved recipe of an older edit it still shows, as for the closed photos', async () => {
    const { result } = renderHook(useEditorActions);
    // The editor has already translated the saved keyless recipe.
    const shown = { ...useEditorStore.getState().adjustments, exposure: 0.5, toneVersion: TONE_VERSION };
    useEditorStore.setState({ adjustments: shown, history: [shown], historyIndex: 0 });
    rememberOpenedRecipe('/first.dng', {
      saved: { exposure: 0.5 },
      camera: {} as never,
      width: 4000,
      height: 3000,
      shown
    });
    act(() => {
      void result.current.applyAdjustmentsToPaths({ toneVersion: 2, highlights: -30 } as never, ['/first.dng'], {
        style: { id: 'soft', remove: false }
      });
    });
    expect(useEditorStore.getState().adjustments).toMatchObject({ toneVersion: TONE_VERSION, highlights: -30 });
    // Its record keeps that response at every Amount (no switch at 50 %).
    const applied = useEditorStore.getState().adjustments;
    const without = revertStyle(applied).recipe;
    expect(without).toMatchObject({ toneVersion: TONE_VERSION, highlights: 0 });
    for (const amount of [49, 50, 0])
      expect(withStyleAmount(applied, without, { toneVersion: TONE_VERSION, highlights: -30 }, amount)).toMatchObject({
        toneVersion: TONE_VERSION
      });
    await act(async () => {});
  });
});

describe('Copy from the Library selection', () => {
  beforeEach(() => {
    useUIStore.setState({ activeView: 'library' });
    select('/a.dng');
  });
  afterEach(() => useUIStore.setState({ activeView: 'editor' }));

  it('copies the focused photo of the remaining selection after Ctrl-click deselects the editor photo', async () => {
    useLibraryStore.setState({ multiSelectedPaths: ['/b.dng', '/c.dng', '/a.dng'] });
    vi.mocked(invoke).mockResolvedValue({ adjustments: { ...INITIAL_ADJUSTMENTS, exposure: 1 } });
    const { result } = renderHook(() => ({ ...useEditorActions(), ...useLibraryActions() }));
    act(() => {
      result.current.handleLibraryImageSingleClick('/a.dng', { ctrlKey: true, metaKey: false, shiftKey: false });
    });
    await act(async () => {
      await result.current.handleCopyAdjustments(undefined, { quick: true });
    });
    expect(useEditorStore.getState().copiedFrom).toBe('/c.dng');
    expect(useEditorStore.getState().copiedAdjustments?.exposure).toBe(1);
  });

  it('keeps the clipboard when Ctrl-click removes the last selected photo', async () => {
    const { result } = renderHook(() => ({ ...useEditorActions(), ...useLibraryActions() }));
    const clipboard = useEditorStore.getState().copiedAdjustments;
    act(() => {
      result.current.handleLibraryImageSingleClick('/a.dng', { ctrlKey: true, metaKey: false, shiftKey: false });
    });
    await act(async () => {
      await result.current.handleCopyAdjustments(undefined, { quick: true });
    });
    expect(useEditorStore.getState().copiedAdjustments).toBe(clipboard);
  });
});

it('counts every zoom command, also Fit at the fit already shown', () => {
  const { result } = renderHook(useEditorActions);
  useEditorStore.setState({
    zoom: 1,
    originalSize: { width: 6000, height: 4000 },
    baseRenderSize: { width: 600, height: 400, offsetX: 0, offsetY: 0, containerWidth: 600, containerHeight: 400 }
  });
  const before = useEditorStore.getState().zoomRequests;
  act(() => result.current.handleZoomChange(0, true));
  // The zoom stays 1 (the viewer applies nothing), the command is counted:
  // the multi view's zoom lock reads it (useMultiViewZoom).
  expect(useEditorStore.getState().zoom).toBe(1);
  expect(useEditorStore.getState().zoomRequests).toBe(before + 1);
});
