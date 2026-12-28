// @vitest-environment jsdom
import '../i18n';
import { act, cleanup, renderHook } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { Invokes } from '../components/ui/AppProperties';
import { useCopySettingsDialog } from '../components/studio/CopySettingsDialog';
import { Mask, SubMaskMode } from '../components/panel/right/Masks';
import { useEditorStore } from '../store/useEditorStore';
import { useUIStore } from '../store/useUIStore';
import { useLibraryStore } from '../store/useLibraryStore';
import {
  initialAdjustmentsFor,
  INITIAL_MASK_ADJUSTMENTS,
  MASK_VERSION,
  withPresetVersions,
  type Adjustments
} from '../utils/adjustments';
import { catalogAction, redo, undo, useCatalogUndoStore } from '../utils/appUndo';
import { shapeFrame } from '../utils/maskGeometry';
import { editorRecipe } from '../utils/neverEdited';
import { clearSavedEdits, expectedRecipe, rememberRevision, unreadableEdits } from '../utils/unreadableEdits';
import { expressPastedSettings } from '../utils/pastedVersions';
import { newEditResponses, pasteInto, SETTINGS_GROUPS, RESPONSE_KEYS } from '../utils/settingsClipboard';
import versions from '../../crates/engine/tests/fixtures/version-keys.json';
import {
  debouncedSave,
  debouncedSetHistory,
  flushRecipeSaves,
  rememberOpenedRecipe,
  recipeWrite,
  updateAdjustments,
  useEditorActions
} from './useEditorActions';
import { createRelightLight } from '../utils/relight';
import { editAllNotSaved, tryEditAllAgain, useEditAllSelected } from './useEditAllSelected';
import { collectPresetAdjustments } from './usePresets';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('../activity/notify', () => ({
  notify: { error: vi.fn(), dismiss: vi.fn(), info: vi.fn(), warning: vi.fn(), isActive: vi.fn(), update: vi.fn() }
}));

const source = '/source.dng';
const targets = ['/first.dng', '/second.dng'];
const selection = [source, ...targets];
const width = 4000;
const height = 3000;
const defaults = initialAdjustmentsFor(true);
const edited = { ...defaults, exposure: 0.2, shadows: 10, aspectRatio: width / height };
const aspectRatio = 1;
const mask: NonNullable<Adjustments['masks']>[number] = {
  id: 'layer',
  name: 'Radial light',
  invert: false,
  opacity: 100,
  visible: true,
  maskVersion: MASK_VERSION,
  adjustments: { ...INITIAL_MASK_ADJUSTMENTS, exposure: 0.5 },
  subMasks: [
    {
      id: 'radial',
      type: Mask.Radial,
      mode: SubMaskMode.Additive,
      visible: true,
      invert: false,
      opacity: 100,
      parameters: {
        centerX: 1200,
        centerY: 1250,
        radiusX: 250,
        radiusY: 150,
        rotation: 0,
        frame: shapeFrame(edited, width, height)!
      }
    }
  ]
};

const cases = [
  { name: 'tone', group: 'exposure', patch: { exposure: 0.8 } },
  { name: 'colour', group: 'presence', patch: { saturation: 22 } },
  {
    name: 'crop',
    group: 'cropAspectRatio',
    patch: { crop: { unit: 'px', x: 500, y: 200, width: 2000, height: 2000 }, aspectRatio }
  },
  { name: 'lens', group: 'lensCorrection', patch: { lensDistortionAmount: 40 } },
  {
    name: 'noise reduction',
    group: 'noiseReduction',
    patch: { lumaNoiseReduction: 32, colorNoiseReduction: 37 },
    responses: true
  },
  { name: 'drawn mask', patch: { masks: [mask] } },
  { name: 'reset to default', group: 'exposure', patch: { exposure: 0 } }
] satisfies { name: string; group?: string; patch: Partial<Adjustments>; responses?: boolean }[];

type Recipe = Partial<Adjustments> | null;
type Paste = {
  source: string;
  replaceLayers?: boolean;
  asChosen?: boolean;
  newEdit?: ReturnType<typeof newEditResponses>;
};
type Request = {
  path: string;
  paths: string[];
  adjustments: Partial<Adjustments>;
  changes: { path: string; adjustments: Recipe; recipeRevision?: string }[];
  paste?: Paste;
};

const rawVersions = versions.photo.filter(({ newEdit }) => newEdit === 'all' || newEdit === 'raw');
const newRawRecipe = {
  ...Object.fromEntries(rawVersions.map(({ key, current }) => [key, current])),
  lumaNoiseReduction: 5
};

let stored: Map<string, Recipe>;
const wire = <T>(value: T): T => JSON.parse(JSON.stringify(value));

function write(path: string, after: Recipe) {
  expect(stored.has(path), path).toBe(true);
  const before = stored.get(path)!;
  stored.set(path, wire(after));
  return { path, before, after };
}

function open(path: string, saved: Recipe, paths: string[]) {
  const shown = editorRecipe(saved, true, width, height, null);
  rememberOpenedRecipe(path, { saved, shown, camera: null, width, height });
  useEditorStore.setState({
    selectedImage: { path, isReady: true, isRaw: true, width, height, exif: {}, thumbnailUrl: '' },
    adjustments: shown,
    history: [shown],
    historyIndex: 0,
    historyPending: false
  });
  useLibraryStore.setState({ libraryActivePath: path, multiSelectedPaths: paths });
}

async function saveOpen(path: string) {
  // As in recipeWorkflow, drive the editor save explicitly at the IPC seam.
  debouncedSave(path, useEditorStore.getState().adjustments);
  expect(await flushRecipeSaves()).toEqual([]);
}

beforeEach(() => {
  vi.useFakeTimers();
  stored = new Map();
  useUIStore.setState({ activeView: 'editor' });
  useCatalogUndoStore.setState({ past: [], future: [] });
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    const { path, paths, adjustments, changes, paste } = wire(args ?? {}) as Request;
    switch (command) {
      case Invokes.SaveMetadataAndUpdateThumbnail:
        write(path, adjustments);
        return null;
      case Invokes.LoadMetadata:
        return { adjustments: stored.get(path) ?? null, exif: {} };
      case Invokes.ReplaceRecipes:
        return { changes: changes.map(({ path, adjustments }) => write(path, adjustments)) };
      case Invokes.ApplyAdjustmentsToPaths:
        return {
          changes: paths.map((path) => {
            const before = stored.get(path)!;
            // The batch command merges in Rust. Use the open editor's
            // counterparts to model the response, including sparse JSON.
            const base = before ?? { ...paste?.newEdit?.raw, ...newRawRecipe };
            const incoming = paste?.asChosen
              ? adjustments
              : expressPastedSettings(adjustments, {
                  recipe: base,
                  isNew: before === null,
                  isRaw: true,
                  replaceLayers: paste?.replaceLayers ?? false
                });
            const merged = pasteInto(before as Adjustments | null, incoming, {
              samePhoto: false,
              replaceLayers: paste?.replaceLayers ?? false,
              newEdit: before === null ? base : undefined,
              keepNulls: !paste
            });
            expect(merged).not.toBeNull();
            return write(path, merged);
          })
        };
      default:
        return null;
    }
  });
});

afterEach(() => {
  cleanup();
  debouncedSave.cancel();
  debouncedSetHistory.cancel();
  useCopySettingsDialog.getState().close();
  vi.clearAllTimers();
  vi.useRealTimers();
  vi.clearAllMocks();
});

// Expected differences for this matrix:
// - A picker transports crop only when selected, and a preset only when
//   saved with geometry. This matrix opts in to both.
// - A tool preset omits values at their default, preserving the target's own.
// - The single editor writes a full recipe and frame size; the batch has a
//   sparse recipe. All photos here have the same size. Check the effective
//   recipe after loading and version presence on the raw JSON separately.
// - Edit All replaces the target's mask stack; paste, sync and presets add
//   layers. The matrix gives both ways an empty initial stack.
function compare(actual: Recipe, expected: Recipe) {
  expect(actual).not.toBeNull();
  const { frameSize, ...shown } = editorRecipe(actual, true, width, height, null);
  const { frameSize: editorSize, ...reference } = editorRecipe(expected, true, width, height, null);
  if (frameSize) expect(frameSize).toEqual(editorSize ?? { width, height });
  expect(shown).toEqual(reference);
  for (const { key } of rawVersions) {
    expect(actual, key).toHaveProperty(key, (expected as Record<string, unknown>)[key]);
  }
}

for (const { name, group, patch, responses } of cases) {
  for (const [state, before] of [
    ['edited', edited],
    ['unopened RAW', null]
  ] as const) {
    it(`${name} on ${state}: open edit, paste, preset, sync, Edit All and batch undo`, async () => {
      const { result } = renderHook(useEditorActions);
      const choose = () => {
        const keys = group ? SETTINGS_GROUPS.find(({ label }) => label.endsWith(`.${group}`))!.keys : ['masks'];
        const request = useCopySettingsDialog.getState().request!;
        request.onChoose({
          keys: responses ? [...keys, ...RESPONSE_KEYS] : keys,
          layerIds: patch.masks?.map(({ id }) => id) ?? []
        });
        useCopySettingsDialog.getState().close();
      };
      const start = () => {
        stored = new Map(targets.map((path) => [path, wire(before)]));
        useCatalogUndoStore.setState({ past: [], future: [] });
      };

      start();
      act(() => {
        open(targets[0], before, [targets[0]]);
        // A previously unopened RAW is already at 0. Move the slider
        // first, then reset it before the editor's first save.
        if (name === 'reset to default' && before === null) updateAdjustments({ exposure: 0.2 });
        updateAdjustments(patch);
      });
      await act(() => saveOpen(targets[0]));
      const expected = stored.get(targets[0])!;
      expect(expected).toMatchObject(patch);

      for (const way of ['paste', 'preset', 'sync', 'Edit All'] as const) {
        start();
        // The same original values in all selected tool groups; Edit All's
        // primary needs a moved slider for an actual reset gesture.
        const sourceBefore = name === 'reset to default' ? { ...defaults, exposure: 0.2 } : null;
        stored.set(source, sourceBefore);
        act(() => open(source, sourceBefore, selection));
        const editAll = renderHook(() => useEditAllSelected(way === 'Edit All', selection));
        await act(async () => {
          updateAdjustments(patch);
          if (way === 'paste') {
            await result.current.handleCopyAdjustments(source);
            choose();
            result.current.handlePasteAdjustments(targets);
          } else if (way === 'preset') {
            const current = useEditorStore.getState().adjustments;
            // Save the moved values from the edited photo with their versions.
            // The tool preset creator omits settings at their default.
            const preset = collectPresetAdjustments(current, defaults, {
              includeMasks: true,
              includeCropTransform: true,
              presetType: 'tool',
              isRaw: true
            });
            expect(await result.current.applyAdjustmentsToPaths(withPresetVersions(preset), targets)).toEqual([]);
          } else if (way === 'sync') {
            await result.current.handleSyncSettings();
            choose();
          }
          expect(await flushRecipeSaves()).toEqual([]);
        });
        editAll.unmount();
        for (const path of targets) {
          const actual = stored.get(path)!;
          try {
            if (name === 'reset to default' && way === 'preset') {
              compare(actual, { ...expected, exposure: before?.exposure ?? defaults.exposure });
            } else {
              expect(actual).toMatchObject(patch);
              compare(actual, expected);
            }
          } catch (error) {
            throw new Error(`${way} on ${path}`, { cause: error });
          }
        }

        expect(useCatalogUndoStore.getState().past).toHaveLength(1);
        await act(() => undo());
        for (const path of targets) expect(stored.get(path)).toStrictEqual(before);
      }
    });
  }
}

it('Edit All restores each exposure and absent recipe, then redoes the same selection', async () => {
  stored.set(source, edited);
  const before = { ...edited, exposure: -0.4 };
  stored.set(targets[0], before);
  stored.set(targets[1], null);
  act(() => open(source, edited, selection));
  renderHook(() => useEditAllSelected(true, selection));
  await act(async () => {
    updateAdjustments({ exposure: 0.8 });
    debouncedSetHistory.flush();
    expect(await flushRecipeSaves()).toEqual([]);
  });
  for (const path of targets) expect(stored.get(path)).toMatchObject({ exposure: 0.8 });

  await act(async () => {
    await undo();
    expect(await flushRecipeSaves()).toEqual([]);
  });
  expect(useEditorStore.getState().adjustments.exposure).toBe(edited.exposure);
  expect(stored.get(targets[0])).toStrictEqual(before);
  expect(stored.get(targets[1])).toBeNull();
  await act(() => redo());
  for (const path of selection) expect(stored.get(path)).toMatchObject({ exposure: 0.8 });
});

async function firstPaste() {
  const { result } = renderHook(useEditorActions);
  stored.set(source, edited);
  stored.set(targets[0], null);
  stored.set(targets[1], null);
  await act(async () => {
    open(source, edited, [source]);
    await result.current.handleCopyAdjustments(source);
    useCopySettingsDialog.getState().request!.onChoose({ keys: ['exposure'], layerIds: [] });
    useCopySettingsDialog.getState().close();
    open(targets[0], null, targets);
    result.current.handlePasteAdjustments();
    await saveOpen(targets[0]);
  });
}

it('the first open paste keeps the same camera versions as a closed paste', async () => {
  await firstPaste();
  compare(stored.get(targets[0])!, stored.get(targets[1])!);
});

it('undo of the first paste restores no recipe after switching photos', async () => {
  await firstPaste();
  // Switch away before Undo, so it restores both recipes from the batch.
  act(() => open(source, edited, [source]));
  await act(() => undo());
  expect(stored.get(targets[1])).toBeNull();
  expect(stored.get(targets[0])).toBeNull();
});

it('travels two Edit All steps with masks after changing the selection and opening a target', async () => {
  const before = { ...edited, masks: [mask] };
  stored.set(source, null);
  stored.set(targets[0], before);
  stored.set(targets[1], null);
  act(() => open(source, null, selection));
  const hook = renderHook((paths) => useEditAllSelected(true, paths), { initialProps: selection });
  await act(async () => {
    updateAdjustments({ masks: [{ ...mask, id: 'replacement' }] });
    debouncedSetHistory.flush();
    await saveOpen(source);
  });
  const first = new Map(stored);
  expect(first.get(targets[0])?.masks).toHaveLength(1);
  expect(first.get(targets[0])?.masks).not.toEqual(before.masks);
  await act(async () => {
    updateAdjustments({ exposure: 0.7 });
    await saveOpen(source);
  });
  const second = new Map(stored);
  hook.rerender([targets[0], '/other.dng']);
  act(() => open(targets[0], stored.get(targets[0])!, [targets[0], '/other.dng']));
  await act(() => undo());
  expect(stored).toEqual(first);
  await act(() => undo());
  expect(stored.get(source)).toBeNull();
  expect(stored.get(targets[0])).toStrictEqual(before);
  expect(stored.get(targets[1])).toBeNull();
  await act(() => redo());
  await act(() => redo());
  await act(async () => {
    expect(await flushRecipeSaves()).toEqual([]);
  });
  expect(stored).toEqual(second);
});

it('waits for a pending Edit All write and undoes only the targets it wrote', async () => {
  for (const path of selection) stored.set(path, null);
  act(() => open(source, null, selection));
  renderHook(() => useEditAllSelected(true, selection));
  const original = vi.mocked(invoke).getMockImplementation()!;
  let release!: () => void;
  const pending = new Promise<void>((resolve) => {
    release = resolve;
  });
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command !== Invokes.ApplyAdjustmentsToPaths) return original(command, args);
    await pending;
    return { changes: [write(targets[0], { exposure: 0.8 })], failure: { message: 'offline', failed: [targets[1]] } };
  });
  await act(async () => {
    updateAdjustments({ exposure: 0.8 });
    const travelling = undo();
    expect(useCatalogUndoStore.getState().busy).toBe(true);
    release();
    await travelling;
    expect(await flushRecipeSaves()).toEqual([]);
  });
  const restores = vi.mocked(invoke).mock.calls.filter(([command]) => command === Invokes.ReplaceRecipes);
  expect(restores).toHaveLength(1);
  expect((restores[0][1] as Request).changes.map(({ path }) => path).sort()).toEqual([targets[0], source]);
  for (const path of selection) expect(stored.get(path)).toBeNull();
});

it('keeps a paste over Edit All as its own step while Edit All stays on', async () => {
  for (const path of selection) stored.set(path, null);
  act(() => open(source, null, selection));
  renderHook(() => useEditAllSelected(true, selection));
  const { result } = renderHook(useEditorActions);
  await act(async () => {
    updateAdjustments({ exposure: 0.8 });
    await saveOpen(source);
    await result.current.applyAdjustmentsToPaths({ exposure: 0.1 }, selection, { pasteFrom: '/clipboard.dng' });
    await saveOpen(source);
  });
  expect(useCatalogUndoStore.getState().past).toHaveLength(2);
  await act(() => undo());
  for (const path of selection) expect(stored.get(path)?.exposure).toBe(0.8);
  await act(() => undo());
  for (const path of selection) expect(stored.get(path)).toBeNull();
});

it('writes one batch for a drag even if it pauses while held', async () => {
  for (const path of selection) stored.set(path, null);
  act(() => open(source, null, selection));
  renderHook(() => useEditAllSelected(true, selection));
  await act(async () => {
    useEditorStore.setState({ isSliderDragging: true });
    updateAdjustments({ exposure: 0.4 });
    await vi.advanceTimersByTimeAsync(900);
    updateAdjustments({ exposure: 0.7 });
    useEditorStore.setState({ isSliderDragging: false });
    await vi.advanceTimersByTimeAsync(600);
    expect(await flushRecipeSaves()).toEqual([]);
  });
  expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === Invokes.ApplyAdjustmentsToPaths)).toHaveLength(
    1
  );
  expect(useCatalogUndoStore.getState().past).toHaveLength(1);
  await act(() => undo());
  for (const path of selection) expect(stored.get(path)).toBeNull();
});

function startGroup(enabled = true, paths = selection) {
  stored.set(source, edited);
  stored.set(targets[0], { ...edited, exposure: -0.4 });
  stored.set(targets[1], null);
  act(() => open(source, edited, selection));
  renderHook(() => useEditAllSelected(enabled, paths));
  return new Map(stored);
}

it.each(['context reset', 'paused Relight'])('links a direct History push for %s to one batch', async (gesture) => {
  const before = startGroup();
  await act(async () => {
    const editor = useEditorStore.getState();
    if (gesture === 'context reset') {
      editor.pushHistory(defaults);
      editor.setEditor({ adjustments: defaults });
    } else {
      const light = createRelightLight();
      editor.setEditor({ isSliderDragging: true });
      editor.setEditor({ adjustments: { ...edited, relightLights: [light] } });
      await vi.advanceTimersByTimeAsync(900);
      editor.setEditor({ adjustments: { ...edited, relightLights: [{ ...light, x: 0.2 }] } });
      debouncedSetHistory.cancel();
      editor.pushHistory(useEditorStore.getState().adjustments);
      editor.setEditor({ isSliderDragging: false });
    }
    await saveOpen(source);
  });
  expect(useCatalogUndoStore.getState().past).toHaveLength(1);
  expect(stored.get(targets[1])).not.toBeNull();
  await act(() => undo());
  expect(stored).toEqual(before);
  expect(useEditorStore.getState().historyIndex).toBe(0);
});

it.each([true, false])('clicks back and forward across two steps with Edit All %s', async (enabled) => {
  const before = startGroup(enabled);
  await act(async () => {
    for (const exposure of [0.4, 0.8]) {
      updateAdjustments({ exposure });
      debouncedSetHistory.flush();
      await saveOpen(source);
    }
  });
  const after = new Map(stored);
  for (const index of [0, 2, 0, 2]) {
    await act(async () => {
      await useEditorStore.getState().goToHistoryIndex(index);
    });
    expect(useEditorStore.getState().historyIndex).toBe(index);
    for (const path of targets) expect(stored.get(path)).toEqual((index ? after : before).get(path));
  }
});

function failOnce(command: string, failed: string) {
  const original = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (name, args) => {
    if (name !== command) return original(name, args);
    vi.mocked(invoke).mockImplementation(original);
    const { paths, changes } = args as Request;
    const result = (await original(name, {
      ...args,
      paths: paths?.filter((path) => path !== failed),
      changes: changes?.filter(({ path }) => path !== failed)
    })) as object;
    return { ...result, failure: { message: 'offline', failed: [failed] } };
  });
}

it('retry completes the original step without losing redo', async () => {
  const paths = [...selection];
  const before = startGroup(true, paths);
  await act(async () => {
    failOnce(Invokes.ApplyAdjustmentsToPaths, targets[1]);
    updateAdjustments({ exposure: 0.8 });
    debouncedSetHistory.flush();
    expect(await flushRecipeSaves()).toEqual([targets[1]]);
    paths.pop();
    updateAdjustments({ contrast: 10 });
    debouncedSetHistory.flush();
    await undo();
    await tryEditAllAgain();
  });
  expect(stored.get(targets[1])?.exposure).toBe(0.8);
  expect(useCatalogUndoStore.getState().future).toHaveLength(1);
  expect(useCatalogUndoStore.getState().past).toHaveLength(1);
  await act(() => undo());
  expect(stored).toEqual(before);
  await act(() => redo());
  expect(stored.get(targets[1])?.exposure).toBe(0.8);
});

it('undo forgets a failed write even without an editor order', async () => {
  const before = startGroup();
  await act(async () => {
    failOnce(Invokes.ApplyAdjustmentsToPaths, targets[1]);
    useEditorStore.setState({ adjustments: { ...edited, exposure: 0.8 } });
    await vi.advanceTimersByTimeAsync(500);
    expect(editAllNotSaved()).toEqual([targets[1]]);
    await undo();
    await tryEditAllAgain();
  });
  expect(editAllNotSaved()).toEqual([]);
  expect(stored).toEqual(before);
});

it('retries a target opened meanwhile without creating a second step', async () => {
  const before = startGroup();
  await act(async () => {
    failOnce(Invokes.ApplyAdjustmentsToPaths, targets[1]);
    updateAdjustments({ exposure: 0.8 });
    debouncedSetHistory.flush();
    expect(await flushRecipeSaves()).toEqual([targets[1]]);
    open(targets[1], null, [targets[1]]);
    await tryEditAllAgain();
  });
  expect(useEditorStore.getState().adjustments.exposure).toBe(0.8);
  expect(useCatalogUndoStore.getState().past).toHaveLength(1);
  await act(() => undo());
  expect(stored).toEqual(before);
});

it('keeps the open recipe visible after a failed restore until Undo succeeds', async () => {
  const before = startGroup();
  await act(async () => {
    updateAdjustments({ exposure: 0.8 });
    await saveOpen(source);
    failOnce(Invokes.ReplaceRecipes, source);
    await undo();
  });
  expect(useEditorStore.getState().adjustments.exposure).toBe(stored.get(source)?.exposure);
  await act(async () => {
    expect(await flushRecipeSaves()).toEqual([]);
    expect(stored.get(source)?.exposure).toBe(0.8);
    await undo();
  });
  expect(stored).toEqual(before);
  expect(useEditorStore.getState().historyIndex).toBe(0);
  await act(async () => {
    failOnce(Invokes.ReplaceRecipes, source);
    await redo();
  });
  expect(useEditorStore.getState().historyIndex).toBe(0);
  expect(stored.get(source)).toEqual(edited);
  await act(() => redo());
  expect(useEditorStore.getState().historyIndex).toBe(1);
  expect(stored.get(source)?.exposure).toBe(0.8);
});

it('a History click stops before a rating between two Edit All entries', async () => {
  startGroup();
  await act(async () => {
    updateAdjustments({ exposure: 0.4 });
    await saveOpen(source);
    await catalogAction('rating', async () => [
      { path: source, before: { kind: 'rating', value: 0 }, after: { kind: 'rating', value: 4 } }
    ]);
    updateAdjustments({ exposure: 0.8 });
    await saveOpen(source);
    await useEditorStore.getState().goToHistoryIndex(0);
  });
  expect(invoke).not.toHaveBeenCalledWith('restore_culling', expect.anything());
  expect(useCatalogUndoStore.getState().past.at(-1)?.action).toBe('rating');
  expect(useEditorStore.getState().historyIndex).toBe(1);
  for (const path of selection) expect(stored.get(path)?.exposure).toBe(0.4);
});

// Two closed targets. The native writer rejects a stale expectation even
// if the previous command did not return the new revision.
it.each(['paste', 'sync', 'style', 'preset', 'lens', 'reset', 'auto', 'recipeValues', 'faceRetouch', 'sourceGeometry'])(
  '%s after paste allows undo, redo and a Develop save after opening the photo',
  async (way) => {
    clearSavedEdits();
    const { result } = renderHook(useEditorActions);
    const disk = new Map<string, string>();
    const stale: string[] = [];
    const changed = (path: string, after: Recipe) => {
      disk.set(path, String(Number(disk.get(path) ?? 0) + 1));
      return write(path, after);
    };
    const check = (path: string, revision?: string) => {
      if (revision && revision !== disk.get(path)) stale.push(path);
    };
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      const request = wire(args ?? {}) as Request & { recipeRevision?: string };
      const { path, paths, adjustments, changes } = request;
      if (command === Invokes.LoadMetadata) return { adjustments: stored.get(path), recipeRevision: disk.get(path) };
      if (command === Invokes.SaveMetadataAndUpdateThumbnail) {
        check(path, request.recipeRevision);
        changed(path, adjustments);
        return { recipeRevision: disk.get(path) };
      }
      if (command === Invokes.ReplaceRecipes) {
        for (const c of changes) check(c.path, c.recipeRevision);
        if (stale.length) return { changes: [], failure: { message: 'saved edits changed on disk', failed: stale } };
        const restored = changes.map((c) => changed(c.path, c.adjustments));
        return { changes: restored, revisions: Object.fromEntries(disk) };
      }
      if (command === Invokes.ApplyAutoAdjustmentsToPaths) {
        paths.forEach((p) => changed(p, { exposure: 1.4 }));
        return Object.fromEntries(disk);
      }
      if (paths) {
        const applied = paths.map((p) =>
          changed(p, command === Invokes.ResetAdjustmentsForPaths ? null : { ...adjustments, contrast: 10 })
        );
        return { changes: applied, revisions: Object.fromEntries(disk) };
      }
      return null;
    });
    act(() => {
      stored.set(source, edited);
      for (const p of targets) stored.set(p, edited);
      open(source, edited, targets);
      useUIStore.setState({ activeView: 'library' });
    });
    await act(async () => {
      await result.current.applyAdjustmentsToPaths({ exposure: 0.4 }, targets, { pasteFrom: source });
      for (const p of targets) expect(expectedRecipe(p)).toEqual({ recipeRevision: disk.get(p) });
      if (way === 'lens') result.current.handleAutoLensCorrection(targets);
      else if (way === 'reset') result.current.handleResetAdjustments(targets);
      else if (['paste', 'sync', 'style', 'preset'].includes(way)) {
        await result.current.applyAdjustmentsToPaths({ exposure: 0.8 }, targets, {
          pasteFrom: way === 'paste' || way === 'sync' ? source : null,
          replaceLayers: way === 'sync',
          style: way === 'style' ? { id: 'look' } : null
        });
      } else {
        await recipeWrite(
          targets,
          async () => {
            if (way === 'auto') {
              const revisions = await invoke<Record<string, string>>(Invokes.ApplyAutoAdjustmentsToPaths, {
                paths: targets
              });
              return { failed: [] as string[], revisions };
            }
            targets.forEach((p) => changed(p, { exposure: 1.2 }));
            return { failed: [] as string[] };
          },
          { kind: way, failedOf: ({ failed }) => failed, batch: way === 'auto' || way === 'faceRetouch' }
        );
      }
      await flushRecipeSaves();
    });
    for (const p of targets) {
      expect(disk.get(p)).toBe('2');
      if (way === 'auto') expect(expectedRecipe(p)).toEqual({ recipeRevision: '2' });
    }
    await act(() => undo());
    expect(stale).toEqual([]);
    for (const p of targets) {
      expect(unreadableEdits(p)).toBeUndefined();
      expect(disk.get(p)).toBe('3');
    }
    await act(() => redo());
    for (const p of targets) {
      expect(disk.get(p)).toBe('4');
      await act(async () => {
        const metadata = await invoke<{ recipeRevision: string; adjustments: Recipe }>(Invokes.LoadMetadata, {
          path: p
        });
        rememberRevision(p, metadata.recipeRevision);
        open(p, metadata.adjustments, [p]);
        updateAdjustments({ exposure: 1.9 });
        await saveOpen(p);
      });
      expect(stored.get(p)?.exposure).toBe(1.9);
    }
    expect(stale).toEqual([]);
    clearSavedEdits();
  }
);

it.each([true, false])('invalidates only written recipes on a partial batch (rejected %s)', async (reject) => {
  clearSavedEdits();
  targets.forEach((path) => rememberRevision(path, 'before'));
  const failure = { failed: [targets[1]], message: 'file missing' };
  const writing = recipeWrite(
    targets,
    async () => {
      if (reject) throw failure;
      return failure;
    },
    { kind: 'partial', failedOf: (answer) => answer.failed }
  );
  if (reject) await expect(writing).rejects.toEqual(failure);
  else await writing;
  expect(expectedRecipe(targets[0])).toEqual({});
  expect(expectedRecipe(targets[1])).toEqual({ recipeRevision: 'before' });
  clearSavedEdits();
});
