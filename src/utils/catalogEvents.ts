import { noteFilterCount, tracingFilterClick } from './filterClickTrace';
/** Fired (on `window`) after a write to the library's catalog settled, so
 * searches, value lists and smart albums show what it holds now. */
export const CATALOG_CHANGED = 'rawtonic:catalog-changed';

export function catalogChanged() {
  // Profiling builds: who announced it, within a traced filter click.
  if (tracingFilterClick())
    noteFilterCount(`catalogChanged@${(new Error().stack ?? '').split('\n')[2]?.trim().slice(0, 80) ?? ''}`);
  // A write may settle after the page (or a test's document) is gone.
  if (typeof window !== 'undefined') window.dispatchEvent(new Event(CATALOG_CHANGED));
}

/** A journaled file operation (including trash/restore/undo) settled. */
export const FILE_OPERATIONS_CHANGED = 'rawtonic:file-operations-changed';

/** Use XMP (or its undo) changed photographs' rating, label, flag, keywords
 * and text in the library of `directory` (detail): the shown photographs
 * are listed again (App.tsx). */
export const XMP_METADATA_READ = 'rawtonic:xmp-metadata-read';

export function xmpMetadataRead(directory: string) {
  if (typeof window !== 'undefined') window.dispatchEvent(new CustomEvent(XMP_METADATA_READ, { detail: directory }));
}

/** Opens the export queue beside the work (StudioWorkspace), e.g. from the
 * refusal to move a session whose exports are not finished. */
export const OPEN_EXPORT_QUEUE = 'rawtonic:open-export-queue';

export function openExportQueue() {
  if (typeof window !== 'undefined') window.dispatchEvent(new Event(OPEN_EXPORT_QUEUE));
}
