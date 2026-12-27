import { invoke } from '@tauri-apps/api/core';
import { Invokes, type ImageMetadata } from '../components/ui/AppProperties';
import { notify } from '../activity/notify';

/** Part of the message the backend refuses a read or write with when a
 * photograph's saved edits are there but cannot be read
 * (`exif_processing::unreadable_edits`). */
export const UNREADABLE_EDITS_MARKER = 'saved edits cannot be read';

/** Why the saved edits of a photograph could not be read when the editor
 * last asked for them: what it shows is not made from them, so saving it
 * would replace them (they may be readable again by then: a network drive
 * that failed for a moment). */
const unreadable = new Map<string, string>();

/** Why the recipe the editor shows for `path` must not be saved, if so. */
export const unreadableEdits = (path: string): string | undefined => unreadable.get(path);

/** The editor's recipe of `path` was made from its saved edits after all. */
export const editsReadable = (path: string): void => void unreadable.delete(path);

/** Reads the saved edits of `path` for the editor to show. A failure is told
 * once and remembered until the photograph is opened again with its edits
 * (`opening`): until then its History holds steps made without them. */
export async function readSavedEdits(path: string, opening = false): Promise<ImageMetadata> {
  try {
    const metadata = await invoke<ImageMetadata>(Invokes.LoadMetadata, { path });
    if (opening) editsReadable(path);
    return metadata;
  } catch (error) {
    const known = unreadable.has(path);
    unreadable.set(path, String(error));
    if (!known) notify.error(String(error), { paths: [path] });
    throw error;
  }
}
