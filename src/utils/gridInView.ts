// SPDX-License-Identifier: AGPL-3.0-or-later

let shown: string[] = [];

/** The photographs of the tiles the Library grid shows now, in its order;
 * none while it is not shown. Kept by the grid (`StudioBrowser`). */
export function setGridInView(paths: string[]) {
  shown = paths;
}

/** For a batch edit of `paths`: the photographs whose tiles are in view,
 * which the backend gives a quick tile first (`quick_tiles.rs`). Nothing for
 * one photograph, whose exact tile is as soon there. */
export function quickTilesFor(paths: string[]): { inView?: string[] } {
  if (paths.length < 2 || !shown.length) return {};
  const edited = new Set(paths);
  const inView = shown.filter((path) => edited.has(path));
  return inView.length ? { inView } : {};
}
