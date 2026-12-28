// @vitest-environment jsdom
// Pasting (settings, a style, a preset) while one of the selected photographs
// still loads in the background: it reaches every one of them, that one too
// (PASTEDROP1). The real loader and the real write queues run against a small
// backend that keeps the sidecars; only the decode is held by the tests.
import '../i18n';
import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import type { MouseEvent } from 'react';
import { useAppContextMenus } from './useAppContextMenus';
import { useImageLoader } from './useImageLoader';
import { debouncedSave, debouncedSetHistory, updateAdjustments, useEditorActions } from './useEditorActions';
import { useEditorStore } from '../store/useEditorStore';
import { useLibraryStore } from '../store/useLibraryStore';
import { useProcessStore } from '../store/useProcessStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { useUIStore } from '../store/useUIStore';
import { INITIAL_ADJUSTMENTS, type Adjustments } from '../utils/adjustments';
import { Invokes } from '../components/ui/AppProperties';
import { redo, undo, useCatalogUndoStore } from '../utils/appUndo';
import { keepHistory } from '../utils/photoHistory';
import { editsShown, readSavedEdits } from '../utils/unreadableEdits';
import { notify } from '../activity/notify';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));
vi.mock('../activity/notify', () => ({
  notify: {
    error: vi.fn(),
    info: vi.fn(),
    success: vi.fn(),
    warning: vi.fn(),
    dismiss: vi.fn(),
    isActive: vi.fn(),
    update: vi.fn()
  }
}));

const menus = vi.hoisted(() => ({ showContextMenu: vi.fn() }));
vi.mock('../context/ContextMenuContext', () => ({ useContextMenu: () => menus }));

type Recipe = Record<string, unknown> | null;
const photos = ['/a.dng', '/b.dng', '/c.dng'];
let sidecars: Map<string, Recipe>;
let decodes: Map<string, { resolve(value: unknown): void; reject(error: unknown): void }>;
/** Set: batch writes wait for it. */
let writeGate: Promise<void> | null;
let writeFailure: string | null;
let saveFails = false;
let readFails = false;
/** Its sidecar is there but unreadable: a batch leaves it out. */
let refuses: string | null = null;
let proxy: unknown = null;
let run = 0;

const exposures = () => photos.map((path) => sidecars.get(path)?.exposure);
const settle = async () => {
  for (let round = 0; round < 5; round++) await act(async () => new Promise((done) => setTimeout(done, 0)));
};

async function backend(command: string, args: Record<string, never>): Promise<unknown> {
  const { path, paths, adjustments, changes, style } = args as unknown as {
    path: string;
    paths: string[];
    adjustments: Record<string, unknown>;
    changes: { path: string; adjustments: Recipe }[];
    style?: { id: string };
  };
  const write = (entries: { path: string; after: Recipe }[]) => ({
    changes: entries.map(({ path, after }) => {
      const before = sidecars.get(path) ?? null;
      sidecars.set(path, after);
      return { path, before, after };
    })
  });
  switch (command) {
    case Invokes.LoadImageProxy:
      return proxy;
    case Invokes.LoadMetadata:
      if (readFails) throw new Error('disk gone');
      return { adjustments: structuredClone(sidecars.get(path) ?? null), exif: {} };
    case Invokes.LoadImage:
      return new Promise((resolve, reject) => decodes.set(path, { resolve, reject }));
    case Invokes.ApplyAdjustmentsToPaths: {
      if (writeGate) await writeGate;
      if (writeFailure) return { changes: [], failure: { message: writeFailure, failed: paths } };
      const written = write(
        paths
          .filter((path) => path !== refuses)
          .map((path) => ({
            path,
            after: { ...(sidecars.get(path) ?? {}), ...adjustments, ...(style ? { appliedBy: style.id } : {}) }
          }))
      );
      return refuses ? { ...written, failure: { message: 'cannot be read', failed: [refuses] } } : written;
    }
    case Invokes.ApplyAutoAdjustmentsToPaths:
    case Invokes.ResetAdjustmentsForPaths:
    case Invokes.ApplyAutoLensCorrectionToPaths: {
      if (writeGate) await writeGate;
      const written = write(
        paths
          .filter((path) => path !== refuses)
          .map((path) => ({
            path,
            after:
              command === Invokes.ResetAdjustmentsForPaths
                ? null
                : {
                    ...(sidecars.get(path) ?? {}),
                    ...(command === Invokes.ApplyAutoAdjustmentsToPaths
                      ? { exposure: 1.5 }
                      : { lensCorrectionMode: 'auto' })
                  }
          }))
      );
      return refuses ? { ...written, failure: { message: `${refuses}: file missing`, failed: [refuses] } } : written;
    }
    case Invokes.ReplaceRecipes:
      return write(changes.map(({ path, adjustments }) => ({ path, after: adjustments })));
    case Invokes.SaveMetadataAndUpdateThumbnail:
      if (saveFails) throw new Error('disk full');
      sidecars.set(path, adjustments);
      return null;
    default:
      return null;
  }
}

const loading = (path: string) => ({
  path,
  isReady: false,
  isDecoded: false,
  isRaw: false,
  width: 0,
  height: 0,
  exif: null,
  metadata: null,
  thumbnailUrl: 'thumb'
});
/** Selects `path` as a click in the Library does: Develop loads it behind. */
const open = async (path: string) => {
  act(() => useEditorStore.setState({ selectedImage: loading(path) as never }));
  await settle();
};
const decoded = async (path: string) => {
  await act(async () =>
    decodes.get(path)!.resolve({ width: 4000, height: 3000, is_raw: true, exif: {}, metadata: { adjustments: null } })
  );
  await settle();
};
const copied = (exposure: number) =>
  useEditorStore.setState({ copiedAdjustments: { exposure } as Adjustments, copiedFrom: '/source.dng' });

/** The Library with the three selected and one of them loading, its recipe
 * read already. */
const start = async () => {
  const hook = renderHook(() => {
    useImageLoader({ current: null });
    const { handleThumbnailContextMenu } = useAppContextMenus({
      handleImageSelect: vi.fn(),
      handleBackToLibrary: vi.fn(),
      handleRenameFiles: vi.fn(),
      handleImportClick: vi.fn(),
      handleLibraryRefresh: vi.fn(),
      refreshAllFolderTrees: vi.fn(),
      refreshImageList: vi.fn(),
      executeDelete: vi.fn(),
      handleTogglePinFolder: vi.fn()
    });
    return { ...useEditorActions(), handleThumbnailContextMenu };
  });
  await open('/c.dng');
  expect(decodes.has('/c.dng')).toBe(true);
  return hook.result;
};

beforeEach(() => {
  sidecars = new Map(photos.map((path, index) => [path, { ...INITIAL_ADJUSTMENTS, exposure: -index / 10 }]));
  decodes = new Map();
  writeGate = null;
  writeFailure = null;
  saveFails = false;
  readFails = false;
  refuses = null;
  // (No photograph counts as unreadable from the test before.)
  photos.forEach(editsShown);
  proxy = null;
  vi.mocked(invoke).mockImplementation(backend as never);
  useEditorStore.setState({
    selectedImage: null,
    adjustments: { ...INITIAL_ADJUSTMENTS },
    history: [{ ...INITIAL_ADJUSTMENTS }],
    historyIndex: 0,
    hasRenderedFirstFrame: false,
    finalPreview: null
  });
  useUIStore.setState({ activeView: 'library' });
  useSettingsStore.setState({ appSettings: null });
  // (Another library: no History kept from the test before.)
  useLibraryStore.setState({ sessionDirectory: `/session-${++run}` });
  useLibraryStore.setState({ multiSelectedPaths: photos, libraryActivePath: '/c.dng', imageList: [] });
  useProcessStore.setState({ isPasted: false, imageErrors: {} });
  useCatalogUndoStore.setState({ past: [], future: [] });
  copied(2);
});
afterEach(async () => {
  await settle();
  cleanup();
  debouncedSave.cancel();
  debouncedSetHistory.cancel();
  vi.clearAllMocks();
});

it('pastes onto every selected photograph while one of them still loads, which then shows the paste', async () => {
  const actions = await start();
  act(() => actions.current.handlePasteAdjustments());
  await settle();
  expect(exposures()).toEqual([2, 2, 2]);
  expect(useProcessStore.getState().isPasted).toBe(true);
  // Its recipe was read before the paste: read again, never the old one.
  await decoded('/c.dng');
  expect(useEditorStore.getState().selectedImage?.isReady).toBe(true);
  expect(useEditorStore.getState().adjustments.exposure).toBe(2);
  // The next edit goes onto the pasted recipe.
  act(() => updateAdjustments({ contrast: 30 }));
  debouncedSave('/c.dng', useEditorStore.getState().adjustments);
  await act(async () => debouncedSave.flush());
  expect(sidecars.get('/c.dng')).toMatchObject({ exposure: 2, contrast: 30 });
});

it('is ready with the paste also when the decode is in before the paste is written', async () => {
  const actions = await start();
  let release!: () => void;
  writeGate = new Promise((done) => (release = done));
  act(() => actions.current.handlePasteAdjustments());
  await decoded('/c.dng');
  // Not shown with the recipe the paste is about to replace.
  expect(useEditorStore.getState().selectedImage?.isReady).toBe(false);
  await act(async () => release());
  await settle();
  expect(useEditorStore.getState().selectedImage?.isReady).toBe(true);
  expect(useEditorStore.getState().adjustments.exposure).toBe(2);
  expect(exposures()).toEqual([2, 2, 2]);
});

it('keeps the order of two pastes: the second wins on every photograph', async () => {
  const actions = await start();
  act(() => actions.current.handlePasteAdjustments());
  copied(3);
  act(() => actions.current.handlePasteAdjustments());
  await settle();
  expect(exposures()).toEqual([3, 3, 3]);
  await decoded('/c.dng');
  expect(useEditorStore.getState().adjustments.exposure).toBe(3);
  await act(() => undo());
  await settle();
  expect(exposures()).toEqual([2, 2, 2]);
  expect(useEditorStore.getState().adjustments.exposure).toBe(2);
});

it('takes the paste back from every photograph in one undo step while one still loads', async () => {
  const actions = await start();
  const before = exposures();
  act(() => actions.current.handlePasteAdjustments());
  await act(() => undo());
  await settle();
  expect(exposures()).toEqual(before);
  await decoded('/c.dng');
  expect(useEditorStore.getState().adjustments.exposure).toBe(before[2]);
  await act(() => redo());
  await settle();
  expect(exposures()).toEqual([2, 2, 2]);
  expect(useEditorStore.getState().adjustments.exposure).toBe(2);
});

it('reaches them all when another photograph is opened before the paste is written', async () => {
  const actions = await start();
  let release!: () => void;
  writeGate = new Promise((done) => (release = done));
  act(() => actions.current.handlePasteAdjustments());
  await open('/a.dng');
  await decoded('/c.dng');
  await act(async () => release());
  await settle();
  await decoded('/a.dng');
  expect(exposures()).toEqual([2, 2, 2]);
  expect(useEditorStore.getState().selectedImage).toMatchObject({ path: '/a.dng', isReady: true });
  expect(useEditorStore.getState().adjustments.exposure).toBe(2);
});

it('reaches them all when the photograph cannot be decoded, which is named', async () => {
  const actions = await start();
  act(() => actions.current.handlePasteAdjustments());
  await act(async () => decodes.get('/c.dng')!.reject(new Error('damaged file')));
  await settle();
  expect(exposures()).toEqual([2, 2, 2]);
  expect(useProcessStore.getState().imageErrors['/c.dng']).toContain('damaged file');
  expect(notify.error).toHaveBeenCalled();
});

it.each(['style', 'preset'] as const)('applies a %s to every photograph while one still loads', async (kind) => {
  const actions = await start();
  act(() => {
    void actions.current.applyAdjustmentsToPaths(
      { exposure: 1.5 },
      photos,
      kind === 'style' ? { style: { id: 'warm' } } : {}
    );
  });
  await settle();
  await decoded('/c.dng');
  expect(exposures()).toEqual([1.5, 1.5, 1.5]);
  expect(useEditorStore.getState().adjustments.exposure).toBe(1.5);
  // Reading its lens data again is no edit of its own.
  expect(useEditorStore.getState().history).toHaveLength(1);
});

it('pastes onto the single photograph still loading in Develop', async () => {
  useUIStore.setState({ activeView: 'editor' });
  useLibraryStore.setState({ multiSelectedPaths: ['/c.dng'] });
  const actions = await start();
  act(() => actions.current.handlePasteAdjustments());
  await decoded('/c.dng');
  expect(exposures()).toEqual([-0, -0.1, 2]);
  expect(useEditorStore.getState().adjustments.exposure).toBe(2);
});

it('pastes onto an edit of the photograph that is not saved yet', async () => {
  const actions = await start();
  // Its editor save still waits when the photograph loads again.
  debouncedSave('/c.dng', { ...INITIAL_ADJUSTMENTS, exposure: 1, contrast: 40 });
  act(() => actions.current.handlePasteAdjustments());
  await decoded('/c.dng');
  expect(sidecars.get('/c.dng')).toMatchObject({ exposure: 2, contrast: 40 });
  expect(useEditorStore.getState().adjustments).toMatchObject({ exposure: 2, contrast: 40 });
});

it('pastes onto an edit no save could write yet, and shows both', async () => {
  saveFails = true;
  debouncedSave('/c.dng', { ...INITIAL_ADJUSTMENTS, exposure: 1, contrast: 40 });
  await act(async () => debouncedSave.flush());
  // Loading reads the edit kept as unsaved; the paste then writes it first.
  const actions = await start();
  saveFails = false;
  act(() => actions.current.handlePasteAdjustments());
  await settle();
  expect(sidecars.get('/c.dng')).toMatchObject({ exposure: 2, contrast: 40 });
  await decoded('/c.dng');
  expect(useEditorStore.getState().adjustments).toMatchObject({ exposure: 2, contrast: 40 });
});

it('never opens a photograph selected while a paste is written with the recipe from before it', async () => {
  const actions = await start();
  await decoded('/c.dng');
  let release!: () => void;
  writeGate = new Promise((done) => (release = done));
  act(() => actions.current.handlePasteAdjustments());
  await open('/a.dng');
  await decoded('/a.dng');
  readFails = true;
  await act(async () => release());
  await settle();
  expect(sidecars.get('/a.dng')?.exposure).toBe(2);
  expect(useEditorStore.getState().selectedImage).toMatchObject({ path: '/a.dng', isReady: false });
  expect(useProcessStore.getState().imageErrors['/a.dng']).toContain('disk gone');
});

it.each(['decode', 'proxy'] as const)(
  'never opens with the recipe from before the paste when it cannot be read again (%s)',
  async (kind) => {
    const actions = await start();
    let release!: () => void;
    writeGate = new Promise((done) => (release = done));
    if (kind === 'proxy') {
      // Selected again with a stored proxy: ready to be shown before the decode.
      proxy = { width: 4000, height: 3000, isRaw: true };
      act(() => useEditorStore.setState({ selectedImage: null }));
      act(() => useEditorStore.setState({ selectedImage: loading('/c.dng') as never }));
    }
    act(() => actions.current.handlePasteAdjustments());
    await settle();
    readFails = true;
    await act(async () => release());
    if (kind === 'proxy') await vi.waitFor(() => expect(decodes.has('/c.dng')).toBe(true));
    await act(async () => new Promise((done) => setTimeout(done, kind === 'proxy' ? 450 : 0)));
    await decoded('/c.dng');
    expect(useEditorStore.getState().selectedImage?.isReady).toBe(false);
    expect(useProcessStore.getState().imageErrors['/c.dng']).toContain('disk gone');
    expect(exposures()).toEqual([2, 2, 2]);
  }
);

it('keeps the History of a photograph loading again, with the paste as its last step', async () => {
  const actions = await start();
  await decoded('/c.dng');
  act(() => updateAdjustments({ contrast: 10 }));
  act(() => debouncedSetHistory.flush());
  const edited = useEditorStore.getState().adjustments;
  sidecars.set('/c.dng', edited as unknown as Recipe);
  // As an Edit With render saved by the other program (useTauriListeners).
  act(() => {
    keepHistory();
    useEditorStore.setState({ selectedImage: loading('/c.dng') as never });
  });
  await settle();
  act(() => actions.current.handlePasteAdjustments());
  await settle();
  await decoded('/c.dng');
  const { history, historyIndex, adjustments } = useEditorStore.getState();
  expect(history.map(({ exposure, contrast }) => [exposure, contrast])).toEqual([
    [-0.2, 0],
    [-0.2, 10],
    [2, 10]
  ]);
  expect(history[historyIndex]).toBe(adjustments);
  // One step for all of them.
  await act(() => undo());
  await settle();
  expect(useEditorStore.getState().adjustments).toMatchObject({ exposure: -0.2, contrast: 10 });
  expect(sidecars.get('/a.dng')?.exposure).toBe(-0);
});

it('says nothing was pasted when nothing was written', async () => {
  const actions = await start();
  writeFailure = 'disk full';
  act(() => actions.current.handlePasteAdjustments());
  await settle();
  expect(useProcessStore.getState().isPasted).toBe(false);
});

/** Edits the open photograph and lets the save run. */
const editAndSave = async (contrast: number) => {
  act(() => updateAdjustments({ contrast }));
  debouncedSave('/c.dng', useEditorStore.getState().adjustments);
  await act(async () => debouncedSave.flush());
  await settle();
};
const savesOf = (path: string) =>
  vi
    .mocked(invoke)
    .mock.calls.filter(
      ([command, args]) =>
        command === Invokes.SaveMetadataAndUpdateThumbnail && (args as { path: string }).path === path
    );

it('shows and saves nothing outdated when only the read after the paste fails', async () => {
  const actions = await start();
  act(() => actions.current.handlePasteAdjustments());
  readFails = true;
  await settle();
  await decoded('/c.dng');
  expect(useEditorStore.getState().selectedImage?.isReady).toBe(false);
  expect(useProcessStore.getState().imageErrors['/c.dng']).toContain('disk gone');
  expect(vi.mocked(notify.error).mock.calls.filter(([message]) => String(message).includes('disk gone'))).toHaveLength(
    1
  );
  // The read before the paste gave edits, but none of them is shown: a save
  // stays refused.
  debouncedSave('/c.dng', { ...INITIAL_ADJUSTMENTS, exposure: -0.2 });
  await act(async () => debouncedSave.flush());
  expect(savesOf('/c.dng')).toHaveLength(0);
  expect(exposures()).toEqual([2, 2, 2]);
  // Selected again once it can be read: the paste, which can be edited.
  readFails = false;
  act(() => useEditorStore.setState({ selectedImage: null }));
  await open('/c.dng');
  await decoded('/c.dng');
  expect(useEditorStore.getState().adjustments.exposure).toBe(2);
  await editAndSave(30);
  expect(sidecars.get('/c.dng')).toMatchObject({ exposure: 2, contrast: 30 });
});

it('shows and saves the edits when only the read before the paste failed', async () => {
  readFails = true;
  const actions = await start();
  readFails = false;
  act(() => actions.current.handlePasteAdjustments());
  await settle();
  await decoded('/c.dng');
  expect(useEditorStore.getState().selectedImage?.isReady).toBe(true);
  expect(useEditorStore.getState().adjustments.exposure).toBe(2);
  await editAndSave(30);
  expect(sidecars.get('/c.dng')).toMatchObject({ exposure: 2, contrast: 30 });
});

it.each(['decode', 'proxy'] as const)(
  'opens a photograph without its edits, told once, when no read succeeds (%s)',
  async (kind) => {
    readFails = true;
    if (kind === 'proxy') proxy = { width: 4000, height: 3000, isRaw: true };
    let release!: () => void;
    writeGate = new Promise((done) => (release = done));
    const hook = renderHook(() => {
      useImageLoader({ current: null });
      const { handleThumbnailContextMenu } = useAppContextMenus({
        handleImageSelect: vi.fn(),
        handleBackToLibrary: vi.fn(),
        handleRenameFiles: vi.fn(),
        handleImportClick: vi.fn(),
        handleLibraryRefresh: vi.fn(),
        refreshAllFolderTrees: vi.fn(),
        refreshImageList: vi.fn(),
        executeDelete: vi.fn(),
        handleTogglePinFolder: vi.fn()
      });
      return { ...useEditorActions(), handleThumbnailContextMenu };
    });
    act(() => useEditorStore.setState({ selectedImage: loading('/c.dng') as never }));
    // The backend refuses to write it too; the others are pasted onto.
    refuses = '/c.dng';
    act(() => hook.result.current.handlePasteAdjustments());
    await settle();
    await act(async () => release());
    if (kind === 'proxy') await vi.waitFor(() => expect(decodes.has('/c.dng')).toBe(true));
    // (The decode's own read, from before the paste, is not shown either.)
    await act(async () =>
      decodes.get('/c.dng')!.resolve({
        width: 4000,
        height: 3000,
        is_raw: true,
        exif: {},
        metadata: { adjustments: { ...INITIAL_ADJUSTMENTS, exposure: -0.2 } }
      })
    );
    await settle();
    expect(useEditorStore.getState().selectedImage).toMatchObject({ isReady: true, isDecoded: true });
    expect(useEditorStore.getState().adjustments.exposure).toBe(0);
    expect(useProcessStore.getState().imageErrors['/c.dng']).toBeUndefined();
    const told = vi.mocked(notify.error).mock.calls.filter(([message]) => String(message).includes('disk gone'));
    expect(told).toHaveLength(1);
    // Read once for the opening and once after the paste, not on and on.
    const reads = vi
      .mocked(invoke)
      .mock.calls.filter(
        ([command, args]) => command === Invokes.LoadMetadata && (args as { path: string }).path === '/c.dng'
      );
    expect(reads).toHaveLength(2);
    await editAndSave(30);
    expect(savesOf('/c.dng')).toHaveLength(0);
    expect(exposures()).toEqual([2, 2, -0.2]);
  }
);

it('never says pasted when the open photograph is shown without its saved edits', async () => {
  readFails = true;
  useLibraryStore.setState({ multiSelectedPaths: ['/c.dng'] });
  const actions = await start();
  await decoded('/c.dng');
  act(() => actions.current.handlePasteAdjustments());
  await act(async () => debouncedSave.flush());
  await settle();
  expect(savesOf('/c.dng')).toHaveLength(0);
  expect(useProcessStore.getState().isPasted).toBe(false);
});

it('saves nothing when the read whose recipe is shown failed, though an earlier one gave the edits', async () => {
  // Counted as unreadable from an earlier opening; it can be read for a moment.
  readFails = true;
  await readSavedEdits('/c.dng').catch(() => undefined);
  readFails = false;
  const actions = await start();
  readFails = true;
  act(() => actions.current.handlePasteAdjustments());
  await settle();
  await decoded('/c.dng');
  expect(useEditorStore.getState().selectedImage?.isReady).toBe(true);
  expect(useEditorStore.getState().adjustments.exposure).toBe(0);
  await editAndSave(30);
  expect(savesOf('/c.dng')).toHaveLength(0);
  expect(exposures()).toEqual([2, 2, 2]);
});

it('saves the recipe that was shown against its read revision, and the next against the saved revision', async () => {
  vi.mocked(invoke).mockImplementation((async (command: string, args: Record<string, never>) => {
    const result = await backend(command, args);
    if (command === Invokes.LoadMetadata) return { ...(result as object), recipeRevision: 'opened' };
    if (command === Invokes.SaveMetadataAndUpdateThumbnail) return { recipeRevision: 'written' };
    return result;
  }) as never);
  await start();
  await decoded('/c.dng');
  await editAndSave(20);
  await editAndSave(40);
  expect(savesOf('/c.dng').map(([, args]) => (args as { recipeRevision?: string }).recipeRevision)).toEqual([
    'opened',
    'written'
  ]);
});

it('reloads the saved recipe after a conflict even on a retry of a failed editor save', async () => {
  const { flushRecipeSaves } = await import('./useEditorActions');
  const path = '/c.dng';
  await start();
  await decoded(path);
  saveFails = true;
  await editAndSave(45);
  saveFails = false;
  sidecars.set(path, { ...INITIAL_ADJUSTMENTS, exposure: 1.5, contrast: 20 });
  vi.mocked(invoke).mockImplementation((async (command: string, args: Record<string, never>) => {
    if (command === Invokes.SaveMetadataAndUpdateThumbnail)
      throw 'The saved edits changed on disk: c.dng.rrdata. Reload.';
    return backend(command, args);
  }) as never);
  await act(async () => {
    expect(await flushRecipeSaves()).toContain(path);
  });
  act(() => useEditorStore.setState({ selectedImage: null }));
  await open(path);
  await decoded(path);
  expect(useEditorStore.getState().adjustments).toMatchObject({ exposure: 1.5, contrast: 20 });
});

it.each([true, false])('counts the full selection when one file cannot take a paste (open ready %s)', async (ready) => {
  const { resetActivityBridges, startActivityBridges } = await import('../activity/bridges');
  const { resetActivityStore, useActivityStore } = await import('../store/useActivityStore');
  resetActivityStore();
  resetActivityBridges();
  const stop = startActivityBridges();
  try {
    const actions = await start();
    if (ready) await decoded('/c.dng');
    refuses = '/b.dng';
    act(() => actions.current.handlePasteAdjustments());
    await settle();
    const failures = useActivityStore.getState().entries.filter((entry) => entry.status === 'failure');
    expect(failures).toHaveLength(1);
    expect(failures[0].detail).toContain('Pasted on 2 of 3 photos');
    expect(failures[0].detail).toContain('b.dng');
    expect(useProcessStore.getState().isPasted).toBe(false);
  } finally {
    stop();
    resetActivityBridges();
    resetActivityStore();
  }
});

function runAuto(actions: Awaited<ReturnType<typeof start>>['current']) {
  actions.handleThumbnailContextMenu({ preventDefault() {}, stopPropagation() {} } as MouseEvent, '/c.dng');
  type Option = { label?: string; onClick(): void; submenu?: Option[] };
  const options = menus.showContextMenu.mock.lastCall![2] as Option[];
  const findAuto = (items: Option[]): Option | undefined => {
    for (const item of items) {
      if (item.label === 'Auto adjust photos') return item;
      const found = item.submenu && findAuto(item.submenu);
      if (found) return found;
    }
  };
  findAuto(options)!.onClick();
}

it.each([
  ['Auto', Invokes.ApplyAutoAdjustmentsToPaths, runAuto, { exposure: 1.5 }],
  ['Reset', Invokes.ResetAdjustmentsForPaths, (a) => a.handleResetAdjustments(), null],
  ['Lens', Invokes.ApplyAutoLensCorrectionToPaths, (a) => a.handleAutoLensCorrection(), { lensCorrectionMode: 'auto' }]
] as const)(
  '%s writes every selected photo and undoes them in one step while decoding',
  async (_, command, apply, expected) => {
    sidecars.set('/c.dng', null);
    const before = [...sidecars.values()];
    const actions = await start();
    act(() => apply(actions.current));
    await settle();
    expect(invoke).toHaveBeenCalledWith(command, expect.objectContaining({ paths: photos }));
    for (const path of photos) {
      if (expected) expect(sidecars.get(path)).toMatchObject(expected);
      else expect(sidecars.get(path)).toBeNull();
    }
    expect(useEditorStore.getState().selectedImage?.isReady).toBe(false);
    await act(() => undo());
    expect([...sidecars.values()]).toEqual(before);
    await decoded('/c.dng');
    expect(useEditorStore.getState().adjustments.exposure).toBe(0);
    expect(sidecars.get('/c.dng')).toBeNull();
    expect(savesOf('/c.dng')).toHaveLength(0);
  }
);

it('runs Auto then Reset in click order, even with Undo requested before either finishes', async () => {
  const actions = await start();
  let release!: () => void;
  writeGate = new Promise((done) => (release = done));
  act(() => {
    runAuto(actions.current);
    actions.current.handleResetAdjustments();
  });
  await settle();
  expect(invoke).toHaveBeenCalledWith(Invokes.ApplyAutoAdjustmentsToPaths, expect.anything());
  expect(vi.mocked(invoke).mock.calls.some(([command]) => command === Invokes.ResetAdjustmentsForPaths)).toBe(false);
  await act(async () => {
    const restored = undo();
    release();
    await restored;
  });
  expect(exposures()).toEqual([1.5, 1.5, 1.5]);
  await decoded('/c.dng');
  expect(useEditorStore.getState().adjustments.exposure).toBe(1.5);
});

it('keeps a never-edited loading photo without a recipe after paste and undo', async () => {
  sidecars.set('/c.dng', null);
  const actions = await start();
  act(() => actions.current.handlePasteAdjustments());
  await settle();
  expect(sidecars.get('/c.dng')?.exposure).toBe(2);
  await act(() => undo());
  await decoded('/c.dng');
  expect(sidecars.get('/c.dng')).toBeNull();
  expect(savesOf('/c.dng')).toHaveLength(0);
});

it('reports the photo Auto could not read and undoes only the writes that succeeded', async () => {
  const log = vi.spyOn(console, 'error').mockImplementation(() => {});
  refuses = '/b.dng';
  const before = [...sidecars.values()];
  const actions = await start();
  act(() => runAuto(actions.current));
  await settle();
  expect(exposures()).toEqual([1.5, -0.1, 1.5]);
  expect(log).toHaveBeenCalledWith('Failed to apply auto adjustments:', expect.objectContaining({ failed: [refuses] }));
  await act(() => undo());
  expect([...sidecars.values()]).toEqual(before);
  log.mockRestore();
});

it('undo of Reset restores an edit whose earlier save failed on the open photo', async () => {
  const log = vi.spyOn(console, 'error').mockImplementation(() => {});
  const actions = await start();
  await decoded('/c.dng');
  saveFails = true;
  await editAndSave(30);
  saveFails = false;
  act(() => actions.current.handleResetAdjustments());
  await settle();
  expect(sidecars.get('/c.dng')).toBeNull();
  await act(() => undo());
  expect(sidecars.get('/c.dng')).toMatchObject({ exposure: -0.2, contrast: 30 });
  expect(useEditorStore.getState().adjustments).toMatchObject({ exposure: -0.2, contrast: 30 });
  log.mockRestore();
});
