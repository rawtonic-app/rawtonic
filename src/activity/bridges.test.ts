// @vitest-environment jsdom
import { act } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  notePartialPaste,
  noteWriteError,
  registerPhotoReload,
  resetActivityBridges,
  startActivityBridges
} from './bridges';
import { resetActivityStore, useActivityStore } from '../store/useActivityStore';
import { useEditorStore } from '../store/useEditorStore';
import { useProcessStore, type ExportJob } from '../store/useProcessStore';
import { Invokes } from '../components/ui/AppProperties';
import { submitPhotoWrite } from '../utils/photoWrites';
import { followRenamedPaths } from '../utils/pathKeyedState';
import { useDuplicatesDialog } from '../utils/duplicates';
import '../i18n';
import i18n from 'i18next';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => undefined) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }));

const handlers = new Map<string, (event: { payload: unknown }) => void>();
const entry = (id: string) => useActivityStore.getState().entries.find((e) => e.id === id);
const job = (part: Partial<ExportJob>): ExportJob => ({
  id: 'j1',
  label: '3 photos as JPG',
  state: 'running',
  createdAt: '',
  total: 3,
  done: 0,
  failed: 0,
  failures: [],
  ...part
});
let stop: () => void;

beforeEach(() => {
  localStorage.clear();
  resetActivityStore();
  resetActivityBridges();
  handlers.clear();
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    handlers.set(event, handler as (event: { payload: unknown }) => void);
    return () => handlers.delete(event);
  });
  useProcessStore.setState({ exportQueue: [], exportQueueHeld: false, activeAiTasks: {} });
  stop = startActivityBridges();
});
afterEach(() => {
  stop();
  vi.clearAllMocks();
});

it('keeps a finished export that missed its file size limit under attention, naming each file', () => {
  const miss = (file: string, bytes = 689_582) => ({ file, limitBytes: 500_000, bytes });
  useProcessStore.getState().setExportQueue({ jobs: [job({ done: 1 })], held: false });
  expect(entry('export:j1')?.status).toBe('running');
  useProcessStore.getState().setExportQueue({
    jobs: [
      job({
        state: 'done',
        total: 2,
        done: 2,
        sizeLimitMisses: [miss('/out/IMG_0001.jpg'), miss('/out/IMG_0001_mask.jpg', 612_000)]
      })
    ],
    held: false
  });
  expect(entry('export:j1')).toMatchObject({
    status: 'warning',
    source: 'export',
    title: 'File size limit not reached: 3 photos as JPG · 2 written',
    detail:
      'IMG_0001.jpg: could not reach 500 KB; saved the smallest file (690 KB)\n' +
      'IMG_0001_mask.jpg: could not reach 500 KB; saved the smallest file (612 KB)'
  });
  // An export that met its limit still just finishes.
  useProcessStore.getState().setExportQueue({ jobs: [job({ id: 'j2', state: 'done', done: 3 })], held: false });
  expect(entry('export:j2')?.status).toBe('done');
});

it('lists every file above its size limit, also of a cancelled or failed export, and stays dismissed', async () => {
  const misses = Array.from({ length: 7 }, (_, i) => ({ file: `/out/${i}.jpg`, limitBytes: 500_000, bytes: 600_000 }));
  const sync = (part: Partial<ExportJob>) =>
    useProcessStore.getState().setExportQueue({ jobs: [job({ sizeLimitMisses: misses, ...part })], held: false });
  sync({ state: 'cancelled', done: 7, total: 9 });
  expect(entry('export:j1')?.status).toBe('warning');
  expect(entry('export:j1')?.detail?.split('\n')).toHaveLength(7);
  sync({ state: 'failed', done: 7, failed: 1, total: 8, failures: [{ path: '/p/8.RAF', error: 'Decoder said no' }] });
  expect(entry('export:j1')).toMatchObject({ status: 'failure' });
  expect(entry('export:j1')?.detail?.split('\n')).toHaveLength(8);

  sync({ state: 'done', done: 7, total: 7 });
  expect(entry('export:j1')?.status).toBe('warning');
  useActivityStore.getState().dismiss('export:j1');
  await Promise.resolve();
  // The queue snapshot after a restart repeats the finished job: not again.
  stop();
  resetActivityBridges();
  resetActivityStore();
  stop = startActivityBridges();
  sync({ state: 'done', done: 7, total: 7 });
  expect(entry('export:j1')?.status).toBe('done');
  // Resumed, the job writes one more file above its limit: only that is new.
  const more = [...misses, { file: '/out/7.jpg', limitBytes: 500_000, bytes: 600_000 }];
  sync({ state: 'running', done: 7, total: 8 });
  sync({ state: 'done', done: 8, total: 8, sizeLimitMisses: more });
  expect(entry('export:j1')?.status).toBe('warning');
  expect(entry('export:j1')?.detail).toBe('7.jpg: could not reach 500 KB; saved the smallest file (600 KB)');

  // A failed export: dismissed while it is failed, its files above the limit
  // stay dismissed after a restart, its failure comes back.
  sync({ state: 'running', done: 8, total: 9 });
  const failed = {
    state: 'failed' as const,
    done: 8,
    failed: 1,
    total: 9,
    failures: [{ path: '/p/8.RAF', error: 'Decoder said no' }],
    sizeLimitMisses: [...more, { file: '/out/8.jpg', limitBytes: 500_000, bytes: 610_000 }]
  };
  sync(failed);
  expect(entry('export:j1')?.status).toBe('failure');
  expect(entry('export:j1')?.detail).toContain('8.jpg: could not reach');
  useActivityStore.getState().dismiss('export:j1');
  await Promise.resolve();
  stop();
  resetActivityBridges();
  resetActivityStore();
  stop = startActivityBridges();
  sync(failed);
  expect(entry('export:j1')?.status).toBe('failure');
  expect(entry('export:j1')?.detail).toContain('Decoder said no');
  expect(entry('export:j1')?.detail ?? '').not.toContain('could not reach');
});

it('shows a running export with its progress and Cancel', async () => {
  useProcessStore.getState().setExportQueue({ jobs: [job({ done: 1 })], held: false });
  expect(entry('export:j1')).toMatchObject({
    status: 'running',
    source: 'export',
    title: 'Exporting 3 photos as JPG',
    progress: { done: 1, total: 3 }
  });
  await entry('export:j1')!.cancel!();
  expect(invoke).toHaveBeenCalledWith(Invokes.ExportQueueCancel, { job: 'j1' });
});

it('keeps an export failure under Needs attention with Try again and the photographs, until dismissed', async () => {
  useProcessStore.getState().setExportQueue({ jobs: [job({})], held: false });
  const failures = [{ path: '/s/A.NEF', error: 'disk full' }];
  useProcessStore
    .getState()
    .setExportQueue({ jobs: [job({ state: 'failed', done: 2, failed: 1, failures })], held: false });
  const failure = entry('export:j1')!;
  expect(failure).toMatchObject({
    status: 'failure',
    title: '1 photo did not export: 3 photos as JPG · 2 written',
    paths: ['/s/A.NEF']
  });
  expect(failure.detail).toBe('A.NEF: disk full');
  expect(failure.actions?.map((a) => a.label)).toEqual(['Try again']);
  await failure.actions![0].run();
  expect(invoke).toHaveBeenCalledWith(Invokes.ExportQueueResume, { job: 'j1' });

  // Dismissed: the same snapshot again does not bring it back.
  useActivityStore.getState().dismiss('export:j1');
  useProcessStore
    .getState()
    .setExportQueue({ jobs: [job({ state: 'failed', done: 2, failed: 1, failures })], held: true });
  expect(entry('export:j1')).toBeUndefined();
});

it('says an export interrupted at the last quit in the interface language, though reported before it was applied', async () => {
  // At launch the queue's first snapshot arrives while the page is still in
  // English; the macOS language follows (MSMOKE1: German UI, English entry).
  useProcessStore.getState().setExportQueue({ jobs: [job({ state: 'interrupted', done: 1 })], held: true });
  expect(entry('export:j1')).toMatchObject({ status: 'warning', title: 'Export interrupted: 3 photos as JPG' });
  try {
    await i18n.changeLanguage('de');
    const shown = entry('export:j1')!;
    expect(shown.title).toBe('Export unterbrochen: 3 photos as JPG');
    expect(shown.actions?.map((a) => a.label)).toEqual(['Fortsetzen']);

    // Dismissed, it stays dismissed when the language changes again.
    useActivityStore.getState().dismiss('export:j1');
    await i18n.changeLanguage('en');
    expect(entry('export:j1')).toBeUndefined();
  } finally {
    await i18n.changeLanguage('en');
  }
});

it('offers no Try again for a failed Edit With render: it is never resumed', () => {
  const failures = [{ path: '/s/A.NEF', error: 'disk full' }];
  useProcessStore
    .getState()
    .setExportQueue({ jobs: [job({ state: 'failed', total: 1, failed: 1, failures })], held: false, editWith: ['j1'] });
  expect(useProcessStore.getState().exportQueue[0].editWith).toBe(true);
  expect(entry('export:j1')).toMatchObject({ status: 'failure', paths: ['/s/A.NEF'] });
  expect(entry('export:j1')!.actions).toBeUndefined();
});

it('counts new files when every photo was written', () => {
  useProcessStore.getState().setExportQueue({ jobs: [job({})], held: false });
  useProcessStore.getState().setExportQueue({ jobs: [job({ state: 'done', done: 3 })], held: false });
  expect(entry('export:j1')?.title).toBe('3 photos as JPG · 3 written');
});

it.each([
  ['en', 'Nothing exported — 1 skipped (a.jpg)'],
  ['de', 'Nichts exportiert — 1 übersprungen (a.jpg)']
])('says nothing was exported when a Save As was skipped (%s)', async (language, title) => {
  await i18n.changeLanguage(language);
  try {
    const run = job({ label: 'a.jpg', total: 1 });
    useProcessStore.getState().setExportQueue({ jobs: [run], held: false });
    useProcessStore.getState().setExportQueue({ jobs: [{ ...run, state: 'done', done: 1, skipped: 1 }], held: false });
    expect(entry('export:j1')?.title).toBe(title);
  } finally {
    await i18n.changeLanguage('en');
  }
});

it('counts every photo on a mixed export', () => {
  const run = job({ label: '6 photos as JPG', total: 6 });
  useProcessStore.getState().setExportQueue({ jobs: [run], held: false });
  useProcessStore.getState().setExportQueue({
    jobs: [{ ...run, state: 'done', done: 6, skipped: 2, replaced: 1 }],
    held: false
  });
  expect(entry('export:j1')?.title).toBe('6 photos as JPG · 3 written · 2 skipped · 1 replaced');
});

it('counts each outcome alongside a partial failure', () => {
  useProcessStore.getState().setExportQueue({
    jobs: [
      job({
        label: '6 photos as JPG',
        total: 6,
        state: 'failed',
        done: 5,
        skipped: 2,
        replaced: 1,
        keptBoth: 1,
        failed: 1
      })
    ],
    held: false
  });
  expect(entry('export:j1')?.title).toBe(
    '1 photo did not export: 6 photos as JPG · 1 written · 2 skipped · 1 replaced · 1 kept as a new name'
  );
});

it('keeps the missing export drive and retry visible with the technical reason', () => {
  const error = 'The drive with the export folder is not connected: /Volumes/Delivery/Web\nNo such file or directory';
  const failures = [{ path: '/source/a.raw', error }];
  useProcessStore.getState().setExportQueue({ jobs: [job({ state: 'failed', failed: 1, failures })], held: false });
  expect(entry('export:j1')).toMatchObject({
    status: 'failure',
    title: 'The drive with the export folder is not connected. Folder: /Volumes/Delivery/Web',
    detail: expect.stringContaining('a.raw: No such file or directory'),
    actions: [expect.objectContaining({ label: 'Try again' })]
  });
});

it('shows why the first library write failed and how to recover', async () => {
  const failure = 'Read the library database journal mode: disk I/O error';
  const path = '/library/Capture/a.dng';
  await submitPhotoWrite(
    [path],
    async () => {
      noteWriteError(`Failed to save changes: The drive with this library is full: /library\n${failure}`);
      return [path];
    },
    { kind: 'recipe', failedOf: (failed) => failed }
  );
  await act(async () => {});
  expect(entry('write:not-saved')).toMatchObject({
    status: 'failure',
    title: 'The drive with this library is full (/library). Free some space, then open the library again.',
    detail: `a.dng\n${failure}`,
    paths: [path]
  });
});

it('keeps a failed paste until dismissed: a later paste of other values says nothing about it', async () => {
  await submitPhotoWrite(['/a.dng', '/b.dng'], async () => ['/b.dng'], { kind: 'paste', failedOf: (failed) => failed });
  await act(async () => {});
  expect(entry('write:not-saved')).toMatchObject({
    status: 'failure',
    source: 'write',
    title: 'Changes to 1 photo were not saved',
    paths: ['/b.dng']
  });
  await submitPhotoWrite(['/b.dng'], async () => [], { kind: 'paste', failedOf: (failed: string[]) => failed });
  await submitPhotoWrite(['/b.dng'], async () => [], { kind: 'recipe', failedOf: (failed: string[]) => failed });
  await act(async () => {});
  expect(entry('write:not-saved')).toMatchObject({ paths: ['/b.dng'] });
  useActivityStore.getState().dismiss('write:not-saved');
  expect(entry('write:not-saved')).toBeUndefined();
});

it('resolves a failed rating or edit once a later one of the same kind is saved, also after a rename', async () => {
  await submitPhotoWrite(['/a.dng'], async () => ['/a.dng'], {
    kind: Invokes.SetRatingForPaths,
    failedOf: (failed) => failed
  });
  await submitPhotoWrite(['/c.dng'], async () => ['/c.dng'], { kind: 'recipe', failedOf: (failed) => failed });
  await act(async () => {});
  expect(entry('write:not-saved')?.paths).toEqual(['/a.dng', '/c.dng']);
  // A rating saved later says nothing about the edit not saved.
  await submitPhotoWrite(['/c.dng'], async () => [], {
    kind: Invokes.SetRatingForPaths,
    failedOf: (failed: string[]) => failed
  });
  await act(async () => {});
  expect(entry('write:not-saved')?.paths).toEqual(['/a.dng', '/c.dng']);
  followRenamedPaths(['/a.dng'], ['/Wedding-001.dng']);
  expect(entry('write:not-saved')?.paths?.slice().sort()).toEqual(['/Wedding-001.dng', '/c.dng']);
  await submitPhotoWrite(['/Wedding-001.dng'], async () => [], {
    kind: Invokes.SetRatingForPaths,
    failedOf: (failed: string[]) => failed
  });
  await submitPhotoWrite(['/c.dng'], async () => [], { kind: 'recipe', failedOf: (failed: string[]) => failed });
  await act(async () => {});
  expect(entry('write:not-saved')).toBeUndefined();
});

it('gives the write failure the reason a caller learns after the queue settled, as one entry', async () => {
  await submitPhotoWrite(['/a.dng'], async () => ['/a.dng'], {
    kind: Invokes.SetRatingForPaths,
    failedOf: (failed) => failed
  });
  await act(async () => {});
  noteWriteError('Failed to apply rating: Permission denied', ['/a.dng']);
  const failures = useActivityStore.getState().entries.filter((e) => e.status === 'failure');
  expect(failures).toHaveLength(1);
  expect(failures[0].detail).toContain('Failed to apply rating: Permission denied');
  // A reason for photographs the queue did not report is its own entry.
  noteWriteError('Failed to set color label: disk full', ['/z.dng']);
  expect(useActivityStore.getState().entries.filter((e) => e.status === 'failure')).toHaveLength(2);
});

it("offers Reload for a save refused because the open photo's file was replaced", async () => {
  const reload = vi.fn();
  const unregister = registerPhotoReload(reload);
  noteWriteError(
    "Failed to save changes: This photo's file was replaced on disk since you opened it. Reload to see the new file with your edit applied."
  );
  await submitPhotoWrite(['/a.dng'], async () => ['/a.dng'], { kind: 'recipe', failedOf: (failed) => failed });
  await act(async () => {});
  const failed = useActivityStore.getState().entries.find((e) => e.status === 'failure')!;
  expect(failed.actions).toHaveLength(1);
  failed.actions![0].run();
  expect(reload).toHaveBeenCalledWith('/a.dng');
  unregister();
});

it('offers Reload for a save refused because the saved edits cannot be read', async () => {
  const reload = vi.fn();
  const unregister = registerPhotoReload(reload);
  noteWriteError('Failed to save changes: The saved edits cannot be read: /a.dng.rrdata: Input/output error');
  await submitPhotoWrite(['/a.dng'], async () => ['/a.dng'], { kind: 'recipe', failedOf: (failed) => failed });
  await act(async () => {});
  const failed = useActivityStore.getState().entries.find((e) => e.status === 'failure')!;
  failed.actions![0].run();
  expect(reload).toHaveBeenCalledWith('/a.dng');
  unregister();
});

it('offers no Reload for other save failures', async () => {
  registerPhotoReload(vi.fn());
  noteWriteError('Failed to save changes: disk full');
  await submitPhotoWrite(['/b.dng'], async () => ['/b.dng'], { kind: 'recipe', failedOf: (failed) => failed });
  await act(async () => {});
  expect(useActivityStore.getState().entries.find((e) => e.status === 'failure')!.actions).toBeUndefined();
});

it('shows AI tasks while they run, with Generative fill progress', async () => {
  await act(async () => {});
  useProcessStore.getState().registerAiTask('mask-1', 'sky');
  useProcessStore.getState().registerAiTask('patch-1', 'inpaint');
  expect(entry('ai:task:mask-1')).toMatchObject({ status: 'running', source: 'ai', title: 'AI mask: Sky' });
  handlers.get('ai-fill-progress')!({ payload: { taskId: 'patch-1', done: 2, total: 8 } });
  expect(entry('ai:task:patch-1')).toMatchObject({ title: 'Generative fill', progress: { done: 2, total: 8 } });
  useProcessStore.getState().unregisterAiTask('mask-1');
  expect(entry('ai:task:mask-1')).toBeUndefined();

  useEditorStore.setState({ aiDenoiseBusy: true });
  expect(entry('ai:denoise')).toMatchObject({ status: 'running', title: 'AI Denoise' });
  useEditorStore.setState({ aiDenoiseBusy: false });
  expect(entry('ai:denoise')).toBeUndefined();
});

it('shows the AI selections of closed photos and names each photo they failed for', async () => {
  await act(async () => {});
  const progress = (part: object) =>
    handlers.get('ai-selections-progress')!({
      payload: { total: 3, done: 0, current: '/s/A.NEF', failed: [], finished: false, ...part }
    });
  progress({});
  expect(entry('ai:selections')).toMatchObject({
    status: 'running',
    source: 'ai',
    title: 'Computing AI selections: 0 of 3 photos',
    progress: { done: 0, total: 3 }
  });
  progress({ done: 2, current: '/s/C.NEF' });
  expect(entry('ai:selections')).toMatchObject({ progress: { done: 2, total: 3 } });
  const failed = [
    { path: '/s/B.NEF', message: 'layer “Skin”: its People selection: there is no person 2 in this photo' }
  ];
  progress({ done: 3, current: null, failed, finished: true });
  expect(entry('ai:selections')).toBeUndefined();
  const report = useActivityStore.getState().entries.find((e) => e.id.startsWith('ai:selections:failed'))!;
  expect(report).toMatchObject({
    status: 'warning',
    title: 'AI selections not computed for 1 of 3 photos',
    paths: ['/s/B.NEF']
  });
  expect(report.detail).toBe('B.NEF: layer “Skin”: its People selection: there is no person 2 in this photo');

  // All computed: a result under Done.
  progress({ total: 2, done: 0 });
  progress({ total: 2, done: 2, current: null, finished: true });
  expect(entry('ai:selections')).toMatchObject({
    status: 'done',
    title: 'AI selections computed for closed photos (2)'
  });
});

it('shows a model download with its progress', async () => {
  await act(async () => {});
  handlers.get('ai-model-download-start')!({ payload: 'sky-v2' });
  handlers.get('ai-model-download-progress')!({ payload: { model: 'sky-v2', received: 50, total: 200 } });
  expect(entry('download:ai-model:sky-v2')).toMatchObject({
    source: 'download',
    title: 'Downloading sky-v2',
    progress: { done: 50, total: 200 }
  });
  handlers.get('ai-model-download-finish')!({ payload: 'sky-v2' });
  expect(entry('download:ai-model:sky-v2')).toBeUndefined();
});

it('cancels a model download from its entry (MODELDL1)', async () => {
  await act(async () => {});
  handlers.get('ai-model-download-start')!({ payload: 'Content search model' });
  await entry('download:ai-model:Content search model')!.cancel!();
  expect(invoke).toHaveBeenCalledWith(Invokes.CancelModelDownload, { model: 'Content search model' });
  handlers.get('ai-model-download-finish')!({ payload: 'Content search model' });
  expect(entry('download:ai-model:Content search model')).toBeUndefined();
});

it("titles a model download in the UI's language, not the backend's English name", async () => {
  await act(async () => {});
  handlers.get('ai-model-download-start')!({ payload: 'Eye and teeth model' });
  expect(entry('download:ai-model:Eye and teeth model')?.title).toBe('Downloading eye and teeth model');
  handlers.get('ai-model-download-finish')!({ payload: 'Eye and teeth model' });
  await i18n.changeLanguage('de');
  try {
    handlers.get('ai-model-download-start')!({ payload: 'Eye and teeth model' });
    expect(entry('download:ai-model:Eye and teeth model')?.title).toBe('Wird geladen: Augen- und Zahnmodell');
    handlers.get('ai-model-download-finish')!({ payload: 'Eye and teeth model' });
    handlers.get('ai-model-download-start')!({ payload: 'Face models' });
    expect(entry('download:ai-model:Face models')?.title).toBe('Wird geladen: Gesichtsmodelle');
  } finally {
    await i18n.changeLanguage('en');
  }
});

it('shows a batch command photo by photo', async () => {
  let release!: () => void;
  const written = submitPhotoWrite(
    ['/a.dng', '/b.dng'],
    () => new Promise<string[]>((resolve) => (release = () => resolve([]))),
    { kind: 'auto', failedOf: (failed) => failed, batch: true }
  );
  await act(async () => {});
  const batch = useActivityStore.getState().entries.find((e) => e.source === 'batch')!;
  expect(batch).toMatchObject({
    status: 'running',
    title: 'Auto adjustments: 2 photos',
    progress: { done: 0, total: 2 }
  });
  release();
  await written;
  await act(async () => {});
  expect(useActivityStore.getState().entries.some((e) => e.source === 'batch')).toBe(false);
});

it('shows the duplicate comparison with Stop, then what it read with Review', async () => {
  await act(async () => {});
  handlers.get('duplicates-progress')!({ payload: { run: 4, directory: '/jobs/A', done: 10, total: 40 } });
  expect(entry('duplicates:4')).toMatchObject({
    status: 'running',
    title: 'Comparing photos for duplicates',
    progress: { done: 10, total: 40 }
  });
  await entry('duplicates:4')!.cancel!();
  expect(invoke).toHaveBeenCalledWith(Invokes.DuplicatesCancel, { run: 4 });
  handlers.get('duplicates-finished')!({
    payload: {
      run: 4,
      directory: '/jobs/A',
      photos: 40,
      hashed: 39,
      unreadable: ['/jobs/A/x.NEF'],
      cancelled: false,
      error: null,
      seconds: 1
    }
  });
  expect(entry('duplicates:4')).toMatchObject({ status: 'done', title: 'Compared 39 photos for duplicates' });
  expect(entry('duplicates:4:unreadable')).toMatchObject({
    status: 'warning',
    title: '1 photo could not be compared for duplicates',
    paths: ['/jobs/A/x.NEF']
  });
  entry('duplicates:4')!.actions![0].run();
  expect(useDuplicatesDialog.getState().open).toBe(true);
  useDuplicatesDialog.getState().close();
});

it('reports a failed duplicate comparison until dismissed', async () => {
  await act(async () => {});
  handlers.get('duplicates-progress')!({ payload: { run: 5, directory: '/jobs/A', done: 0, total: 3 } });
  handlers.get('duplicates-finished')!({
    payload: {
      run: 5,
      directory: '/jobs/A',
      photos: 0,
      hashed: 0,
      unreadable: [],
      cancelled: false,
      error: 'disk gone',
      seconds: 0
    }
  });
  expect(entry('duplicates:5')).toMatchObject({
    status: 'failure',
    title: 'Finding duplicates failed',
    detail: 'disk gone'
  });
});

it('says once what an interrupted job left and was removed, and names staging folders left in place', async () => {
  await vi.waitFor(() => expect(handlers.has('leftovers-removed')).toBe(true));
  act(() =>
    handlers.get('leftovers-removed')!({
      payload: { tempFiles: 2, folders: 1, bytes: 2_400_000_000, kept: ['/cat/Photos/.rawtonic-import-old'] }
    })
  );
  expect(entry('leftovers:removed')).toMatchObject({
    status: 'done',
    source: 'files',
    title: 'Removed 2.4 GB of unfinished copies from interrupted jobs'
  });
  expect(entry('leftovers:kept')).toMatchObject({
    status: 'warning',
    title: '1 unfinished folder of an interrupted job was left in place',
    detail: '/cat/Photos/.rawtonic-import-old'
  });
});

it('says once, in the activity panel, that photos registered twice were merged and where the catalog was saved', async () => {
  await vi.waitFor(() => expect(handlers.has('library-duplicates-merged')).toBe(true));
  act(() =>
    handlers.get('library-duplicates-merged')!({
      payload: {
        files: [
          { path: '/Shoot/Canon_R6.CR3', fields: ['flag', 'title'] },
          { path: '/Shoot/Nikon_Z6.NEF', fields: [] }
        ],
        backup: '/cat/catalog.sqlite.before-duplicate-repair-20261114'
      }
    })
  );
  expect(entry('library:duplicates-merged')).toMatchObject({
    status: 'done',
    source: 'files',
    title: '2 photos were registered twice and have been merged — earlier edits are kept as snapshots',
    detail:
      'Canon_R6.CR3, Nikon_Z6.NEF\nEach file is one photo again; no photo file was changed. The catalog as it was is saved as catalog.sqlite.before-duplicate-repair-20261114.\nCanon_R6.CR3: flag, title taken from its other record',
    paths: ['/Shoot/Canon_R6.CR3', '/Shoot/Nikon_Z6.NEF']
  });
});

it('names every merged photograph, not only the first few', async () => {
  await vi.waitFor(() => expect(handlers.has('library-duplicates-merged')).toBe(true));
  const files = Array.from({ length: 12 }, (_, i) => ({
    path: `/Shoot/IMG_${i}.CR3`,
    fields: i === 0 ? ['flag'] : []
  }));
  act(() => handlers.get('library-duplicates-merged')!({ payload: { files, backup: null } }));
  const detail = entry('library:duplicates-merged')!.detail!;
  // The names come first (the panel shows only a few lines); all are there.
  expect(detail.split('\n')[0]).toBe(files.map((f) => f.path.split('/').pop()).join(', '));
  expect(entry('library:duplicates-merged')!.paths).toHaveLength(12);
});

it('says once, not as a dialog, that the opening scan left copies of catalog photographs out', async () => {
  await vi.waitFor(() => expect(handlers.has('library-duplicates-skipped')).toBe(true));
  const send = () =>
    act(() =>
      handlers.get('library-duplicates-skipped')!({
        payload: { files: [{ path: '/cat/Photos/Canon_R6_copy.CR3', of: '/cat/Photos/Canon_R6.CR3' }] }
      })
    );
  send();
  send();
  expect(useActivityStore.getState().entries.filter((e) => e.id === 'library:duplicates-skipped')).toHaveLength(1);
  expect(entry('library:duplicates-skipped')).toMatchObject({
    status: 'done',
    title: '1 duplicate in the catalog’s folder was not added — already in the catalog as Canon_R6.CR3',
    paths: ['/cat/Photos/Canon_R6.CR3']
  });
  expect(entry('library:duplicates-skipped')?.detail).toContain('Canon_R6_copy.CR3 = Canon_R6.CR3');
});

it('shows the duplicates report of a scan that ran before the panel listened', async () => {
  vi.mocked(invoke).mockImplementation(async (command) =>
    command === Invokes.SessionMissedDuplicates
      ? { files: [{ path: '/cat/Photos/Nikon_Z6_copy.NEF', of: '/cat/Photos/Nikon_Z6.NEF' }] }
      : undefined
  );
  stop();
  resetActivityStore();
  stop = startActivityBridges();
  await vi.waitFor(() => expect(entry('library:duplicates-skipped')).toBeDefined());
  expect(entry('library:duplicates-skipped')?.detail).toContain('Nikon_Z6_copy.NEF = Nikon_Z6.NEF');
});

it('shows the merge report of a library that opened before the panel listened', async () => {
  vi.mocked(invoke).mockImplementation(async (command) =>
    command === Invokes.SessionMissedMergedDuplicates
      ? { files: [{ path: '/Shoot/Canon_R6.CR3', fields: [] }], backup: null }
      : undefined
  );
  stop();
  resetActivityStore();
  stop = startActivityBridges();
  await vi.waitFor(() => expect(entry('library:duplicates-merged')).toBeDefined());
  expect(entry('library:duplicates-merged')?.detail).toContain('Canon_R6.CR3');
});

it.each([true, false])('reports a broken edit file once, with the paste count (read first %s)', async (readFirst) => {
  const { readSavedEdits, editsShown } = await import('../utils/unreadableEdits');
  const path = '/bad.jpg';
  const error = `The saved edits cannot be read: /bad.jpg.rrdata (damaged edit file ${'a'.repeat(64)})`;
  const reload = vi.fn();
  const unregister = registerPhotoReload(reload);
  const read = async () => {
    vi.mocked(invoke).mockRejectedValueOnce(error);
    await expect(readSavedEdits(path)).rejects.toEqual(error);
  };
  try {
    if (readFirst) await read();
    noteWriteError(error);
    await submitPhotoWrite(['/a.jpg', path, '/b.jpg'], async () => [path], {
      kind: 'paste',
      failedOf: (failed) => failed
    });
    await act(async () => {});
    if (!readFirst) await read();
    notePartialPaste(3, [path]);
    // The open photo finishes saving beside the batch.
    await submitPhotoWrite(['/a.jpg'], async () => [], { kind: 'recipe', failedOf: (failed) => failed });
    await act(async () => {});
    const failures = useActivityStore.getState().entries.filter((e) => e.status === 'failure');
    expect(failures).toHaveLength(1);
    expect(failures[0].detail).toContain('bad.jpg');
    expect(failures[0].detail).toContain('Pasted on 2 of 3 photos');
    expect(failures[0].actions?.map((a) => a.label)).toEqual(['Reload', 'Keep the damaged file and start over']);
    vi.mocked(invoke).mockResolvedValueOnce('bad.jpg.rrdata.damaged' as never);
    await failures[0].actions![1].run();
    expect(reload).toHaveBeenCalledWith(path);
    expect(useActivityStore.getState().entries.some((e) => e.title.includes('bad.jpg.rrdata.damaged'))).toBe(true);
  } finally {
    unregister();
    editsShown(path);
  }
});

it('offers only Reload for a changed or temporarily inaccessible file', async () => {
  const reload = vi.fn();
  const unregister = registerPhotoReload(reload);
  noteWriteError('The saved edits changed on disk: a.jpg.rrdata. Reload.');
  await submitPhotoWrite(['/a.jpg'], async () => ['/a.jpg'], { kind: 'recipe', failedOf: (failed) => failed });
  await act(async () => {});
  const failed = entry('write:not-saved')!;
  expect(failed.actions?.map((a) => a.label)).toEqual(['Reload']);
  await failed.actions![0].run();
  expect(reload).toHaveBeenCalledWith('/a.jpg');
  unregister();
});

it('keeps the photo open on a failed rename and never offers the action for a temporary read error', async () => {
  const { readSavedEdits, editsShown } = await import('../utils/unreadableEdits');
  const reload = vi.fn();
  const unregister = registerPhotoReload(reload);
  const path = '/again.jpg';
  try {
    vi.mocked(invoke).mockRejectedValueOnce('The saved edits cannot be read: permission denied');
    await readSavedEdits(path).catch(() => undefined);
    const failure = () => useActivityStore.getState().entries.find((e) => e.status === 'failure')!;
    expect(failure().actions?.map((a) => a.label)).toEqual(['Reload']);
    // Reload can reach a damaged file after the drive becomes readable.
    vi.mocked(invoke).mockRejectedValueOnce(`The saved edits cannot be read (damaged edit file ${'b'.repeat(64)})`);
    await readSavedEdits(path).catch(() => undefined);
    vi.mocked(invoke).mockRejectedValueOnce('permission denied');
    await failure().actions![1].run();
    expect(reload).not.toHaveBeenCalled();
    expect(useActivityStore.getState().entries.some((e) => e.title.includes('Nothing changed'))).toBe(true);
  } finally {
    unregister();
    editsShown(path);
  }
});
