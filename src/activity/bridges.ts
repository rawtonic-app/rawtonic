// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * Feeds the activity centre from the app's existing reporting paths that
 * keep their own state: the export queue, AI tasks, AI Denoise, model
 * downloads, library indexing, the eye check, batch commands and the photo
 * write queue.
 * Paths that only say something once go through `notify` instead.
 */
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import i18n from 'i18next';
import { Invokes } from '../components/ui/AppProperties';
import { exportDestinationNotice, renderErrorMessage } from '../utils/renderErrors';
import { libraryFullNotice } from '../utils/libraryErrors';
import { describeCompletedExports, describeSizeLimitMisses } from '../utils/exportFeedback';
import { formatBytes } from '../utils/previews';
import { useActivityStore } from '../store/useActivityStore';
import { useEditorStore } from '../store/useEditorStore';
import { useProcessStore, type ExportJob, type SizeLimitMiss } from '../store/useProcessStore';
import { batchPhotoCount, onPhotoBatchChanged, onPhotoWritesSettled, type PhotoBatch } from '../utils/photoWrites';
import {
  DUPLICATES_FINISHED,
  DUPLICATES_PROGRESS,
  cancelDuplicatesPass,
  useDuplicatesDialog,
  type DuplicatesFinished,
  type DuplicatesProgress
} from '../utils/duplicates';
import { sourceOf } from '../entities/photo/photoRef';
import { CONTENT_INDEX_DONE, CONTENT_INDEX_PROGRESS, type ContentIndexProgress } from '../utils/contentSearch';
export { registerPhotoReload } from '../utils/unreadableEdits';
import {
  CHANGED_EDITS_MARKER,
  UNREADABLE_EDITS_MARKER,
  WRITES_ID,
  editErrorDetail,
  editErrorTitle,
  readNotice,
  savedEditActions,
  followSavedEditMoves
} from '../utils/unreadableEdits';

const fileName = (path: string) => {
  const file = sourceOf(path);
  return file.slice(Math.max(file.lastIndexOf('/'), file.lastIndexOf('\\')) + 1);
};

/** At most `count` names, then "(+N)". */
function names(paths: string[], count = 5): string {
  const listed = paths.slice(0, count).map(fileName).join(', ');
  return paths.length > count ? `${listed} (+${paths.length - count})` : listed;
}

const act = (command: Invokes, args: Record<string, unknown>) =>
  invoke(command, args).catch((error) =>
    useActivityStore.getState().report('failure', { source: 'export', title: String(error) })
  );

const SIZE_NOTICES_SEEN = 'rawtonic.export.sizeLimitNoticesSeen';
const SIZE_NOTICES_KEPT = 1000;
let sizeNoticesSeen: string[] | null = null;

/** The files above their size limit the user dismissed in Activity (job,
 * file and sizes): kept across restarts, so a finished job in the queue does
 * not raise the same warning again, while a resumed job that wrote more such
 * files warns about those only. */
function seenSizeNotices(): string[] {
  if (!sizeNoticesSeen) {
    try {
      const stored = JSON.parse(localStorage.getItem(SIZE_NOTICES_SEEN) ?? '[]');
      sizeNoticesSeen = Array.isArray(stored) ? stored.filter((id): id is string => typeof id === 'string') : [];
    } catch {
      sizeNoticesSeen = [];
    }
  }
  return sizeNoticesSeen;
}

function sizeNoticeKey(job: ExportJob, miss: SizeLimitMiss): string {
  let hash = 2166136261;
  for (const char of `${miss.file}\0${miss.bytes}\0${miss.limitBytes}`)
    hash = Math.imul(hash ^ char.charCodeAt(0), 16777619) >>> 0;
  return `${job.id}:${hash.toString(36)}`;
}

/** The files of `job` above their size limit that the user has not dismissed. */
function undismissedMisses(job: ExportJob): SizeLimitMiss[] {
  const seen = seenSizeNotices();
  return (job.sizeLimitMisses ?? []).filter((miss) => !seen.includes(sizeNoticeKey(job, miss)));
}

function markSizeNoticesSeen(job: ExportJob, misses: SizeLimitMiss[]) {
  const keys = misses.map((miss) => sizeNoticeKey(job, miss));
  sizeNoticesSeen = [...seenSizeNotices().filter((seen) => !keys.includes(seen)), ...keys].slice(-SIZE_NOTICES_KEPT);
  try {
    localStorage.setItem(SIZE_NOTICES_SEEN, JSON.stringify(sizeNoticesSeen));
  } catch {
    // Not remembered: the warning may return after a restart.
  }
}

/** What each export job last reported, so a snapshot repeating it (or one
 * after the user dismissed its failure) reports nothing new. */
const exportReported = new Map<string, string>();

/** The backend's model names (`download_verified`'s English labels, also
 * in its log) as the UI's language names them; an unknown one as it is. */
type ModelId =
  | 'faces'
  | 'eyesTeeth'
  | 'denoise'
  | 'depth'
  | 'fill'
  | 'landscape'
  | 'objectRemoval'
  | 'sky'
  | 'subject'
  | 'superResolution'
  | 'superResolutionFast'
  | 'search'
  | 'relight';

const MODEL_NAMES: Record<string, ModelId | undefined> = {
  'Face models': 'faces',
  'Eye and teeth model': 'eyesTeeth',
  'AI Denoise model': 'denoise',
  'Depth Model': 'depth',
  'Inpainting Model': 'fill',
  'Landscape Model': 'landscape',
  'Object removal model': 'objectRemoval',
  'Sky Model': 'sky',
  'Subject Model': 'subject',
  'Super Resolution Model': 'superResolution',
  'Super Resolution Fast Model': 'superResolutionFast',
  'Super Resolution CPU Model': 'superResolution',
  'Super Resolution GPU Model': 'superResolution',
  'Search model': 'search',
  'Relight geometry': 'relight',
  'Relight people normals': 'relight'
};

/** The Activity entry of a model's download (`model`: the backend's name),
 * one per model, so two downloads at once each show their own progress. */
export function modelDownloadId(model: string): string {
  return `download:ai-model:${model}`;
}

export function modelName(model: string): string {
  const key = MODEL_NAMES[model];
  return key ? i18n.t(`activity.download.names.${key}`) : model;
}

const sizeNoticeTitle = (job: ExportJob) => i18n.t('activity.export.sizeLimitMissed', { label: job.label });

/** A file above the size limit the photographer asked for needs a look (an
 * upload may refuse it): the warning stays until dismissed, and stays dismissed. */
function sizeNotice(job: ExportJob, misses: SizeLimitMiss[], title: string) {
  return {
    id: `export:${job.id}`,
    source: 'export' as const,
    title,
    detail: describeSizeLimitMisses(misses).join('\n'),
    onDismiss: () => markSizeNoticesSeen(job, misses)
  };
}

export function syncExportJobs(jobs: ExportJob[], held: boolean) {
  const activity = useActivityStore.getState();
  const ids = new Set(jobs.map((job) => job.id));
  for (const id of [...exportReported.keys()]) {
    if (ids.has(id)) continue;
    exportReported.delete(id);
    // A removed job's task goes; what it failed stays until dismissed.
    if (activity.entries.some((entry) => entry.id === `export:${id}` && entry.status === 'running'))
      activity.resolve(`export:${id}`);
  }
  for (const job of jobs) {
    const id = `export:${job.id}`;
    const waiting = job.state === 'queued' && !held;
    const key = job.state === 'running' || waiting ? `${job.state}:${job.done}:${job.failed}` : job.state;
    if (exportReported.get(job.id) === key) continue;
    exportReported.set(job.id, key);
    if (job.state === 'running' || waiting) {
      const fields = {
        source: 'export' as const,
        title: i18n.t(job.state === 'running' ? 'activity.export.running' : 'activity.export.waiting', {
          label: job.label
        }),
        progress: { done: job.done + job.failed, total: job.total },
        cancel: () => act(Invokes.ExportQueueCancel, { job: job.id })
      };
      if (activity.entries.some((entry) => entry.id === id && entry.status === 'running')) activity.update(id, fields);
      else activity.start({ id, ...fields });
    } else if (job.state === 'failed') {
      const failures = job.failures ?? [];
      const title = i18n.t('activity.export.failed', { count: job.failed, label: job.label });
      const completed = job.failed > 0 ? describeCompletedExports(job) : '';
      const jobTitle = completed ? `${title} · ${completed}` : title;
      const destination = exportDestinationNotice(failures[0]?.error ?? '');
      const sameDestination =
        destination && failures.every((failure) => exportDestinationNotice(failure.error)?.title === destination.title);
      const missed = undismissedMisses(job);
      activity.report('failure', {
        id,
        source: 'export',
        title: sameDestination ? destination.title : jobTitle,
        detail:
          [
            ...(sameDestination ? [jobTitle] : []),
            ...failures.slice(0, 3).map((failure) => {
              const error = sameDestination
                ? exportDestinationNotice(failure.error)!.detail
                : renderErrorMessage(failure.error);
              return `${fileName(failure.path)}: ${error}`;
            }),
            ...describeSizeLimitMisses(missed)
          ].join('\n') || undefined,
        paths: failures.map((failure) => failure.path),
        onDismiss: missed.length ? () => markSizeNoticesSeen(job, missed) : undefined,
        // An Edit With render is not resumed: nothing would hand it over.
        actions: job.editWith
          ? undefined
          : [
              {
                label: i18n.t('activity.tryAgain'),
                settles: true,
                run: () => act(Invokes.ExportQueueResume, { job: job.id })
              }
            ]
      });
    } else if (job.state === 'interrupted') {
      // The app quit during it: it waits for Resume.
      activity.report('warning', {
        id,
        source: 'export',
        title: i18n.t('activity.export.interrupted', { label: job.label }),
        actions: [
          {
            label: i18n.t('activity.resume'),
            settles: true,
            run: () => act(Invokes.ExportQueueResume, { job: job.id })
          }
        ]
      });
    } else if (job.state === 'done') {
      const completed = describeCompletedExports(job);
      const title =
        job.skipped === job.total
          ? i18n.t('activity.export.nothingExported', { label: job.label, existing: completed })
          : `${job.label} · ${completed}`;
      const missed = undismissedMisses(job);
      if (missed.length) activity.report('warning', sizeNotice(job, missed, `${sizeNoticeTitle(job)} · ${completed}`));
      else activity.finish(id, { source: 'export', title });
    } else if (job.state === 'cancelled' && undismissedMisses(job).length) {
      // Files already written stay above their limit.
      activity.report('warning', sizeNotice(job, undismissedMisses(job), sizeNoticeTitle(job)));
    } else {
      // Cancelled or paused by the user, or waiting while the queue is held.
      activity.resolve(id);
    }
  }
}

const AI_TASKS = ['subject', 'depth', 'foreground', 'sky', 'people', 'inpaint', 'object'] as const;
type AiTaskKind = (typeof AI_TASKS)[number] | 'other';

/** The AI tasks running (masks, Generative Fill), one entry each. */
export function syncAiTasks(tasks: Record<string, { type: string }>) {
  const activity = useActivityStore.getState();
  for (const entry of activity.entries)
    if (entry.id.startsWith('ai:task:') && !(entry.id.slice('ai:task:'.length) in tasks)) activity.finish(entry.id);
  for (const [id, task] of Object.entries(tasks)) {
    const entryId = `ai:task:${id}`;
    if (activity.entries.some((entry) => entry.id === entryId)) continue;
    const kind: AiTaskKind = (AI_TASKS as readonly string[]).includes(task.type) ? (task.type as AiTaskKind) : 'other';
    activity.start({ id: entryId, source: 'ai', title: i18n.t(`activity.ai.${kind}`) });
  }
}

/** What each photograph could not save: per kind of write (`recipe`,
 * `paste`, `rating`, …), its reason. */
const unsavedWrites = new Map<string, Map<string, string>>();
/** The kind each photograph last failed with (a late reason belongs to it). */
const lastFailedKind = new Map<string, string>();
let lastWriteError: string | null = null;

/** Part of the message the backend refuses a save or export with when the
 * open photograph's file was replaced on disk (`session_bridge::FILE_REPLACED`). */
export const FILE_REPLACED_MARKER = 'file was replaced on disk';
/** The reason a failed write gives (the command's own message): for the
 * next failed write, or, with `paths` the write queue already reported, for
 * those photographs at once (a caller that learns why only after the queue
 * settled), so one failure is one entry. */
export function noteWriteError(message: string, paths?: string[]) {
  if (paths?.length && paths.every((path) => unsavedWrites.has(path))) {
    for (const path of paths) unsavedWrites.get(path)!.set(lastFailedKind.get(path)!, message);
    showUnsavedWrites(true);
    return;
  }
  if (paths?.length) {
    // Not a write of the queue: its own entry, so it is never lost.
    const full = libraryFullNotice(message);
    useActivityStore.getState().report('failure', { source: 'write', title: message, ...full, paths });
    return;
  }
  lastWriteError = message;
}

/** Writes that set the whole of what they write (the editor's whole
 * recipe, a rating, a label, a flag): a later one of the same kind saved
 * for a photograph supersedes one that failed. Other writes (a paste, a
 * preset, Auto…) carry only some values, so one saved later says nothing
 * about another's: their failures stay until dismissed. */
const SUPERSEDING_WRITES = new Set<string>([
  'recipe',
  Invokes.SetRatingForPaths,
  Invokes.SetColorLabelForPaths,
  Invokes.SessionSetFlag
]);

/** A failed write stays under Needs attention until a later write
 * supersedes it (`SUPERSEDING_WRITES`) or the user dismisses it. */
export function syncPhotoWrite(paths: string[], failed: string[], kind: string) {
  const failedSet = new Set(failed);
  let superseded = false;
  for (const path of paths) {
    if (failedSet.has(path) || !SUPERSEDING_WRITES.has(kind)) continue;
    const kinds = unsavedWrites.get(path);
    if (kinds?.delete(kind)) superseded = true;
    if (kinds && !kinds.size) {
      unsavedWrites.delete(path);
      lastFailedKind.delete(path);
    }
  }
  const reason = lastWriteError;
  lastWriteError = null;
  for (const path of failed) {
    const kinds = unsavedWrites.get(path) ?? new Map<string, string>();
    kinds.set(kind, reason ?? kinds.get(kind) ?? '');
    unsavedWrites.set(path, kinds);
    lastFailedKind.set(path, kind);
  }
  // An unrelated save (also the open photo finishing a paste) does
  // not change the failure or its count.
  if (superseded || failed.length) showUnsavedWrites(failed.length > 0);
}

/** The open photo takes the paste through Develop. Count it together
 * with the batch, including when only this photo could not be edited. */
export function notePartialPaste(total: number, failed: string[]) {
  if (!failed.length || failed.length >= total) return;
  const text = i18n.t('activity.writes.pasted', { done: total - failed.length, total });
  const activity = useActivityStore.getState();
  const failure = activity.entries.find(
    (entry) =>
      entry.status === 'failure' &&
      (entry.id === WRITES_ID || failed.some((path) => entry.id === readNotice(path))) &&
      entry.paths?.some((path) => failed.includes(path))
  );
  if (failure) activity.update(failure.id, { detail: [text, failure.detail].filter(Boolean).join('\n') });
}

/** After a rename or move: the photographs not saved at their new places
 * (`move`: a path's new place, the same path when it did not move). */
export function followWriteFailureMoves(move: (path: string) => string) {
  followSavedEditMoves(move);
  let moved = false;
  for (const [path, kinds] of [...unsavedWrites]) {
    const to = move(path);
    if (to === path) continue;
    moved = true;
    unsavedWrites.delete(path);
    unsavedWrites.set(to, kinds);
    const kind = lastFailedKind.get(path);
    lastFailedKind.delete(path);
    if (kind) lastFailedKind.set(to, kind);
  }
  if (moved) showUnsavedWrites(false);
}

/** The one entry of the photographs not saved (`fresh`: a new failure,
 * shown again after a dismissal). */
function showUnsavedWrites(fresh: boolean) {
  const activity = useActivityStore.getState();
  const shown = activity.entries.find((entry) => entry.id === WRITES_ID);
  if (!unsavedWrites.size) {
    if (shown) activity.resolve(WRITES_ID);
    return;
  }
  if (!shown && !fresh) return;
  const unsaved = [...unsavedWrites.keys()];
  const reasons = [...new Set([...unsavedWrites.values()].flatMap((kinds) => [...kinds.values()]).filter(Boolean))];
  const replaced = unsaved.filter((path) =>
    [...unsavedWrites.get(path)!.values()].some(
      (reason) =>
        reason.includes(FILE_REPLACED_MARKER) ||
        reason.includes(UNREADABLE_EDITS_MARKER) ||
        reason.includes(CHANGED_EDITS_MARKER)
    )
  );
  const full = reasons.map(libraryFullNotice).find((notice) => notice !== undefined);
  for (const path of replaced) activity.resolve(readNotice(path));
  activity.report('failure', {
    id: WRITES_ID,
    source: 'write',
    title:
      full?.title ??
      (unsaved.length === 1 ? editErrorTitle(unsaved[0], reasons.join('\n')) : undefined) ??
      i18n.t('activity.writes.failed', { count: unsaved.length }),
    detail: [
      names(unsaved),
      ...reasons.slice(0, 3).map((reason) => libraryFullNotice(reason)?.detail ?? editErrorDetail(reason))
    ].join('\n'),
    paths: unsaved,
    actions: savedEditActions(replaced, reasons.join('\n'))
  });
}

/** Test helper. */
export function resetActivityBridges() {
  exportReported.clear();
  sizeNoticesSeen = null;
  unsavedWrites.clear();
  lastFailedKind.clear();
  lastWriteError = null;
}

function syncBatch(batch: PhotoBatch, finished: boolean) {
  const activity = useActivityStore.getState();
  const id = `batch:${batch.id}`;
  if (finished) {
    activity.finish(id);
    return;
  }
  const { done, total } = batchPhotoCount(batch);
  const title = i18n.t(
    batch.kind === 'auto' || batch.kind === 'faceRetouch' ? `activity.batch.${batch.kind}` : 'activity.batch.other',
    {
      count: total
    }
  );
  if (activity.entries.some((entry) => entry.id === id)) activity.update(id, { title, progress: { done, total } });
  else activity.start({ id, source: 'batch', title, progress: { done, total } });
}

/** Find Duplicates' pass over a library (`utils/duplicates`): progress
 * with Stop while it reads, then what it read, with Review. */
/** `selection_queue::PROGRESS_EVENT`: AI selections of photos given layers
 * with them while closed (a preset applied in the Library, a capture). */
export const AI_SELECTIONS_PROGRESS = 'ai-selections-progress';

/** Mirrors `selection_queue::Progress`. */
export interface AiSelectionsProgress {
  total: number;
  done: number;
  current: string | null;
  failed: { path: string; message: string }[];
  finished: boolean;
}

const AI_SELECTIONS = 'ai:selections';

/** The queue's progress as a running entry; when it is empty, the photos
 * whose selections were not computed are reported by name and reason
 * (never left out silently), else the entry goes under Done. */
export function syncAiSelections({ total, done, failed, finished }: AiSelectionsProgress) {
  const activity = useActivityStore.getState();
  if (!finished) {
    const fields = {
      source: 'ai' as const,
      title: i18n.t('activity.aiSelections.running', { done, total }),
      progress: { done, total }
    };
    if (activity.entries.some((entry) => entry.id === AI_SELECTIONS && entry.status === 'running'))
      activity.update(AI_SELECTIONS, fields);
    else activity.start({ id: AI_SELECTIONS, ...fields });
    return;
  }
  if (failed.length === 0) {
    activity.finish(AI_SELECTIONS, { title: i18n.t('activity.aiSelections.done', { total }) });
    return;
  }
  activity.finish(AI_SELECTIONS);
  activity.report('warning', {
    id: `${AI_SELECTIONS}:failed:${Date.now()}`,
    source: 'ai',
    title: i18n.t('activity.aiSelections.failed', { failed: failed.length, total }),
    detail: failed.map((failure) => `${fileName(failure.path)}: ${failure.message}`).join('\n'),
    paths: failed.map((failure) => failure.path)
  });
}

export function syncDuplicatesProgress({ run, done, total }: DuplicatesProgress) {
  const activity = useActivityStore.getState();
  const id = `duplicates:${run}`;
  const fields = {
    source: 'app' as const,
    title: i18n.t('activity.duplicates.reading'),
    progress: total > 0 ? { done, total } : undefined,
    cancel: () => void cancelDuplicatesPass(run).catch(() => {})
  };
  if (activity.entries.some((entry) => entry.id === id && entry.status === 'running')) activity.update(id, fields);
  else activity.start({ id, ...fields });
}

export function syncDuplicatesFinished(finished: DuplicatesFinished) {
  const activity = useActivityStore.getState();
  const id = `duplicates:${finished.run}`;
  if (finished.error) {
    activity.finish(id);
    activity.report('failure', {
      id,
      source: 'app',
      title: i18n.t('activity.duplicates.failed'),
      detail: finished.error
    });
    return;
  }
  const review = { label: i18n.t('activity.duplicates.review'), run: () => useDuplicatesDialog.getState().show() };
  if (finished.unreadable.length) {
    activity.finish(id);
    activity.report('warning', {
      id: `${id}:unreadable`,
      source: 'app',
      title: i18n.t('activity.duplicates.unreadable', { count: finished.unreadable.length }),
      detail: names(finished.unreadable),
      paths: finished.unreadable
    });
  }
  if (finished.hashed === 0 && !finished.cancelled) {
    activity.finish(id);
    return;
  }
  activity.finish(id, {
    title: i18n.t(finished.cancelled ? 'activity.duplicates.stopped' : 'activity.duplicates.read', {
      count: finished.hashed
    }),
    actions: [review]
  });
}

/** Mirrors `LeftoversReport` in src-tauri/src/folder_sync.rs. */
export type LeftoversReport = { tempFiles: number; folders: number; bytes: number; kept: string[] };

/** What an interrupted job left (a crash, a kill) was removed at the next
 * start or export (G66): said once, with the space it freed; staging
 * folders that could not be removed safely are a warning naming them. */
export function syncLeftovers({ tempFiles, folders, bytes, kept }: LeftoversReport) {
  const activity = useActivityStore.getState();
  if (folders > 0 || tempFiles > 0)
    activity.report('done', {
      id: 'leftovers:removed',
      source: 'files',
      title: i18n.t('activity.leftovers.removed', { size: formatBytes(bytes), count: folders + tempFiles }),
      detail: i18n.t('activity.leftovers.removedDetail')
    });
  if (kept.length > 0)
    activity.report('warning', {
      id: 'leftovers:kept',
      source: 'files',
      title: i18n.t('activity.leftovers.kept', { count: kept.length }),
      detail: kept.join('\n')
    });
}

/** Mirrors `DuplicatesReport` in src-tauri/src/session_bridge.rs. */
export type SkippedDuplicates = { files: { path: string; of: string }[] };

/** The scan a catalog runs when it opens left files of its folder out
 * because their content is a photograph it holds (the one duplicate rule of
 * import, Add Folder and this scan): said once, with the photograph the
 * first one copies and Show photos for the photographs they copy. */
export function syncSkippedDuplicates({ files }: SkippedDuplicates) {
  if (files.length === 0) return;
  useActivityStore.getState().report('done', {
    id: 'library:duplicates-skipped',
    source: 'files',
    title: i18n.t('activity.duplicatesNotAdded', { count: files.length, name: fileName(files[0].of) }),
    detail: `${i18n.t('activity.duplicatesNotAddedDetail')}\n${files
      .map((f) => `${fileName(f.path)} = ${fileName(f.of)}`)
      .slice(0, 10)
      .join('\n')}`,
    paths: [...new Set(files.map((f) => f.of))]
  });
}

/** Mirrors `MergedReport` in src-tauri/src/session_bridge.rs. */
export type MergedDuplicates = { files: { path: string; fields: string[] }[]; backup: string | null };

/** Opening the catalog found files registered twice (two rows for one file)
 * and merged each into one photo, keeping the other row's edit as a
 * snapshot: said once, with the photos and where the catalog as it was is
 * saved. */
export function syncMergedDuplicates({ files, backup }: MergedDuplicates) {
  if (files.length === 0) return;
  useActivityStore.getState().report('done', {
    id: 'library:duplicates-merged',
    source: 'files',
    title: i18n.t('activity.duplicatesMerged', { count: files.length }),
    // Every photo by name first (the panel shows a few lines; the photos'
    // names must not fall below them), then what was kept and which fields
    // came from the other record; "Copy details" has all of it.
    detail: [
      files.map(({ path }) => fileName(path)).join(', '),
      i18n.t('activity.duplicatesMergedDetail', { backup: backup ? fileName(backup) : '' }),
      ...files
        .filter(({ fields }) => fields.length > 0)
        .map(({ path, fields }) =>
          i18n.t('activity.duplicatesMergedFields', { name: fileName(path), fields: fields.join(', ') })
        )
    ].join('\n'),
    paths: files.map((f) => f.path)
  });
}

/** Tauri's `listen`, quiet without the native side (tests, `npm run dev`). */
function listenSafely<T>(event: string, handler: (payload: T) => void): Promise<() => void> {
  return Promise.resolve()
    .then(() => listen<T>(event, ({ payload }) => handler(payload)))
    .catch(() => () => {});
}

type DownloadProgress = { model: string; received: number; total: number; batchReceived?: number; batchTotal?: number };

/** Reports the export entries still shown again in the interface's
 * language. The queue's first snapshot (an export the app quit during, to
 * Resume) arrives before the macOS language is applied, and an entry keeps
 * the words it was reported with. Dismissed entries stay dismissed. */
function retranslateExportJobs() {
  const shown = new Set(useActivityStore.getState().entries.map((entry) => entry.id));
  for (const id of [...exportReported.keys()]) if (shown.has(`export:${id}`)) exportReported.delete(id);
  const { exportQueue, exportQueueHeld } = useProcessStore.getState();
  syncExportJobs(exportQueue, exportQueueHeld);
}

/** Starts every bridge; returns their stop. */
export function startActivityBridges(): () => void {
  const stops: (() => void)[] = [];
  const process = useProcessStore.getState();
  syncExportJobs(process.exportQueue, process.exportQueueHeld);
  i18n.on('languageChanged', retranslateExportJobs);
  stops.push(() => i18n.off('languageChanged', retranslateExportJobs));
  syncAiTasks(process.activeAiTasks);
  stops.push(
    useProcessStore.subscribe((state, previous) => {
      if (state.exportQueue !== previous.exportQueue || state.exportQueueHeld !== previous.exportQueueHeld)
        syncExportJobs(state.exportQueue, state.exportQueueHeld);
      if (state.activeAiTasks !== previous.activeAiTasks) syncAiTasks(state.activeAiTasks);
      if (state.isIndexing !== previous.isIndexing || state.indexingProgress !== previous.indexingProgress) {
        const activity = useActivityStore.getState();
        if (!state.isIndexing) activity.finish('library:indexing');
        else {
          const { current, total } = state.indexingProgress;
          const fields = {
            source: 'app' as const,
            title: i18n.t('activity.indexing'),
            progress: total > 0 ? { done: current ?? 0, total } : undefined
          };
          if (activity.entries.some((entry) => entry.id === 'library:indexing'))
            activity.update('library:indexing', fields);
          else activity.start({ id: 'library:indexing', ...fields });
        }
      }
    }),
    useEditorStore.subscribe((state, previous) => {
      if (state.aiDenoiseBusy === previous.aiDenoiseBusy) return;
      const activity = useActivityStore.getState();
      if (state.aiDenoiseBusy) activity.start({ id: 'ai:denoise', source: 'ai', title: i18n.t('activity.ai.denoise') });
      else activity.finish('ai:denoise');
    }),
    onPhotoBatchChanged(syncBatch),
    onPhotoWritesSettled(({ paths, failed, kind }) => syncPhotoWrite(paths, failed, kind))
  );
  const listeners = [
    listenSafely<string>('ai-model-download-start', (model) => {
      useActivityStore.getState().start({
        id: modelDownloadId(model),
        source: 'download',
        title: i18n.t('activity.download.model', { name: modelName(model) }),
        // Stops the download (`model_cancel`); its temporary file goes.
        cancel: () => invoke(Invokes.CancelModelDownload, { model }).catch(() => {})
      });
    }),
    listenSafely<DownloadProgress>('ai-model-download-progress', (payload) => {
      const total = payload.batchTotal || payload.total;
      const done = payload.batchTotal ? (payload.batchReceived ?? 0) : payload.received;
      if (total > 0) useActivityStore.getState().update(modelDownloadId(payload.model), { progress: { done, total } });
    }),
    listenSafely<string>('ai-model-download-finish', (model) =>
      useActivityStore.getState().finish(modelDownloadId(model))
    ),
    listenSafely<DuplicatesProgress>(DUPLICATES_PROGRESS, syncDuplicatesProgress),
    listenSafely<AiSelectionsProgress>(AI_SELECTIONS_PROGRESS, syncAiSelections),
    listenSafely<LeftoversReport>('leftovers-removed', syncLeftovers),
    listenSafely<SkippedDuplicates>('library-duplicates-skipped', syncSkippedDuplicates),
    listenSafely<MergedDuplicates>('library-duplicates-merged', syncMergedDuplicates),
    listenSafely<DuplicatesFinished>(DUPLICATES_FINISHED, syncDuplicatesFinished),
    // The eye check's background pass (`face_eyes`): progress and Cancel.
    listenSafely<{ done: number; total: number }>('eye-check-progress', ({ done, total }) => {
      const activity = useActivityStore.getState();
      const fields = {
        source: 'app' as const,
        title: i18n.t('activity.eyes.running'),
        progress: total > 0 ? { done, total } : undefined,
        cancel: () => invoke(Invokes.StopEyeCheck).catch(() => {})
      };
      if (activity.entries.some((entry) => entry.id === 'library:eyes' && entry.status === 'running'))
        activity.update('library:eyes', fields);
      else activity.start({ id: 'library:eyes', ...fields });
    }),
    listenSafely<{ read: number; failed: number; cancelled: boolean }>(
      'eye-check-done',
      ({ read, failed, cancelled }) => {
        const activity = useActivityStore.getState();
        if (read + failed === 0) {
          activity.finish('library:eyes');
          return;
        }
        activity.finish('library:eyes', {
          title: i18n.t(cancelled ? 'activity.eyes.stopped' : 'activity.eyes.done', { n: read.toLocaleString() }),
          detail: failed > 0 ? i18n.t('activity.eyes.failed', { n: failed.toLocaleString() }) : undefined
        });
      }
    ),
    // Content search's index pass (`content_search`): progress and Cancel.
    listenSafely<ContentIndexProgress>(CONTENT_INDEX_PROGRESS, ({ indexed, failed, total }) => {
      const activity = useActivityStore.getState();
      const fields = {
        source: 'app' as const,
        title: i18n.t('activity.contentSearch.running'),
        progress: total > 0 ? { done: indexed + failed, total } : undefined,
        cancel: () => invoke(Invokes.StopContentIndex, { directory: null }).catch(() => {})
      };
      if (activity.entries.some((entry) => entry.id === 'library:content' && entry.status === 'running'))
        activity.update('library:content', fields);
      else activity.start({ id: 'library:content', ...fields });
    }),
    listenSafely<ContentIndexProgress>(CONTENT_INDEX_DONE, ({ indexed, total, cancelled }) => {
      const activity = useActivityStore.getState();
      if (!activity.entries.some((entry) => entry.id === 'library:content')) return;
      activity.finish('library:content', {
        title: i18n.t(cancelled ? 'activity.contentSearch.stopped' : 'activity.contentSearch.done', {
          indexed: indexed.toLocaleString(),
          total: total.toLocaleString()
        })
      });
    }),
    listenSafely<{ taskId: string | null; done: number; total: number }>(
      'ai-fill-progress',
      ({ taskId, done, total }) => {
        if (taskId && total > 0) useActivityStore.getState().update(`ai:task:${taskId}`, { progress: { done, total } });
      }
    )
  ];
  // A library reopened at start scans before this listener exists: ask for
  // the report it emitted meanwhile (the entry has one id, so a report seen
  // both ways is still one).
  void Promise.all(listeners)
    .then(() => invoke<SkippedDuplicates | null>(Invokes.SessionMissedDuplicates))
    .then((missed) => {
      if (missed) syncSkippedDuplicates(missed);
    })
    .catch(() => {});
  void Promise.all(listeners)
    .then(() => invoke<MergedDuplicates | null>(Invokes.SessionMissedMergedDuplicates))
    .then((missed) => {
      if (missed) syncMergedDuplicates(missed);
    })
    .catch(() => {});
  return () => {
    for (const stop of stops) stop();
    for (const listener of listeners) void listener.then((stop) => stop());
  };
}

/** First edits written without the camera's crop: their originals are in the
 * cloud and nothing cached the crop (the edit is saved; the original is not
 * downloaded for it). */
export function noteCropMissing(paths: string[]) {
  useActivityStore.getState().report('warning', {
    id: `crop-missing:${Date.now()}`,
    source: 'write',
    title: i18n.t('activity.cropMissing', { count: paths.length }),
    detail: paths.map(fileName).join('\n'),
    paths
  });
}
