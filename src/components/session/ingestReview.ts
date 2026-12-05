// SPDX-License-Identifier: AGPL-3.0-or-later
// Reviewing photographs in the import dialog before they are imported, and
// memory cards as its source (task IMPD; reference: Capture One's importer
// keys and card behaviour, notes reference/ux-import-2026-11-08).
import { emptyImportMetadata, type ImportMetadata } from './IngestMetadata';
import { normalizeKeyword, resolveKeywordEntries } from '../../utils/keywordTree';
import { COMPANIONS } from './ingestMode';

/** What a key does to the photograph the import grid or large view has. */
export type ReviewKey = { kind: 'include' } | { kind: 'exclude' } | { kind: 'rate'; rating: number };

/** P includes in the import, X leaves out (the Library's pick and reject
 * letters), 0–5 rate it; anything else is not a review key. Modifier keys
 * are left to the app. */
export function reviewKey(e: {
  key: string;
  metaKey?: boolean;
  ctrlKey?: boolean;
  altKey?: boolean;
}): ReviewKey | null {
  if (e.metaKey || e.ctrlKey || e.altKey) return null;
  const key = e.key.toLowerCase();
  if (key === 'p') return { kind: 'include' };
  if (key === 'x') return { kind: 'exclude' };
  if (/^[0-5]$/.test(key)) return { kind: 'rate', rating: Number(key) };
  return null;
}

/** `selected` and `ratings` after `key` on the photograph at `path`. */
export function applyReviewKey(
  key: ReviewKey,
  path: string,
  selected: Set<string>,
  ratings: Record<string, number>
): { selected: Set<string>; ratings: Record<string, number> } {
  if (key.kind === 'rate') {
    const next = { ...ratings };
    if (key.rating > 0) next[path] = key.rating;
    else delete next[path];
    return { selected, ratings: next };
  }
  const next = new Set(selected);
  if (key.kind === 'include') next.add(path);
  else next.delete(path);
  return { selected: next, ratings };
}

/** RAW source paths from the backend scan (`isRaw`), or null when the
 * candidates do not carry `isRaw` (so callers can fall back to extensions). */
export function scannedRawPaths(sources: readonly { path: string; isRaw?: boolean }[]): Set<string> | null {
  if (!sources.some((file) => file.isRaw !== undefined)) return null;
  return new Set(sources.filter((file) => file.isRaw).map((file) => file.path));
}

/** For RAW+JPEG pairs imported as one photograph: each companion (JPEG,
 * HEIF) among `files` mapped to its RAW (same folder, same name in any
 * letter case, exactly one RAW and one companion), as `ingest` pairs them.
 * `raw` is either the set of RAW file paths from the backend scan
 * (`IngestCandidate.isRaw`, which also detects TIFF-based RAWs by content)
 * or a fallback list of RAW extensions. */
export function companionRaws(files: string[], raw: readonly string[] | ReadonlySet<string>): Map<string, string> {
  const ext = (path: string) => path.slice(path.lastIndexOf('.') + 1).toLowerCase();
  const isRaw = Array.isArray(raw)
    ? (() => {
        const raws = new Set(raw.map((e) => e.toLowerCase()));
        return (path: string) => raws.has(ext(path));
      })()
    : (path: string) => (raw as ReadonlySet<string>).has(path);
  const byName = new Map<string, string[]>();
  for (const path of files) {
    const cut = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
    const name = path.slice(cut + 1);
    const dot = name.lastIndexOf('.');
    if (dot <= 0) continue;
    const key = `${path.slice(0, cut)}\n${name.slice(0, dot).replace(/[A-Z]/g, (c) => c.toLowerCase())}`;
    byName.set(key, [...(byName.get(key) ?? []), path]);
  }
  const pairs = new Map<string, string>();
  for (const group of byName.values()) {
    if (group.length !== 2) continue;
    const rawFile = group.find((path) => isRaw(path));
    const companion = group.find((path) => COMPANIONS.has(ext(path)));
    if (rawFile && companion) pairs.set(companion, rawFile);
  }
  return pairs;
}

/** The files of `files` that share `first`'s folder and name (letter case
 * aside, extensions apart), `first` included. The import dialog's example
 * name sends them with the first photograph so the backend can tell, with
 * the import's own pairing (`ingest::batch::pair_sources`, RAW told by
 * content), whether `first` comes in as a RAW's companion and the example
 * is made from that RAW (`session_naming_preview`). */
export function sameNameFiles(first: string, files: string[]): string[] {
  const key = (path: string) => {
    const cut = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
    const dot = path.lastIndexOf('.');
    return `${path.slice(0, cut)}\n${(dot > cut + 1 ? path.slice(cut + 1, dot) : path.slice(cut + 1)).toLowerCase()}`;
  };
  const wanted = key(first);
  const same = files.filter((path) => path === first || key(path) === wanted);
  return same.includes(first) ? same : [first, ...same];
}

/** The import's metadata with the ratings of the photographs being imported
 * (`files`); the chosen preset as it is when nothing is rated, and null
 * when there is neither. A companion imported with its RAW (`pairs`,
 * `companionRaws`) is no photograph of its own: its rating goes to the RAW
 * unless the RAW has one. Applied to the copies after their verified copy,
 * never to the card (`ingest::metadata::ImportMetadata::ratings`). */
export function withRatings(
  metadata: ImportMetadata | null,
  ratings: Record<string, number>,
  files: string[],
  pairs: Map<string, string> = new Map()
): ImportMetadata | null {
  const rated: Record<string, number> = {};
  for (const path of files) {
    const rating = ratings[path] ?? 0;
    if (rating <= 0) continue;
    rated[path] = rating;
    const raw = pairs.get(path);
    if (raw && !((ratings[raw] ?? 0) > 0)) rated[raw] = rating;
  }
  if (!Object.keys(rated).length) return metadata;
  return { ...(metadata ?? {}), ratings: rated } as ImportMetadata;
}

/** Adds the shoot's keywords to a copy of the chosen preset for this import. */
export function withImportKeywords(
  metadata: ImportMetadata | null,
  text: string,
  known: readonly string[]
): ImportMetadata | null {
  const entered = resolveKeywordEntries(text, known);
  if (!entered.length) return metadata;
  const preset = metadata ?? emptyImportMetadata();
  const keywords = new Map<string, string>();
  for (const keyword of [...preset.keywords, ...entered]) {
    const key = normalizeKeyword(keyword).toLowerCase();
    if (key && !keywords.has(key)) keywords.set(key, keyword);
  }
  return { ...preset, keywords: [...keywords.values()] };
}

/** Mirrors `ingest::cards::Card`. */
export interface MemoryCard {
  mountPoint: string;
  name: string;
}

/** What to do with a memory card just inserted: open the import with it,
 * wait until the running export has finished (no focus steal), or nothing
 * (preference off, an import running, tethering, another dialog open). */
export function cardInsertAction(state: {
  enabled: boolean;
  importing: boolean;
  tethering: boolean;
  exporting: boolean;
  dialogOpen: boolean;
}): 'open' | 'wait' | 'ignore' {
  if (!state.enabled || state.importing || state.tethering || state.dialogOpen) return 'ignore';
  return state.exporting ? 'wait' : 'open';
}

/** Whether `path` is on the card mounted at `mount`. */
export function onCard(path: string, mount: string): boolean {
  const root = mount.replace(/[\\/]+$/, '');
  return path === root || path.startsWith(`${root}/`) || path.startsWith(`${root}\\`);
}

/** Mirrors the parts of `ingest::ImportResult` the eject decision reads. */
interface Result {
  source: string;
  error?: string | null;
  /** Where the photograph is kept now: its copy, or for a skipped
   * duplicate the library's photograph with its content. */
  destination?: string | null;
}

/** The card to eject after an import of `files` from it: only when every
 * photograph asked for came through without an error (verified copies; a
 * duplicate already in the library counts as safe), each is kept off the
 * card (a drive with `DCIM` at its top counts as a card, and photographs
 * copied into a folder on that drive would go offline with it) and the
 * import was not cut short; null otherwise. */
export function cardToEject(mount: string | null, files: string[], results: Result[]): string | null {
  if (!mount || !files.length || !files.every((file) => onCard(file, mount))) return null;
  const done = new Map(results.map((result) => [result.source, result]));
  return files.every((file) => {
    const result = done.get(file);
    return !!result && !result.error && !!result.destination && !onCard(result.destination, mount);
  })
    ? mount
    : null;
}
