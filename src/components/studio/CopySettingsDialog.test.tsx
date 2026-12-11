import '../../i18n';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, renderHook, screen } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import { CopySettingsDialogHost } from './CopySettingsDialog';
import { updateAdjustments, useEditorActions } from '../../hooks/useEditorActions';
import { registerSliderDraftRenderer } from '../../utils/sliderDraft';
import { useEditorStore } from '../../store/useEditorStore';
import { useLibraryStore } from '../../store/useLibraryStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { INITIAL_ADJUSTMENTS, INITIAL_MASK_CONTAINER, PasteMode, type Adjustments } from '../../utils/adjustments';
import { Invokes, type AppSettings } from '../ui/AppProperties';
import { undo, useCatalogUndoStore } from '../../utils/appUndo';
import { useUIStore } from '../../store/useUIStore';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('../../activity/notify', () => ({ notify: { error: vi.fn() } }));

const sky = {
  ...structuredClone(INITIAL_MASK_CONTAINER),
  id: 'sky',
  name: 'Sky',
  subMasks: [
    {
      id: 'sky-c',
      type: 'ai-sky',
      visible: true,
      invert: false,
      opacity: 100,
      mode: 'additive',
      parameters: { maskDataBase64: 'data:a' }
    }
  ]
};
const dodge = { ...structuredClone(INITIAL_MASK_CONTAINER), id: 'dodge', name: 'Dodge', subMasks: [] };
const source: Adjustments = {
  ...structuredClone(INITIAL_ADJUSTMENTS),
  exposure: 1,
  contrast: 20,
  vignetteAmount: -30,
  masks: [sky, dodge]
} as unknown as Adjustments;
const photo = (path: string) => ({
  path,
  isReady: true,
  isRaw: true,
  width: 6000,
  height: 4000,
  exif: {},
  thumbnailUrl: ''
});
const applied = () =>
  vi
    .mocked(invoke)
    .mock.calls.filter(([name]) => name === Invokes.ApplyAdjustmentsToPaths)
    .map(
      ([, args]) =>
        args as {
          paths: string[];
          adjustments: Partial<Adjustments>;
          paste?: { source: string; replaceLayers: boolean };
        }
    );

beforeEach(() => {
  vi.mocked(invoke).mockImplementation(async (name: string) => {
    if (name === Invokes.LoadMetadata)
      return { adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), exposure: -1, clarity: 15 } };
    return undefined;
  });
  useEditorStore.setState({
    ...useEditorStore.getInitialState(),
    selectedImage: photo('/s/A.ARW') as never,
    adjustments: structuredClone(source)
  });
  useLibraryStore.setState({ multiSelectedPaths: ['/s/A.ARW'], libraryActivePath: '/s/A.ARW' });
  const handleSettingsChange = vi.fn(async (settings: AppSettings) =>
    useSettingsStore.setState({ appSettings: settings })
  );
  useSettingsStore.setState({
    appSettings: {
      copyPasteSettings: {
        mode: PasteMode.Merge,
        includedAdjustments: ['exposure', 'contrast', 'brightness'],
        knownAdjustments: []
      }
    } as unknown as AppSettings,
    handleSettingsChange
  });
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

it('copies exactly the chosen tools and layers and remembers the choice', async () => {
  render(<CopySettingsDialogHost />);
  const { result } = renderHook(useEditorActions);
  await act(() => result.current.handleCopyAdjustments());
  expect(screen.getByRole('dialog', { name: 'Copy adjustments' })).toBeTruthy();
  expect(screen.getByRole('checkbox', { name: 'Light effects' })).toBeTruthy();
  const clarity = screen.getByRole('checkbox', { name: 'Presence: clarity, structure & dehaze' });
  expect(clarity.closest('fieldset')?.querySelector('legend')?.textContent).toContain('Light');
  expect(screen.getByText(/copy this photo.s processing versions/i)).toBeTruthy();
  // Remembered: the group holding exposure; layers were not chosen.
  expect((screen.getByRole('checkbox', { name: /^Exposure(?:•)?$/ }) as HTMLInputElement).checked).toBe(true);
  expect(
    (screen.getByRole('checkbox', { name: 'Sky AI selections are detected on each photo' }) as HTMLInputElement).checked
  ).toBe(false);
  // Capture One's "adjusted tools": those this photo changed, all layers.
  fireEvent.click(screen.getByRole('button', { name: 'Changed' }));
  expect((screen.getByRole('checkbox', { name: /^Dynamic range/ }) as HTMLInputElement).checked).toBe(false);
  expect((screen.getByRole('checkbox', { name: /^Grain/ }) as HTMLInputElement).checked).toBe(false);
  fireEvent.click(screen.getByRole('checkbox', { name: 'Dodge' }));
  fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
  expect(screen.queryByRole('dialog')).toBeNull();
  const { copiedAdjustments, copiedFrom } = useEditorStore.getState();
  expect(copiedFrom).toBe('/s/A.ARW');
  expect(copiedAdjustments).toMatchObject({ exposure: 1, contrast: 20, vignetteAmount: -30 });
  expect('clarity' in copiedAdjustments!).toBe(false);
  expect(copiedAdjustments!.masks!.map((layer) => layer.id)).toEqual(['sky']);
  const remembered = useSettingsStore.getState().appSettings!.copyPasteSettings!.includedAdjustments;
  expect(remembered).toContain('contrast');
  expect(remembered).toContain('masks');
  // Processing versions are off unless chosen: none on the clipboard.
  expect('toneVersion' in copiedAdjustments!).toBe(false);

  // Paste: onto the selection, from that photograph (layers join theirs).
  useEditorStore.setState({
    selectedImage: photo('/s/B.ARW') as never,
    adjustments: structuredClone(INITIAL_ADJUSTMENTS)
  });
  act(() => result.current.handlePasteAdjustments(['/s/C.ARW']));
  await act(async () => {});
  const [paste] = applied();
  expect(paste.paths).toEqual(['/s/C.ARW']);
  expect(paste.paste).toMatchObject({ source: '/s/A.ARW', replaceLayers: false, newEdit: { raw: expect.any(Object) } });
  expect(paste.adjustments).toMatchObject({ exposure: 1, contrast: 20 });
  expect('sharpenVersion' in paste.adjustments).toBe(false);
  expect(paste.adjustments.masks?.[0].subMasks[0].parameters).toMatchObject({ maskDataBase64: 'data:a' });
});

it("syncs the open photo's chosen settings to the other selected photographs", async () => {
  useLibraryStore.setState({ multiSelectedPaths: ['/s/A.ARW', '/s/B.ARW', '/s/C.ARW'] });
  render(<CopySettingsDialogHost />);
  const { result } = renderHook(useEditorActions);
  await act(() => result.current.handleSyncSettings());
  expect(screen.getByRole('dialog', { name: 'Sync adjustments to the other selected photos (2)' })).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Sync (2)' }));
  await act(async () => {});
  expect(applied()).toEqual([
    {
      paths: ['/s/B.ARW', '/s/C.ARW'],
      adjustments: expect.objectContaining({ exposure: 1 }),
      paste: expect.objectContaining({ source: '/s/A.ARW', replaceLayers: false })
    }
  ]);
  expect(applied()[0].adjustments.contrast).toBe(20);
  expect('shadows' in applied()[0].adjustments).toBe(false);
  // Option: the choice of last time, without the picker.
  await act(() => result.current.handleSyncSettings({ quick: true }));
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(applied()).toHaveLength(2);
});

it('syncs only the remembered Tone settings from before the Exposure split', async () => {
  const remembered = ['contrast', 'brightness', 'highlights', 'shadows', 'whites', 'blacks'];
  const appSettings = useSettingsStore.getState().appSettings!;
  useSettingsStore.setState({
    appSettings: {
      ...appSettings,
      copyPasteSettings: { ...appSettings.copyPasteSettings!, includedAdjustments: remembered }
    }
  });
  useLibraryStore.setState({ multiSelectedPaths: ['/s/A.ARW', '/s/B.ARW'] });
  render(<CopySettingsDialogHost />);
  const { result } = renderHook(useEditorActions);
  await act(() => result.current.handleSyncSettings());
  expect((screen.getByRole('checkbox', { name: /^Exposure(?:•)?$/ }) as HTMLInputElement).indeterminate).toBe(true);
  fireEvent.click(screen.getByRole('button', { name: 'Sync (1)' }));
  await act(async () => {});
  expect(applied()[0].adjustments).toMatchObject({ contrast: 20, brightness: 0, shadows: 0 });
  expect(applied()[0].adjustments).not.toHaveProperty('exposure');
  expect([...useSettingsStore.getState().appSettings!.copyPasteSettings!.includedAdjustments].sort()).toEqual(
    [...remembered].sort()
  );

  await act(() => result.current.handleSyncSettings());
  fireEvent.click(screen.getByRole('checkbox', { name: /^Exposure(?:•)?$/ }));
  fireEvent.click(screen.getByRole('button', { name: 'Sync (1)' }));
  await act(async () => {});
  expect(applied()[1].adjustments).toMatchObject({ exposure: 1, contrast: 20 });
});

it("pastes the previous photograph's settings, as last chosen", async () => {
  const appSettings = useSettingsStore.getState().appSettings!;
  useSettingsStore.setState({
    appSettings: {
      ...appSettings,
      copyPasteSettings: { ...appSettings.copyPasteSettings!, includedAdjustments: ['exposure'] }
    }
  });
  const { result } = renderHook(useEditorActions);
  // A.ARW open, then B.ARW: A is the previous one.
  act(() => useEditorStore.setState({ selectedImage: photo('/s/B.ARW') as never }));
  expect(useEditorStore.getState().previousPhoto).toBe('/s/A.ARW');
  await act(() => result.current.handlePasteFromPrevious(['/s/C.ARW']));
  await act(async () => {});
  // A's saved recipe (not the open edit), as remembered: exposure only.
  expect(vi.mocked(invoke)).toHaveBeenCalledWith(Invokes.LoadMetadata, { path: '/s/A.ARW' });
  const [paste] = applied();
  expect(paste.adjustments).toMatchObject({ exposure: -1 });
  expect('clarity' in paste.adjustments).toBe(false);
  expect(paste.paste).toMatchObject({ source: '/s/A.ARW', replaceLayers: false });
});

it("Previous reads the previous photograph's edit after its save, and pastes where it was asked", async () => {
  const { debouncedSave } = await import('../../hooks/useEditorActions');
  let failSave = () => {};
  let saves = 0;
  vi.mocked(invoke).mockImplementation(async (name: string) => {
    // A's save fails; B's (saved as shown before the paste) goes through.
    if (name === Invokes.SaveMetadataAndUpdateThumbnail && ++saves === 1)
      return new Promise((_, reject) => (failSave = () => reject(new Error('disk full'))));
    if (name === Invokes.LoadMetadata)
      return { adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), exposure: -1 } };
    return undefined;
  });
  const { result } = renderHook(useEditorActions);
  // A's last edit is still being saved when B opens.
  debouncedSave('/s/A.ARW', { ...structuredClone(INITIAL_ADJUSTMENTS), exposure: 4 });
  debouncedSave.flush();
  act(() => useEditorStore.setState({ selectedImage: photo('/s/B.ARW') as never }));
  useLibraryStore.setState({ multiSelectedPaths: ['/s/D.ARW'] });
  let done!: Promise<void>;
  act(() => {
    done = result.current.handlePasteFromPrevious();
  });
  // Meanwhile another photo is selected; the paste still goes to B.
  useLibraryStore.setState({ multiSelectedPaths: ['/s/C.ARW'] });
  await act(async () => failSave());
  await act(() => done);
  await act(async () => {});
  await act(async () => {});
  const [paste] = applied();
  expect(paste.paths).toEqual(['/s/D.ARW']);
  // The edit the failed save kept, not the older saved recipe.
  expect(paste.adjustments.exposure).toBe(4);
});

it('takes the keyboard while open and gives it back', async () => {
  render(
    <>
      <button>Workspace control</button>
      <CopySettingsDialogHost />
    </>
  );
  const control = screen.getByRole('button', { name: 'Workspace control' });
  control.focus();
  const { result } = renderHook(useEditorActions);
  await act(() => result.current.handleCopyAdjustments());
  const dialog = screen.getByRole('dialog', { name: 'Copy adjustments' });
  expect(document.activeElement).toBe(dialog);
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(document.activeElement).toBe(control);
});

it('Enter confirms the chosen settings, and a focused button keeps its own Enter', async () => {
  render(<CopySettingsDialogHost />);
  const { result } = renderHook(useEditorActions);
  await act(() => result.current.handleCopyAdjustments());
  const dialog = screen.getByRole('dialog', { name: 'Copy adjustments' });
  // Cancel is a button: Enter there leaves the decision to its own click.
  fireEvent.keyDown(screen.getByRole('button', { name: 'Cancel' }), { key: 'Enter' });
  expect(screen.getByRole('dialog')).toBeTruthy();
  fireEvent.keyDown(dialog, { key: 'Enter' });
  expect(screen.queryByRole('dialog')).toBeNull();
});

it('remembers the layers chosen on a photograph and None clears the versions too', async () => {
  render(<CopySettingsDialogHost />);
  const { result } = renderHook(useEditorActions);
  await act(() => result.current.handleCopyAdjustments());
  fireEvent.click(screen.getByRole('checkbox', { name: 'Sky AI selections are detected on each photo' }));
  fireEvent.click(screen.getByRole('checkbox', { name: "Also copy this photo's processing versions" }));
  fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
  // Again on the same photo: Sky only, not Dodge.
  await act(() => result.current.handleCopyAdjustments());
  expect(
    (screen.getByRole('checkbox', { name: 'Sky AI selections are detected on each photo' }) as HTMLInputElement).checked
  ).toBe(true);
  expect((screen.getByRole('checkbox', { name: 'Dodge' }) as HTMLInputElement).checked).toBe(false);
  fireEvent.click(screen.getByRole('button', { name: 'None' }));
  expect(
    (screen.getByRole('checkbox', { name: "Also copy this photo's processing versions" }) as HTMLInputElement).checked
  ).toBe(false);
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
  // Option-copy honours the same layers.
  await act(() => result.current.handleCopyAdjustments(undefined, { quick: true }));
  expect(useEditorStore.getState().copiedAdjustments!.masks!.map((layer) => layer.id)).toEqual(['sky']);
});

it('takes the processing versions only when they are chosen', async () => {
  render(<CopySettingsDialogHost />);
  const { result } = renderHook(useEditorActions);
  useEditorStore.setState({ adjustments: { ...structuredClone(source), toneVersion: 2 } as Adjustments });
  await act(() => result.current.handleCopyAdjustments());
  const versions = screen.getByRole('checkbox', {
    name: "Also copy this photo's processing versions"
  }) as HTMLInputElement;
  expect(versions.checked).toBe(false);
  fireEvent.click(versions);
  fireEvent.click(screen.getByRole('button', { name: 'Copy' }));
  expect(useEditorStore.getState().copiedAdjustments).toMatchObject({ toneVersion: 2, exposure: 1 });
  // Remembered: on next time.
  await act(() => result.current.handleCopyAdjustments());
  expect(
    (screen.getByRole('checkbox', { name: "Also copy this photo's processing versions" }) as HTMLInputElement).checked
  ).toBe(true);
});

it('leaves the processing versions out of quick copies when preferences list them without the choice', async () => {
  // Preferences from before the picker: every copyable key, versions too.
  useSettingsStore.setState({
    appSettings: {
      copyPasteSettings: {
        mode: PasteMode.Merge,
        includedAdjustments: ['exposure', 'toneVersion', 'sharpenVersion'],
        knownAdjustments: []
      }
    } as unknown as AppSettings
  });
  useEditorStore.setState({ adjustments: { ...structuredClone(source), toneVersion: 2 } as Adjustments });
  const { result } = renderHook(useEditorActions);
  await act(() => result.current.handleCopyAdjustments(undefined, { quick: true }));
  expect(useEditorStore.getState().copiedAdjustments).toMatchObject({ exposure: 1 });
  expect('toneVersion' in useEditorStore.getState().copiedAdjustments!).toBe(false);
});

it('remembers the previous photograph across a closed editor', () => {
  act(() => useEditorStore.setState({ selectedImage: photo('/s/B.ARW') as never }));
  act(() => useEditorStore.setState({ selectedImage: null }));
  act(() => useEditorStore.setState({ selectedImage: photo('/s/C.ARW') as never }));
  expect(useEditorStore.getState().previousPhoto).toBe('/s/B.ARW');
});

it("Previous takes a never-edited RAW's settings as the editor showed them", async () => {
  vi.mocked(invoke).mockImplementation(async (name: string) => {
    if (name === Invokes.LoadMetadata) return { adjustments: null };
    if (name === Invokes.GetCameraLensProfile)
      return { settings: { lensCorrectionMode: 'camera', lensDistortionParams: { k1: 0.2 } } };
    return undefined;
  });
  useSettingsStore.setState({
    appSettings: {
      copyPasteSettings: {
        mode: PasteMode.Merge,
        includedAdjustments: ['lensCorrectionMode', 'lensDistortionParams'],
        knownAdjustments: []
      }
    } as unknown as AppSettings,
    // A RAW by its extension (A is not in the shown list).
    supportedTypes: { raw: ['arw'], nonRaw: ['jpg'] }
  });
  const { result } = renderHook(useEditorActions);
  // E (never edited) open, then B.
  act(() => useEditorStore.setState({ selectedImage: photo('/s/E.ARW') as never }));
  act(() => useEditorStore.setState({ selectedImage: photo('/s/B.ARW') as never }));
  await act(() => result.current.handlePasteFromPrevious(['/s/C.ARW']));
  await act(async () => {});
  expect(applied()[0].adjustments).toMatchObject({ lensCorrectionMode: 'camera', lensDistortionParams: { k1: 0.2 } });
});

it('Previous frames drawn masks with the size the previous photo was shown at', async () => {
  const radial = {
    ...structuredClone(INITIAL_MASK_CONTAINER),
    id: 'vignette',
    name: 'Vignette',
    subMasks: [
      {
        id: 'r',
        type: 'radial',
        visible: true,
        invert: false,
        opacity: 100,
        mode: 'additive',
        parameters: { centerX: 3000, centerY: 2000 }
      }
    ]
  };
  vi.mocked(invoke).mockImplementation(async (name: string) => {
    if (name === Invokes.LoadMetadata)
      return { adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), masks: [radial] } };
    return undefined;
  });
  useSettingsStore.setState({
    appSettings: {
      copyPasteSettings: {
        mode: PasteMode.Merge,
        includedAdjustments: ['masks'],
        knownAdjustments: []
      }
    } as unknown as AppSettings
  });
  const { result } = renderHook(useEditorActions);
  // P shown at 6000 × 4000, then Q.
  act(() => useEditorStore.setState({ selectedImage: photo('/s/P.ARW') as never }));
  act(() => useEditorStore.setState({ selectedImage: { ...photo('/s/Q.ARW'), width: 3000, height: 2000 } as never }));
  await act(() => result.current.handlePasteFromPrevious(['/s/R.ARW']));
  await act(async () => {});
  const frame = (
    applied()[0].adjustments.masks?.[0].subMasks[0].parameters as { frame?: { width?: number; height?: number } }
  ).frame;
  expect([frame?.width, frame?.height]).toEqual([6000, 4000]);
});

it('pastes onto the open photo at once, as one undoable edit, the others in the backend', async () => {
  const { result } = renderHook(useEditorActions);
  useEditorStore.setState({
    copiedAdjustments: { exposure: 2, masks: [sky] } as unknown as Adjustments,
    copiedFrom: '/s/A.ARW'
  });
  const opened = structuredClone(INITIAL_ADJUSTMENTS);
  const own = { ...opened, clarity: 7, masks: [dodge] } as unknown as Adjustments;
  useEditorStore.setState({
    selectedImage: photo('/s/B.ARW') as never,
    adjustments: own,
    history: [opened, own],
    historyIndex: 1
  });
  useLibraryStore.setState({ multiSelectedPaths: ['/s/B.ARW', '/s/C.ARW'] });
  act(() => result.current.handlePasteAdjustments());
  // The others' write is queued with their undo step.
  await act(async () => {});
  expect(applied().map((call) => call.paths)).toEqual([['/s/C.ARW']]);
  const shown = useEditorStore.getState().adjustments;
  expect([shown.exposure, shown.clarity]).toEqual([2, 7]);
  // Its own layer kept, the pasted one added, its detection its own.
  expect(shown.masks.map((layer) => layer.id)).toEqual(['dodge', 'sky']);
  expect(shown.masks[1].subMasks[0].parameters).toMatchObject({ maskDataBase64: null, detectPending: true });
  expect(shown.masks[1].subMasks[0].id).not.toBe('sky-c');
  expect(useEditorStore.getState().history).toHaveLength(3);
  act(() => useEditorStore.getState().undo());
  expect(useEditorStore.getState().adjustments).toBe(own);
});

it("pastes onto the open photo's saved recipe while it is not edited, as loading makes it", async () => {
  const { rememberOpenedRecipe } = await import('../../hooks/useEditorActions');
  const { result } = renderHook(useEditorActions);
  useEditorStore.setState({ copiedAdjustments: { exposure: 2 } as unknown as Adjustments, copiedFrom: '/s/A.ARW' });
  // A never-edited RAW with camera lens data, as it was opened.
  const own = structuredClone(INITIAL_ADJUSTMENTS);
  rememberOpenedRecipe('/s/F.ARW', {
    saved: null,
    camera: {
      settings: {
        lensCorrectionMode: 'camera',
        lensDistortionParams: { k1: 0.1 } as unknown as Adjustments['lensDistortionParams']
      }
    },
    width: 6000,
    height: 4000,
    shown: own
  });
  useEditorStore.setState({
    selectedImage: photo('/s/F.ARW') as never,
    adjustments: own,
    history: [own],
    historyIndex: 0,
    historyPending: false
  });
  act(() => result.current.handlePasteAdjustments(['/s/F.ARW']));
  const shown = useEditorStore.getState().adjustments;
  expect(shown.exposure).toBe(2);
  expect(shown.lensCorrectionMode).toBe('camera');
  expect(shown.lensDistortionParams).toEqual({ k1: 0.1 });
  expect(shown.aspectRatio).toBe(1.5);
});

it("pastes onto the open photo's current recipe after a Reset started its history again", async () => {
  const { rememberOpenedRecipe } = await import('../../hooks/useEditorActions');
  const { result } = renderHook(useEditorActions);
  // Opened with a saved crop and layer, then reset (one step again).
  const saved = { ...structuredClone(INITIAL_ADJUSTMENTS), clarity: 30, masks: [dodge] } as unknown as Adjustments;
  const loaded = structuredClone(saved);
  rememberOpenedRecipe('/s/G.ARW', { saved, camera: null, width: 6000, height: 4000, shown: loaded });
  useEditorStore.setState({
    selectedImage: photo('/s/G.ARW') as never,
    adjustments: loaded,
    history: [loaded],
    historyIndex: 0,
    historyPending: false
  });
  const reset = structuredClone(INITIAL_ADJUSTMENTS);
  act(() => useEditorStore.getState().resetHistory(reset));
  useEditorStore.setState({ copiedAdjustments: { exposure: 2 } as unknown as Adjustments, copiedFrom: '/s/A.ARW' });
  act(() => result.current.handlePasteAdjustments(['/s/G.ARW']));
  const shown = useEditorStore.getState().adjustments;
  expect(shown.exposure).toBe(2);
  // The discarded settings stay discarded.
  expect([shown.clarity, shown.masks.length]).toEqual([0, 0]);
});

it("keeps the ids of the open photo's bitmaps a paste did not change, and its own bitmap on a virtual copy", () => {
  const { result } = renderHook(useEditorActions);
  const opened = structuredClone(INITIAL_ADJUSTMENTS);
  const own = { ...opened, masks: [sky] } as unknown as Adjustments;
  useEditorStore.setState({
    selectedImage: photo('/s/B.ARW') as never,
    adjustments: own,
    history: [opened, own],
    historyIndex: 1
  });
  useEditorStore.setState({ copiedAdjustments: { exposure: 2 } as unknown as Adjustments, copiedFrom: '/s/A.ARW' });
  act(() => result.current.handlePasteAdjustments(['/s/B.ARW']));
  expect(useEditorStore.getState().adjustments.masks[0].subMasks[0].id).toBe('sky-c');
  // Pasted from its virtual copy: the same pixels, the bitmap stays.
  useEditorStore.setState({
    copiedAdjustments: { masks: [sky] } as unknown as Adjustments,
    copiedFrom: '/s/B.ARW?vc=c0ffee'
  });
  act(() => result.current.handlePasteAdjustments(['/s/B.ARW']));
  expect(useEditorStore.getState().adjustments.masks[0].subMasks[0].parameters).toMatchObject({
    maskDataBase64: 'data:a'
  });
});

it('refuses a paste onto the open photo beyond the layers the renderer applies', async () => {
  const { notify: toast } = await import('../../activity/notify');
  const { result } = renderHook(useEditorActions);
  const many = Array.from({ length: 32 }, (_, i) => ({
    ...dodge,
    id: `l${i}`,
    subMasks: [{ ...sky.subMasks[0], id: `c${i}`, type: 'radial' }]
  }));
  const opened = structuredClone(INITIAL_ADJUSTMENTS);
  const own = { ...opened, masks: [many[0]] } as unknown as Adjustments;
  useEditorStore.setState({
    selectedImage: photo('/s/B.ARW') as never,
    adjustments: own,
    history: [opened, own],
    historyIndex: 1
  });
  useEditorStore.setState({
    copiedAdjustments: { masks: many.slice(1).concat([{ ...many[0], id: 'extra' }]) } as unknown as Adjustments,
    copiedFrom: '/s/A.ARW'
  });
  act(() => result.current.handlePasteAdjustments(['/s/B.ARW']));
  expect(useEditorStore.getState().adjustments).toBe(own);
  expect(toast.error).toHaveBeenCalled();
});

/** A delayed `resolve_pasted_lens`: `release` answers it with `lens`. */
function delayedLensLookup() {
  const lookup = { release: (_lens: Partial<Adjustments>) => {}, asked: [] as Adjustments[] };
  vi.mocked(invoke).mockImplementation(async (name: string, args?: unknown) => {
    if (name !== Invokes.ResolvePastedLens) return undefined;
    lookup.asked.push((args as { adjustments: Adjustments }).adjustments);
    return new Promise((resolve) => (lookup.release = resolve));
  });
  return lookup;
}
const settle = async () => {
  for (let i = 0; i < 3; i++) await act(async () => {});
};

it("pastes a lens choice at once, unresolved until its data for the open photo is in the paste's step", async () => {
  const lookup = delayedLensLookup();
  const { result } = renderHook(useEditorActions);
  const opened = structuredClone(INITIAL_ADJUSTMENTS);
  const own = {
    ...opened,
    clarity: 1,
    lensCorrectionMode: 'manual',
    lensDistortionParams: { k1: 0.9 },
    lensProfileFor: 'own'
  } as unknown as Adjustments;
  useEditorStore.setState({
    selectedImage: photo('/s/B.ARW') as never,
    adjustments: own,
    history: [opened, own],
    historyIndex: 1
  });
  useEditorStore.setState({
    copiedAdjustments: { exposure: 1, lensCorrectionMode: 'camera', cameraCaVersion: 1 } as unknown as Adjustments,
    copiedFrom: '/s/A.ARW'
  });
  act(() => result.current.handlePasteAdjustments(['/s/B.ARW']));
  await settle();
  // While its data is looked up, the recipe an export or save takes is
  // marked unresolved, without the previous lens's data, so it is resolved
  // for this photo (`prepare_recipe_lens`) rather than exported without it.
  let shown = useEditorStore.getState().adjustments;
  expect([shown.exposure, shown.lensCorrectionMode, shown.lensDistortionParams, shown.lensProfileFor]).toEqual([
    1,
    'camera',
    null,
    'unresolved'
  ]);
  expect(lookup.asked).toEqual([shown]);
  await act(async () =>
    lookup.release({
      lensMaker: null,
      lensModel: null,
      lensDistortionParams: { k1: 0.3 } as never,
      lensProfileFor: 'camera stamp'
    })
  );
  await settle();
  shown = useEditorStore.getState().adjustments;
  expect([shown.lensDistortionParams, shown.lensProfileFor]).toEqual([{ k1: 0.3 }, 'camera stamp']);
  expect(useEditorStore.getState().history).toHaveLength(3);
  expect(useEditorStore.getState().history[2]).toBe(shown);
  // One undo takes the whole paste away, redo brings it with its data.
  act(() => useEditorStore.getState().undo());
  expect(useEditorStore.getState().adjustments).toBe(own);
  act(() => useEditorStore.getState().redo());
  expect(useEditorStore.getState().adjustments.lensDistortionParams).toEqual({ k1: 0.3 });
});

it('leaves a lens the open photo already has as it is', async () => {
  const lookup = delayedLensLookup();
  const { result } = renderHook(useEditorActions);
  const own = {
    ...structuredClone(INITIAL_ADJUSTMENTS),
    lensCorrectionMode: 'manual',
    lensMaker: 'M',
    lensModel: '50mm',
    lensDistortionParams: { k1: 0.5 },
    lensProfileFor: 'own'
  } as unknown as Adjustments;
  useEditorStore.setState({
    selectedImage: photo('/s/B.ARW') as never,
    adjustments: own,
    history: [INITIAL_ADJUSTMENTS, own],
    historyIndex: 1
  });
  useEditorStore.setState({
    copiedAdjustments: {
      exposure: 1,
      lensCorrectionMode: 'manual',
      lensMaker: 'M',
      lensModel: '50mm'
    } as unknown as Adjustments,
    copiedFrom: '/s/A.ARW'
  });
  act(() => result.current.handlePasteAdjustments(['/s/B.ARW']));
  await settle();
  const shown = useEditorStore.getState().adjustments;
  expect([shown.exposure, shown.lensDistortionParams, shown.lensProfileFor]).toEqual([1, { k1: 0.5 }, 'own']);
  expect(lookup.asked).toHaveLength(0);
});

it("puts a pasted lens's data into later edits keeping its choice and into an undone paste's redo", async () => {
  const lookup = delayedLensLookup();
  const { result } = renderHook(useEditorActions);
  const opened = structuredClone(INITIAL_ADJUSTMENTS);
  const own = { ...opened, clarity: 1 } as unknown as Adjustments;
  useEditorStore.setState({
    selectedImage: photo('/s/B.ARW') as never,
    adjustments: own,
    history: [opened, own],
    historyIndex: 1
  });
  useEditorStore.setState({
    copiedAdjustments: { exposure: 1, lensCorrectionMode: 'camera', cameraCaVersion: null } as unknown as Adjustments,
    copiedFrom: '/s/A.ARW'
  });
  act(() => result.current.handlePasteAdjustments(['/s/B.ARW']));
  await settle();
  // A camera choice from a recipe without a camera CA version: asked so.
  expect('cameraCaVersion' in lookup.asked[0]).toBe(false);
  // An edit while the lens data is read: it stays, the lens joins it.
  const later = { ...useEditorStore.getState().adjustments, exposure: 2 };
  useEditorStore.setState({
    adjustments: later,
    history: [...useEditorStore.getState().history, later],
    historyIndex: 3
  });
  await act(async () => lookup.release({ lensDistortionParams: { k1: 0.3 } as never, lensProfileFor: 'camera stamp' }));
  await settle();
  let shown = useEditorStore.getState().adjustments;
  expect([shown.exposure, shown.lensDistortionParams]).toEqual([2, { k1: 0.3 }]);
  // Its paste's step has it too: undoing the later edit keeps the lens.
  expect(useEditorStore.getState().history).toHaveLength(4);
  act(() => useEditorStore.getState().undo());
  shown = useEditorStore.getState().adjustments;
  expect([shown.exposure, shown.lensDistortionParams]).toEqual([1, { k1: 0.3 }]);
  act(() => useEditorStore.getState().redo());
  // Undone before its lens data came: the undone step gets it, redo shows it.
  useEditorStore.setState({
    copiedAdjustments: { lensCorrectionMode: 'manual', lensMaker: 'M', lensModel: '50mm' } as unknown as Adjustments
  });
  act(() => result.current.handlePasteAdjustments(['/s/B.ARW']));
  await settle();
  const before = useEditorStore.getState().history.length;
  act(() => useEditorStore.getState().undo());
  await act(async () =>
    lookup.release({
      lensMaker: 'M',
      lensModel: '50mm',
      lensDistortionParams: { k1: 0.5 } as never,
      lensProfileFor: 'manual stamp'
    })
  );
  await settle();
  expect(useEditorStore.getState().history).toHaveLength(before);
  expect(useEditorStore.getState().adjustments.lensDistortionParams).toEqual({ k1: 0.3 });
  act(() => useEditorStore.getState().redo());
  shown = useEditorStore.getState().adjustments;
  expect([shown.lensModel, shown.lensDistortionParams, shown.lensProfileFor]).toEqual([
    '50mm',
    { k1: 0.5 },
    'manual stamp'
  ]);
});

it("keeps a pasted lens's data when a slider drag started during its lookup commits", async () => {
  const lookup = delayedLensLookup();
  const stop = registerSliderDraftRenderer(() => true);
  try {
    const { result } = renderHook(useEditorActions);
    const own = { ...structuredClone(INITIAL_ADJUSTMENTS), clarity: 1 } as unknown as Adjustments;
    useEditorStore.setState({
      selectedImage: photo('/s/B.ARW') as never,
      adjustments: own,
      history: [INITIAL_ADJUSTMENTS, own],
      historyIndex: 1
    });
    useEditorStore.setState({
      copiedAdjustments: { lensCorrectionMode: 'camera' } as unknown as Adjustments,
      copiedFrom: '/s/A.ARW'
    });
    act(() => result.current.handlePasteAdjustments(['/s/B.ARW']));
    await settle();
    // A drag of Exposure while the lens data is looked up: a draft only.
    act(() => useEditorStore.setState({ isSliderDragging: true }));
    act(() => updateAdjustments({ exposure: 0.5 }));
    await act(async () =>
      lookup.release({ lensDistortionParams: { k1: 0.3 } as never, lensProfileFor: 'camera stamp' })
    );
    await settle();
    // Its next move and its end build on the resolved data.
    act(() => updateAdjustments({ exposure: 0.7 }));
    act(() => useEditorStore.setState({ isSliderDragging: false }));
    await settle();
    const shown = useEditorStore.getState().adjustments;
    expect([shown.exposure, shown.lensDistortionParams, shown.lensProfileFor]).toEqual([
      0.7,
      { k1: 0.3 },
      'camera stamp'
    ]);
    // The drag is one step: one Undo goes back to the paste, with its data.
    act(() => useEditorStore.getState().undo());
    const pasted = useEditorStore.getState().adjustments;
    expect([pasted.exposure, pasted.lensCorrectionMode, pasted.lensDistortionParams]).toEqual([
      0,
      'camera',
      { k1: 0.3 }
    ]);
    act(() => useEditorStore.getState().undo());
    expect(useEditorStore.getState().adjustments).toBe(own);
  } finally {
    stop();
  }
});

it('resolves a lens pasted while a slider is dragged for the pasted choice, as a step of its own', async () => {
  const lookup = delayedLensLookup();
  const stop = registerSliderDraftRenderer(() => true);
  try {
    const { result } = renderHook(useEditorActions);
    const own = {
      ...structuredClone(INITIAL_ADJUSTMENTS),
      lensCorrectionMode: 'manual',
      lensMaker: 'M',
      lensModel: '35mm',
      lensDistortionParams: { k1: 0.9 },
      lensProfileFor: 'own'
    } as unknown as Adjustments;
    useEditorStore.setState({
      selectedImage: photo('/s/B.ARW') as never,
      adjustments: own,
      history: [INITIAL_ADJUSTMENTS, own],
      historyIndex: 1
    });
    useEditorStore.setState({
      copiedAdjustments: { lensCorrectionMode: 'camera' } as unknown as Adjustments,
      copiedFrom: '/s/A.ARW'
    });
    act(() => useEditorStore.setState({ isSliderDragging: true }));
    act(() => updateAdjustments({ exposure: 0.5 }));
    act(() => result.current.handlePasteAdjustments(['/s/B.ARW']));
    await settle();
    expect(lookup.asked.map((asked) => [asked.lensCorrectionMode, asked.lensProfileFor])).toEqual([
      ['camera', 'unresolved']
    ]);
    act(() => updateAdjustments({ exposure: 0.7 }));
    await act(async () =>
      lookup.release({
        lensMaker: null,
        lensModel: null,
        lensDistortionParams: { k1: 0.3 } as never,
        lensProfileFor: 'camera stamp'
      })
    );
    await settle();
    act(() => useEditorStore.setState({ isSliderDragging: false }));
    await settle();
    const shown = useEditorStore.getState().adjustments;
    expect([shown.exposure, shown.lensCorrectionMode, shown.lensDistortionParams]).toEqual([
      0.7,
      'camera',
      { k1: 0.3 }
    ]);
    act(() => useEditorStore.getState().undo());
    const pasted = useEditorStore.getState().adjustments;
    expect([pasted.exposure, pasted.lensCorrectionMode, pasted.lensDistortionParams]).toEqual([
      0.5,
      'camera',
      { k1: 0.3 }
    ]);
  } finally {
    stop();
  }
});

it("never puts a pasted lens's data over a later lens edit", async () => {
  const lookup = delayedLensLookup();
  const { result } = renderHook(useEditorActions);
  const opened = structuredClone(INITIAL_ADJUSTMENTS);
  const own = { ...opened, clarity: 1 } as unknown as Adjustments;
  useEditorStore.setState({
    selectedImage: photo('/s/B.ARW') as never,
    adjustments: own,
    history: [opened, own],
    historyIndex: 1
  });
  useEditorStore.setState({
    copiedAdjustments: { lensCorrectionMode: 'camera' } as unknown as Adjustments,
    copiedFrom: '/s/A.ARW'
  });
  act(() => result.current.handlePasteAdjustments(['/s/B.ARW']));
  await settle();
  const later = {
    ...useEditorStore.getState().adjustments,
    lensCorrectionMode: 'manual',
    lensMaker: 'M',
    lensModel: '35mm',
    lensDistortionParams: { k1: 0.2 }
  };
  useEditorStore.setState({
    adjustments: later as never,
    history: [...useEditorStore.getState().history, later as never],
    historyIndex: 3
  });
  await act(async () => lookup.release({ lensDistortionParams: { k1: 0.3 } as never, lensProfileFor: 'camera stamp' }));
  await settle();
  expect(useEditorStore.getState().adjustments).toBe(later);
  act(() => useEditorStore.getState().undo());
  expect(useEditorStore.getState().adjustments.lensDistortionParams).toEqual({ k1: 0.3 });
});

it('keeps a pasted lens unresolved while its data cannot be resolved for the open photo yet', async () => {
  const lookup = delayedLensLookup();
  const { result } = renderHook(useEditorActions);
  const own = { ...structuredClone(INITIAL_ADJUSTMENTS), clarity: 1 } as unknown as Adjustments;
  useEditorStore.setState({
    selectedImage: photo('/s/B.ARW') as never,
    adjustments: own,
    history: [INITIAL_ADJUSTMENTS, own],
    historyIndex: 1
  });
  useEditorStore.setState({
    copiedAdjustments: { lensCorrectionMode: 'manual', lensMaker: 'M', lensModel: '50mm' } as unknown as Adjustments,
    copiedFrom: '/s/A.ARW'
  });
  act(() => result.current.handlePasteAdjustments(['/s/B.ARW']));
  await settle();
  const pasted = useEditorStore.getState().adjustments;
  await act(async () =>
    lookup.release({ lensMaker: 'M', lensModel: '50mm', lensDistortionParams: null, lensProfileFor: 'unresolved' })
  );
  await settle();
  expect(useEditorStore.getState().adjustments).toBe(pasted);
  expect(pasted.lensProfileFor).toBe('unresolved');
});

it('a paste onto the open photo and others undoes on all of them after another photo opened (O-01)', async () => {
  const disk: Record<string, unknown> = { '/s/C.ARW': { exposure: -1 } };
  vi.mocked(invoke).mockImplementation(async (name: string, args?: unknown) => {
    if (name === Invokes.ApplyAdjustmentsToPaths) {
      const { paths } = args as { paths: string[] };
      return {
        changes: paths.map((path) => {
          const before = disk[path];
          disk[path] = { exposure: 2 };
          return { path, before, after: disk[path] };
        })
      };
    }
    if (name === Invokes.ReplaceRecipes) {
      const { changes } = args as { changes: { path: string; adjustments: unknown }[] };
      changes.forEach(({ path, adjustments }) => (disk[path] = adjustments));
      return { changes: changes.map(({ path, adjustments }) => ({ path, before: null, after: adjustments })) };
    }
    return undefined;
  });
  useUIStore.setState({ activeView: 'editor' });
  useCatalogUndoStore.setState(useCatalogUndoStore.getInitialState());
  const { result } = renderHook(useEditorActions);
  useEditorStore.setState({ copiedAdjustments: { exposure: 2 } as unknown as Adjustments, copiedFrom: '/s/A.ARW' });
  const own = { ...structuredClone(INITIAL_ADJUSTMENTS), exposure: 0.5 };
  useEditorStore.setState({
    selectedImage: photo('/s/B.ARW') as never,
    adjustments: own,
    history: [own],
    historyIndex: 0
  });
  useLibraryStore.setState({ multiSelectedPaths: ['/s/B.ARW', '/s/C.ARW'] });
  act(() => result.current.handlePasteAdjustments());
  await act(async () => {});
  expect(useEditorStore.getState().adjustments.exposure).toBe(2);
  // Another photograph opens; one Undo still takes the paste back on both.
  useEditorStore.setState({ selectedImage: photo('/s/D.ARW') as never, history: [own], historyIndex: 0 });
  await act(() => undo());
  expect(disk['/s/C.ARW']).toEqual({ exposure: -1 });
  expect((disk['/s/B.ARW'] as Adjustments).exposure).toBe(0.5);
});
