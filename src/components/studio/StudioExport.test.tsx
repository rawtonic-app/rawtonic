import '../../i18n';
import i18n from 'i18next';
import { afterEach, beforeEach, expect, it, onTestFinished, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import StudioExport, { describeExportJob } from './StudioExport';
import { useEditorStore } from '../../store/useEditorStore';
import { useLibraryStore } from '../../store/useLibraryStore';
import { useProcessStore, type ExportJob } from '../../store/useProcessStore';
import { Status } from '../ui/ExportImportProperties';
import { useSettingsStore } from '../../store/useSettingsStore';
import { DEFAULT_RECIPE_DRAFT, presetFromDraft } from '../../utils/exportRecipes';
import type { AppSettings } from '../ui/AppProperties';

// Every test here mounts a big part of the app (jsdom + React): 1-6 s at host load 100 on a fast
// laptop, several times that on a slow loaded host, where the default 5 s limit failed ship runs
// without a defect (UISH2). The limit of this file only; most tests need far less, a hang still fails.
vi.setConfig({ testTimeout: 30_000 });

vi.mock('@tauri-apps/api/core', () => ({
  // The session's Output folder (G38) is where the session keeps it.
  invoke: vi.fn((command: string, args?: { directory?: string }) =>
    Promise.resolve(command === 'session_usable_folder' ? `${args?.directory}/Output` : undefined)
  )
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({
  open: vi.fn(() => Promise.resolve('/out')),
  save: vi.fn(() => Promise.resolve('/out/a.jpg'))
}));
vi.mock('react-toastify', () => ({
  toast: { error: vi.fn(), success: vi.fn(), isActive: vi.fn(() => false), update: vi.fn(), dismiss: vi.fn() }
}));

/** The exports the form queued: one request per recipe, queued together. */
const exported = () =>
  vi
    .mocked(invoke)
    .mock.calls.filter((c) => c[0] === 'export_images_batch')
    .flatMap((c) => (c[1] as { requests: Record<string, unknown>[] }).requests);

const job = (part: Partial<ExportJob>): ExportJob => ({
  id: 'j1',
  label: '30 photos as JPG',
  state: 'interrupted',
  createdAt: '',
  total: 30,
  done: 12,
  failed: 0,
  failures: [],
  ...part
});

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  localStorage.removeItem('rawtonic.export.recipes');
  useSettingsStore.setState({ appSettings: null });
  useLibraryStore.setState({
    multiSelectedPaths: ['/p/a.RAF', '/p/b.RAF'],
    sessionDirectory: null
  });
  useProcessStore.setState({
    exportQueue: [],
    exportQueueHeld: false,
    exportItems: {},
    exportPausing: [],
    exportState: {
      status: Status.Idle,
      errorMessage: '',
      progress: { current: 0, total: 0 }
    }
  });
});
afterEach(() => cleanup());

it('describes what each queued export is waiting for', () => {
  expect(describeExportJob(job({}))).toBe('Interrupted (12 of 30 exported)');
  expect(describeExportJob(job({ state: 'failed', failed: 3 }))).toBe('3 of 30 failed · 12 written');
  expect(describeExportJob(job({ state: 'queued', done: 0 }))).toBe('Waiting');
  expect(describeExportJob(job({ state: 'cancelled' }))).toBe('Cancelled (12 of 30 exported)');
});

it('lists why each photo of a failed export did not export', async () => {
  useProcessStore.setState({
    exportQueue: [
      job({
        state: 'failed',
        failed: 2,
        failures: [
          {
            path: '/p/big.RAF?vc=2',
            error: 'The image (40000 × 9000 px) is larger than this graphics card can render (16384 px per side).'
          },
          { path: '/p/b.RAF', error: 'Decoder said no' }
        ]
      })
    ]
  });
  render(<StudioExport />);
  const failures = screen.getByRole('list', {
    name: 'Photos that did not export'
  });
  const items = within(failures).getAllByRole('listitem');
  expect(items.map((item) => item.textContent)).toEqual([
    'big.RAFThe photo (40000 × 9000 px) is larger than this graphics card can render (16384 px per side).',
    'b.RAFDecoder said no'
  ]);
  const i18n = (await import('i18next')).default;
  await i18n.changeLanguage('de');
  try {
    await vi.waitFor(() =>
      expect(within(failures).getAllByRole('listitem')[0].textContent).toBe(
        'big.RAFDas Bild (40000 × 9000 px) ist größer, als diese Grafikkarte rendern kann (16384 px pro Seite).'
      )
    );
  } finally {
    await i18n.changeLanguage('en');
  }
});

it('resumes and removes interrupted exports', () => {
  useProcessStore.setState({
    exportQueue: [job({}), job({ id: 'j2', state: 'done' })]
  });
  render(<StudioExport />);
  const queue = screen.getByRole('region', { name: 'Export queue' });
  expect(within(queue).getAllByRole('listitem')).toHaveLength(1);
  fireEvent.click(screen.getByRole('button', { name: 'Resume' }));
  expect(invoke).toHaveBeenCalledWith('export_queue_resume', { job: 'j1' });
  fireEvent.click(screen.getByRole('button', { name: 'Remove' }));
  expect(invoke).toHaveBeenCalledWith('export_queue_remove', { job: 'j1' });
});

it('queues another export while one runs instead of refusing it', async () => {
  useProcessStore.setState({
    exportState: {
      status: Status.Exporting,
      errorMessage: '',
      progress: { current: 3, total: 10 }
    }
  });
  render(<StudioExport />);
  expect(screen.getByRole('button', { name: 'Cancel export' })).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Add to queue' }));
  await vi.waitFor(() =>
    expect(exported()).toContainEqual(expect.objectContaining({ paths: ['/p/a.RAF', '/p/b.RAF'] }))
  );
  // The running export's progress stays on screen.
  expect(useProcessStore.getState().exportState.progress).toEqual({
    current: 3,
    total: 10
  });
});

it('exports a session into its Output folder without asking, like Capture One', async () => {
  useLibraryStore.setState({ sessionDirectory: '/job' });
  render(<StudioExport />);
  fireEvent.click(screen.getByRole('button', { name: 'Export' }));
  await vi.waitFor(() =>
    expect(exported()).toContainEqual(
      expect.objectContaining({
        outputFolderOrFile: '/job/Output',
        isExplicitFilePath: false
      })
    )
  );
  const { open, save } = await import('@tauri-apps/plugin-dialog');
  expect(open).not.toHaveBeenCalled();
  expect(save).not.toHaveBeenCalled();
});

it('asks for the export folder when it is chosen, not again on Export', async () => {
  const { open, save } = await import('@tauri-apps/plugin-dialog');
  vi.mocked(open).mockClear();
  vi.mocked(save).mockClear();
  render(<StudioExport />);
  // Without a session the form starts on "Choose a folder…": its button asks now.
  fireEvent.click(screen.getByRole('button', { name: 'Choose a folder…' }));
  await vi.waitFor(() => expect(open).toHaveBeenCalledWith(expect.objectContaining({ directory: true })));
  await vi.waitFor(() => expect(screen.getByRole('option', { name: 'out' })).toBeTruthy());
  vi.mocked(open).mockClear();
  fireEvent.click(document.querySelector('.studio-export-submit') as HTMLButtonElement);
  await vi.waitFor(() =>
    expect(exported()).toContainEqual(
      expect.objectContaining({ outputFolderOrFile: '/out', isExplicitFilePath: false })
    )
  );
  expect(open).not.toHaveBeenCalled();
  expect(save).not.toHaveBeenCalled();
});

it('keeps the destination when the folder dialog is cancelled', async () => {
  const { open } = await import('@tauri-apps/plugin-dialog');
  vi.mocked(open).mockResolvedValueOnce(null);
  render(<StudioExport />);
  fireEvent.change(screen.getByRole('combobox', { name: 'Export destination' }), {
    target: { value: 'original' }
  });
  fireEvent.change(screen.getByRole('combobox', { name: 'Export destination' }), {
    target: { value: 'choose' }
  });
  await vi.waitFor(() => expect(open).toHaveBeenCalled());
  expect((screen.getByRole('combobox', { name: 'Export destination' }) as HTMLSelectElement).value).toBe('original');
});

it('uses saved recipes and names the open source for reuse only when ready', async () => {
  // Switching from a to b: b is not yet ready to be reused.
  const previous = useEditorStore.getState();
  useEditorStore.setState({
    selectedImage: { path: '/p/b.RAF', isReady: false } as never,
    adjustments: { exposure: 1.5 } as never
  });
  useLibraryStore.setState({ sessionDirectory: '/job' });
  try {
    render(<StudioExport />);
    fireEvent.click(document.querySelector('.studio-export-submit') as HTMLButtonElement);
    await vi.waitFor(() =>
      expect(exported()).toContainEqual(
        expect.objectContaining({ currentEditPath: null, currentEditAdjustments: null })
      )
    );
    cleanup();
    vi.mocked(invoke).mockClear();
    useEditorStore.setState({ selectedImage: { path: '/p/b.RAF', isReady: true } as never });
    render(<StudioExport />);
    fireEvent.click(document.querySelector('.studio-export-submit') as HTMLButtonElement);
    await vi.waitFor(() =>
      expect(exported()).toContainEqual(
        expect.objectContaining({ currentEditPath: '/p/b.RAF', currentEditAdjustments: null })
      )
    );
  } finally {
    useEditorStore.setState({ selectedImage: previous.selectedImage, adjustments: previous.adjustments });
  }
});

it('closes once the export is queued, the progress staying on the top bar', async () => {
  useLibraryStore.setState({ sessionDirectory: '/job' });
  const onStarted = vi.fn();
  render(<StudioExport onStarted={onStarted} />);
  fireEvent.click(screen.getByRole('button', { name: 'Export' }));
  await vi.waitFor(() => expect(onStarted).toHaveBeenCalledTimes(1));
  expect(exported()).not.toHaveLength(0);
});

it('stays open when no destination was chosen', async () => {
  const { open } = await import('@tauri-apps/plugin-dialog');
  vi.mocked(open).mockImplementation(() => Promise.resolve(null));
  try {
    const onStarted = vi.fn();
    render(<StudioExport onStarted={onStarted} />);
    const submit = document.querySelector('.studio-export-submit') as HTMLButtonElement;
    fireEvent.click(submit);
    await vi.waitFor(() => expect(open).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 0));
    expect(onStarted).not.toHaveBeenCalled();
    expect(exported()).toHaveLength(0);
  } finally {
    vi.mocked(open).mockImplementation(() => Promise.resolve('/out'));
  }
});

it("cancels the whole export when the first ticked recipe's folder is cancelled", async () => {
  const { open } = await import('@tauri-apps/plugin-dialog');
  vi.mocked(open).mockImplementation(() => Promise.resolve(null));
  try {
    const handleSettingsChange = vi.fn(async () => {});
    const recipe = (id: string, name: string) =>
      presetFromDraft({ ...DEFAULT_RECIPE_DRAFT, where: 'choose', folder: undefined }, id, name);
    useSettingsStore.setState({
      appSettings: {
        exportPresets: [recipe('web', 'Web'), recipe('print', 'Print')]
      } as unknown as AppSettings,
      handleSettingsChange
    });
    const onStarted = vi.fn();
    render(<StudioExport onStarted={onStarted} />);
    const submit = document.querySelector('.studio-export-submit') as HTMLButtonElement;
    fireEvent.click(screen.getByRole('checkbox', { name: 'Export with Web' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Export with Print' }));
    fireEvent.click(screen.getByRole('button', { name: 'Export with 2 recipes' }));
    await vi.waitFor(() => expect(open).toHaveBeenCalled());
    await vi.waitFor(() => expect(submit.disabled).toBe(false));
    // The whole export stopped: nothing queued, the second folder never
    // asked for, no error, and the dialog did not close as a started export does.
    expect(exported()).toHaveLength(0);
    expect(open).toHaveBeenCalledTimes(1);
    expect(useProcessStore.getState().exportState).toMatchObject({
      status: Status.Idle,
      errorMessage: ''
    });
    expect(onStarted).not.toHaveBeenCalled();
    // The cancelled recipe's folder is not remembered as chosen.
    expect(handleSettingsChange).not.toHaveBeenCalled();
  } finally {
    vi.mocked(open).mockImplementation(() => Promise.resolve('/out'));
  }
});

it('starts a waiting export that a cancel held', () => {
  useProcessStore.setState({
    exportQueue: [job({ state: 'queued', done: 0 })],
    exportQueueHeld: false
  });
  const { unmount } = render(<StudioExport />);
  // Not held: it starts by itself after the running one.
  expect(screen.queryByRole('button', { name: 'Start' })).toBeNull();
  unmount();
  useProcessStore.setState({ exportQueueHeld: true });
  render(<StudioExport />);
  fireEvent.click(screen.getByRole('button', { name: 'Start' }));
  expect(invoke).toHaveBeenCalledWith('export_queue_resume', { job: 'j1' });
});

it('exports once per ticked recipe, each with its own settings and place', async () => {
  const web = presetFromDraft(
    {
      ...DEFAULT_RECIPE_DRAFT,
      format: 'jpg',
      quality: 70,
      depth: 16,
      resize: true,
      resizeValue: 2048,
      metadata: true,
      stripGps: true,
      template: '{original_filename}_web',
      where: 'output'
    },
    'web',
    'Web'
  );
  const print = presetFromDraft(
    {
      ...DEFAULT_RECIPE_DRAFT,
      format: 'tiff',
      quality: 90,
      depth: 16,
      resize: false,
      resizeValue: 3000,
      metadata: true,
      stripGps: false,
      template: '{original_filename}',
      where: 'choose',
      folder: '/print'
    },
    'print',
    'Print'
  );
  const handleSettingsChange = vi.fn(async () => {});
  useSettingsStore.setState({
    appSettings: { exportPresets: [web, print] } as unknown as AppSettings,
    handleSettingsChange
  });
  useLibraryStore.setState({ sessionDirectory: '/job' });
  localStorage.removeItem('rawtonic.export.recipes');
  render(<StudioExport />);
  fireEvent.click(screen.getByRole('checkbox', { name: 'Export with Web' }));
  fireEvent.click(screen.getByRole('checkbox', { name: 'Export with Print' }));
  fireEvent.click(screen.getByRole('button', { name: 'Export with 2 recipes' }));
  await vi.waitFor(() => expect(exported()).toHaveLength(2));
  // Queued in one call, so they run together: each photo developed once.
  expect(vi.mocked(invoke).mock.calls.filter((c) => c[0] === 'export_images_batch')).toHaveLength(1);
  const calls = exported();
  expect(calls[0].displayLabel).toContain('Web · JPG · Long edge 2048 px · /job/Output');
  expect(calls[1].displayLabel).toContain('Print · TIFF · Full resolution · /print');
  expect(calls[0]).toMatchObject({
    outputFolderOrFile: '/job/Output',
    outputFormat: 'jpg'
  });
  expect((calls[0].exportSettings as { resize: unknown }).resize).toEqual({
    mode: 'longEdge',
    value: 2048,
    dontEnlarge: true
  });
  expect(calls[1]).toMatchObject({
    outputFolderOrFile: '/print',
    outputFormat: 'tiff'
  });
});

// 0.2–0.5 s whole-test duration in three full runs at host load 5–30 (vitest JSON, FTT1 2026-11-29), yet it timed out
// at 5 s in a one-worker ship run on a busy host (ship run 3); 15 s is headroom, not a prediction.
it('remembers the folder chosen for each of several recipes', { timeout: 15_000 }, async () => {
  const { open } = await import('@tauri-apps/plugin-dialog');
  vi.mocked(open).mockResolvedValueOnce('/out/web').mockResolvedValueOnce('/out/print');
  const recipe = (id: string, name: string) =>
    presetFromDraft({ ...DEFAULT_RECIPE_DRAFT, where: 'choose', folder: undefined }, id, name);
  // Like the real store: the new settings are there at once.
  const handleSettingsChange = vi.fn(async (settings: AppSettings) =>
    useSettingsStore.setState({ appSettings: settings })
  );
  useSettingsStore.setState({
    appSettings: {
      exportPresets: [recipe('web', 'Web'), recipe('print', 'Print')]
    } as unknown as AppSettings,
    handleSettingsChange
  });
  render(<StudioExport />);
  fireEvent.click(screen.getByRole('checkbox', { name: 'Export with Web' }));
  fireEvent.click(screen.getByRole('checkbox', { name: 'Export with Print' }));
  fireEvent.click(screen.getByRole('button', { name: 'Export with 2 recipes' }));
  await vi.waitFor(() => expect(exported()).toHaveLength(2));
  const saved = useSettingsStore.getState().appSettings?.exportPresets ?? [];
  expect(Object.fromEntries(saved.map((p) => [p.id, p.lastExportPath]))).toEqual({
    web: '/out/web',
    print: '/out/print'
  });
});

it('saves the form as a new recipe', () => {
  const handleSettingsChange = vi.fn(async () => {});
  useSettingsStore.setState({
    appSettings: { exportPresets: [] } as unknown as AppSettings,
    handleSettingsChange
  });
  render(<StudioExport />);
  fireEvent.change(screen.getByLabelText('New recipe name'), {
    target: { value: 'Client JPEG' }
  });
  fireEvent.click(screen.getByRole('button', { name: 'Save as recipe' }));
  expect(handleSettingsChange).toHaveBeenCalledWith(
    expect.objectContaining({
      exportPresets: [expect.objectContaining({ name: 'Client JPEG', fileFormat: 'jpeg' })]
    })
  );
});

it('localizes built-in recipe names while keeping custom names and stored IDs', async () => {
  await i18n.changeLanguage('de');
  onTestFinished(() => i18n.changeLanguage('en').then(() => undefined));
  const presets = [
    presetFromDraft(DEFAULT_RECIPE_DRAFT, 'default-hq', 'High Quality'),
    presetFromDraft(DEFAULT_RECIPE_DRAFT, 'default-fast', 'Fast (Web)'),
    presetFromDraft(DEFAULT_RECIPE_DRAFT, 'custom', 'High Quality')
  ];
  useSettingsStore.setState({ appSettings: { exportPresets: presets } as AppSettings });
  render(<StudioExport />);
  for (const name of ['Hohe Qualität', 'Schnell (Web)', 'High Quality']) {
    expect(screen.getByRole('button', { name })).toBeTruthy();
  }
  expect(useSettingsStore.getState().appSettings?.exportPresets).toEqual(presets);
});

// UXR4M-22: one click on × deleted a recipe at once, with no question and no
// undo. It asks in the row, as deleting a preset does; Cancel is focused.
it('asks before deleting a recipe and keeps it on Cancel', () => {
  const web = presetFromDraft(DEFAULT_RECIPE_DRAFT, 'web', 'Fast (Web)');
  const handleSettingsChange = vi.fn(async (settings: AppSettings) => {
    useSettingsStore.setState({ appSettings: settings });
  });
  useSettingsStore.setState({
    appSettings: { exportPresets: [web] } as unknown as AppSettings,
    handleSettingsChange
  });
  render(<StudioExport />);
  fireEvent.click(screen.getByRole('button', { name: 'Delete recipe Fast (Web)' }));
  expect(handleSettingsChange).not.toHaveBeenCalled();
  const ask = screen.getByRole('alertdialog', { name: 'Delete recipe Fast (Web)' });
  expect(ask.textContent).toContain('Delete the recipe “Fast (Web)”?');
  expect(document.activeElement).toBe(within(ask).getByRole('button', { name: 'Cancel' }));
  fireEvent.click(within(ask).getByRole('button', { name: 'Cancel' }));
  expect(handleSettingsChange).not.toHaveBeenCalled();
  expect(screen.getByRole('button', { name: 'Fast (Web)' })).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Delete recipe Fast (Web)' }));
  fireEvent.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Delete' }));
  expect(handleSettingsChange).toHaveBeenCalledWith(expect.objectContaining({ exportPresets: [] }));
});

it('saves the recipe on Return in its name field instead of exporting', () => {
  const handleSettingsChange = vi.fn(async () => {});
  useSettingsStore.setState({
    appSettings: { exportPresets: [] } as unknown as AppSettings,
    handleSettingsChange
  });
  render(<StudioExport />);
  const name = screen.getByLabelText('New recipe name');
  fireEvent.change(name, { target: { value: 'Client JPEG' } });
  // false: the key's default (submitting the form, i.e. exporting) was prevented.
  expect(fireEvent.keyDown(name, { key: 'Enter', code: 'Enter' })).toBe(false);
  expect(handleSettingsChange).toHaveBeenCalledWith(
    expect.objectContaining({
      exportPresets: [expect.objectContaining({ name: 'Client JPEG' })]
    })
  );
  expect(exported()).toHaveLength(0);
});

it('does not capitalise or correct a typed subfolder name', () => {
  render(<StudioExport />);
  const subfolder = screen.getByLabelText('Put in subfolder');
  expect(subfolder.getAttribute('autocapitalize')).toBe('off');
  expect(subfolder.getAttribute('autocorrect')).toBe('off');
  expect(subfolder.getAttribute('spellcheck')).toBe('false');
});

it('takes a typed subfolder name after a click into the empty subfolder field, and its tokens', async () => {
  render(<StudioExport />);
  fireEvent.change(screen.getByRole('combobox', { name: 'Export destination' }), {
    target: { value: 'original' }
  });
  const code = screen.getByLabelText('Put in subfolder') as HTMLInputElement;
  expect(code.value).toBe('');
  const editor = code.closest('.naming-editor') as HTMLElement;
  const field = within(editor).getByRole('group', { name: 'Naming blocks' });
  fireEvent.mouseDown(field);
  const text = within(field).getByRole('textbox') as HTMLInputElement;
  await waitFor(() => expect(document.activeElement).toBe(text));
  fireEvent.change(text, { target: { value: 'Client/' } });
  expect(code.value).toBe('Client/');
  // The same token list as the file name: the job name as a folder.
  fireEvent.click(within(editor).getByRole('button', { name: 'Add a naming token' }));
  fireEvent.keyDown(within(editor).getByRole('button', { name: 'File format' }), { key: 'Enter' });
  expect(code.value).toBe('Client/{format}');
});

it('shows a subfolder name of spaces only as no subfolder, without a slash', () => {
  render(<StudioExport />);
  fireEvent.change(screen.getByRole('combobox', { name: 'Export destination' }), {
    target: { value: 'original' }
  });
  const plan = () => document.querySelector('.studio-export-plan li span')?.textContent ?? '';
  const before = plan();
  expect(before).not.toContain(' / ');
  fireEvent.change(screen.getByLabelText('Put in subfolder'), {
    target: { value: '   ' }
  });
  expect(plan()).toBe(before);
  expect(plan()).not.toContain(' / ');
  fireEvent.change(screen.getByLabelText('Put in subfolder'), {
    target: { value: ' Web ' }
  });
  expect(plan()).toContain('Next to the originals / Web');
});

/** Sets every export setting the inherited panel had through the Studio form. */
async function fillEverything() {
  const { open } = await import('@tauri-apps/plugin-dialog');
  vi.mocked(open).mockResolvedValueOnce('/marks/logo.png');
  const change = (label: string, value: string) =>
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  const tick = (label: string) => fireEvent.click(screen.getByLabelText(label));
  change('Format', 'webp');
  change('WebP quality', '72');
  change('Put in subfolder', 'Web/small');
  tick('Keep the folder structure');
  tick('Date files with the capture time');
  tick('Resize to fit');
  change('Resize mode', 'megapixels');
  change('Megapixels (MP)', '2.5');
  tick('Don’t enlarge');
  tick('Add a watermark');
  fireEvent.click(screen.getByRole('button', { name: 'Choose watermark image' }));
  await screen.findByText('logo.png');
  fireEvent.click(screen.getByRole('radio', { name: 'Top left' }));
  change('Width (% of short edge)', '15');
  change('Inset (% of short edge)', '2');
  change('Opacity (%)', '50');
  fireEvent.click(screen.getByText('More'));
  tick('Add a border');
  change('Border measured on', 'eachEdge');
  change('Left and right (%)', '3');
  change('Top and bottom (%)', '1.5');
  change('Border color', '#000000');
  tick('Pad to an aspect ratio');
  change('Ratio width', '4');
  change('Ratio height', '5');
  change('Canvas color', '#eeeeee');
  tick('Also export each mask');
}

const everyExportSetting = {
  jpegQuality: 72,
  preserveTimestamps: false,
  resize: { mode: 'megapixels', value: 2.5, dontEnlarge: false },
  border: {
    basis: 'eachEdge',
    horizontalPercent: 3,
    verticalPercent: 1.5,
    color: '#000000'
  },
  pad: { ratioWidth: 4, ratioHeight: 5, color: '#eeeeee' },
  watermark: {
    path: '/marks/logo.png',
    anchor: 'topLeft',
    scale: 15,
    spacing: 2,
    opacity: 50
  },
  exportMasks: true,
  preserveFolders: true,
  destinationType: 'customFolder',
  subfolder: 'Web/small'
};

// 0.7–1.1 s whole-test duration in three full runs at host load 5–30 (vitest JSON, FTT1 2026-11-29): about 25 form edits.
// It timed out at 5 s in a one-worker ship run on a busy host; 15 s is headroom, not a prediction.
it('exports with every setting of the former advanced panel', { timeout: 15_000 }, async () => {
  render(<StudioExport />);
  await fillEverything();
  fireEvent.click(screen.getByRole('button', { name: 'Choose destination & export' }));
  await vi.waitFor(() =>
    expect(exported()).toContainEqual(
      expect.objectContaining({
        outputFolderOrFile: '/out',
        isExplicitFilePath: false,
        outputFormat: 'webp',
        exportSettings: expect.objectContaining(everyExportSetting)
      })
    )
  );
});

// 0.8–1.2 s whole-test duration in three full runs at host load 5–30 (vitest JSON, FTT1 2026-11-29): about 25 form edits.
// It timed out at 5 s in a one-worker ship run on a busy host; 15 s is headroom, not a prediction.
it('saves every setting in a recipe and exports it again from the recipe', { timeout: 15_000 }, async () => {
  const handleSettingsChange = vi.fn(async () => {});
  useSettingsStore.setState({
    appSettings: { exportPresets: [] } as unknown as AppSettings,
    handleSettingsChange
  });
  const { unmount } = render(<StudioExport />);
  await fillEverything();
  fireEvent.change(screen.getByLabelText('New recipe name'), {
    target: { value: 'Web' }
  });
  fireEvent.click(screen.getByRole('button', { name: 'Save as recipe' }));
  const saved = (handleSettingsChange.mock.calls[0] as unknown as [AppSettings])[0].exportPresets![0];
  expect(saved).toMatchObject({
    fileFormat: 'webp',
    jpegQuality: 72,
    resizeMode: 'megapixels',
    resizeValue: 2.5,
    dontEnlarge: false,
    subfolder: 'Web/small',
    preserveFolders: true,
    preserveTimestamps: false,
    exportMasks: true,
    enableWatermark: true,
    watermarkPath: '/marks/logo.png',
    watermarkAnchor: 'topLeft',
    watermarkScale: 15,
    watermarkSpacing: 2,
    watermarkOpacity: 50,
    enableBorder: true,
    borderBasis: 'eachEdge',
    borderHorizontalPercent: 3,
    borderVerticalPercent: 1.5,
    borderColor: '#000000',
    enablePad: true,
    padRatioWidth: 4,
    padRatioHeight: 5,
    padColor: '#eeeeee'
  });
  unmount();
  // A fresh form, the recipe ticked: its settings reach the export.
  useSettingsStore.setState({
    appSettings: { exportPresets: [saved] } as unknown as AppSettings
  });
  localStorage.removeItem('rawtonic.export.recipes');
  render(<StudioExport />);
  fireEvent.click(screen.getByRole('checkbox', { name: 'Export with Web' }));
  fireEvent.click(screen.getByRole('button', { name: 'Export with Web' }));
  await vi.waitFor(() =>
    expect(exported()).toContainEqual(
      expect.objectContaining({
        outputFormat: 'webp',
        exportSettings: expect.objectContaining(everyExportSetting)
      })
    )
  );
  // Showing the recipe fills the form with it.
  fireEvent.click(screen.getByRole('button', { name: 'Web' }));
  expect((screen.getByLabelText('Format') as HTMLSelectElement).value).toBe('webp');
  expect((screen.getByLabelText('Megapixels (MP)') as HTMLInputElement).value).toBe('2.5');
  expect((screen.getByRole('radio', { name: 'Top left' }) as HTMLInputElement).checked).toBe(true);
});

it("saves a shown recipe's changes to it, so a ticked recipe exports what it shows", async () => {
  const web = presetFromDraft({ ...DEFAULT_RECIPE_DRAFT, quality: 80 }, 'web', 'Web');
  const handleSettingsChange = vi.fn(async (settings: AppSettings) => {
    useSettingsStore.setState({ appSettings: settings });
  });
  useSettingsStore.setState({
    appSettings: { exportPresets: [web] } as unknown as AppSettings,
    handleSettingsChange
  });
  render(<StudioExport />);
  fireEvent.change(screen.getByLabelText('JPEG quality'), {
    target: { value: '70' }
  });
  fireEvent.click(screen.getByRole('checkbox', { name: 'Export with Web' }));
  // The unsaved settings are named as such, and not exported now.
  expect(screen.getByText('Current settings. The ticked recipes export with their own settings.')).toBeTruthy();
  const plan = screen.getByRole('region', { name: 'This export' });
  expect(plan.textContent).toContain('Web');
  expect(plan.textContent).toContain('quality 80');
  // With recipes listed, Current settings lines up with their names (a tick box's width in).
  expect(screen.getByRole('button', { name: 'Current settings' }).closest('ul')?.classList).toContain('has-recipes');
  // Showing the recipe and changing it changes the plan at once and the
  // saved recipe shortly after; no separate update step.
  fireEvent.click(screen.getByRole('button', { name: 'Web' }));
  expect(screen.getByText('Editing the recipe Web. Changes are saved to it.')).toBeTruthy();
  fireEvent.change(screen.getByLabelText('JPEG quality'), {
    target: { value: '100' }
  });
  expect(plan.textContent).toContain('quality 100');
  await vi.waitFor(() => expect(useSettingsStore.getState().appSettings?.exportPresets?.[0].jpegQuality).toBe(100));
  // Current settings come back as they were left.
  fireEvent.click(screen.getByRole('button', { name: 'Current settings' }));
  expect((screen.getByLabelText('JPEG quality') as HTMLInputElement).value).toBe('70');
});

it('puts Current settings flush with the text above when no recipe is saved', () => {
  useSettingsStore.setState({ appSettings: { exportPresets: [] } as unknown as AppSettings });
  render(<StudioExport />);
  expect(screen.getByRole('button', { name: 'Current settings' }).closest('ul')?.classList).not.toContain(
    'has-recipes'
  );
});

it('a JPEG file size limit replaces the quality with auto and shows in the plan', () => {
  render(<StudioExport />);
  const quality = screen.getByLabelText('JPEG quality') as HTMLInputElement;
  expect(quality.disabled).toBe(false);
  fireEvent.click(screen.getByRole('checkbox', { name: 'Limit file size to' }));
  fireEvent.change(screen.getByLabelText('File size limit in KB'), { target: { value: '800' } });
  expect(quality.disabled).toBe(true);
  expect(quality.value).toBe('auto');
  expect(screen.getByRole('region', { name: 'This export' }).textContent).toContain('≤ 800 KB');
  // Another format has no size limit.
  fireEvent.change(screen.getByLabelText('Format'), { target: { value: 'webp' } });
  expect(screen.queryByRole('checkbox', { name: 'Limit file size to' })).toBeNull();
  expect((screen.getByLabelText('WebP quality') as HTMLInputElement).disabled).toBe(false);
});

it('offers every image format the export writes', () => {
  render(<StudioExport />);
  const formats = Array.from((screen.getByLabelText('Format') as HTMLSelectElement).options).map((o) => o.value);
  expect(formats).toEqual(['jpg', 'tiff', 'png', 'webp', 'jxl', 'avif', 'cube']);
  fireEvent.change(screen.getByLabelText('Format'), {
    target: { value: 'jxl' }
  });
  expect(screen.getByText('Quality 100 is lossless.')).toBeTruthy();
  fireEvent.change(screen.getByLabelText('Format'), {
    target: { value: 'avif' }
  });
  expect(screen.getByLabelText('AVIF quality')).toBeTruthy();
});

it('resizes by long edge, short edge, width, height, megapixels or percentage', async () => {
  render(<StudioExport />);
  fireEvent.click(screen.getByLabelText('Resize to fit'));
  const modes = Array.from((screen.getByLabelText('Resize mode') as HTMLSelectElement).options).map((o) => o.value);
  expect(modes).toEqual(['longEdge', 'shortEdge', 'width', 'height', 'dimensions', 'megapixels', 'percentage']);
  fireEvent.change(screen.getByLabelText('Resize mode'), {
    target: { value: 'percentage' }
  });
  // Another unit starts from a sensible value instead of 3000 %.
  expect((screen.getByLabelText('Percentage (%)') as HTMLInputElement).value).toBe('50');
  fireEvent.click(screen.getByRole('button', { name: 'Choose destination & export' }));
  await vi.waitFor(() =>
    expect(exported()).toContainEqual(
      expect.objectContaining({
        exportSettings: expect.objectContaining({
          resize: { mode: 'percentage', value: 50, dontEnlarge: true }
        })
      })
    )
  );
});

it('holds the export until a watermark image is chosen or a subfolder is valid', () => {
  render(<StudioExport />);
  const submit = () =>
    screen.getByRole('button', {
      name: 'Choose destination & export'
    }) as HTMLButtonElement;
  fireEvent.click(screen.getByLabelText('Add a watermark'));
  expect(screen.getByRole('alert').textContent).toMatch(/Choose a watermark image/);
  expect(submit().disabled).toBe(true);
  fireEvent.click(screen.getByLabelText('Add a watermark'));
  expect(submit().disabled).toBe(false);
  fireEvent.change(screen.getByLabelText('Put in subfolder'), {
    target: { value: '../elsewhere' }
  });
  expect(screen.getByRole('alert').textContent).toMatch(/inside the destination/);
  expect(submit().disabled).toBe(true);
});

it('shows the estimated file size for the current settings', async () => {
  vi.mocked(invoke).mockImplementation(
    (command: string) => Promise.resolve(command === 'estimate_export_sizes' ? 12_400_000 : undefined) as never
  );
  render(<StudioExport />);
  expect(
    await screen.findByText('Estimated size: about 12.4 MB (6.2 MB per file)', {}, { timeout: 2000 })
  ).toBeTruthy();
  expect(invoke).toHaveBeenCalledWith(
    'estimate_export_sizes',
    expect.objectContaining({
      paths: ['/p/a.RAF', '/p/b.RAF'],
      outputFormat: 'jpg'
    })
  );
  vi.mocked(invoke).mockImplementation(() => Promise.resolve() as never);
});

it.each([
  ['ONNX Runtime (WebGPU, fp16)', 'fast', true, null],
  ['Core ML', 'full', false, null],
  // Offline without the Fast files: Full, which the installed model can export.
  ['ONNX Runtime (CUDA, fp16)', 'full', true, 'download failed']
])('starts a new Super Resolution recipe on %s as %s', async (backend, expected, fastByDefault, fastError) => {
  vi.mocked(invoke).mockImplementation(
    (command: string) =>
      Promise.resolve(
        command === 'prepare_super_resolution' ? { backend, fastByDefault, fastError } : undefined
      ) as never
  );
  render(<StudioExport />);
  fireEvent.click(screen.getByLabelText('Super Resolution (2×, AI)'));
  // Prepared first: the select shows Full while the default is still open.
  await screen.findByText(`Super Resolution model ready (${backend}).`);
  const quality = screen.getByRole('option', { name: 'Fast' }).closest('select')!;
  await waitFor(() => expect(quality.value).toBe(expected));
  vi.mocked(invoke).mockImplementation(() => Promise.resolve() as never);
});

it('exports the form with Super Resolution only once its default quality is set', async () => {
  let prepared: (value: unknown) => void = () => {};
  vi.mocked(invoke).mockImplementation(
    (command: string) =>
      (command === 'prepare_super_resolution'
        ? new Promise((resolve) => (prepared = resolve))
        : Promise.resolve(undefined)) as never
  );
  render(<StudioExport />);
  fireEvent.click(screen.getByLabelText('Super Resolution (2×, AI)'));
  const submit = document.querySelector('.studio-export-submit') as HTMLButtonElement;
  expect(submit.disabled).toBe(true);
  prepared({ backend: 'ONNX Runtime (CUDA, fp16)', fastByDefault: true, fastError: null });
  await waitFor(() => expect(submit.disabled).toBe(false));
  vi.mocked(invoke).mockImplementation(() => Promise.resolve() as never);
});

it('saves a Super Resolution recipe with its default quality while another recipe is ticked', async () => {
  let prepared: (value: unknown) => void = () => {};
  vi.mocked(invoke).mockImplementation(
    (command: string) =>
      (command === 'prepare_super_resolution'
        ? new Promise((resolve) => (prepared = resolve))
        : Promise.resolve(undefined)) as never
  );
  const handleSettingsChange = vi.fn(async () => {});
  const web = presetFromDraft(DEFAULT_RECIPE_DRAFT, 'web', 'Web');
  useSettingsStore.setState({
    appSettings: { exportPresets: [web] } as unknown as AppSettings,
    handleSettingsChange
  });
  render(<StudioExport />);
  fireEvent.click(screen.getByRole('checkbox', { name: 'Export with Web' }));
  fireEvent.click(screen.getByLabelText('Super Resolution (2×, AI)'));
  fireEvent.change(screen.getByLabelText('New recipe name'), { target: { value: 'Big prints' } });
  const save = screen.getByRole('button', { name: 'Save as recipe' }) as HTMLButtonElement;
  const submit = document.querySelector('.studio-export-submit') as HTMLButtonElement;
  // Until the model is prepared the form's default quality is open: it is not saved. The ticked
  // Web recipe does not use the form, so its export does not wait.
  expect(save.disabled).toBe(true);
  expect(submit.disabled).toBe(false);
  expect(invoke).toHaveBeenCalledWith('prepare_super_resolution');
  prepared({ backend: 'ONNX Runtime (WebGPU, fp16)', fastByDefault: true, fastError: null });
  await waitFor(() => expect(save.disabled).toBe(false));
  fireEvent.click(save);
  expect(handleSettingsChange).toHaveBeenCalledWith(
    expect.objectContaining({
      exportPresets: [web, expect.objectContaining({ name: 'Big prints', superResolutionQuality: 'fast' })]
    })
  );
  vi.mocked(invoke).mockImplementation(() => Promise.resolve() as never);
});

it('offers output sharpening for screen and for print', () => {
  render(<StudioExport />);
  expect(screen.queryByLabelText('Sharpening amount')).toBeNull();
  fireEvent.change(screen.getByLabelText('Sharpen for'), {
    target: { value: 'screen' }
  });
  expect((screen.getByLabelText('Sharpening radius') as HTMLInputElement).value).toBe('0.8');
  fireEvent.change(screen.getByLabelText('Sharpen for'), {
    target: { value: 'print' }
  });
  expect(screen.queryByLabelText('Sharpening radius')).toBeNull();
  fireEvent.change(screen.getByLabelText('Viewing distance (cm)'), {
    target: { value: '100' }
  });
  expect(screen.getByText(/Radius 3\.4 px/)).toBeTruthy();
});

it('resizes to a box turned to each photo', () => {
  render(<StudioExport />);
  fireEvent.click(screen.getByLabelText('Resize to fit'));
  fireEvent.change(screen.getByLabelText('Resize mode'), {
    target: { value: 'dimensions' }
  });
  expect((screen.getByLabelText('Dimensions (px)') as HTMLInputElement).value).toBe('3000');
  expect((screen.getByLabelText('Dimensions other side (px)') as HTMLInputElement).value).toBe('2000');
  expect(screen.getByText(/turned to each photo's orientation/)).toBeTruthy();
});

it('makes a text watermark in an installed font', async () => {
  vi.mocked(invoke).mockImplementation(
    (name: string) =>
      Promise.resolve(name === 'list_font_families' ? ['Avenir Next', 'Helvetica Neue'] : undefined) as never
  );
  render(<StudioExport />);
  fireEvent.click(screen.getByLabelText('Add a watermark'));
  fireEvent.change(screen.getByLabelText('Watermark kind'), {
    target: { value: 'text' }
  });
  const font = (await screen.findByRole('option', { name: 'Avenir Next' })).closest('select')!;
  fireEvent.change(font, { target: { value: 'Avenir Next' } });
  fireEvent.change(screen.getByLabelText('Watermark text'), {
    target: { value: '' }
  });
  expect(screen.getByText('Enter the watermark text or turn the watermark off.')).toBeTruthy();
  fireEvent.change(screen.getByLabelText('Watermark text'), {
    target: { value: '© Studio' }
  });
  expect(screen.queryByText('Enter the watermark text or turn the watermark off.')).toBeNull();
});

it('exports into a wide colour space in every image format', async () => {
  useLibraryStore.setState({ sessionDirectory: '/job' });
  render(<StudioExport />);
  const space = screen.getByLabelText('Color space') as HTMLSelectElement;
  expect(space.value).toBe('srgb');
  fireEvent.change(space, { target: { value: 'proPhoto' } });
  expect(screen.getByText(/ProPhoto RGB needs 16-bit TIFF/)).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Export' }));
  await vi.waitFor(() =>
    expect(exported()).toContainEqual(
      expect.objectContaining({
        exportSettings: expect.objectContaining({ colorSpace: 'proPhoto' })
      })
    )
  );
  fireEvent.change(screen.getByLabelText('Format'), {
    target: { value: 'avif' }
  });
  expect(space.disabled).toBe(false);
  expect(space.value).toBe('proPhoto');
});

it("offers a single photo's file the name the export engine gives it", async () => {
  useLibraryStore.setState({ multiSelectedPaths: ['/p/a.RAF'] });
  vi.mocked(invoke).mockImplementation(((command: string) =>
    Promise.resolve(
      command === 'export_naming_preview' ? { folder: '', name: '20261011_a.jpg' } : undefined
    )) as never);
  render(<StudioExport />);
  fireEvent.change(screen.getByLabelText('Naming preset'), { target: { value: 'builtin:1' } });
  fireEvent.click(screen.getByRole('button', { name: 'Choose destination & export' }));
  const { save } = await import('@tauri-apps/plugin-dialog');
  await vi.waitFor(() => expect(save).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: '20261011_a.jpg' })));
  expect(invoke).toHaveBeenCalledWith(
    'export_naming_preview',
    expect.objectContaining({
      path: '/p/a.RAF',
      exportSettings: expect.objectContaining({ nameTemplate: '{date:yyyymmdd}_{orig_base}' })
    })
  );
});

it('sends a custom counter start to batch exports and uses it in the single-file save dialog', async () => {
  render(<StudioExport />);
  fireEvent.change(screen.getByLabelText('Filename template'), { target: { value: 'Image_{seq}' } });
  fireEvent.change(screen.getByLabelText('Counter starts at'), { target: { value: '98' } });
  fireEvent.click(screen.getByRole('button', { name: 'Choose destination & export' }));
  await vi.waitFor(() =>
    expect(exported()).toContainEqual(
      expect.objectContaining({
        exportSettings: expect.objectContaining({ sequenceStart: 98 })
      })
    )
  );
  cleanup();
  useProcessStore.setState({
    exportState: { status: Status.Idle, errorMessage: '', progress: { current: 0, total: 0 } }
  });
  useLibraryStore.setState({ multiSelectedPaths: ['/p/a.RAF'] });
  render(<StudioExport />);
  fireEvent.change(screen.getByLabelText('Filename template'), { target: { value: 'Image_{seq}' } });
  fireEvent.change(screen.getByLabelText('Counter starts at'), { target: { value: '0' } });
  fireEvent.click(screen.getByRole('button', { name: 'Choose destination & export' }));
  const { save } = await import('@tauri-apps/plugin-dialog');
  // The name offered is the one the backend gives the photo with that start.
  await vi.waitFor(() =>
    expect(invoke).toHaveBeenCalledWith(
      'export_naming_preview',
      expect.objectContaining({
        exportSettings: expect.objectContaining({ nameTemplate: 'Image_{seq}', sequenceStart: 0 })
      })
    )
  );
  await vi.waitFor(() => expect(save).toHaveBeenCalled());
});

it('shows a translated summary with backend export details as secondary text', () => {
  useProcessStore.setState({
    exportState: { status: Status.Error, errorMessage: 'EIO: cannot write', progress: { current: 0, total: 0 } }
  });
  render(<StudioExport />);
  const alert = screen.getByRole('alert');
  expect(within(alert).getByText('The operation could not be completed.')).toBeTruthy();
  expect(within(alert).getByText('EIO: cannot write').tagName).toBe('SMALL');
});

it('retains specific German translations for known export failures', async () => {
  await i18n.changeLanguage('de');
  try {
    useProcessStore.setState({
      exportState: { status: Status.Error, errorMessage: '3 of 12 exports failed', progress: { current: 0, total: 0 } }
    });
    render(<StudioExport />);
    const alert = screen.getByRole('alert');
    expect(alert.textContent).toContain('Der Vorgang konnte nicht abgeschlossen werden.');
    expect(within(alert).getByText('3 von 12 Exporten fehlgeschlagen').tagName).toBe('SMALL');
  } finally {
    await i18n.changeLanguage('en');
  }
});

it('discloses copyright retention and offers opt-in contact retention when stripping metadata', () => {
  useSettingsStore.setState({ appSettings: { exportPresets: [] } as unknown as AppSettings });
  render(<StudioExport />);
  fireEvent.click(screen.getByLabelText('Include metadata'));
  expect(screen.getByText(/Stripped exports retain creator, copyright/).textContent).toContain('postal address');
  const include = screen.getByLabelText('Include creator contact details') as HTMLInputElement;
  expect(include.disabled).toBe(false);
  expect(include.checked).toBe(false);
  fireEvent.click(include);
  expect(include.checked).toBe(true);
});

it('keeps a visible edge on its footer buttons in Windows contrast themes', () => {
  useProcessStore.setState({
    exportState: { status: Status.Exporting, errorMessage: '', progress: { current: 1, total: 2 } }
  });
  render(<StudioExport />);
  const footer = document.querySelector('.studio-export-form footer');
  expect(footer).toBeTruthy();
  // Cancel and Export are plain buttons; the forced-colours rule of
  // studio.css (checked by forcedColors.test.ts) gives them their edge.
  const buttons = [...footer!.querySelectorAll('button')];
  expect(buttons.length).toBeGreaterThan(1);
  expect(buttons.every((button) => !button.classList.contains('studio-button'))).toBe(true);
  expect(buttons.map((button) => button.textContent)).toEqual(['Cancel export', 'Add to queue']);
});

it('sends the job name and a folder template, and remembers the job name for the library', async () => {
  useLibraryStore.setState({ sessionDirectory: '/Shoots/Wedding', multiSelectedPaths: ['/p/a.RAF', '/p/b.RAF'] });
  localStorage.removeItem('rawtonic.export.job:/Shoots/Wedding');
  render(<StudioExport />);
  const job = screen.getByLabelText('Job name') as HTMLInputElement;
  // Unset, the job is the library's name, as {job} on import.
  expect(job.value).toBe('Wedding');
  fireEvent.change(job, { target: { value: 'Acme' } });
  fireEvent.change(screen.getByLabelText('Put in subfolder'), { target: { value: '{job}/{date}/{format}' } });
  fireEvent.click(screen.getByRole('button', { name: 'Export' }));
  await vi.waitFor(() =>
    expect(exported()).toContainEqual(
      expect.objectContaining({
        exportSettings: expect.objectContaining({ jobName: 'Acme', subfolder: '{job}/{date}/{format}' })
      })
    )
  );
  cleanup();
  useProcessStore.setState({
    exportState: { status: Status.Idle, errorMessage: '', progress: { current: 0, total: 0 } }
  });
  render(<StudioExport />);
  expect((screen.getByLabelText('Job name') as HTMLInputElement).value).toBe('Acme');
  fireEvent.change(screen.getByLabelText('Put in subfolder'), { target: { value: '{job}/../x' } });
  expect((screen.getByRole('button', { name: 'Export' }) as HTMLButtonElement).disabled).toBe(true);
});

it('remembers the last form settings per library and starts the next dialog there', () => {
  useLibraryStore.setState({ sessionDirectory: '/Shoots/Wedding' });
  render(<StudioExport />);
  fireEvent.change(screen.getByLabelText('Format'), { target: { value: 'tiff' } });
  fireEvent.change(screen.getByLabelText('Put in subfolder'), { target: { value: '{job}/{format}' } });
  cleanup();
  render(<StudioExport />);
  expect((screen.getByLabelText('Format') as HTMLSelectElement).value).toBe('tiff');
  expect((screen.getByLabelText('Put in subfolder') as HTMLInputElement).value).toBe('{job}/{format}');
  // Another library keeps its own, starting from the defaults.
  cleanup();
  useLibraryStore.setState({ sessionDirectory: '/Shoots/Other' });
  render(<StudioExport />);
  expect((screen.getByLabelText('Format') as HTMLSelectElement).value).toBe('jpg');
  expect((screen.getByLabelText('Put in subfolder') as HTMLInputElement).value).toBe('');
});

it("shows the footer's destination with the subfolder rendered for the first photo", async () => {
  vi.mocked(invoke).mockImplementation(((command: string) =>
    Promise.resolve(
      command === 'export_naming_preview' ? { folder: 'Acme/2026-10-11/jpg', name: 'a.jpg' } : undefined
    )) as never);
  useLibraryStore.setState({ sessionDirectory: '/Shoots/Wedding' });
  render(<StudioExport />);
  fireEvent.change(screen.getByLabelText('Put in subfolder'), { target: { value: '{job}/{date}/{format}' } });
  const plan = () => document.querySelector('.studio-export-plan li span')?.textContent ?? '';
  await vi.waitFor(() => expect(plan()).toContain('Acme/2026-10-11/jpg'));
  expect(plan()).not.toContain('{job}');
  expect(invoke).toHaveBeenCalledWith('export_naming_preview', expect.objectContaining({ path: '/p/a.RAF' }));
});

it('shows the destination without a subfolder when the template renders empty for the photo', async () => {
  vi.mocked(invoke).mockImplementation(((command: string) =>
    Promise.resolve(command === 'export_naming_preview' ? { folder: '', name: 'a.jpg' } : undefined)) as never);
  render(<StudioExport />);
  fireEvent.change(screen.getByLabelText('Put in subfolder'), { target: { value: '{title}' } });
  const plan = () => document.querySelector('.studio-export-plan li span')?.textContent ?? '';
  await vi.waitFor(() => expect(vi.mocked(invoke)).toHaveBeenCalledWith('export_naming_preview', expect.anything()));
  await vi.waitFor(() => expect(plan()).not.toContain('{title}'));
});

it('accepts a typed lossless JXL quality of 100', () => {
  render(<StudioExport />);
  fireEvent.change(screen.getByLabelText('Format'), { target: { value: 'jxl' } });
  const input = screen.getByLabelText('JPEG XL quality') as HTMLInputElement;
  fireEvent.change(input, { target: { value: '100' } });
  expect(input.value).toBe('100');
});

it('does not start a ticked recipe that asks for provenance without a signing certificate', async () => {
  const signed = presetFromDraft(
    { ...DEFAULT_RECIPE_DRAFT, format: 'jpg', where: 'output', provenance: true, provenanceAuthor: false },
    'signed',
    'Signed'
  );
  useSettingsStore.setState({
    appSettings: { exportPresets: [signed] } as unknown as AppSettings,
    handleSettingsChange: vi.fn(async () => {})
  });
  useLibraryStore.setState({ sessionDirectory: '/job' });
  render(<StudioExport />);
  fireEvent.click(screen.getByRole('checkbox', { name: 'Export with Signed' }));
  // The default mock answers `provenance_identity` with no identity.
  const alert = await screen.findByText(/Provenance \(C2PA\) cannot sign Signed/);
  expect(alert).toBeTruthy();
  const submit = screen.getByRole('button', { name: 'Export with Signed' }) as HTMLButtonElement;
  expect(submit.disabled).toBe(true);
  fireEvent.click(submit);
  expect(exported()).toHaveLength(0);
});

it("reviews a ticked recipe's manifest and queues it with the certificate shown", async () => {
  const identity = {
    kind: 'generated',
    signer: 'Studio',
    issuer: 'Studio (local certificate authority)',
    validUntil: '2031-01-01T00:00:00Z',
    algorithm: 'ES256',
    fingerprint: 'f1',
    subject: 'CN=Studio, O=Rawtonic local identity (unverified)',
    expired: false
  };
  const original = vi.mocked(invoke).getMockImplementation();
  onTestFinished(() => {
    vi.mocked(invoke).mockImplementation(original!);
  });
  vi.mocked(invoke).mockImplementation(((command: string, args?: { directory?: string }) => {
    if (command === 'provenance_identity') return Promise.resolve(identity);
    if (command === 'export_provenance_preview')
      return Promise.resolve({
        manifest: {
          generator: 'Rawtonic',
          generatorVersion: '0.1.0',
          ingredientTitle: 'a.RAF',
          actions: [{ action: 'c2pa.opened' }],
          author: 'Ada'
        },
        identity,
        formatError: null
      });
    return Promise.resolve(command === 'session_usable_folder' ? `${args?.directory}/Output` : undefined);
  }) as never);
  const signed = presetFromDraft(
    { ...DEFAULT_RECIPE_DRAFT, format: 'jpg', where: 'output', provenance: true, provenanceAuthor: true },
    'signed',
    'Signed'
  );
  useSettingsStore.setState({
    appSettings: { exportPresets: [signed] } as unknown as AppSettings,
    handleSettingsChange: vi.fn(async () => {})
  });
  useLibraryStore.setState({ sessionDirectory: '/job' });
  render(<StudioExport />);
  fireEvent.click(screen.getByRole('checkbox', { name: 'Export with Signed' }));
  // The form's own option is off; the ticked recipe's manifest is reviewed.
  expect(await screen.findByRole('region', { name: 'What goes into the manifest: Signed' })).toBeTruthy();
  // The embedded certificate is shown: recipients can read it.
  expect(screen.getByText('CN=Studio, O=Rawtonic local identity (unverified)')).toBeTruthy();
  expect(screen.getByText('Ada')).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Export with Signed' }));
  await vi.waitFor(() => expect(exported()).toHaveLength(1));
  expect((exported()[0].exportSettings as { provenance: unknown }).provenance).toEqual({
    includeAuthor: true,
    signer: 'f1'
  });
});

it('offers Save As beside Export for one photo only, and exports the named file with the form', async () => {
  const { save } = await import('@tauri-apps/plugin-dialog');
  // Several photos: a folder export only.
  const { unmount } = render(<StudioExport />);
  expect(screen.queryByRole('button', { name: 'Save As…' })).toBeNull();
  unmount();
  useLibraryStore.setState({ multiSelectedPaths: ['/p/a.RAF'], sessionDirectory: '/job' });
  render(<StudioExport />);
  fireEvent.change(screen.getByRole('combobox', { name: 'Export destination' }), { target: { value: 'original' } });
  vi.mocked(save).mockResolvedValueOnce('/Delivery/a print.jpg');
  fireEvent.click(screen.getByRole('button', { name: 'Save As…' }));
  await vi.waitFor(() =>
    expect(exported()).toEqual([
      expect.objectContaining({
        paths: ['/p/a.RAF'],
        outputFolderOrFile: '/Delivery/a print.jpg',
        isExplicitFilePath: true,
        exportSettings: expect.objectContaining({ destinationType: 'customFolder' })
      })
    ])
  );
  // The form's Export still exports beside the original, without a dialog.
  vi.mocked(save).mockClear();
  fireEvent.click(document.querySelector('.studio-export-submit') as HTMLButtonElement);
  await vi.waitFor(() => expect(exported()).toHaveLength(2));
  expect(exported()[1]).toMatchObject({ isExplicitFilePath: false });
  expect(save).not.toHaveBeenCalled();
});

it('keeps Save As available when only the subfolder, which it does not use, is invalid', async () => {
  const { save } = await import('@tauri-apps/plugin-dialog');
  useLibraryStore.setState({ multiSelectedPaths: ['/p/a.RAF'], sessionDirectory: '/job' });
  render(<StudioExport />);
  fireEvent.change(screen.getByLabelText('Put in subfolder'), { target: { value: '../Delivery' } });
  expect((document.querySelector('.studio-export-submit') as HTMLButtonElement).disabled).toBe(true);
  const saveAs = screen.getByRole('button', { name: 'Save As…' }) as HTMLButtonElement;
  expect(saveAs.disabled).toBe(false);
  vi.mocked(save).mockResolvedValueOnce('/Delivery/a.jpg');
  fireEvent.click(saveAs);
  await vi.waitFor(() =>
    expect(exported()).toEqual([
      expect.objectContaining({
        outputFolderOrFile: '/Delivery/a.jpg',
        exportSettings: expect.objectContaining({ subfolder: '' })
      })
    ])
  );
});
