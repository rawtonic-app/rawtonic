import { invoke } from '@tauri-apps/api/core';
import i18n from 'i18next';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { Invokes } from '../components/ui/AppProperties';
import { useUIStore } from '../store/useUIStore';
import { useProcessStore } from '../store/useProcessStore';
import { useActivityStore } from '../store/useActivityStore';
import {
  batchFailures,
  batchOfEntry,
  batchPhotoCount,
  onBatchWriteSettled,
  onPhotoWritesSettled,
  photoBatches,
  photoWritesAndStepsSettled
} from './photoWrites';
import { sourceFileName } from '../entities/photo/photoRef';

/** A write that must reach disk before the app quits (a debounced save):
 * resolves with what it could not save, empty when everything is saved. */
export type QuitFlush = () => Promise<string[]>;

const flushes = new Set<QuitFlush>();

const listed = (failures: string[]) =>
  failures.slice(0, 5).join(', ') + (failures.length > 5 ? `, … (${failures.length} in all)` : '');

/** Every queue that must be written before quitting registers here when its
 * module loads (`utils/quit.ts` itself registers none: this file is imported
 * by those modules). */
export function registerQuitFlush(flush: QuitFlush): () => void {
  flushes.add(flush);
  return () => {
    flushes.delete(flush);
  };
}

/** Runs every registered flush; resolves with what could not be saved. */
export async function flushBeforeQuit(): Promise<string[]> {
  const results = await Promise.allSettled([...flushes].map((flush) => Promise.resolve().then(flush)));
  return results.flatMap((result) => (result.status === 'fulfilled' ? result.value : [String(result.reason)]));
}

/** What a write that failed is called in the quit prompt. */
const WRITE_NAMES: Record<string, string> = {
  recipe: 'Edits',
  paste: 'Pasted settings',
  preset: 'Preset',
  style: 'Style',
  presets: 'Preset list',
  albums: 'Album list',
  presetsUnread: 'Preset list',
  reset: 'Reset',
  lens: 'Lens correction',
  auto: 'Auto adjustments',
  faceRetouch: 'Face retouch',
  recipeValues: 'Recipe changes',
  exif: 'EXIF',
  text: 'Text metadata',
  snapshot: 'Snapshot',
  useXmp: 'Use XMP',
  useXmpUndo: 'Undo of Use XMP',
  keepLibraryXmp: 'Keep library (XMP)'
};

const fileName = (path: string) => sourceFileName(path);

/** `what` of `file` (`Edits of a.dng`). */
function describe(kind: string, path: string): string {
  // Catalog writes (ratings, labels, flags, keywords) are commands, not paths.
  const name = WRITE_NAMES[kind] ?? (kind.split(/[\\/]/).length > 1 ? 'Write' : kind);
  return `${name} of ${fileName(path)}`;
}

/** A failed write or an unfinished batch, as the prompt lists it. */
type QuitFailure = { order: number; items: string[] };

/** Failures of queued writes during this quit: the last failure of each
 * write is kept (one whose retry succeeded is not), so a report taken
 * before a write was retried still has that write's failure. */
class QuitDrain {
  private readonly identified = new Map<number, { kind: string; failed: string[] }>();
  private readonly unidentified: string[] = [];
  /** A batch heard short of all its photographs written yet (`why`). */
  private readonly batches = new Map<number, string[]>();
  /** Batches done before the quit started: their failures were told then,
   * and staying open would save nothing of theirs. */
  private readonly before = new Set<number>();

  /** The batches running when the quit starts: their failures are this
   * quit's business too (a batch that settled before is not). */
  recordRunningBatches(): void {
    for (const batch of photoBatches().values()) {
      if (batchPhotoCount(batch).done < batch.total) this.batches.set(batch.id, []);
      else this.before.add(batch.id);
    }
  }

  /** A settled write (`failed`: the photographs it did not write). */
  record(id: number, kind: string, failed: string[]): void {
    // A whole-command failure can name every photo, including ones whose
    // successful per-photo report already arrived. The batch registry has
    // the precise failures and conservatively marks any unreported photo.
    if (batchOfEntry(id)) return;
    // Whether a photo's whole recipe is still unsaved is the recipe flush's
    // answer at the end (`unsavedRecipes` after its retry): a failed save
    // may be written again by the flush or before a batch write meanwhile.
    if (kind === 'recipe') return;
    if (failed.length === 0) this.identified.delete(id);
    else this.identified.set(id, { kind, failed });
  }

  /** A photograph of batch `id` was not written (`why`), though the batch
   * goes on. */
  recordBatchPhoto(id: number, why: string): void {
    const kept = this.batches.get(id) ?? [];
    if (!kept.includes(why)) kept.push(why);
    this.batches.set(id, kept);
  }

  /** Failures without an identity (a flush's own), kept until the end. */
  recordOther(items: string[]): void {
    if (items.length > 0) this.unidentified.push(...items);
  }

  /** Everything that failed, in submission order. A batch still running is
   * reported as far as it got: its photographs written so far are saved,
   * the others lose their change if the user quits. */
  items(): string[] {
    const identified: QuitFailure[] = [...this.identified].map(([order, { kind, failed }]) => ({
      order,
      items: failed.map((path) => describe(kind, path))
    }));
    for (const batch of photoBatches().values()) {
      if (this.before.has(batch.id)) continue;
      const { done, total } = batchPhotoCount(batch);
      if (done < total) {
        identified.push({
          order: batch.id,
          items: [`${WRITE_NAMES[batch.kind] ?? 'Batch'} not finished (${done} of ${total} photos saved)`]
        });
      }
      // The registry and this drain may both have heard the same report.
      // De-duplicate within this batch, without hiding another write's loss.
      const failed = [...new Set([...batchFailures(batch), ...(this.batches.get(batch.id) ?? [])])];
      if (failed.length > 0) identified.push({ order: batch.id, items: failed });
    }
    identified.sort((a, b) => a.order - b.order);
    // A write and the flush that retried it may name the same change.
    return [...new Set([...identified.flatMap((failure) => failure.items), ...this.unidentified])];
  }
}

/** The quit request whose save holds the app (`quitSaving`), if any. */
let quitHold: number | null = null;

/** What the shield says while a quit saves: how far the running batches
 * got, if any runs. */
function quitSavingText(): string {
  let done = 0;
  let total = 0;
  for (const batch of photoBatches().values()) {
    const count = batchPhotoCount(batch);
    if (count.done >= count.total) continue;
    done += count.done;
    total += count.total;
  }
  return total > 0 ? i18n.t('notifications.quitSavingPhotos', { done, total }) : i18n.t('notifications.quitSaving');
}

/** Holds the app while request `requestId` saves (the switch shield, with
 * the quit's progress): an edit made during a quit could fail after the
 * quit's last look at what is unsaved. Returns the progress update. */
function holdForQuit(requestId: number): () => void {
  quitHold = requestId;
  useUIStore.getState().setUI({ quitSaving: quitSavingText() });
  return () => {
    if (quitHold === requestId) useUIStore.getState().setUI({ quitSaving: quitSavingText() });
  };
}

/** Ends request `requestId`'s hold (saved, asked, or cancelled natively). */
function releaseQuitHold(requestId: number): void {
  if (quitHold !== requestId) return;
  quitHold = null;
  useUIStore.getState().setUI({ quitSaving: null });
}

/** What is still not saved, read without writing once every flush ran and
 * the writes in flight settled (`registerQuitCheck`). */
export type QuitCheck = () => string[];

const checks = new Set<QuitCheck>();

/** Registers a final check for quitting; returns its unregistration. */
export function registerQuitCheck(check: QuitCheck): () => void {
  checks.add(check);
  return () => {
    checks.delete(check);
  };
}

/** Records settled queue writes and the real bridge's per-photo events.
 * Every progress command belongs only to this quit request. */
function hearWrites(kept: QuitDrain, requestId: number, update: () => void): () => void {
  const progress = () => {
    update();
    if (handlingQuit === requestId) void invoke(Invokes.QuitSaving, { requestId }).catch(() => undefined);
  };
  const stopWrites = onPhotoWritesSettled((settled) => {
    kept.record(settled.id, settled.kind, settled.failed);
    progress();
  });
  const stopBatches = onBatchWriteSettled(({ tag, path, ok, also }) => {
    const batch = [...photoBatches().values()].find((candidate) => candidate.tag === tag);
    if (!batch) return;
    // A failed photograph is kept even though its write may still finish (a
    // retry inside the command reports it written later).
    if (ok !== undefined) kept.recordBatchPhoto(batch.id, `${fileName(path)} (${ok})`);
    for (const extra of also)
      kept.recordBatchPhoto(batch.id, `${fileName(extra)} (not written with ${fileName(path)})`);
    progress();
  });
  return () => {
    stopBatches();
    stopWrites();
  };
}

/** Drains the pending saves once. Each flush (`QuitFlush`) waits for the
 * writes already queued, then writes what it has and returns what it could
 * not save - its own retry; its failures are not pending work, so a flush
 * returning them is not run again (a save that keeps failing must reach the
 * user's decision, never a retry loop). Resolves with what could not be
 * saved (the flushes' failures first), or null when everything is saved. */
async function drainBeforeQuit(requestId: number): Promise<string[] | null> {
  const kept = new QuitDrain();
  kept.recordRunningBatches();
  const update = holdForQuit(requestId);
  const stopHearing = hearWrites(kept, requestId, update);
  try {
    if ((await invoke<boolean>(Invokes.QuitSaving, { requestId })) !== true) {
      cancelQuitRequest(requestId);
      return null;
    }
    // A short file operation ends first, so that its follow-up saves are
    // among those written below; a longer one is asked about afterwards.
    await runningFileOperations(FILE_OPERATION_WAIT_MS);
    kept.recordOther(await flushBeforeQuit());
    // A write that settled after its flush answered (one in flight, or a
    // step's) is in the final state: read it, without writing again.
    await photoWritesAndStepsSettled();
    kept.recordOther([...checks].flatMap((check) => check()));
    const items = kept.items();
    return items.length > 0 ? items : null;
  } finally {
    stopHearing();
  }
}

/** A restart's own quit hold (native quit requests use positive ids). */
const RELAUNCH_HOLD = -1;

/** The photo-side drain of a quit for an app restart (`relaunch()` ends the
 * process without the native quit handshake). Like a quit it holds editing
 * (`quitSaving`) from before the flushes until `restart` ran, so an edit made
 * while it waits cannot be left unwritten; runs every flush, waits for the
 * writes in flight and steps, and calls `restart` only when nothing is left
 * unsaved (failed writes, running batch operations). Resolves with what is
 * not saved; the hold ends then (also when `restart` failed). */
export async function relaunchAfterPhotoSaves(
  before: () => Promise<string[]>,
  restart: () => Promise<void>
): Promise<string[]> {
  const kept = new QuitDrain();
  holdForQuit(RELAUNCH_HOLD);
  const stopWrites = onPhotoWritesSettled((settled) => kept.record(settled.id, settled.kind, settled.failed));
  try {
    const earlier = await before();
    kept.recordRunningBatches();
    kept.recordOther(await flushBeforeQuit());
    await photoWritesAndStepsSettled();
    kept.recordOther([...checks].flatMap((check) => check()));
    const failures = [...earlier, ...kept.items()];
    if (failures.length === 0) await restart();
    return failures;
  } finally {
    stopWrites();
    releaseQuitHold(RELAUNCH_HOLD);
  }
}

/** Forgets what a library's pending saves held once a switch to another
 * library begins (its saves are written or discarded by then); returns the
 * end of the switch. */
export type LibrarySwitchReset = () => () => void;

const resets = new Set<LibrarySwitchReset>();

/** Registers a reset for library switches; returns its unregistration. */
export function registerLibrarySwitchReset(reset: LibrarySwitchReset): () => void {
  resets.add(reset);
  return () => {
    resets.delete(reset);
  };
}

/** Saves that failed and are sent again only when the user asks: Retry
 * in the library switch's question. */
const retries = new Set<() => Promise<void>>();

/** Registers what Retry sends again; returns its unregistration. */
export function registerRetryAfterAsking(retry: () => Promise<void>): () => void {
  retries.add(retry);
  return () => {
    retries.delete(retry);
  };
}

/** What the user chose when saves failed before a library switch. */
export type UnsavedChoice = 'retry' | 'discard' | 'cancel';
export type AskBeforeSwitch = (failures: string[]) => Promise<UnsavedChoice>;

/** The app's dialog for a library switch with unsaved edits. */
export const confirmSwitchWithUnsaved: AskBeforeSwitch = (failures) =>
  new Promise((resolve) => {
    const t = i18n.t.bind(i18n);
    useUIStore.getState().setUI({
      confirmModalState: {
        isOpen: true,
        title: t('session.unsaved.title'),
        message: t('session.unsaved.message', { files: listed(failures) }),
        confirmText: t('session.unsaved.retry'),
        secondaryText: t('session.unsaved.discard'),
        secondaryVariant: 'destructive',
        cancelText: t('session.unsaved.cancel'),
        onConfirm: () => resolve('retry'),
        onSecondary: () => resolve('discard'),
        onCancel: () => resolve('cancel')
      }
    });
  });

/**
 * Switching library (opening or creating a session or catalog) is a
 * barrier: every pending save is written to the library it was made in
 * first (the same flushes as quitting). While one still fails the switch
 * waits for the user: Retry, Discard the unsaved edits, or Cancel (null,
 * nothing opened). Once past it, nothing pending from the old library is
 * written through the new one (`registerLibrarySwitchReset`).
 */
export async function switchLibraryAfterSaves<T>(
  open: () => Promise<T>,
  ask: AskBeforeSwitch = confirmSwitchWithUnsaved
): Promise<T | null> {
  // From the first save until the next library is open nothing can be
  // edited: an edit made while the saves are written could miss them, and
  // one made later could be saved in neither library. While the user is
  // asked, the question holds the app instead.
  const hold = (holding: boolean) => useUIStore.getState().setUI({ switchingLibrary: holding });
  hold(true);
  let ends: (() => void)[] = [];
  try {
    for (;;) {
      const failures = await flushBeforeQuit();
      if (!failures.length) break;
      hold(false);
      const choice = await ask(failures);
      if (choice === 'cancel') return null;
      hold(true);
      if (choice === 'discard') break;
      await Promise.all([...retries].map((retry) => retry()));
    }
    ends = [...resets].map((reset) => reset());
    return await open();
  } finally {
    ends.forEach((end) => end());
    hold(false);
  }
}

/** Asks the user whether to quit although `failures` were not saved;
 * `quit` quits. */
export type AskToQuitAnyway = (failures: string[], quit: () => void, cancel: () => void, note?: string | null) => void;

/** The app's confirmation dialog for a quit with unsaved edits. */
export const confirmQuitWithUnsaved: AskToQuitAnyway = (failures, quit, cancel, note) => {
  let decided = false;
  const decide = (action: () => void) => {
    if (decided) return;
    decided = true;
    action();
  };
  // Quit may come from the menu while the window is minimised or hidden.
  const appWindow = getCurrentWindow();
  void appWindow
    .unminimize()
    .then(() => appWindow.show())
    .then(() => appWindow.setFocus())
    .catch(() => undefined);
  useUIStore.getState().setUI({
    confirmModalState: {
      confirmText: i18n.t('modals.quit.quitAnyway'),
      confirmVariant: 'destructive',
      isOpen: true,
      message: withNote(i18n.t('modals.quit.unsavedMessage', { changes: listed(failures) }), note),
      onConfirm: () => decide(quit),
      onCancel: () => decide(cancel),
      title: i18n.t('modals.quit.unsavedTitle')
    }
  });
};

/** How long a quit or a restart waits for a file operation to end before it
 * asks: a short one just finishes. */
export const FILE_OPERATION_WAIT_MS = 1000;

/** The file operations running or waiting for their turn, as the native side
 * lists them (`running_operations.rs`), after waiting at most `waitMs`. */
async function runningFileOperations(waitMs: number): Promise<string[]> {
  try {
    const labels = await invoke<string[]>(Invokes.RunningFileOperations, { waitMs });
    return Array.isArray(labels) ? labels : [];
  } catch (error) {
    // Not knowing must not keep the app from quitting.
    console.error('Listing running file operations failed:', error);
    return [];
  }
}

let waitingFileActions: () => number = () => 0;

/** File operations given but not yet started: the frontend runs them one after
 * another (`utils/appUndo.ts`), so the native list does not know them yet. */
export function registerWaitingFileActions(count: () => number): void {
  waitingFileActions = count;
}

export interface RunningWork {
  /** What the question names. */
  work: string[];
  /** The file operations among them. */
  files: string[];
  /** What else it has to say: stopping a file operation can leave photos in
   * both places. */
  note: string | null;
}

/** Work that quitting would stop, as the quit prompt names it (UXR4M-03):
 * every export running or waiting in the queue, every running import the
 * activity centre shows (ingest, catalog import, Add Folder), and every
 * file operation, after waiting at most `waitMs` for those to end. Lightroom
 * and Capture One ask before quitting while such tasks run. A hot folder is
 * not asked about: it is kept with the library and resumes at the next
 * start, taking the files not copied yet (its watched files never move). */
export async function runningWork(waitMs = 0): Promise<RunningWork> {
  const files = await runningFileOperations(waitMs);
  const exports = useProcessStore
    .getState()
    .exportQueue.filter((job) => job.state === 'running' || job.state === 'queued')
    .map((job) =>
      // The queue's snapshot counts lag the running export: no count.
      i18n.t(job.state === 'running' ? 'modals.quit.exportRunning' : 'modals.quit.exportWaiting', { label: job.label })
    );
  const imports = useActivityStore
    .getState()
    .entries.filter((entry) => entry.source === 'import' && entry.status === 'running')
    .map((entry) => entry.title);
  const queued = waitingFileActions();
  const waiting = queued > 0 ? [i18n.t('modals.quit.fileOperationsWaiting', { number: queued })] : [];
  return {
    work: [...exports, ...imports, ...files, ...waiting],
    files,
    note: files.length + waiting.length > 0 ? i18n.t('modals.quit.fileOperationNote') : null
  };
}

/** The question stays open while the queue goes on: the work to ask about
 * again when a file operation runs now that `answered` did not name. */
async function unnamedFileWork(answered: RunningWork): Promise<RunningWork | null> {
  // No file operation ran or waited, and the question lets none be given.
  if (!answered.note) return null;
  const now = await runningWork();
  return now.files.some((file) => !answered.files.includes(file)) ? now : null;
}

const withNote = (message: string, note?: string | null) => (note ? `${message} ${note}` : message);

/** Asks whether to quit although `work` is still running; `quit` quits. */
export type AskToQuitWhileRunning = (
  work: string[],
  quit: () => void,
  cancel: () => void,
  note?: string | null
) => void;

/** The app's confirmation for a quit while work runs: Keep Working is the
 * default (focused) button. */
export const confirmQuitWhileRunning: AskToQuitWhileRunning = (work, quit, cancel, note) =>
  confirmWhileRunning(
    (running) => withNote(i18n.t('modals.quit.runningMessage', { work: running }), note),
    i18n.t('modals.quit.quitAnyway'),
    work,
    quit,
    cancel
  );

/** The same question before a restart (to update, "Save & Relaunch", after
 * "Reset graphics settings"). */
export const confirmRestartWhileRunning: AskToQuitWhileRunning = (work, restart, cancel, note) =>
  confirmWhileRunning(
    (running) => withNote(i18n.t('updates.restartRunningMessage', { work: running }), note),
    i18n.t('updates.restartAnyway'),
    work,
    restart,
    cancel
  );

let checkingForRestart = false;

/** Whether a restart may go on: nothing runs that it would stop, or the user
 * said to restart anyway. A second request while the first one waits for a
 * file operation is dropped. */
export async function confirmRestartIfRunning(
  ask: AskToQuitWhileRunning = confirmRestartWhileRunning
): Promise<boolean> {
  if (checkingForRestart) return false;
  checkingForRestart = true;
  let running: RunningWork;
  try {
    running = await runningWork(FILE_OPERATION_WAIT_MS);
  } finally {
    checkingForRestart = false;
  }
  if (running.work.length === 0) return true;
  for (let asked: RunningWork | null = running; asked; asked = await unnamedFileWork(asked)) {
    const { work, note } = asked;
    const anyway = await new Promise<boolean>((resolve) =>
      ask(
        work,
        () => resolve(true),
        () => resolve(false),
        note
      )
    );
    if (!anyway) return false;
  }
  return true;
}

/** The same question for another way out of the app (a restart to update):
 * `message` names the work, `confirmText` is the button that stops it. */
export function confirmWhileRunning(
  message: (work: string) => string,
  confirmText: string,
  work: string[],
  quit: () => void,
  cancel: () => void
): void {
  let decided = false;
  const decide = (action: () => void) => {
    if (decided) return;
    decided = true;
    action();
  };
  const appWindow = getCurrentWindow();
  void appWindow
    .unminimize()
    .then(() => appWindow.show())
    .then(() => appWindow.setFocus())
    .catch(() => undefined);
  useUIStore.getState().setUI({
    confirmModalState: {
      cancelText: i18n.t('modals.quit.keepWorking'),
      confirmText,
      confirmVariant: 'destructive',
      isOpen: true,
      message: message(listed(work)),
      onConfirm: () => decide(quit),
      onCancel: () => decide(cancel),
      title: i18n.t('modals.quit.runningTitle')
    }
  });
}

let handlingQuit: number | null = null;
let latestQuitRequest: number | null = null;

/** A native deadline cancelled this request. A stale event cannot clear
 * a newer request's guard; disk work already submitted keeps running. */
export function cancelQuitRequest(requestId: number): boolean {
  if (!Number.isSafeInteger(requestId) || requestId <= 0 || latestQuitRequest !== requestId) return false;
  latestQuitRequest = null;
  if (handlingQuit === requestId) handlingQuit = null;
  // The app stays open and usable while the writes go on.
  releaseQuitHold(requestId);
  return true;
}

/** Saves for one native request. Only that request may finish, and only
 * explicit confirmation may force a quit after failed saves. */
export async function handleQuitRequest(
  askToQuitAnyway: AskToQuitAnyway,
  requestId: number,
  askWhileRunning: AskToQuitWhileRunning = confirmQuitWhileRunning
): Promise<void> {
  if (!Number.isSafeInteger(requestId) || requestId <= 0 || handlingQuit !== null) return;
  handlingQuit = requestId;
  latestQuitRequest = requestId;
  const request = { requestId };
  let sessionPrepared = false;
  try {
    const failures = await drainBeforeQuit(requestId);
    if (handlingQuit !== requestId) return;
    // Edits are saved first either way; running work then asks too, since
    // quitting stops it.
    const running = await runningWork();
    if (handlingQuit !== requestId) return;
    if (!failures && running.work.length === 0) {
      sessionPrepared = (await invoke(Invokes.FinishQuit, { ...request, force: false })) === 'sessionPrepared';
      return;
    }
    const allowed = await invoke<boolean>(Invokes.CancelQuit, { ...request, allowQuitAnyway: true });
    if (allowed !== true || handlingQuit !== requestId) return;
    let decided = false;
    const decide = (command: Invokes, args: Record<string, unknown>) => {
      if (decided || latestQuitRequest !== requestId) return;
      decided = true;
      latestQuitRequest = null;
      void invoke(command, { ...request, ...args }).catch((error) => console.error('Quit decision failed:', error));
    };
    const finish = () => decide(Invokes.FinishQuit, { force: true });
    const quit = (answered: RunningWork) => {
      if (!answered.note) return finish();
      void unnamedFileWork(answered).then((now) => {
        if (!now) finish();
        else if (!decided && latestQuitRequest === requestId) ask(now);
      });
    };
    const cancel = () => decide(Invokes.CancelQuit, { allowQuitAnyway: false });
    const ask = (asked: RunningWork) => {
      if (failures) askToQuitAnyway(failures, () => quit(asked), cancel, asked.note);
      else askWhileRunning(asked.work, () => quit(asked), cancel, asked.note);
    };
    ask(running);
  } catch (error) {
    // Logging alone leaves the native timeout armed. Cancel it explicitly;
    // the backend rejects this command if a newer request already owns it.
    await invoke(Invokes.CancelQuit, { ...request, allowQuitAnyway: false }).catch((cancelError) =>
      console.error('Cancelling the quit failed:', cancelError)
    );
    cancelQuitRequest(requestId);
    console.error('Saving before quitting failed:', error);
  } finally {
    if (!sessionPrepared) releaseQuitHold(requestId);
    if (handlingQuit === requestId) handlingQuit = null;
  }
}
