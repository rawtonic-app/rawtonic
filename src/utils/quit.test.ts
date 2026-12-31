// @vitest-environment jsdom
import '../i18n';
import { afterEach, beforeAll, expect, it, vi } from 'vitest';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useUIStore } from '../store/useUIStore';
import { useProcessStore, type ExportJob } from '../store/useProcessStore';
import { invoke } from '@tauri-apps/api/core';
import {
  relaunchAfterPhotoSaves,
  cancelQuitRequest,
  confirmRestartIfRunning,
  FILE_OPERATION_WAIT_MS,
  confirmQuitWhileRunning,
  confirmQuitWithUnsaved,
  flushBeforeQuit,
  handleQuitRequest,
  registerQuitFlush
} from './quit';
import { fileAction } from './appUndo';
import { AppSettings, Invokes } from '../components/ui/AppProperties';
import { saveSettings } from '../store/useSettingsStore';
import { registerAppWrites } from './appWrites';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve(true)) }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: vi.fn() }));

const unregister: Array<() => void> = [];
const register = (flush: () => Promise<string[]>) => unregister.push(registerQuitFlush(flush));
/** The quit's own commands (`quit_saving`, its outcome); the app's write
 * queues also hear `library_flush` on every quit, which a test's own save
 * answer would otherwise stand in for, and every quit asks which file
 * operations run. */
const commands = () =>
  vi
    .mocked(invoke)
    .mock.calls.map(([command]) => command)
    .filter((command) => command !== Invokes.LibraryFlush && command !== Invokes.RunningFileOperations);

/** What the app's own write queues hear from the backend while these tests
 * drive quits: every change is written (nothing fails), and each quit's
 * flush finds nothing left to write. `flush` answers for `LibraryFlush`. */
const backendFlushes: unknown[] = [];
const backend = (command: Invokes): Promise<unknown> => {
  if (command === Invokes.LibraryFlush) {
    backendFlushes.push(command);
    return Promise.resolve([]);
  }
  return Promise.resolve(true);
};

beforeAll(() => {
  unregister.push(registerAppWrites());
  vi.mocked(invoke).mockImplementation(((command: Invokes) => backend(command)) as typeof invoke);
});

afterEach(() => {
  unregister.splice(0).forEach((done) => done());
  vi.clearAllMocks();
  backendFlushes.splice(0);
  // The app's queues are still registered: they get the backend's answers.
  vi.mocked(invoke).mockImplementation(((command: Invokes) => backend(command)) as typeof invoke);
});

it('quits only after every pending save finished', async () => {
  let finishSave!: (failures: string[]) => void;
  register(
    () =>
      new Promise((resolve) => {
        finishSave = resolve;
      })
  );
  const ask = vi.fn();
  const quitting = handleQuitRequest(ask, 1);
  await vi.waitFor(() => expect(finishSave).toBeTypeOf('function'));
  expect(commands().filter((command) => command !== Invokes.SaveSettings)).toEqual([Invokes.QuitSaving]);
  finishSave([]);
  await quitting;
  expect(commands()).toEqual([Invokes.QuitSaving, Invokes.FinishQuit]);
  expect(ask).not.toHaveBeenCalled();
});

it('keeps the prepared Windows session locked until Windows cancels it', async () => {
  vi.mocked(invoke).mockImplementation(((command: Invokes) =>
    command === Invokes.FinishQuit ? Promise.resolve('sessionPrepared') : backend(command)) as typeof invoke);
  await handleQuitRequest(vi.fn(), 501);
  expect(useUIStore.getState().quitSaving).not.toBeNull();
  expect(cancelQuitRequest(501)).toBe(true);
  expect(useUIStore.getState().quitSaving).toBeNull();
});

it('quits only after a settings save changed just before quitting is written', async () => {
  // The save made just before the quit is still not written: the quit's
  // settings flush waits for it before the quit may end.
  let finishSave!: () => void;
  vi.mocked(invoke).mockImplementation(((command: Invokes) =>
    command === Invokes.LibraryFlush
      ? Promise.resolve([])
      : command === Invokes.SaveSettings
        ? new Promise<undefined>((resolve) => {
            finishSave = () => resolve(undefined);
          })
        : Promise.resolve(true)) as typeof invoke);
  void saveSettings({ theme: 'dark' } as unknown as AppSettings).catch(() => undefined);
  await vi.waitFor(() => expect(finishSave).toBeTypeOf('function'));
  const ask = vi.fn();
  const quitting = handleQuitRequest(ask, 1);
  // The quit waits for the save still running (every quit runs the settings
  // queue's flush, which waits for it): it has not ended while it runs.
  await vi.waitFor(() => expect(commands()[0]).toBe(Invokes.SaveSettings));
  expect(commands()).not.toContain(Invokes.FinishQuit);
  finishSave();
  await quitting;
  expect(ask).not.toHaveBeenCalled();
  expect(commands()).toEqual([Invokes.SaveSettings, Invokes.QuitSaving, Invokes.FinishQuit]);
});

it('keeps the app open and lets the user decide when a save failed', async () => {
  register(async () => ['Edits of a.dng']);
  register(async () => {
    throw new Error('disk full');
  });
  register(async () => []);
  const ask = vi.fn();
  await handleQuitRequest(ask, 1);
  expect(commands()).toEqual([Invokes.QuitSaving, Invokes.CancelQuit]);
  expect(ask).toHaveBeenCalledWith(
    ['Edits of a.dng', 'Error: disk full'],
    expect.any(Function),
    expect.any(Function),
    null
  );
  ask.mock.calls[0][1]();
  expect(commands()).toEqual([Invokes.QuitSaving, Invokes.CancelQuit, Invokes.FinishQuit]);
});

it("runs each flush once for a save that keeps failing, and never quits without the user's choice", async () => {
  const failing = vi.fn(async () => ['Edits of a.dng']);
  const saved = vi.fn(async () => []);
  register(failing);
  register(saved);
  const ask = vi.fn();
  await handleQuitRequest(ask, 1);
  // Its failures are not pending work: no flush is run again.
  expect(failing).toHaveBeenCalledTimes(1);
  expect(saved).toHaveBeenCalledTimes(1);
  expect(commands()).toEqual([Invokes.QuitSaving, Invokes.CancelQuit]);
  expect(ask).toHaveBeenCalledTimes(1);
  expect(ask.mock.calls[0][0]).toEqual(['Edits of a.dng']);
  // Stayed open: nothing asked for more saves or quit on its own.
  await new Promise((done) => setTimeout(done, 0));
  expect(failing).toHaveBeenCalledTimes(1);
  expect(commands()).toEqual([Invokes.QuitSaving, Invokes.CancelQuit]);
  // The user decides: quit anyway.
  ask.mock.calls[0][1]();
  await new Promise((done) => setTimeout(done, 0));
  expect(commands()).toEqual([Invokes.QuitSaving, Invokes.CancelQuit, Invokes.FinishQuit]);
});

it('ignores a second request while the first one saves', async () => {
  let finishSave!: (failures: string[]) => void;
  const flush = vi.fn(
    () =>
      new Promise<string[]>((resolve) => {
        finishSave = resolve;
      })
  );
  register(flush);
  const first = handleQuitRequest(vi.fn(), 1);
  await handleQuitRequest(vi.fn(), 1);
  await vi.waitFor(() => expect(flush).toHaveBeenCalledTimes(1));
  finishSave([]);
  await first;
  expect(commands().filter((command) => command === Invokes.FinishQuit)).toHaveLength(1);
});

it('no longer runs unregistered flushes', async () => {
  const flush = vi.fn(async () => ['x']);
  registerQuitFlush(flush)();
  expect(await flushBeforeQuit()).toEqual([]);
  expect(flush).not.toHaveBeenCalled();
});

it('tells the backend it is still saving each time a queued photo write settles', async () => {
  const { submitPhotoWrite } = await import('./photoWrites');
  let finishBatch!: () => void;
  const batch = submitPhotoWrite(
    ['/a.dng'],
    () =>
      new Promise<void>((resolve) => {
        finishBatch = resolve;
      }),
    { kind: 'auto' }
  );
  const save = submitPhotoWrite(['/a.dng'], async () => {}, { kind: 'recipe' });
  register(async () => {
    await save;
    return [];
  });
  const quitting = handleQuitRequest(vi.fn(), 1);
  await Promise.resolve();
  expect(commands().filter((command) => command !== Invokes.SaveSettings)).toEqual([Invokes.QuitSaving]);
  finishBatch();
  await batch;
  await quitting;
  // Twice more: the batch and the save behind it, each progress; then quit.
  expect(commands()).toEqual([Invokes.QuitSaving, Invokes.QuitSaving, Invokes.QuitSaving, Invokes.FinishQuit]);
});

it('keeps a cancelled request from quitting when its pending save finally finishes', async () => {
  let finish!: (failures: string[]) => void;
  const flush = vi.fn(
    () =>
      new Promise<string[]>((resolve) => {
        finish = resolve;
      })
  );
  register(flush);
  const quitting = handleQuitRequest(vi.fn(), 10);
  await vi.waitFor(() => expect(flush).toHaveBeenCalledOnce());
  expect(cancelQuitRequest(10)).toBe(true);
  finish([]);
  await quitting;
  expect(commands()).not.toContain(Invokes.FinishQuit);
});

it('does not let an old cancellation or handler finally clear a newer request', async () => {
  const finishes: Array<(failures: string[]) => void> = [];
  const flush = vi.fn(() => new Promise<string[]>((resolve) => finishes.push(resolve)));
  register(flush);
  const old = handleQuitRequest(vi.fn(), 20);
  await vi.waitFor(() => expect(finishes).toHaveLength(1));
  cancelQuitRequest(20);
  const current = handleQuitRequest(vi.fn(), 21);
  await vi.waitFor(() => expect(finishes).toHaveLength(2));
  finishes[0]([]);
  await old;
  expect(cancelQuitRequest(20)).toBe(false);
  await handleQuitRequest(vi.fn(), 22);
  expect(flush).toHaveBeenCalledTimes(2);
  finishes[1]([]);
  await current;
  expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === Invokes.FinishQuit)).toEqual([
    [Invokes.FinishQuit, { requestId: 21, force: false }]
  ]);
});

it('authorizes only the current explicit decision, and cancel invalidates its confirm callback', async () => {
  register(async () => ['unsaved']);
  const oldAsk = vi.fn();
  await handleQuitRequest(oldAsk, 30);
  const ask = vi.fn();
  await handleQuitRequest(ask, 31);
  oldAsk.mock.calls[0][1]();
  expect(commands()).not.toContain(Invokes.FinishQuit);
  ask.mock.calls[0][2]();
  ask.mock.calls[0][1]();
  expect(commands()).not.toContain(Invokes.FinishQuit);
  expect(vi.mocked(invoke).mock.calls.at(-1)).toEqual([Invokes.CancelQuit, { requestId: 31, allowQuitAnyway: false }]);
});

it('captures a synchronous flush throw as an unsaved change', async () => {
  register(() => {
    throw new Error('disk unavailable');
  });
  const ask = vi.fn();
  await handleQuitRequest(ask, 40);
  expect(ask).toHaveBeenCalledWith(['Error: disk unavailable'], expect.any(Function), expect.any(Function), null);
  expect(vi.mocked(invoke).mock.calls.at(-1)).toEqual([Invokes.CancelQuit, { requestId: 40, allowQuitAnyway: true }]);
  ask.mock.calls[0][1]();
  expect(vi.mocked(invoke).mock.calls.at(-1)).toEqual([Invokes.FinishQuit, { requestId: 40, force: true }]);
});

it('does not drain or quit when the native acknowledgement rejects an expired request', async () => {
  const flush = vi.fn(async () => []);
  register(flush);
  vi.mocked(invoke).mockResolvedValueOnce(false);
  await handleQuitRequest(vi.fn(), 50);
  expect(flush).not.toHaveBeenCalled();
  expect(commands().filter((command) => command !== Invokes.SaveSettings)).toEqual([Invokes.QuitSaving]);
});

it('cancels a dismissed confirmation, but closing after confirmation does not cancel the chosen quit', () => {
  vi.mocked(getCurrentWindow).mockReturnValue({
    unminimize: vi.fn(async () => {}),
    show: vi.fn(async () => {}),
    setFocus: vi.fn(async () => {})
  } as unknown as ReturnType<typeof getCurrentWindow>);
  const quit = vi.fn();
  const cancel = vi.fn();
  confirmQuitWithUnsaved(['unsaved'], quit, cancel);
  const first = useUIStore.getState().confirmModalState;
  first.onCancel?.();
  first.onConfirm?.();
  expect(cancel).toHaveBeenCalledOnce();
  expect(quit).not.toHaveBeenCalled();
  confirmQuitWithUnsaved(['unsaved'], quit, cancel);
  const next = useUIStore.getState().confirmModalState;
  next.onConfirm?.();
  next.onCancel?.();
  expect(quit).toHaveBeenCalledOnce();
  expect(cancel).toHaveBeenCalledOnce();
});

it('a restart keeps the app open while a photo save failed (Reset graphics and retry)', async () => {
  register(() => Promise.resolve(['Edits: a.raw']));
  const restart = vi.fn(() => Promise.resolve());
  expect(await relaunchAfterPhotoSaves(() => Promise.resolve([]), restart)).toEqual(['Edits: a.raw']);
  expect(restart).not.toHaveBeenCalled();
  expect(useUIStore.getState().quitSaving).toBeNull();
});

it('a restart holds editing from before its flushes until it restarts', async () => {
  const held: unknown[] = [];
  register(() => {
    held.push(useUIStore.getState().quitSaving);
    return Promise.resolve([]);
  });
  const restart = vi.fn(() => {
    held.push(useUIStore.getState().quitSaving);
    return Promise.resolve();
  });
  const before = () => {
    held.push(useUIStore.getState().quitSaving);
    return Promise.resolve([]);
  };
  expect(await relaunchAfterPhotoSaves(before, restart)).toEqual([]);
  expect(restart).toHaveBeenCalledOnce();
  expect(held.every((value) => value != null)).toBe(true);
  expect(useUIStore.getState().quitSaving).toBeNull();
});

// UXR4M-03: ⌘Q, ⌘W, Alt+F4 and the close button all reach this request; with
// an export running or waiting it asks first (Lightroom and Capture One do),
// after the edits were saved.
it('asks before quitting while an export runs or waits, Keep Working keeps the app open', async () => {
  const job = (id: string, state: 'running' | 'queued' | 'done') =>
    ({ id, label: '12 photos as JPG', state, createdAt: '', total: 12, done: 3, failed: 0, failures: [] }) as ExportJob;
  useProcessStore.setState({ exportQueue: [job('a', 'running'), job('b', 'queued'), job('c', 'done')] });
  try {
    const ask = vi.fn();
    const askRunning = vi.fn();
    await handleQuitRequest(ask, 1, askRunning);
    expect(ask).not.toHaveBeenCalled();
    expect(askRunning).toHaveBeenCalledWith(
      ['12 photos as JPG (exporting)', '12 photos as JPG (waiting)'],
      expect.any(Function),
      expect.any(Function),
      null
    );
    expect(commands()).toEqual([Invokes.QuitSaving, Invokes.CancelQuit]);
    expect(vi.mocked(invoke)).toHaveBeenLastCalledWith(Invokes.CancelQuit, { requestId: 1, allowQuitAnyway: true });
    askRunning.mock.calls[0][2]();
    expect(vi.mocked(invoke)).toHaveBeenLastCalledWith(Invokes.CancelQuit, { requestId: 1, allowQuitAnyway: false });
    expect(commands()).not.toContain(Invokes.FinishQuit);

    // Asked again, Quit Anyway quits.
    vi.mocked(invoke).mockClear();
    await handleQuitRequest(ask, 2, askRunning);
    askRunning.mock.calls[1][1]();
    expect(vi.mocked(invoke)).toHaveBeenLastCalledWith(Invokes.FinishQuit, { requestId: 2, force: true });

    // The app's own prompt: Keep Working is the safe default.
    confirmQuitWhileRunning(['12 photos as JPG (waiting)'], vi.fn(), vi.fn());
    const prompt = useUIStore.getState().confirmModalState;
    expect(prompt.title).toBe('Work Is Still Running');
    expect(prompt.cancelText).toBe('Keep Working');
    expect(prompt.confirmVariant).toBe('destructive');
    expect(prompt.message).toContain('12 photos as JPG (waiting)');
  } finally {
    useProcessStore.setState({ exportQueue: [] });
  }
});

it('a finished or held-done export does not hold the quit', async () => {
  useProcessStore.setState({
    exportQueue: [{ id: 'c', label: 'x', state: 'done', createdAt: '', total: 1, done: 1, failed: 0, failures: [] }]
  });
  try {
    const askRunning = vi.fn();
    await handleQuitRequest(vi.fn(), 1, askRunning);
    expect(askRunning).not.toHaveBeenCalled();
    expect(commands()).toEqual([Invokes.QuitSaving, Invokes.FinishQuit]);
  } finally {
    useProcessStore.setState({ exportQueue: [] });
  }
});

/** The native list: `running` stays listed for `lastsMs` (Infinity: beyond
 * any wait). */
const fileOperation = (running: string, lastsMs: number) => {
  const waits: number[] = [];
  let left = lastsMs;
  vi.mocked(invoke).mockImplementation(((command: Invokes, args?: { waitMs: number }) => {
    if (command !== Invokes.RunningFileOperations) return backend(command);
    waits.push(args!.waitMs);
    left -= args!.waitMs;
    return Promise.resolve(left > 0 ? [running] : []);
  }) as typeof invoke);
  return waits;
};

// QUITOPS1: quitting broke off a running move without a word.
it('asks before quitting while a file operation runs, and says what stopping it risks', async () => {
  fileOperation('Move 500 photos to Selects', Infinity);
  const askRunning = vi.fn();
  await handleQuitRequest(vi.fn(), 1, askRunning);
  expect(askRunning).toHaveBeenCalledWith(
    ['Move 500 photos to Selects'],
    expect.any(Function),
    expect.any(Function),
    'If a file operation is stopped, some photos can be in both places afterwards.'
  );
  expect(commands()).not.toContain(Invokes.FinishQuit);
  askRunning.mock.calls[0][1]();
  await vi.waitFor(() =>
    expect(vi.mocked(invoke)).toHaveBeenLastCalledWith(Invokes.FinishQuit, { requestId: 1, force: true })
  );
});

it('waits for a short file operation before saving, and quits without a question', async () => {
  const waits = fileOperation('Rename 2 photos', 200);
  const order: string[] = [];
  register(async () => {
    order.push(`flush after ${waits.length} wait`);
    return [];
  });
  const ask = vi.fn();
  const askRunning = vi.fn();
  await handleQuitRequest(ask, 1, askRunning);
  expect(waits[0]).toBe(FILE_OPERATION_WAIT_MS);
  expect(order).toEqual(['flush after 1 wait']);
  expect(ask).not.toHaveBeenCalled();
  expect(askRunning).not.toHaveBeenCalled();
  expect(commands()).toContain(Invokes.FinishQuit);
});

it('the unsaved question says it too while a file operation runs', async () => {
  fileOperation('Delete 3 photos', Infinity);
  register(async () => ['unsaved']);
  const ask = vi.fn();
  await handleQuitRequest(ask, 1);
  expect(ask.mock.calls[0][3]).toContain('both places');
});

it('a restart asks while a file operation runs; Keep Working stops the restart', async () => {
  fileOperation('Move 500 photos to Selects', Infinity);
  const keep = vi.fn((_work: string[], _go: () => void, cancel: () => void) => cancel());
  expect(await confirmRestartIfRunning(keep)).toBe(false);
  const anyway = vi.fn((_work: string[], go: () => void) => go());
  expect(await confirmRestartIfRunning(anyway)).toBe(true);
  expect(keep).toHaveBeenCalledOnce();
  expect(anyway).toHaveBeenCalledOnce();
});

it('a restart goes on without a question when a short file operation ends', async () => {
  fileOperation('Rename 2 photos', 200);
  const ask = vi.fn();
  expect(await confirmRestartIfRunning(ask)).toBe(true);
  expect(ask).not.toHaveBeenCalled();
});

it('names a file operation still waiting for the running one', async () => {
  fileOperation('Move 500 photos to Selects', Infinity);
  let finish!: () => void;
  const first = fileAction(() => new Promise<void>((resolve) => (finish = resolve)));
  const second = fileAction(() => Promise.resolve());
  const askRunning = vi.fn();
  await handleQuitRequest(vi.fn(), 1, askRunning);
  expect(askRunning.mock.calls[0][0]).toEqual(['Move 500 photos to Selects', 'File operations waiting: 1']);
  finish();
  await Promise.all([first, second]);
  askRunning.mockClear();
  await handleQuitRequest(vi.fn(), 2, askRunning);
  expect(askRunning.mock.calls[0][0]).toEqual(['Move 500 photos to Selects']);
});

it('asks again when another file operation runs by the time the answer comes', async () => {
  let running = ['Move folder Big to Dest'];
  vi.mocked(invoke).mockImplementation(async (name) => (name === Invokes.RunningFileOperations ? running : undefined));
  const answers: Array<() => void> = [];
  const ask = vi.fn((_work: string[], anyway: () => void) => void answers.push(anyway));
  let restarts: boolean | null = null;
  void confirmRestartIfRunning(ask).then((go) => {
    restarts = go;
  });
  await vi.waitFor(() => expect(ask).toHaveBeenCalledTimes(1));
  running = ['Move folder Second to Dest'];
  answers[0]();
  await vi.waitFor(() => expect(ask).toHaveBeenCalledTimes(2));
  expect(ask.mock.calls[1][0]).toEqual(['Move folder Second to Dest']);
  expect(restarts).toBe(null);
  answers[1]();
  await vi.waitFor(() => expect(restarts).toBe(true));
});
