// @vitest-environment jsdom
import '../i18n';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { runExportJobs } from './runExportJobs';
import { invokeInOrder } from './catalogWrites';
import { DEFAULT_RECIPE_DRAFT, draftFromPreset, exportSettingsFromDraft, presetFromDraft } from './exportRecipes';
import { useLibraryStore } from '../store/useLibraryStore';
import { useSettingsStore } from '../store/useSettingsStore';
import type { AppSettings } from '../components/ui/AppProperties';
import { useEditorStore } from '../store/useEditorStore';
import { useProcessStore } from '../store/useProcessStore';
import { Status } from '../components/ui/ExportImportProperties';
import { notify as toast } from '../activity/notify';

vi.mock('../activity/notify', () => ({ notify: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn(), save: vi.fn() }));
const saves = vi.hoisted(() => ({ flush: vi.fn(async (): Promise<string[]> => []) }));
vi.mock('../hooks/useEditorActions', () => ({ flushRecipeSaves: saves.flush }));

beforeEach(async () => {
  vi.mocked(invoke).mockReset();
  // Fresh pickers and toasts per test: a leftover answer would stand in for a
  // picker this test never meant to answer.
  const { open, save } = await import('@tauri-apps/plugin-dialog');
  vi.mocked(open).mockReset();
  vi.mocked(save).mockReset();
  vi.mocked(toast.success).mockReset();
  vi.mocked(toast.error).mockReset();
  // Recipes' folders are remembered through the settings, never a real file here.
  useSettingsStore.setState({ appSettings: null, handleSettingsChange: (async () => {}) as never });
  useLibraryStore.setState({ sessionDirectory: '/Shoots/A', rootPaths: ['/Shoots/A'] });
  useEditorStore.setState({
    selectedImage: { path: '/p/a.NEF', isReady: true } as never,
    adjustments: { exposure: 1 } as never
  });
});

it('queues an export from its library once the recipes being saved are written', async () => {
  let saved: () => void = () => {};
  saves.flush.mockImplementationOnce(() => new Promise((resolve) => (saved = () => resolve([]))));
  const draft = { ...DEFAULT_RECIPE_DRAFT, where: 'original' as const };
  const { settings, outputFormat } = exportSettingsFromDraft(draft);
  const run = runExportJobs([{ recipe: null, draft, settings, outputFormat }], ['/p/a.NEF', '/p/b.NEF']);
  await vi.waitFor(() => expect(saves.flush).toHaveBeenCalled());
  expect(vi.mocked(invoke)).not.toHaveBeenCalled();
  // Another library opens while the saves finish, showing the same
  // photograph with its own edit. The backend reads the saved edit from A.
  useLibraryStore.setState({ sessionDirectory: '/Shoots/B', rootPaths: ['/Shoots/B'] });
  useEditorStore.setState({ adjustments: { exposure: 2 } as never });
  saved();
  expect(await run).toBe(1);
  const [command, args] = vi.mocked(invoke).mock.calls[0];
  expect(command).toBe('export_images_batch');
  const [request] = (args as { requests: Record<string, unknown>[] }).requests;
  expect(request).toMatchObject({
    library: { library: '/Shoots/A' },
    baseOriginFolders: ['/Shoots/A'],
    currentEditPath: '/p/a.NEF',
    currentEditAdjustments: null
  });
});

it('says an export comes from no library when none is open', async () => {
  useLibraryStore.setState({ sessionDirectory: null });
  const draft = { ...DEFAULT_RECIPE_DRAFT, where: 'original' as const };
  const { settings, outputFormat } = exportSettingsFromDraft(draft);
  expect(await runExportJobs([{ recipe: null, draft, settings, outputFormat }], ['/p/a.NEF'])).toBe(1);
  const [, args] = vi.mocked(invoke).mock.calls[0];
  expect((args as { requests: { library: unknown }[] }).requests[0].library).toBe('noLibrary');
});

it("exports nothing while a selected photograph's edits could not be saved", async () => {
  saves.flush.mockResolvedValueOnce(['/p/b.NEF', '/elsewhere/c.NEF']);
  const draft = { ...DEFAULT_RECIPE_DRAFT, where: 'original' as const };
  const { settings, outputFormat } = exportSettingsFromDraft(draft);
  expect(await runExportJobs([{ recipe: null, draft, settings, outputFormat }], ['/p/a.NEF', '/p/b.NEF'])).toBe(0);
  expect(vi.mocked(invoke)).not.toHaveBeenCalled();
  const { status, errorMessage } = useProcessStore.getState().exportState;
  expect(status).toBe(Status.Error);
  expect(errorMessage).toContain('b.NEF');
  expect(errorMessage).not.toContain('c.NEF');
});

it("cancels the whole export when a recipe's folder picker is cancelled", async () => {
  const { open } = await import('@tauri-apps/plugin-dialog');
  // The first recipe's folder is cancelled: the second one is not asked for.
  vi.mocked(open).mockResolvedValueOnce(null).mockResolvedValueOnce('/out/print');
  const handleSettingsChange = vi.fn(async () => {});
  const recipe = (id: string, name: string) =>
    presetFromDraft({ ...DEFAULT_RECIPE_DRAFT, where: 'choose', folder: undefined }, id, name);
  useSettingsStore.setState({
    appSettings: { exportPresets: [recipe('web', 'Web'), recipe('print', 'Print')] } as never,
    handleSettingsChange
  });
  const planned = ['web', 'print'].map((id) => {
    const preset = recipe(id, id);
    const draft = draftFromPreset(preset);
    return { recipe: preset, draft, ...exportSettingsFromDraft(draft) };
  });
  useProcessStore.setState({
    exportState: { status: Status.Idle, errorMessage: '', progress: { current: 0, total: 0 } }
  });
  expect(await runExportJobs(planned, ['/p/a.NEF'])).toBe(0);
  // Nothing is exported, and no later folder is asked for.
  expect(vi.mocked(invoke)).not.toHaveBeenCalled();
  expect(vi.mocked(open)).toHaveBeenCalledTimes(1);
  // Cancelling is not a failure: no error, and the button is back to normal.
  expect(useProcessStore.getState().exportState).toMatchObject({ status: Status.Idle, errorMessage: '' });
  // The cancelled recipe's folder is not remembered as chosen.
  expect(handleSettingsChange).not.toHaveBeenCalled();
});

it("exports nothing when a later recipe's folder picker is cancelled", async () => {
  const { open } = await import('@tauri-apps/plugin-dialog');
  // The first recipe's folder is chosen, the second one's is cancelled: the
  // requests are only sent once every picker answered, so none is sent.
  vi.mocked(open).mockResolvedValueOnce('/out/web').mockResolvedValueOnce(null);
  const handleSettingsChange = vi.fn(async (_settings: AppSettings) => {});
  const recipe = (id: string, name: string) =>
    presetFromDraft({ ...DEFAULT_RECIPE_DRAFT, where: 'choose', folder: undefined }, id, name);
  useSettingsStore.setState({
    appSettings: { exportPresets: [recipe('web', 'Web'), recipe('print', 'Print')] } as never,
    handleSettingsChange
  });
  const planned = ['web', 'print'].map((id) => {
    const preset = recipe(id, id);
    const draft = draftFromPreset(preset);
    return { recipe: preset, draft, ...exportSettingsFromDraft(draft) };
  });
  useProcessStore.setState({
    exportState: { status: Status.Idle, errorMessage: '', progress: { current: 0, total: 0 } }
  });
  expect(await runExportJobs(planned, ['/p/a.NEF'])).toBe(0);
  // Neither recipe is exported, although the first one's folder was chosen.
  expect(vi.mocked(invoke)).not.toHaveBeenCalled();
  expect(vi.mocked(open)).toHaveBeenCalledTimes(2);
  // No toast, no error: cancelling is not a failure.
  expect(toast.success).not.toHaveBeenCalled();
  expect(toast.error).not.toHaveBeenCalled();
  expect(useProcessStore.getState().exportState).toMatchObject({ status: Status.Idle, errorMessage: '' });
  // The first recipe's chosen folder may be remembered, the cancelled one's not.
  for (const [changed] of handleSettingsChange.mock.calls)
    expect(changed.exportPresets?.filter((p) => p.lastExportPath)).toMatchObject([{ lastExportPath: '/out/web' }]);
});

it('queues an export once a rating set just before Export is written', async () => {
  let rated: (value?: unknown) => void = () => {};
  vi.mocked(invoke).mockImplementation((command: string) =>
    command === 'set_rating_for_paths' ? new Promise((resolve) => (rated = resolve)) : Promise.resolve(undefined)
  );
  void invokeInOrder('set_rating_for_paths', { paths: ['/p/a.NEF'], rating: 5 });
  const draft = { ...DEFAULT_RECIPE_DRAFT, where: 'original' as const };
  const { settings, outputFormat } = exportSettingsFromDraft(draft);
  const run = runExportJobs([{ recipe: null, draft, settings, outputFormat }], ['/p/a.NEF']);
  await vi.waitFor(() => expect(saves.flush).toHaveBeenCalled());
  await new Promise((resolve) => setTimeout(resolve, 10));
  // The rating is still being written: the export (which reads it when
  // queued) waits.
  expect(vi.mocked(invoke).mock.calls.map(([command]) => command)).toEqual(['set_rating_for_paths']);
  rated([]);
  expect(await run).toBe(1);
  expect(vi.mocked(invoke).mock.calls.map(([command]) => command)).toEqual([
    'set_rating_for_paths',
    'export_images_batch'
  ]);
});

it('names an unavailable default Output folder with native Windows separators', async () => {
  const directory = 'C:\\Shoots\\A';
  useLibraryStore.setState({ sessionDirectory: directory, sessionFolders: [] });
  vi.mocked(invoke).mockRejectedValueOnce(new Error('unavailable'));
  const draft = { ...DEFAULT_RECIPE_DRAFT, where: 'output' as const };
  const { settings, outputFormat } = exportSettingsFromDraft(draft);
  expect(await runExportJobs([{ recipe: null, draft, settings, outputFormat }], ['C:\\Shoots\\A\\a.NEF'])).toBe(0);
  expect(useProcessStore.getState().exportState.errorMessage).toContain('C:\\Shoots\\A\\Output');
});

it('says where the command ran when the queue refuses an export (the File menu, panel closed)', async () => {
  vi.mocked(invoke).mockRejectedValueOnce(
    'Signed · JPG: Provenance (C2PA) is on in this export recipe, but no signing certificate is set up.'
  );
  const draft = { ...DEFAULT_RECIPE_DRAFT, where: 'original' as const, provenance: true };
  const { settings, outputFormat } = exportSettingsFromDraft(draft);
  expect(await runExportJobs([{ recipe: null, draft, settings, outputFormat }], ['/p/a.NEF'])).toBe(0);
  expect(toast.error).toHaveBeenCalledWith(expect.stringContaining('Signed · JPG: Provenance (C2PA)'));
  expect(useProcessStore.getState().exportState.status).toBe(Status.Error);
});

describe('Save As (one photo, a file the photographer names)', () => {
  const planFor = (part: Partial<typeof DEFAULT_RECIPE_DRAFT>) => {
    const draft = { ...DEFAULT_RECIPE_DRAFT, ...part };
    return { recipe: null, draft, ...exportSettingsFromDraft(draft) };
  };
  const named = (name: string, stamp: string | null = null) =>
    vi
      .mocked(invoke)
      .mockImplementation((command: string) =>
        Promise.resolve(
          command === 'export_naming_preview' ? { name } : command === 'save_as_target_stamp' ? stamp : undefined
        )
      );
  const requests = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter(([command]) => command === 'export_images_batch')
      .flatMap(([, args]) => (args as { requests: Record<string, unknown>[] }).requests);

  it('offers the name from the naming template and exports that file with the other settings', async () => {
    const { save } = await import('@tauri-apps/plugin-dialog');
    named('a-web.jpg', 'stamp-of-the-file');
    vi.mocked(save).mockResolvedValueOnce('/Delivery/client a.jpg');
    // A folder, subfolder and folder preservation set in the form do not
    // apply: the file goes exactly where the dialog says.
    const job = planFor({
      where: 'original',
      folder: '/elsewhere',
      subfolder: 'web',
      preserveFolders: true,
      quality: 77,
      resize: true,
      resizeMode: 'longEdge',
      resizeValue: 2048,
      template: '{orig_base}-web',
      existingFiles: 'replaceIfChanged'
    });
    expect(await runExportJobs([job], ['/p/a.NEF'], { saveAs: true })).toBe(1);
    expect(vi.mocked(save)).toHaveBeenCalledTimes(1);
    expect(vi.mocked(save).mock.calls[0][0]).toMatchObject({ defaultPath: expect.stringMatching(/a-web\.jpg$/) });
    const [request] = requests();
    expect(request).toMatchObject({
      paths: ['/p/a.NEF'],
      outputFolderOrFile: '/Delivery/client a.jpg',
      isExplicitFilePath: true,
      // The save panel asked before naming an existing file: the one it
      // asked about (stamped as the panel returned) is replaced.
      replaceConfirmed: true,
      panelStamp: 'stamp-of-the-file',
      outputFormat: 'jpg'
    });
    const settings = request.exportSettings as Record<string, unknown>;
    expect(settings).toMatchObject({
      jpegQuality: 77,
      nameTemplate: '{orig_base}-web',
      existingFiles: 'replaceIfChanged',
      resize: job.settings.resize,
      destinationType: 'customFolder',
      preserveFolders: false,
      subfolder: ''
    });
    // Everything else is the dialog's settings as they are.
    const { destinationType: _d, preserveFolders: _p, subfolder: _s, ...rest } = job.settings;
    expect(settings).toMatchObject(rest);
  });

  it('asks nothing more for "If a file exists: Ask": the save panel already asked', async () => {
    const { save } = await import('@tauri-apps/plugin-dialog');
    named('a.jpg');
    vi.mocked(save).mockResolvedValueOnce('/Delivery/a.jpg');
    expect(await runExportJobs([planFor({ existingFiles: 'ask' })], ['/p/a.NEF'], { saveAs: true })).toBe(1);
    expect(vi.mocked(invoke).mock.calls.some(([command]) => command === 'plan_export_collisions')).toBe(false);
    // A free name when the panel returned: no stamp, nothing to replace.
    expect(requests()[0]).toMatchObject({
      replaceConfirmed: true,
      panelStamp: null,
      exportSettings: { existingFiles: 'keepBoth' }
    });
  });

  it('exports in the format of a typed image extension', async () => {
    const { save } = await import('@tauri-apps/plugin-dialog');
    named('a.jpg');
    vi.mocked(save).mockResolvedValueOnce('/Delivery/a.TIF');
    expect(await runExportJobs([planFor({ format: 'jpg' })], ['/p/a.NEF'], { saveAs: true })).toBe(1);
    expect(requests()[0]).toMatchObject({ outputFormat: 'tiff', outputFolderOrFile: '/Delivery/a.TIF' });
    // The recipe's format first, the other image formats where the dialog offers a type.
    expect(vi.mocked(save).mock.calls[0][0]?.filters?.map((f) => f.name)).toEqual([
      'JPG',
      'TIFF',
      'PNG',
      'WEBP',
      'JXL',
      'AVIF'
    ]);
  });

  it.each(['/p/a.NEF', '/p/A.nef', '/p/a.NEF.xmp', '/p/a.xmp', '/p/a.NEF.rrdata', '/p/a.cr3'])(
    'refuses %s (the original, its sidecar or no image format) and writes nothing',
    async (chosen) => {
      const { save } = await import('@tauri-apps/plugin-dialog');
      named('a.jpg');
      vi.mocked(save).mockResolvedValueOnce(chosen);
      expect(await runExportJobs([planFor({})], ['/p/a.NEF'], { saveAs: true })).toBe(0);
      expect(requests()).toEqual([]);
      expect(toast.error).toHaveBeenCalledWith(expect.stringContaining(chosen.split('/').pop()!));
    }
  );

  it("refuses a virtual copy's source file", async () => {
    const { save } = await import('@tauri-apps/plugin-dialog');
    named('a.jpg');
    vi.mocked(save).mockResolvedValueOnce('/p/a.jpg');
    expect(await runExportJobs([planFor({})], ['/p/a.jpg?vc=2'], { saveAs: true })).toBe(0);
    expect(requests()).toEqual([]);
    expect(toast.error).toHaveBeenCalledWith(expect.stringContaining('a.jpg'));
  });

  it("keeps a ticked recipe's own destination", async () => {
    const { save } = await import('@tauri-apps/plugin-dialog');
    named('a.jpg');
    vi.mocked(save).mockResolvedValueOnce('/Delivery/client.jpg');
    const handleSettingsChange = vi.fn(async () => {});
    const preset = presetFromDraft({ ...DEFAULT_RECIPE_DRAFT, where: 'choose', folder: undefined }, 'web', 'Web');
    useSettingsStore.setState({ appSettings: { exportPresets: [preset] } as never, handleSettingsChange });
    const draft = draftFromPreset(preset);
    expect(
      await runExportJobs([{ recipe: preset, draft, ...exportSettingsFromDraft(draft) }], ['/p/a.NEF'], {
        saveAs: true
      })
    ).toBe(1);
    expect(requests()[0]).toMatchObject({ outputFolderOrFile: '/Delivery/client.jpg', isExplicitFilePath: true });
    // The name offered is the one the export gives, {recipe} included.
    const preview = vi.mocked(invoke).mock.calls.find(([command]) => command === 'export_naming_preview');
    expect((preview?.[1] as { exportSettings: { recipeName: string } }).exportSettings.recipeName).toBe('Web');
    expect(handleSettingsChange).not.toHaveBeenCalled();
  });

  it("leaves Export's own one-photo file dialog as it was: no refusal, the recipe's format", async () => {
    const { save } = await import('@tauri-apps/plugin-dialog');
    named('a.jpg');
    vi.mocked(save).mockResolvedValueOnce('/p/a.TIF');
    const job = planFor({ where: 'choose', folder: undefined, format: 'jpg' });
    expect(await runExportJobs([job], ['/p/a.TIF'])).toBe(1);
    expect(requests()[0]).toMatchObject({
      outputFolderOrFile: '/p/a.TIF',
      isExplicitFilePath: true,
      outputFormat: 'jpg'
    });
    expect(requests()[0].replaceConfirmed).toBeFalsy();
    expect(vi.mocked(invoke).mock.calls.some(([command]) => command === 'save_as_target_stamp')).toBe(false);
    expect(vi.mocked(save).mock.calls[0][0]?.filters).toEqual([{ name: 'JPG', extensions: ['jpg', 'jpeg'] }]);
  });

  it('does nothing when the save dialog is cancelled', async () => {
    const { save } = await import('@tauri-apps/plugin-dialog');
    named('a.jpg');
    vi.mocked(save).mockResolvedValueOnce(null);
    useProcessStore.setState({
      exportState: { status: Status.Idle, errorMessage: '', progress: { current: 0, total: 0 } }
    });
    expect(await runExportJobs([planFor({ where: 'original' })], ['/p/a.NEF'], { saveAs: true })).toBe(0);
    expect(requests()).toEqual([]);
    expect(toast.error).not.toHaveBeenCalled();
    expect(useProcessStore.getState().exportState).toMatchObject({ status: Status.Idle, errorMessage: '' });
  });

  it('names one file for one photo and one recipe only', async () => {
    const { save } = await import('@tauri-apps/plugin-dialog');
    expect(await runExportJobs([planFor({})], ['/p/a.NEF', '/p/b.NEF'], { saveAs: true })).toBe(0);
    expect(await runExportJobs([planFor({}), planFor({})], ['/p/a.NEF'], { saveAs: true })).toBe(0);
    expect(vi.mocked(save)).not.toHaveBeenCalled();
    expect(requests()).toEqual([]);
  });
});
