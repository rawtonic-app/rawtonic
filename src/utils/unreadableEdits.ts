import { invoke } from '@tauri-apps/api/core';
import i18n from 'i18next';
import { Invokes, type ImageMetadata } from '../components/ui/AppProperties';
import { sourceFileName } from '../entities/photo/photoRef';
import { notify } from '../activity/notify';
import { useActivityStore, type ActivityAction } from '../store/useActivityStore';

export const UNREADABLE_EDITS_MARKER = 'saved edits cannot be read';
export const CHANGED_EDITS_MARKER = 'saved edits changed on disk';
const damaged = / \(damaged edit file ([0-9a-f]{64})\)/;
export const editErrorDetail = (message: string) => message.replace(new RegExp(damaged, 'g'), '');
export function editErrorTitle(path: string, reason: string) {
  const name = sourceFileName(path);
  if (reason.includes(CHANGED_EDITS_MARKER)) return i18n.t('activity.writes.changed', { name });
  if (reason.includes(UNREADABLE_EDITS_MARKER)) return i18n.t('activity.writes.unreadable', { name });
}
export const readNotice = (path: string) => `read-edits:${path}`;
export const WRITES_ID = 'write:not-saved';

/** The recipe Develop actually showed, or its last successful save. A
 * read for a thumbnail, or a load still waiting for a decode, cannot
 * advance it. Only the revision travels back to the writer. */
const revisions = new Map<string, string>();
export function rememberRevision(path: string, revision: string | undefined) {
  if (revision) revisions.set(path, revision);
  else revisions.delete(path);
}
export function expectedRecipe(path: string) {
  const recipeRevision = revisions.get(path);
  return recipeRevision ? { recipeRevision } : {};
}

/** Why what the editor shows for this photograph must not be saved. */
const unreadable = new Map<string, string>();
export const unreadableEdits = (path: string): string | undefined => unreadable.get(path);

export function clearSavedEdits() {
  revisions.clear();
  unreadable.clear();
}

export function followSavedEditMoves(move: (path: string) => string) {
  for (const map of [revisions, unreadable]) {
    const entries = [...map];
    map.clear();
    for (const [path, value] of entries) map.set(move(path), value);
  }
}

let reloadPhoto: ((path: string) => unknown) | null = null;
export function registerPhotoReload(reload: (path: string) => unknown): () => void {
  reloadPhoto = reload;
  return () => {
    if (reloadPhoto === reload) reloadPhoto = null;
  };
}

export function savedEditActions(paths: string[], reason: string): ActivityAction[] | undefined {
  const reload = reloadPhoto;
  if (!reload || !paths.length) return;
  const actions: ActivityAction[] = [
    { label: i18n.t('ui.errorBoundary.reload'), run: () => paths.forEach((path) => reload(path)) }
  ];
  // Never offer one button that would set aside several files at once.
  const digest = paths.length === 1 && reason.match(damaged)?.[1];
  if (digest) {
    const path = paths[0];
    actions.push({
      label: i18n.t('activity.writes.startOver'),
      async run() {
        let name: string;
        try {
          name = await invoke<string>(Invokes.KeepDamagedEdits, { path, digest });
        } catch (error) {
          notify.error(i18n.t('activity.writes.keepFailed', { path }), { detail: String(error), paths: [path] });
          return;
        }
        notify.success(i18n.t('activity.writes.kept', { name }));
        await reload(path);
      }
    });
  }
  return actions;
}

/** The editor shows the saved edits now. Drop History made without them. */
export const editsShown = (path: string): boolean => {
  if (!unreadable.delete(path)) return false;
  useActivityStore.getState().resolve(readNotice(path));
  return true;
};

/** A write conflict is not a retryable disk failure. The editor still
 * shows the unsaved work until the user chooses Reload. */
export function refusedRecipe(path: string, error: unknown): boolean {
  const reason = String(error);
  if (!reason.includes(CHANGED_EDITS_MARKER) && !reason.includes(UNREADABLE_EDITS_MARKER)) return false;
  unreadable.set(path, reason);
  return true;
}

export async function readSavedEdits(path: string): Promise<ImageMetadata> {
  try {
    return await invoke<ImageMetadata>(Invokes.LoadMetadata, { path });
  } catch (error) {
    const reason = String(error);
    const known = unreadable.get(path) === reason;
    unreadable.set(path, reason);
    const activity = useActivityStore.getState();
    const reported = activity.entries.find((entry) => entry.id === WRITES_ID && entry.paths?.includes(path));
    // A new read can reach a damaged file after a temporary failure,
    // or fail to reach one that was damaged. Only offer a current action.
    if (!known && reported?.paths?.length === 1) {
      activity.update(WRITES_ID, { actions: savedEditActions([path], reason) });
    }
    if (!known && !reported)
      notify.error(editErrorTitle(path, reason) ?? editErrorDetail(reason), {
        detail: editErrorDetail(reason),
        toastId: readNotice(path),
        paths: [path],
        actions: savedEditActions([path], reason)
      });
    throw error;
  }
}
