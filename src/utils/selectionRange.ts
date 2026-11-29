/** Paths between two positions in the visible, sorted photo list, inclusive. */
export function selectionRange(files: readonly { path: string }[], anchor: number, end: number): string[] {
  return files.slice(Math.min(anchor, end), Math.max(anchor, end) + 1).map((file) => file.path);
}
