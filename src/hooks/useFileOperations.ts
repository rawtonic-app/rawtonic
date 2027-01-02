import { dirname, joinPath } from '../utils/path';
import { pathKey } from '../utils/pathKey';
import { fileManagerLabelKey } from '../utils/platformLabels';
import { createElement, useCallback, useEffect } from 'react';
import { stackKey, useStackStore } from '../store/useStackStore';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { notify } from '../activity/notify';
import { useActivityStore } from '../store/useActivityStore';
import i18next from 'i18next';
import { useLibraryStore } from '../store/useLibraryStore';
import { useEditorStore } from '../store/useEditorStore';
import { useUIStore } from '../store/useUIStore';
import { useProcessStore } from '../store/useProcessStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { ImageFile, Invokes } from '../components/ui/AppProperties';
import { followPathMoves, type PathMove } from '../utils/pathKeyedState';
import { libraryViewer, viewerShown } from '../utils/viewerMode';
import { recountAfterFileOperation } from '../utils/offline';
import { openDialog } from '../utils/fileDialog';
import { registerContentsMover, usableSessionFolder, type ContentsMoved } from '../utils/sessionFolders';
import { flushRecipeSaves } from './useEditorActions';
import {
  fileAction,
  fileOperationTravel,
  registerFileUndoHandlers,
  clearFileUndoHistory,
  undoBranchId,
  useCatalogUndoStore,
  libraryRemovalAction,
  libraryRemovalSettled,
  registerLibraryRemovalFollower,
  type LibraryRemovalStep
} from '../utils/appUndo';

/** Mirrors `LibraryRemoval` in src-tauri/src/library_removal.rs. */
interface LibraryRemoval {
  steps: LibraryRemovalStep[];
  notInLibrary: string[];
  /** Libraries that could not be changed, with why (the others' steps stand). */
  failed: string[];
}
import { isBelow } from '../utils/catalogFolders';
import { openExportQueue } from '../utils/catalogEvents';
import type { PlannedFile } from '../components/modals/RenameFileModal';
import { isCopy, isCopyOf, sourceOf } from '../entities/photo/photoRef';
import { errorCode, errorMessage } from '../shared/ipc/errors';

/** Mirrors `OperationSummary` in src-tauri/src/file_operations.rs. */
export interface FileOperationSummary {
  id: string;
  kind: string;
  label: string;
  items: number;
  sessionTrash: number;
  systemTrash: number;
  newPaths: string[];
  /** Photos and folders now elsewhere, in the direction just applied (an
   * undo reverses its operation). */
  moves: PathMove[];
  /** What the user should know, e.g. originals a move to another drive kept. */
  note?: string | null;
}

/** Mirrors `MovePlan` in src-tauri/src/file_management/operations.rs. */
export interface MovePlan {
  /** Some files are copied to another drive and their originals trashed. */
  crossVolume: boolean;
  photos: number;
  files: number;
  bytes: number;
  drive: string;
  freeBytes: number;
  sourceDrives: string[];
  refusal?: string | null;
  /** The move would take photos out of their session, which is not done:
   * the whole session can be moved there instead. */
  sessionMove?: SessionMoveOffer | null;
}

/** Mirrors `SessionMoveOffer` in src-tauri/src/session_move.rs. */
export interface SessionMoveOffer {
  session: string;
  name: string;
  destination: string;
  crossVolume: boolean;
  bytes: number;
  drive: string;
  freeBytes: number;
  /** Why the session cannot go there either. */
  refusal?: string | null;
  /** An export of the session waits, runs or is paused: it is finished or
   * cancelled first. */
  exportsPending?: boolean;
}

/** Bytes in decimal units, as file browsers show them. */
export function formatBytes(bytes: number): string {
  const units = ['KB', 'MB', 'GB', 'TB'];
  if (bytes < 1000) return `${bytes} bytes`;
  let value = bytes;
  let unit = -1;
  while (value >= 1000 && unit + 1 < units.length) {
    value /= 1000;
    unit += 1;
  }
  return `${value.toFixed(1)} ${units[unit]}`;
}

/** The question before photos are copied to another drive: which drive,
 * how much is copied and how much is free there, where the originals go. */
export function describeCrossVolumeMove(plan: MovePlan): string {
  return i18next.t('studio.library.fileOperations.otherDriveMessage', {
    count: plan.photos,
    files: plan.files,
    size: formatBytes(plan.bytes),
    drive: plan.drive,
    free: formatBytes(plan.freeBytes),
    sources: plan.sourceDrives.join(', ')
  });
}

/** The question before a folder is copied to another drive: the same, for
 * the folder with everything in it (`plan.photos` are the photographs in it). */
export function describeCrossVolumeFolderMove(plan: MovePlan, name: string): string {
  return i18next.t('studio.library.fileOperations.otherDriveFolderMessage', {
    name,
    count: plan.photos,
    files: plan.files,
    size: formatBytes(plan.bytes),
    drive: plan.drive,
    free: formatBytes(plan.freeBytes),
    sources: plan.sourceDrives.join(', ')
  });
}

/** The question instead of moving photos out of their session: why that is
 * not done, in one sentence, and what moving the whole session involves. */
export function describeSessionMove(offer: SessionMoveOffer): string {
  const t = i18next.t.bind(i18next);
  const folder = offer.destination.split(/[\\/]/).filter(Boolean).pop() ?? offer.destination;
  const why = t('studio.library.fileOperations.sessionMoveWhy', { name: offer.name, folder });
  const how = offer.crossVolume
    ? t('studio.library.fileOperations.sessionMoveOtherDrive', {
        size: formatBytes(offer.bytes),
        drive: offer.drive,
        free: formatBytes(offer.freeBytes)
      })
    : t('studio.library.fileOperations.sessionMoveSameDrive');
  return `${why} ${how}`;
}

/** Offers to move the whole session instead of photos or a folder out of
 * it (G40): a session stays one self-contained folder. Says why when the
 * session cannot go there either; moves nothing until the user agreed. */
function offerSessionMove(offer: SessionMoveOffer) {
  const t = i18next.t.bind(i18next);
  const folder = offer.destination.split(/[\\/]/).filter(Boolean).pop() ?? offer.destination;
  if (offer.exportsPending) {
    askToFinishExports(offer);
    return;
  }
  if (offer.refusal) {
    notify.error(t('studio.library.fileOperations.sessionMoveRefused', { name: offer.name, error: offer.refusal }));
    return;
  }
  useUIStore.getState().setUI({
    confirmModalState: {
      isOpen: true,
      title: t('studio.library.fileOperations.sessionMoveTitle', { name: offer.name }),
      message: describeSessionMove(offer),
      confirmText: t('studio.library.fileOperations.sessionMoveConfirm', { folder }),
      confirmVariant: 'primary',
      onConfirm: () => void moveSession(offer, folder)
    }
  });
}

/** The kind of a whole-session move's operation (`KIND` in
 * src-tauri/src/session_move.rs). Its move, undo and redo are followed by
 * the `session-moved` event (SessionWorkspace reopens the session at its
 * new place, useTauriListeners refreshes another open library), not here:
 * reading the list now would read the session where it no longer is. */
const SESSION_MOVE = 'moveSession';

/** A session with exports waiting, running or paused does not move (the
 * jobs would find their photos gone): finish or cancel them first, with
 * the export queue one click away. */
function askToFinishExports(offer: SessionMoveOffer) {
  const t = i18next.t.bind(i18next);
  useUIStore.getState().setUI({
    confirmModalState: {
      isOpen: true,
      title: t('studio.library.fileOperations.sessionMoveTitle', { name: offer.name }),
      message: t('studio.library.fileOperations.sessionMoveExportsPending', { name: offer.name }),
      confirmText: t('studio.library.fileOperations.openExportQueue'),
      confirmVariant: 'primary',
      onConfirm: openExportQueue
    }
  });
}

/** Moves the whole session (one undoable operation); the open session is
 * opened again at its new place when the backend says it moved
 * (`session-moved`, SessionWorkspace). */
async function moveSession(offer: SessionMoveOffer, folder: string) {
  const t = i18next.t.bind(i18next);
  try {
    if (!(await saveEditsFirst([offer.session]))) return;
    const summary = await fileAction(
      () =>
        withCopyProgress(() =>
          invoke<FileOperationSummary>(Invokes.MoveSession, {
            session: offer.session,
            destination: offer.destination
          })
        ),
      'move',
      undefined,
      undefined,
      [offer.session, offer.destination]
    );
    if (summary)
      notify.success(t('studio.library.fileOperations.sessionMoved', { name: offer.name, folder, hint: undoHint() }));
    warnAboutNote(summary);
  } catch (err) {
    // An export of the session waits, runs or is paused
    // (`EXPORTS_PENDING` in src-tauri/src/session_move.rs).
    if (errorCode(err) === 'exports_pending') {
      askToFinishExports(offer);
      return;
    }
    notify.error(t('studio.library.fileOperations.sessionMoveFailed', { name: offer.name, error: errorMessage(err) }));
  }
}

/** Mirrors `CopyProgress` in src-tauri/src/file_operations.rs. */
interface CopyProgress {
  /** The run Stop names, so it never stops another operation. */
  run: number;
  label: string;
  done: number;
  total: number;
}

/** Runs a file operation; while it copies files to another drive the
 * activity centre shows how far it is, with Cancel (what was copied is
 * removed, nothing moves). */
async function withCopyProgress<T>(run: () => Promise<T>): Promise<T> {
  const activity = useActivityStore.getState();
  let shown: string | null = null;
  const unlisten = await listen<CopyProgress>('file-operation-progress', ({ payload }) => {
    const title = i18next.t('studio.library.fileOperations.copying', {
      label: payload.label,
      done: formatBytes(payload.done),
      total: formatBytes(payload.total)
    });
    // Below the total: a full bar would read as done before the move is.
    const progress = { done: Math.min(payload.done, payload.total * 0.99), total: Math.max(payload.total, 1) };
    if (shown === null) {
      shown = activity.start({
        source: 'files',
        title,
        progress,
        cancel: () => void invoke(Invokes.StopFileOperation, { run: payload.run })
      });
    } else {
      activity.update(shown, { title, progress });
    }
  });
  try {
    return await run();
  } finally {
    unlisten();
    if (shown !== null) activity.finish(shown);
  }
}

/** Mirrors `KeptCopies` in src-tauri/src/file_operations.rs: copies a
 * stopped or failed move made on the other drive and left there (they are
 * never removed by the app on its own; the originals were not touched). */
export interface KeptCopies {
  operationId: string;
  copies: { path: string; source: string; complete: boolean }[];
}

const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path;

/** The two photos of the refusal `rawtonic_fileops::refuse_shared_photos`
 * gives for a photo that shares its file (a hard link) with another photo of
 * the library: `<path> shares its file with <path>; nothing was trashed`. */
export function sharedFileRefusal(err: unknown): { name: string; other: string } | null {
  const match = /(?:^|: )(.+) shares its file with (.+); nothing was trashed$/s.exec(errorMessage(err));
  if (!match) return null;
  // The shortest tails of the two paths that differ (folders tell apart
  // links of one name).
  const [one, two] = [match[1], match[2]].map((path) => path.split(/[\\/]/).filter(Boolean));
  let depth = 1;
  while (depth < Math.min(one.length, two.length) && one.slice(-depth).join('/') === two.slice(-depth).join('/'))
    depth++;
  const named = (parts: string[]) => parts.slice(-depth).join('/');
  return { name: named(one), other: named(two) };
}

/** The name the system Trash refused because its drive has no Trash it can
 * use (Linux: Rawtonic never lets it copy to another drive's Trash, which
 * splits hard links and cannot be undone), from the backend's wording
 * (`no_trash_on_its_drive` in file_operations.rs); null for other errors. */
export function noTrashOnDrive(err: unknown): string | null {
  const match = /(?:^|: |\n)([^\n]+?) has no usable Trash on its drive/.exec(errorMessage(err));
  return match ? (match[1].split(/[\\/]/).filter(Boolean).pop() ?? match[1]) : null;
}

/** The name the system Trash refused because its drive cannot take a file
 * into the Trash without the risk of replacing one that is already there
 * (HLT3: its file system has no atomic no-replace rename, for example
 * ntfs-3g), from the backend's wording (`no_safe_trash_move` in
 * file_operations.rs); null for other errors. */
export function noSafeTrashMove(err: unknown): string | null {
  const match = /(?:^|: |\n)([^\n]+?) cannot be moved to the Trash/.exec(errorMessage(err));
  return match ? (match[1].split(/[\\/]/).filter(Boolean).pop() ?? match[1]) : null;
}

/** Which of the two refusals Rawtonic names itself this error is, and the
 * file it is about (null for every other failure). */
export function trashRefusal(err: unknown): { key: 'noTrashOnDrive' | 'noSafeTrashMove'; name: string } | null {
  const drive = noTrashOnDrive(err);
  if (drive) return { key: 'noTrashOnDrive', name: drive };
  const safe = noSafeTrashMove(err);
  return safe ? { key: 'noSafeTrashMove', name: safe } : null;
}

/** A toast naming the copies a move left, each with Show in Finder and
 * Move to Trash (only for these very copies: the backend refuses any other
 * file; not undoable: it is taken back by dragging it out of the Trash). `onTrashed` runs
 * after one went. */
export function showKeptCopies(kept: KeptCopies, onTrashed: () => void) {
  const t = i18next.t.bind(i18next);
  const button = (label: string, onClick: () => void) =>
    createElement('button', { className: 'ml-3 underline', onClick }, label);
  const show = (path: string) =>
    void invoke(Invokes.ShowInFinder, { path }).catch((err) =>
      notify.error(t('contextMenus.toasts.couldNotShowExplorer', { err }))
    );
  const trash = async (path: string) => {
    try {
      await invoke(Invokes.TrashKeptCopy, { operationId: kept.operationId, path });
      notify.success(ops('keptCopyTrashed', { name: fileName(path) }));
      onTrashed();
    } catch (err) {
      notify.error(ops('keptCopyTrashFailed', { name: fileName(path), error: String(err) }));
    }
  };
  const showLabel = t(fileManagerLabelKey(useSettingsStore.getState().osPlatform));
  const rows = kept.copies.map((copy) =>
    createElement(
      'li',
      { key: copy.path, title: copy.path },
      copy.complete ? fileName(copy.path) : ops('keptCopyIncomplete', { name: fileName(copy.path) }),
      button(showLabel, () => show(copy.path)),
      button(ops('trashConfirm'), () => void trash(copy.path))
    )
  );
  notify.warn(
    createElement(
      'div',
      null,
      opsCount('keptCopies', kept.copies.length),
      createElement('ul', { className: 'mt-1 max-h-40 overflow-y-auto' }, rows)
    ),
    { autoClose: false, closeOnClick: false }
  );
}

/** Tells what a finished operation left for the user to know (originals kept). */
function warnAboutNote(summary: FileOperationSummary | null | undefined) {
  if (summary?.note) notify.warn(summary.note, { autoClose: false });
}

/** Before files change place: the open photograph's recipe is written to
 * where it is now, not after it moved. False (and the user is told) when the
 * recipe of a photograph in `moving` (photographs or folders about to move;
 * with `sameName` also the photographs sharing their name, RAW+JPEG pairs)
 * could not be saved: the operation must not run, or that edit would stay
 * behind at the old place. A failed save elsewhere does not hold it up. */
async function saveEditsFirst(moving: string[] = [], sameName = false): Promise<boolean> {
  const physical = (path: string) => sourceOf(path);
  const withoutExtension = (path: string) => physical(path).replace(/\.[^.\\/]*$/, '');
  let failed: string[];
  try {
    failed = await flushRecipeSaves();
  } catch (err) {
    console.error('Saving edits before the file operation failed:', err);
    failed = moving;
  }
  const kept = failed.filter((path) =>
    moving.some(
      (target) =>
        physical(path) === physical(target) ||
        isBelow(physical(path), physical(target)) ||
        (sameName && withoutExtension(path) === withoutExtension(target))
    )
  );
  if (!kept.length) return true;
  notify.error(
    i18next.t('studio.library.fileOperations.unsavedEdits', {
      files: kept.map((path) => path.split(/[\\/]/).pop()).join(', ')
    })
  );
  return false;
}

export const undoKey = () => (useSettingsStore.getState().osPlatform === 'macos' ? '⌘Z' : 'Ctrl+Z');
export const redoKey = () => (useSettingsStore.getState().osPlatform === 'macos' ? '⇧⌘Z' : 'Ctrl+Y');

type FileOperationText =
  | 'alreadyInSelects'
  | 'copyFilesFailed'
  | 'copyXmpRenamed'
  | 'createFolderFailed'
  | 'deleteFailed'
  | 'noTrashOnDrive'
  | 'noSafeTrashMove'
  | 'keptCopyIncomplete'
  | 'keptCopyTrashed'
  | 'keptCopyTrashFailed'
  | 'moveFailed'
  | 'moveFilesFailed'
  | 'moveFolderFailed'
  | 'moveFolderTo'
  | 'nothingToUndo'
  | 'renameFilesFailed'
  | 'renameFolderFailed'
  | 'renamed'
  | 'removeConfirm'
  | 'removeCopiesOnly'
  | 'removeFailed'
  | 'removeMessage'
  | 'selectForSelects'
  | 'selectsNeedSession'
  | 'trashConfirm'
  | 'trashCopiesConfirm'
  | 'trashCopiesMessage'
  | 'trashCopiesTitle'
  | 'trashFolderFailed'
  | 'trashFolderMessage'
  | 'trashFolderTitle'
  | 'trashOneMessage'
  | 'trashOutOfLibraryConfirm'
  | 'trashOutOfLibraryFolder'
  | 'trashOutOfLibraryMany'
  | 'trashOutOfLibraryOne'
  | 'trashOutOfLibrarySome'
  | 'trashOutOfLibraryTitle'
  | 'trashSelectedOnly'
  | 'trashSharedConfirm'
  | 'trashSharedMessage'
  | 'trashSharedRemove'
  | 'trashSharedRemoveHint'
  | 'trashSharedTitle'
  | 'trashTitle'
  | 'undoFailed'
  | 'undoHint'
  | 'undoHintFromDevelop';

const ops = (key: FileOperationText, options: Record<string, unknown> = {}) =>
  i18next.t(`studio.library.fileOperations.${key}`, options);
/** The open library's kind, for texts that name it (never "session" in a catalog). */
const kind = () => ({ context: useLibraryStore.getState().libraryKind ?? undefined });
/** The texts with a number (plural forms). */
type FileOperationCount =
  | 'keptCopies'
  | 'movedTo'
  | 'removeNotInLibrary'
  | 'removeTitle'
  | 'removedFromLibrary'
  | 'trashManyMessage'
  | 'trashSharedOthers'
  | 'trashSharedTitleMany'
  | 'trashedBoth'
  | 'trashedSession'
  | 'trashedSystem';
const opsCount = (key: FileOperationCount, count: number, options: Record<string, unknown> = {}) =>
  i18next.t(`studio.library.fileOperations.${key}`, { ...options, count });

/** The open library's own Trash folder (a session's or a catalog's), where
 * Delete moves its photographs; null without an open library. */
export function libraryTrashFolder(libraryDirectory: string | null | undefined): string | null {
  if (!libraryDirectory) return null;
  return joinPath(libraryDirectory, 'Trash');
}

/** How to undo a file operation from where the user is: in Develop ⌘Z
 * undoes edits (the edit history), so the hint names the Library. */
export function undoHint(): string {
  const key = undoKey();
  return useUIStore.getState().activeView === 'editor' ? ops('undoHintFromDevelop', { key }) : ops('undoHint', { key });
}

/** Mirrors `TrashContents` in src-tauri/src/file_operations.rs. */
export interface TrashContents {
  /** Photographs and virtual copies. */
  photos: number;
  /** Every file, sidecars and XMP included. */
  files: number;
  /** Top-level files and folders. */
  entries: number;
  /** Set when some files could not be deleted yet. */
  note?: string | null;
  operations?: FileOperationSummary[];
  failures?: string[];
  /** Successful entries relative to the library Trash folder. */
  movedEntries?: string[];
  remaining?: TrashContents | null;
}

/** Counts, destination and recovery for the Empty Trash dialog. */
export function describeEmptyTrash(contents: TrashContents): string {
  const t = i18next.t.bind(i18next);
  const what =
    contents.photos > 0
      ? `${t('studio.library.trash.messagePhotos', { count: contents.photos, ...kind() })} ${t('studio.library.trash.messageFiles', { count: contents.files, ...kind() })}`
      : contents.files > 0
        ? t('studio.library.trash.messageOnlyFiles', { count: contents.files, ...kind() })
        : t('studio.library.trash.messageEmptyFolders', kind());
  return `${what} ${t('studio.library.trash.restoreHint')}`;
}

/** What a finished file operation did, with how to undo it (`hint`). */
export function describeFileOperation(summary: FileOperationSummary, hint = undoHint()): string {
  if (summary.kind === 'trash') {
    const where =
      summary.systemTrash === 0 ? 'trashedSession' : summary.sessionTrash === 0 ? 'trashedSystem' : 'trashedBoth';
    return `${opsCount(where, summary.items, kind())} ${hint}`;
  }
  if (summary.kind === 'move' && summary.newPaths.length) {
    const folder = summary.newPaths[0].split(/[\\/]/).slice(-2, -1)[0];
    return `${opsCount('movedTo', summary.newPaths.length, { folder })} ${hint}`;
  }
  return `${summary.label}. ${hint}`;
}

/** Runs `move` at once when the photos stay on their drive; when files go
 * to another drive, asks first (naming the drive, the bytes to copy and
 * the free space there) or says why they cannot go. */
async function askBeforeOtherDrive(
  paths: string[],
  destination: string,
  move: () => Promise<void>,
  failed: 'moveFailed' | 'moveFilesFailed'
) {
  let plan: MovePlan;
  try {
    plan = await invoke<MovePlan>(Invokes.PlanMoveFiles, { sourcePaths: paths, destinationFolder: destination });
  } catch (err) {
    notify.error(ops(failed, { error: String(err) }));
    return;
  }
  if (plan?.sessionMove) {
    offerSessionMove(plan.sessionMove);
    return;
  }
  if (!plan?.crossVolume) {
    await move();
    return;
  }
  if (plan.refusal) {
    notify.error(ops(failed, { error: plan.refusal }));
    return;
  }
  useUIStore.getState().setUI({
    confirmModalState: {
      isOpen: true,
      title: i18next.t('studio.library.fileOperations.otherDriveTitle', { drive: plan.drive }),
      message: describeCrossVolumeMove(plan),
      confirmText: i18next.t('studio.library.fileOperations.otherDriveConfirm'),
      onConfirm: () => void move()
    }
  });
}

/**
 * The photo to show after `removed` left the list (trash or move): the next
 * one after `active` that stays, else the previous one; null when none is
 * left. A virtual copy goes with its photo's file.
 */
export function photoAfterRemoval(list: ImageFile[], active: string, removed: string[]): string | null {
  const gone = (path: string) => removed.some((p) => p === path || p === sourceOf(path));
  if (!gone(active)) return active;
  const index = list.findIndex((img) => img.path === active);
  if (index === -1) return null;
  return (
    list.slice(index + 1).find((img) => !gone(img.path))?.path ??
    list
      .slice(0, index)
      .reverse()
      .find((img) => !gone(img.path))?.path ??
    null
  );
}

export function useFileOperations(
  refreshImageList: () => Promise<void>,
  refreshAllFolderTrees: () => Promise<void>,
  handleImageSelect: (path: string, openInEditor?: boolean) => void,
  handleBackToLibrary: () => void,
  sortedImageList: ImageFile[]
) {
  /**
   * Renames, moves and their undo: the path-keyed state follows the moved
   * photographs and folders at once (`followPathMoves`). Returns the step to
   * run once the list was read again: the open photograph opens at its new
   * place — in Develop, or in the Library without leaving it.
   */
  const followMoves = useCallback(
    (moves: PathMove[]) => {
      const { openPhoto } = followPathMoves(moves);
      return () => {
        if (openPhoto && useEditorStore.getState().selectedImage) {
          handleImageSelect(openPhoto, useUIStore.getState().activeView === 'editor');
        }
      };
    },
    [handleImageSelect]
  );

  // Copies a stopped or failed move left on the other drive: offered to
  // show and to move to the Trash.
  useEffect(() => {
    const unlisten = listen<KeptCopies>('file-operation-kept-copies', ({ payload }) =>
      showKeptCopies(payload, () => {
        void refreshImageList();
        void refreshAllFolderTrees();
      })
    );
    return () => void unlisten.then((stop) => stop());
  }, [refreshImageList, refreshAllFolderTrees]);

  // Native photo operations also move registered companion photos. Until the
  // native plan exposes their exact set, protect each source folder as well.
  const withSourceParents = (paths: string[]) => [...paths, ...paths.map(dirname)];

  /** After photos left the list (Move to Trash, Remove from Library): the
   * open photo and the selection go on to `nextImagePath`, the next one
   * that stays. */
  const followRemoval = useCallback(
    (removed: string[], nextImagePath: string | null, openPath: string | null, activeView: string) => {
      const { setLibrary } = useLibraryStore.getState();
      const openGone = !!openPath && removed.some((p) => p === openPath || p === sourceOf(openPath));
      if (openPath && activeView === 'editor') {
        if (openGone) {
          if (nextImagePath) {
            handleImageSelect(nextImagePath);
          } else {
            handleBackToLibrary();
          }
        }
        return;
      }
      if (nextImagePath) {
        setLibrary({ multiSelectedPaths: [nextImagePath], libraryActivePath: nextImagePath });
      } else {
        setLibrary({ multiSelectedPaths: [], libraryActivePath: null });
      }
      if (openGone) {
        // UXR4M-20 / UX4-03: the loupe and full screen stay open on the
        // next photo (the previous one at the end), as Develop does
        // and as in Lightroom and Capture One; the grid when none is left.
        if (nextImagePath && libraryViewer(useUIStore.getState())) handleImageSelect(nextImagePath, false);
        else useEditorStore.getState().setEditor({ selectedImage: null });
      }
    },
    [handleImageSelect, handleBackToLibrary]
  );

  /** What `followRemoval` does once `removed` left the list, the next photo
   * chosen now, while the list still holds them. */
  const followerFor = useCallback(
    (removed: string[]) => {
      const { libraryActivePath } = useLibraryStore.getState();
      const { selectedImage } = useEditorStore.getState();
      const { activeView } = useUIStore.getState();
      const activePath = selectedImage && viewerShown(useUIStore.getState()) ? selectedImage.path : libraryActivePath;
      const nextImagePath = activePath ? photoAfterRemoval(sortedImageList, activePath, removed) : null;
      return () => followRemoval(removed, nextImagePath, selectedImage?.path ?? null, activeView);
    },
    [sortedImageList, followRemoval]
  );

  /** Remove from Library (RFL1, G40): the photos at `paths` leave the
   * library, their files and sidecars stay untouched; one Undo step. A
   * virtual copy is no photo of its own here (Move to Trash deletes it). */
  const removeFromLibrary = useCallback(
    async (paths: string[]): Promise<void> => {
      const originals = paths.filter((path) => !isCopy(path));
      if (originals.length === 0) return;
      const follow = followerFor(originals);
      try {
        if (!(await saveEditsFirst())) return;
        const removal = await invoke<LibraryRemoval>(Invokes.LibraryRemovePhotos, { paths: originals });
        const count = removal.steps.reduce((sum, step) => sum + step.removed.length, 0);
        libraryRemovalAction(removal.steps, originals);
        libraryRemovalSettled(removal.steps.map((step) => step.library));
        if (count > 0) notify.success(`${opsCount('removedFromLibrary', count)} ${undoHint()}`);
        if (removal.notInLibrary.length > 0) notify.info(opsCount('removeNotInLibrary', removal.notInLibrary.length));
        for (const error of removal.failed) notify.error(ops('removeFailed', { error }));
        await refreshImageList();
        await refreshAllFolderTrees();
        if (count > 0) follow();
      } catch (err) {
        notify.error(ops('removeFailed', { error: errorMessage(err) }));
      }
    },
    [refreshImageList, refreshAllFolderTrees, followerFor]
  );

  // Redo of Remove from Library moves on from the photos as the removal did.
  useEffect(
    () => registerLibraryRemovalFollower((paths) => followerFor(paths)(), refreshAllFolderTrees),
    [followerFor, refreshAllFolderTrees]
  );

  /** Remove from Library… (menu, ⌥⌫, context menu): asks first, naming
   * what stays (the files) and how to get the photos back. */
  const handleRemoveFromLibrary = useCallback(
    (paths: string[] = useLibraryStore.getState().multiSelectedPaths) => {
      const originals = paths.filter((path) => !isCopy(path));
      if (originals.length === 0) {
        if (paths.length > 0) notify.info(ops('removeCopiesOnly'));
        return;
      }
      useUIStore.getState().setUI({
        confirmModalState: {
          confirmText: ops('removeConfirm'),
          // Undoable and no file changes: not destructive.
          confirmVariant: 'primary',
          isOpen: true,
          message: ops('removeMessage', { hint: undoHint() }),
          onConfirm: () => void removeFromLibrary(originals),
          title: opsCount('removeTitle', originals.length)
        }
      });
    },
    [removeFromLibrary]
  );

  /** Trashes photos; `onlyTheseNames` after the user chose, in the dialog
   * that names a photo sharing its file (a hard link) with another photo of
   * the library, to move only the selected name (G40): the other keeps it. */
  const executeDelete = useCallback(
    async function trash(
      pathsToDelete: Array<string>,
      options: { includeAssociated: boolean; onlyTheseNames?: boolean } = { includeAssociated: false }
    ): Promise<void> {
      if (!pathsToDelete || pathsToDelete.length === 0) return;

      const { libraryActivePath } = useLibraryStore.getState();
      const { selectedImage } = useEditorStore.getState();
      const { activeView } = useUIStore.getState();

      // The photo the user is on: the open one wherever the viewer shows it
      // (Develop, the Library loupe or full screen), else the grid's active one.
      const activePath = selectedImage && viewerShown(useUIStore.getState()) ? selectedImage.path : libraryActivePath;
      const nextImagePath = activePath ? photoAfterRemoval(sortedImageList, activePath, pathsToDelete) : null;

      // Ask before anything changes (no file, no recipe, no undo history),
      // so Cancel leaves the Redo list as it was. `photos` is what the move
      // takes (with RAW+JPEG partners): one name, or the whole move.
      const askAboutSharedFile = (shared: { name: string; other: string; photos: number }) => {
        const { photos, ...names } = shared;
        const several = photos > 1;
        const others = several ? ` ${opsCount('trashSharedOthers', photos - 1)}` : '';
        useUIStore.getState().setUI({
          confirmModalState: {
            confirmText: several ? ops('trashTitle') : ops('trashSharedConfirm'),
            // Undoable, and the other name keeps the file: not destructive.
            confirmVariant: 'primary',
            isOpen: true,
            message: `${ops('trashSharedMessage', { ...names, hint: undoHint() })}${others} ${ops('trashSharedRemoveHint')}`,
            onConfirm: () => trash(pathsToDelete, { ...options, onlyTheseNames: true }),
            // The way forward that keeps every file (HLT1): the selected
            // names leave the library, the other name keeps showing the photo.
            onSecondary: () => void removeFromLibrary(pathsToDelete),
            secondaryText: several ? ops('removeConfirm') : ops('trashSharedRemove'),
            secondaryVariant: 'secondary',
            title: several ? opsCount('trashSharedTitleMany', photos) : ops('trashSharedTitle')
          }
        });
      };
      const sharedFile = async () => {
        const found = await invoke<{ refusal: string; photos: number } | null>(Invokes.SharedTrashRefusal, {
          paths: pathsToDelete,
          includeAssociated: options.includeAssociated
        }).catch(() => null);
        const shared = found ? sharedFileRefusal(found.refusal) : null;
        return shared && found ? { ...shared, photos: found.photos } : null;
      };
      if (!options.onlyTheseNames) {
        const shared = await sharedFile();
        if (shared) {
          askAboutSharedFile(shared);
          return;
        }
      }

      try {
        if (!(await saveEditsFirst(pathsToDelete, options.includeAssociated))) return;
        const command = options.includeAssociated ? Invokes.DeleteFilesWithAssociated : Invokes.DeleteFilesFromDisk;
        const summary = await fileAction(
          () =>
            invoke<FileOperationSummary>(command, {
              paths: pathsToDelete,
              onlyTheseNames: options.onlyTheseNames ?? false
            }),
          'trash',
          undefined,
          undefined,
          withSourceParents(pathsToDelete)
        );
        if (summary) notify.success(describeFileOperation(summary));
        await refreshImageList();
        await refreshAllFolderTrees();
        void recountAfterFileOperation();

        followRemoval(pathsToDelete, nextImagePath, selectedImage?.path ?? null, activeView);
      } catch (err) {
        console.error('Failed to delete files:', err);
        const shared = sharedFileRefusal(err);
        // A link made after the check above: ask now.
        if (shared && !options.onlyTheseNames) {
          askAboutSharedFile((await sharedFile()) ?? { ...shared, photos: pathsToDelete.length });
          return;
        }
        // "Nothing was moved" only when the run was fully rolled back; an
        // incomplete rollback keeps the journal's own warning and paths.
        const stays = /Not everything was put back/.test(errorMessage(err)) ? null : trashRefusal(err);
        notify.error(stays ? ops(stays.key, { name: stays.name }) : ops('deleteFailed', { error: String(err) }));
      }
    },
    [refreshImageList, refreshAllFolderTrees, sortedImageList, followRemoval, removeFromLibrary]
  );

  const handleUndoFileOperation = useCallback(async () => {
    const startedOnBranch = undoBranchId();
    try {
      await saveEditsFirst();
      const summary = await withCopyProgress(() => invoke<FileOperationSummary | null>(Invokes.UndoFileOperation));
      fileOperationTravel('undo', summary, startedOnBranch);
      if (!summary) {
        notify.info(ops('nothingToUndo'));
        return;
      }
      warnAboutNote(summary);
      if (summary.kind === SESSION_MOVE) {
        notify.success(i18next.t('studio.library.fileOperations.undone', { label: summary.label, key: redoKey() }));
        return;
      }
      // Renamed and moved photographs and folders are back at their old
      // places: the selection, the open photograph, picks and thumbnails
      // go with them, as after a rename.
      const reopen = followMoves(summary.moves ?? []);
      notify.success(i18next.t('studio.library.fileOperations.undone', { label: summary.label, key: redoKey() }));
      await refreshImageList();
      await refreshAllFolderTrees();
      reopen();
      void recountAfterFileOperation();
    } catch (err) {
      notify.error(ops('undoFailed', { error: String(err) }));
    }
  }, [refreshImageList, refreshAllFolderTrees, followMoves]);

  /** Redoes the file operation undone last (validated again; refused when
   * something took a place since). */
  const handleRedoFileOperation = useCallback(async () => {
    if (useCatalogUndoStore.getState().fileRedoBlocked && useCatalogUndoStore.getState().filesFuture.length === 0) {
      notify.info(i18next.t('studio.library.fileOperations.nothingToRedo'));
      return;
    }
    const startedOnBranch = undoBranchId();
    try {
      await saveEditsFirst();
      const summary = await withCopyProgress(() => invoke<FileOperationSummary | null>(Invokes.RedoFileOperation));
      fileOperationTravel('redo', summary, startedOnBranch);
      if (!summary) {
        notify.info(i18next.t('studio.library.fileOperations.nothingToRedo'));
        return;
      }
      warnAboutNote(summary);
      if (summary.kind === SESSION_MOVE) {
        notify.success(i18next.t('studio.library.fileOperations.redone', { label: summary.label, key: undoKey() }));
        return;
      }
      // As after the operation itself: path-keyed state follows the moves.
      const reopen = followMoves(summary.moves ?? []);
      notify.success(i18next.t('studio.library.fileOperations.redone', { label: summary.label, key: undoKey() }));
      await refreshImageList();
      await refreshAllFolderTrees();
      reopen();
      void recountAfterFileOperation();
    } catch (err) {
      notify.error(i18next.t('studio.library.fileOperations.redoFailed', { error: String(err) }));
    }
  }, [refreshImageList, refreshAllFolderTrees, followMoves]);

  /** Moves library Trash entries to the computer Trash after confirmation. */
  const handleEmptySessionTrash = useCallback(async () => {
    const { sessionDirectory } = useLibraryStore.getState();
    if (!sessionDirectory) return;
    const t = i18next.t.bind(i18next);
    let contents: TrashContents;
    try {
      contents = await invoke<TrashContents>(Invokes.SessionTrashContents, { session: sessionDirectory });
    } catch (err) {
      notify.error(t('studio.library.trash.countFailed', { error: String(err) }));
      return;
    }
    if (!contents || contents.entries === 0) {
      notify.info(t('studio.library.trash.alreadyEmpty'));
      return;
    }
    const trashFolder = libraryTrashFolder(sessionDirectory) ?? '';
    const inTrash = (path: string) => isBelow(sourceOf(path), trashFolder);
    useUIStore.getState().setUI({
      confirmModalState: {
        isOpen: true,
        title: t('studio.library.trash.title', kind()),
        message: describeEmptyTrash(contents),
        confirmText: t('studio.library.trash.confirm'),
        confirmVariant: 'destructive',
        onConfirm: async () => {
          try {
            if (!(await saveEditsFirst([trashFolder]))) return;
            const result = await invoke<TrashContents>(Invokes.EmptySessionTrash, {
              session: sessionDirectory,
              photos: contents.photos,
              files: contents.files,
              entries: contents.entries
            });
            for (const operation of result?.operations ?? []) {
              // Every returned operation committed a move, including folders and sidecar-only entries.
              await fileAction(
                () => Promise.resolve(operation),
                'trash',
                () => true
              );
            }
            if (result?.failures?.length) {
              const remaining = result.remaining;
              // Why they stayed: their drive has no Trash Rawtonic can use,
              // or it cannot take a free name atomically (Linux, G40/HLT3).
              const why = [
                result.failures.some((failure) => noTrashOnDrive(failure))
                  ? t('studio.library.trash.noTrashOnDrive')
                  : '',
                result.failures.some((failure) => noSafeTrashMove(failure))
                  ? t('studio.library.trash.noSafeTrashMove')
                  : ''
              ]
                .filter(Boolean)
                .join('\n');
              const noTrash = why ? `${why}\n` : '';
              useUIStore.getState().setUI({
                confirmModalState: {
                  isOpen: true,
                  title: t('studio.library.trash.permanentTitle'),
                  message: `${t('studio.library.trash.moveFailed')} ${t('studio.library.trash.messageFiles', { count: remaining?.files ?? 0 })}\n${result.failures.join('\n')}\n${noTrash}${t('studio.library.trash.cannotUndo')}`,
                  confirmText: t('studio.library.trash.permanentConfirm'),
                  confirmVariant: 'destructive',
                  onConfirm: async () => {
                    if (!remaining?.entries) return;
                    try {
                      const purged = await invoke<TrashContents>(Invokes.EmptySessionTrash, {
                        session: sessionDirectory,
                        photos: remaining.photos,
                        files: remaining.files,
                        entries: remaining.entries,
                        permanently: true
                      });
                      clearFileUndoHistory();
                      const editor = useEditorStore.getState();
                      if (editor.selectedImage && inTrash(editor.selectedImage.path)) {
                        if (useUIStore.getState().activeView === 'editor') handleBackToLibrary();
                        editor.setEditor({ selectedImage: null });
                      }
                      const library = useLibraryStore.getState();
                      library.setLibrary({
                        multiSelectedPaths: library.multiSelectedPaths.filter((path) => !inTrash(path)),
                        libraryActivePath:
                          library.libraryActivePath && inTrash(library.libraryActivePath)
                            ? null
                            : library.libraryActivePath
                      });
                      if (purged?.note) notify.warn(purged.note, { autoClose: false });
                      await refreshAllFolderTrees();
                      await refreshImageList();
                      void recountAfterFileOperation();
                    } catch (error) {
                      notify.error(t('studio.library.trash.failed', { error: String(error) }));
                    }
                  }
                }
              });
            } else if (result?.note) {
              notify.warn(t('studio.library.trash.incomplete', { note: result.note }), { autoClose: false });
            } else if (contents.photos > 0) {
              notify.success(t('studio.library.trash.emptied', { count: contents.photos, ...kind() }));
            } else {
              notify.success(t('studio.library.trash.emptiedNow'));
            }
            const moved = (path: string) =>
              result?.movedEntries
                ? result.movedEntries.some((entry) => {
                    const movedPath = joinPath(trashFolder, entry);
                    return pathKey(sourceOf(path)) === pathKey(movedPath) || isBelow(sourceOf(path), movedPath);
                  })
                : !result?.failures?.length && inTrash(path);
            // Keep selection only for entries that stayed in the library Trash.
            const { selectedImage, setEditor } = useEditorStore.getState();
            if (selectedImage && moved(selectedImage.path)) {
              if (useUIStore.getState().activeView === 'editor') handleBackToLibrary();
              setEditor({ selectedImage: null });
            }
            const library = useLibraryStore.getState();
            const kept = library.multiSelectedPaths.filter((p) => !moved(p));
            library.setLibrary({
              multiSelectedPaths: kept,
              libraryActivePath:
                library.libraryActivePath && moved(library.libraryActivePath) ? null : library.libraryActivePath,
              ...(library.currentFolderPath && isBelow(library.currentFolderPath, trashFolder)
                ? { currentFolderPath: trashFolder }
                : {})
            });
            await refreshAllFolderTrees();
            await refreshImageList();
            void recountAfterFileOperation();
          } catch (err) {
            notify.error(t('studio.library.trash.failed', { error: String(err) }));
          }
        }
      }
    });
  }, [refreshImageList, refreshAllFolderTrees, handleBackToLibrary]);

  /** Moves photos (with their sidecars and virtual copies) into `destination`;
   * to another drive only after the user agreed (`askBeforeOtherDrive`). */
  const handleMoveToFolder = useCallback(
    async (paths: Array<string>, destination: string) => {
      if (paths.length === 0) return;
      const move = async () => {
        try {
          if (!(await saveEditsFirst(paths))) return;
          const summary = await fileAction(
            () =>
              withCopyProgress(() =>
                invoke<FileOperationSummary>(Invokes.MoveFiles, {
                  sourcePaths: paths,
                  destinationFolder: destination
                })
              ),
            'move',
            undefined,
            undefined,
            [...withSourceParents(paths), destination]
          );
          if (summary) notify.success(describeFileOperation(summary));
          warnAboutNote(summary);
          const { selectedImage } = useEditorStore.getState();
          const ui = useUIStore.getState();
          const openMoved = !!selectedImage && paths.some((p) => sourceOf(p) === sourceOf(selectedImage.path));
          // The viewer (Develop, the Library loupe or full screen) goes on to
          // the next photo (the previous one at the end), as after Move to
          // Trash and as Capture One does after Move to Selects (UXR4M-20).
          // A move takes the files: a virtual copy's photo and its other
          // copies go with it (a trash of a copy removes only that copy).
          const next =
            openMoved && viewerShown(ui)
              ? photoAfterRemoval(sortedImageList, selectedImage.path, paths.map(sourceOf))
              : null;
          if (openMoved && !next) {
            if (ui.activeView === 'editor') handleBackToLibrary();
            useEditorStore.getState().setEditor({ selectedImage: null });
          }
          // They left the shown folder: nothing stays selected; picks,
          // ratings and thumbnails go with them.
          useLibraryStore.getState().setLibrary({ multiSelectedPaths: [], libraryActivePath: null });
          followMoves(summary?.moves ?? []);
          await refreshImageList();
          await refreshAllFolderTrees();
          void recountAfterFileOperation();
          if (next) {
            useLibraryStore.getState().setLibrary({ multiSelectedPaths: [next], libraryActivePath: next });
            handleImageSelect(next, ui.activeView === 'editor');
          }
        } catch (err) {
          notify.error(ops('moveFailed', { error: String(err) }));
        }
      };
      await askBeforeOtherDrive(paths, destination, move, 'moveFailed');
    },
    [refreshImageList, refreshAllFolderTrees, handleBackToLibrary, followMoves, sortedImageList, handleImageSelect]
  );

  /** Session Folders' "Move contents" (G38): everything in `from` moves
   * into `to`, each part one undoable operation (the files; each folder
   * going to another drive), with the edits saved first and the shown
   * folders, selection and open photograph following. */
  const handleMoveFolderContents = useCallback(
    async (from: string, to: string): Promise<ContentsMoved> => {
      const moved: ContentsMoved = { items: 0, operations: 0 };
      if (!(await saveEditsFirst([from]))) return { ...moved, error: ops('moveFailed', { error: from }) };
      try {
        // Each call moves the next part; none is left when it returns null.
        for (let part = 0; part < 1000; part++) {
          const summary = await fileAction(
            () =>
              withCopyProgress(() =>
                invoke<FileOperationSummary | null>(Invokes.SessionMoveFolderContents, { from, to })
              ),
            'move',
            undefined,
            undefined,
            [from, to]
          );
          // Only an empty folder ends it: a part may move files that are no
          // photos (a .DS_Store) before the folders with the photos.
          if (!summary) break;
          moved.items += summary.items;
          moved.operations++;
          warnAboutNote(summary);
          followMoves(summary.moves ?? [])();
        }
      } catch (err) {
        moved.error = String(err);
      }
      const { selectedImage } = useEditorStore.getState();
      if (selectedImage && isBelow(sourceOf(selectedImage.path), from)) {
        if (useUIStore.getState().activeView === 'editor') handleBackToLibrary();
        useEditorStore.getState().setEditor({ selectedImage: null });
      }
      if (moved.operations) {
        useLibraryStore.getState().setLibrary({ multiSelectedPaths: [], libraryActivePath: null });
        await refreshImageList();
        await refreshAllFolderTrees();
        void recountAfterFileOperation();
      }
      return moved;
    },
    [refreshImageList, refreshAllFolderTrees, handleBackToLibrary, followMoves]
  );
  useEffect(() => {
    registerContentsMover(handleMoveFolderContents);
    return () => registerContentsMover(null);
  }, [handleMoveFolderContents]);

  /** Moves a folder with everything in it into a folder the user picks
   * (`destination` skips the picker): a rename on its drive; to another
   * drive the whole folder is copied and checked first, after the user
   * agreed. The shown folders, selection and open photograph follow it. */
  const handleMoveFolder = useCallback(
    async (path: string, destination?: string) => {
      const name = path.split(/[\\/]/).pop() ?? path;
      const picked =
        destination ??
        (await openDialog({ directory: true, multiple: false, title: ops('moveFolderTo', { name }) }).catch(
          () => null
        ));
      if (typeof picked !== 'string' || !picked) return;
      const move = async () => {
        try {
          if (!(await saveEditsFirst([path]))) return;
          const summary = await fileAction(
            () =>
              withCopyProgress(() =>
                invoke<FileOperationSummary>(Invokes.MoveFolder, { path, destinationFolder: picked })
              ),
            'move',
            undefined,
            undefined,
            [path, picked]
          );
          if (summary) notify.success(describeFileOperation(summary));
          warnAboutNote(summary);
          const reopen = followMoves(
            summary?.moves?.length ? summary.moves : [{ from: path, to: joinPath(picked, name) }]
          );
          await refreshAllFolderTrees();
          await refreshImageList();
          reopen();
          void recountAfterFileOperation();
        } catch (err) {
          notify.error(ops('moveFolderFailed', { error: String(err) }));
        }
      };
      let plan: MovePlan;
      try {
        plan = await invoke<MovePlan>(Invokes.PlanMoveFolder, { path, destinationFolder: picked });
      } catch (err) {
        notify.error(ops('moveFolderFailed', { error: String(err) }));
        return;
      }
      if (plan?.sessionMove) {
        offerSessionMove(plan.sessionMove);
        return;
      }
      if (!plan?.crossVolume) {
        await move();
        return;
      }
      if (plan.refusal) {
        notify.error(ops('moveFolderFailed', { error: plan.refusal }));
        return;
      }
      useUIStore.getState().setUI({
        confirmModalState: {
          isOpen: true,
          title: i18next.t('studio.library.fileOperations.otherDriveTitle', { drive: plan.drive }),
          message: describeCrossVolumeFolderMove(plan, name),
          confirmText: i18next.t('studio.library.fileOperations.otherDriveConfirm'),
          onConfirm: () => void move()
        }
      });
    },
    [refreshImageList, refreshAllFolderTrees, followMoves]
  );

  /** Capture One's Move to Selects (⌘J): the selection into the session's Selects folder. */
  const handleMoveToSelects = useCallback(async () => {
    const { sessionDirectory, multiSelectedPaths, libraryActivePath } = useLibraryStore.getState();
    const { selectedImage } = useEditorStore.getState();
    const { activeView } = useUIStore.getState();
    if (!sessionDirectory) {
      notify.info(ops('selectsNeedSession'));
      return;
    }
    const paths =
      activeView === 'editor' && selectedImage
        ? [selectedImage.path]
        : multiSelectedPaths.length
          ? multiSelectedPaths
          : libraryActivePath
            ? [libraryActivePath]
            : [];
    // The session's Selects folder, wherever it is set (G38).
    const shown =
      useLibraryStore.getState().sessionFolders.find((f) => f.role === 'selects')?.path ??
      joinPath(sessionDirectory, 'Selects');
    const outside = paths.filter((p) => pathKey(dirname(sourceOf(p))) !== pathKey(shown));
    if (outside.length === 0) {
      notify.info(ops(paths.length ? 'alreadyInSelects' : 'selectForSelects'));
      return;
    }
    let selects: string;
    try {
      // Made again inside the session when removed; a folder outside it
      // whose drive is away is refused, and nothing moves elsewhere.
      selects = await usableSessionFolder(sessionDirectory, 'selects');
    } catch {
      notify.error(i18next.t('session.folders.selectsUnavailable', { folder: shown }));
      return;
    }
    await handleMoveToFolder(outside, selects);
  }, [handleMoveToFolder]);

  /** Moves a folder to the Trash (a session's own Trash folder inside a session). */
  const handleTrashFolder = useCallback(
    (path: string) => {
      const name = path.split(/[\\/]/).pop();
      const trashFolder = libraryTrashFolder(useLibraryStore.getState().sessionDirectory);
      const inLibraryTrash = !!trashFolder && isBelow(path, trashFolder);
      useUIStore.getState().setUI({
        confirmModalState: {
          confirmText: ops(inLibraryTrash ? 'trashOutOfLibraryConfirm' : 'trashConfirm'),
          // Undoable, so not destructive; only Empty Trash is.
          confirmVariant: 'primary',
          isOpen: true,
          message: ops(inLibraryTrash ? 'trashOutOfLibraryFolder' : 'trashFolderMessage', {
            name,
            hint: undoHint(),
            ...kind()
          }),
          onConfirm: async () => {
            try {
              if (!(await saveEditsFirst([path]))) return;
              const summary = await fileAction(
                () => invoke<FileOperationSummary>(Invokes.DeleteFolder, { path }),
                'trash',
                undefined,
                undefined,
                [path]
              );
              if (summary) notify.success(describeFileOperation(summary));
              const { currentFolderPath, setLibrary } = useLibraryStore.getState();
              if (currentFolderPath && (currentFolderPath === path || isBelow(currentFolderPath, path))) {
                setLibrary({ currentFolderPath: null, imageList: [], multiSelectedPaths: [], libraryActivePath: null });
              }
              await refreshAllFolderTrees();
              await refreshImageList();
              void recountAfterFileOperation();
            } catch (err) {
              notify.error(ops('trashFolderFailed', { error: String(err) }));
            }
          },
          title: ops(inLibraryTrash ? 'trashOutOfLibraryTitle' : 'trashFolderTitle', kind())
        }
      });
    },
    [refreshAllFolderTrees, refreshImageList]
  );

  const handleDeleteSelected = useCallback(() => {
    const { multiSelectedPaths, imageList } = useLibraryStore.getState();
    const { setUI } = useUIStore.getState();

    const pathsToDelete = multiSelectedPaths;
    if (pathsToDelete.length === 0) {
      return;
    }

    const isSingle = pathsToDelete.length === 1;

    const selectionHasVirtualCopies =
      isSingle && !isCopy(pathsToDelete[0]) && imageList.some((image) => isCopyOf(image.path, pathsToDelete[0]));

    const hint = undoHint();
    let modalTitle = ops('trashTitle');
    let modalMessage: string;
    let confirmText: string;

    // Delete moves a library's photographs into its own Trash folder; one
    // already there goes on to the computer's Trash. Say so, instead of the
    // usual text that promises the library's Trash folder (UXR4L-05).
    const trashFolder = libraryTrashFolder(useLibraryStore.getState().sessionDirectory);
    const alreadyTrashed = trashFolder
      ? pathsToDelete.filter((path) => isBelow(sourceOf(path), trashFolder)).length
      : 0;

    if (alreadyTrashed === pathsToDelete.length) {
      modalTitle = ops('trashOutOfLibraryTitle', kind());
      modalMessage = ops(isSingle ? 'trashOutOfLibraryOne' : 'trashOutOfLibraryMany', { hint, ...kind() });
      confirmText = ops('trashOutOfLibraryConfirm');
    } else if (selectionHasVirtualCopies) {
      modalTitle = ops('trashCopiesTitle');
      modalMessage = ops('trashCopiesMessage', { hint, ...kind() });
      confirmText = ops('trashCopiesConfirm');
    } else if (isSingle) {
      modalMessage = ops('trashOneMessage', { hint, ...kind() });
      confirmText = ops('trashSelectedOnly');
    } else {
      modalMessage = opsCount('trashManyMessage', pathsToDelete.length, { hint, ...kind() });
      confirmText = ops('trashSelectedOnly');
    }

    // A collapsed stack shows its top only: say that only it goes, and that
    // the next member becomes the top (Lightroom shows the stack first).
    const { byPath } = useStackStore.getState();
    const collapsedTops =
      useLibraryStore.getState().activeAlbumId === null
        ? pathsToDelete.filter((path) => byPath.get(stackKey(path))?.stack.collapsed).length
        : 0;
    if (collapsedTops > 0) modalMessage = `${modalMessage} ${i18next.t('stacks.trashTop', { count: collapsedTops })}`;
    if (alreadyTrashed > 0 && alreadyTrashed < pathsToDelete.length) {
      modalMessage = `${modalMessage} ${ops('trashOutOfLibrarySome', kind())}`;
    }

    setUI({
      confirmModalState: {
        confirmText,
        // Undoable, so not destructive; only Empty Trash is.
        confirmVariant: 'primary',
        isOpen: true,
        message: modalMessage,
        onConfirm: () => executeDelete(pathsToDelete, { includeAssociated: false }),
        title: modalTitle
      }
    });
  }, [executeDelete]);

  const handleCreateFolder = useCallback(
    async (folderName: string) => {
      const { folderActionTarget } = useUIStore.getState();

      if (folderName && folderName.trim() !== '' && folderActionTarget) {
        try {
          await invoke(Invokes.CreateFolder, { path: joinPath(folderActionTarget, folderName.trim()) });
          await refreshAllFolderTrees();
        } catch (err) {
          notify.error(ops('createFolderFailed', { error: String(err) }));
        }
      }
    },
    [refreshAllFolderTrees]
  );

  const handleRenameFolder = useCallback(
    async (newName: string) => {
      const { folderActionTarget } = useUIStore.getState();

      if (newName && newName.trim() !== '' && folderActionTarget) {
        try {
          const oldPath = folderActionTarget;
          const trimmedNewName = newName.trim();

          if (!(await saveEditsFirst([oldPath]))) return;
          const summary = await fileAction(
            () =>
              invoke<FileOperationSummary>(Invokes.RenameFolder, {
                path: oldPath,
                newName: trimmedNewName
              }),
            'rename',
            undefined,
            undefined,
            [oldPath, dirname(oldPath)]
          );
          if (summary) notify.success(describeFileOperation(summary));

          const newPath = joinPath(dirname(oldPath), trimmedNewName);
          // The shown, root and pinned folders, the selection, the open
          // photograph, picks and thumbnails follow the folder.
          const reopen = followMoves(summary?.moves?.length ? summary.moves : [{ from: oldPath, to: newPath }]);

          await refreshAllFolderTrees();
          // The photos in it have new paths; the list and its picks are read again.
          await refreshImageList();
          reopen();
          void recountAfterFileOperation();
        } catch (err) {
          notify.error(ops('renameFolderFailed', { error: String(err) }));
        }
      }
    },
    [refreshAllFolderTrees, refreshImageList, followMoves]
  );

  const handleSaveRename = useCallback(
    async (nameTemplate: string, expected: PlannedFile[], sequenceStart = 1) => {
      const { renameTargetPaths, setUI } = useUIStore.getState();

      if (renameTargetPaths.length > 0 && nameTemplate) {
        try {
          if (!(await saveEditsFirst(renameTargetPaths))) return;
          const newPaths: Array<string> = await fileAction(
            () =>
              invoke<string[]>(Invokes.RenameFiles, {
                expected,
                nameTemplate,
                sequenceStart,
                paths: renameTargetPaths
              }),
            'rename',
            (renamed) => renamed.some((path, index) => path !== renameTargetPaths[index]),
            (renamed) =>
              renameTargetPaths.flatMap((from, index) => (renamed[index] ? [{ from, to: renamed[index] }] : [])),
            [...renameTargetPaths, ...renameTargetPaths.map(dirname)]
          );
          // The selection, the open photograph, picks, ratings and
          // thumbnails stay with the renamed photos (as on undo).
          const moves = renameTargetPaths.flatMap((from, i) => (newPaths[i] ? [{ from, to: newPaths[i] }] : []));
          const reopen = followMoves(moves);
          notify.success(ops('renamed', { hint: undoHint() }));
          useLibraryStore.getState().setLibrary({ multiSelectedPaths: newPaths });

          await refreshImageList();
          reopen();
          void recountAfterFileOperation();
        } catch (err) {
          notify.error(ops('renameFilesFailed', { error: String(err) }));
        }
      }
      setUI({ renameTargetPaths: [] });
    },
    [refreshImageList, followMoves]
  );

  const handleRenameFiles = useCallback(async (paths: Array<string>) => {
    // Saved first, so the preview already shows the edit sidecars the
    // rename then takes along.
    if (paths && paths.length > 0 && (await saveEditsFirst(paths))) {
      useUIStore.getState().setUI({ renameTargetPaths: paths, isRenameFileModalOpen: true });
    }
  }, []);

  /** Pastes the copied photos into `destination` (the shown folder by default). */
  const handlePasteFiles = useCallback(
    async (mode = 'copy', destination?: string) => {
      const { copiedFilePaths, setProcess } = useProcessStore.getState();
      const { currentFolderPath, setLibrary } = useLibraryStore.getState();
      const target = destination ?? currentFolderPath;

      if (copiedFilePaths.length === 0 || !target || target.startsWith('Album: ')) return;

      try {
        if (mode === 'copy') {
          await invoke(Invokes.CopyFiles, { sourcePaths: copiedFilePaths, destinationFolder: target });
          if (target !== currentFolderPath) await refreshAllFolderTrees();
        } else {
          const move = async () => {
            try {
              if (!(await saveEditsFirst(copiedFilePaths))) return;
              const summary = await fileAction(
                () =>
                  withCopyProgress(() =>
                    invoke<FileOperationSummary>(Invokes.MoveFiles, {
                      sourcePaths: copiedFilePaths,
                      destinationFolder: target
                    })
                  ),
                'move',
                undefined,
                undefined,
                [...withSourceParents(copiedFilePaths), target]
              );
              if (summary) notify.success(describeFileOperation(summary));
              warnAboutNote(summary);
              setProcess({ copiedFilePaths: [] });
              setLibrary({ multiSelectedPaths: [] });
              const reopen = followMoves(summary?.moves ?? []);
              await refreshAllFolderTrees();
              await refreshImageList();
              reopen();
              void recountAfterFileOperation();
            } catch (err) {
              notify.error(ops('moveFilesFailed', { error: String(err) }));
            }
          };
          await askBeforeOtherDrive(copiedFilePaths, target, move, 'moveFilesFailed');
          return;
        }
        await refreshImageList();
      } catch (err) {
        if (
          mode === 'copy' &&
          err &&
          typeof err === 'object' &&
          'message' in err &&
          'renamed' in err &&
          Array.isArray(err.renamed)
        ) {
          const names = err.renamed.map(([from, to]) => ops('copyXmpRenamed', { from, to }));
          notify.error([ops('copyFilesFailed', { error: err.message }), ...names].join('\n'));
        } else {
          notify.error(ops(mode === 'copy' ? 'copyFilesFailed' : 'moveFilesFailed', { error: String(err) }));
        }
      }
    },
    [refreshImageList, refreshAllFolderTrees, followMoves]
  );

  useEffect(
    () =>
      registerFileUndoHandlers({
        undo: handleUndoFileOperation,
        redo: handleRedoFileOperation
      }),
    [handleUndoFileOperation, handleRedoFileOperation]
  );

  return {
    executeDelete,
    handleDeleteSelected,
    handleRemoveFromLibrary,
    handleUndoFileOperation,
    handleRedoFileOperation,
    handleEmptySessionTrash,
    handleMoveToFolder,
    handleMoveToSelects,
    handleMoveFolder,
    handleTrashFolder,
    handleCreateFolder,
    handleRenameFolder,
    handleSaveRename,
    handleRenameFiles,
    handlePasteFiles
  };
}
