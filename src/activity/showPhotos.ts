// SPDX-License-Identifier: AGPL-3.0-or-later
/** Asks the app to show these photographs in the grid (App.tsx), as a view
 * like Missing Photographs: an activity entry's Show photos. */
export const SHOW_ACTIVITY_PHOTOS_EVENT = 'rawtonic:show-activity-photos';
export const ACTIVITY_PHOTOS_VIEW_ID = 'rawtonic:activity-photos';

export type ShowActivityPhotos = { name: string; paths: string[] };

/** The view last asked for: listed again when the library refreshes, its
 * paths following renames and moves (`followActivityPhotoMoves`). */
let shown: (ShowActivityPhotos & { listing?: string }) | null = null;
/** How often a listing was held (`holdPhotos`). */
let holds = 0;

/** Which listing the grid shows for this view (StudioBrowser starts a new one
 * at the top): a held view is still the listing it was held from, and that
 * view, shown again, is a new one. */
export function viewListing(viewId: string | null): string | null {
  if (viewId === ACTIVITY_PHOTOS_VIEW_ID && shown?.listing) return shown.listing;
  return viewId && `${viewId}#${holds}`;
}

export function showPhotos(name: string, paths: string[]): void {
  shown = { name, paths: [...paths] };
  window.dispatchEvent(new CustomEvent<ShowActivityPhotos>(SHOW_ACTIVITY_PHOTOS_EVENT, { detail: shown }));
}

/** Makes the grid's current listing, of the view `viewId`, this fixed view
 * without listing it again: the caller sets `ACTIVITY_PHOTOS_VIEW_ID`. */
export function holdPhotos(viewId: string, name: string, paths: string[]): void {
  shown = { name, paths: [...paths], listing: `${viewId}#${holds++}` };
}

/** The photographs of the activity view, at their current places. */
export function shownActivityPhotos(): ShowActivityPhotos | null {
  return shown;
}

/** After a rename or move: the view's photographs at their new places. */
export function followActivityPhotoMoves(move: (paths: string[]) => string[]): void {
  if (shown) shown = { ...shown, paths: move(shown.paths) };
}
