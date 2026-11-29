/** Fired (on `window`) after a write to the library's catalog settled, so
 * searches, value lists and smart albums show what it holds now. */
export const CATALOG_CHANGED = 'rawtonic:catalog-changed';

/** Writes running as one batch (`holdingCatalogChanges`); while any runs,
 * their announcements wait and go out once at its end. */
let holding = 0;
let held = false;

export function catalogChanged() {
  if (holding > 0) {
    held = true;
    return;
  }
  // A write may settle after the page (or a test's document) is gone.
  if (typeof window !== 'undefined') window.dispatchEvent(new Event(CATALOG_CHANGED));
}

/** Runs `batch` (several writes of one action, part by part) and announces
 * the catalog changes it made once, when it settled: searches and value
 * lists are asked again once, not after every part (XMPQ1). */
export async function holdingCatalogChanges<T>(batch: () => Promise<T>): Promise<T> {
  holding++;
  try {
    return await batch();
  } finally {
    holding--;
    if (holding === 0 && held) {
      held = false;
      catalogChanged();
    }
  }
}

/** Fired after writes that changed only photographs' XMP sidecars and
 * their XMP status (the catch-up of XMP left from the last session, Try
 * again, Keep library). No search, value list or smart album reads the
 * XMP status, so they are not asked again; the XMP views follow it. */
export const XMP_STATUS_CHANGED = 'rawtonic:xmp-status-changed';

export function xmpStatusChanged() {
  if (typeof window !== 'undefined') window.dispatchEvent(new Event(XMP_STATUS_CHANGED));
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
