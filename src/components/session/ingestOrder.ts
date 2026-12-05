import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Invokes } from '../ui/AppProperties';

/** Mirrors `rawtonic_ingest::capture::CaptureStamp`: when a photograph was
 * taken, and where that came from (`modified`: the file had no capture time
 * and this is its modification time). */
export interface CaptureStamp {
  /** Local wall time as the camera recorded it, `2026-10-01T14:37:08`. */
  time: string;
  /** The fraction of a second as written (digits), for shots within one second. */
  subsec?: string | null;
  /** `fileDate`: the EXIF date the file was saved; `modified`: its modification time. */
  dateSource: 'original' | 'digitized' | 'fileDate' | 'modified' | 'now';
}

/** The time is a file date (a save or modification time), not a capture time. */
export const isFileDate = (stamp: CaptureStamp | null | undefined) =>
  !!stamp && (stamp.dateSource === 'fileDate' || stamp.dateSource === 'modified' || stamp.dateSource === 'now');

/** Text order of this is time order: seconds, then the fraction as a fixed-width number. */
const sortKey = (stamp: CaptureStamp) =>
  `${stamp.time}.${(stamp.subsec ?? '').replace(/\D/g, '').padEnd(9, '0').slice(0, 9)}`;

/** A capture time per path; null: not readable. A path not in it is not read yet. */
export type CaptureStamps = Record<string, CaptureStamp | null>;

export type IngestSort = 'time' | 'name';

const SORT_KEY = 'rawtonic.ingestSort';

/** The sort the user chose last (capture time until then). */
export const storedSort = (): IngestSort => {
  try {
    return window.localStorage?.getItem(SORT_KEY) === 'name' ? 'name' : 'time';
  } catch {
    return 'time';
  }
};

export const saveSort = (sort: IngestSort) => {
  try {
    window.localStorage?.setItem(SORT_KEY, sort);
  } catch {
    // Not kept; the sort still applies now.
  }
};

interface Listed {
  path: string;
}

/** Photographs of one day (or one run of the name sort). */
export interface Group {
  /** The day, `2026-10-01`; `unknown` for photographs without a readable
   * time; null for a list that is not grouped. */
  key: string | null;
  /** Index of its first photograph in the ordered list. */
  start: number;
  count: number;
  /** Some of its times are file dates, not capture times. */
  fileDates: boolean;
}

export const UNKNOWN_DAY = 'unknown';

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });
const nameOf = (path: string) => path.split(/[\\/]/).pop() ?? path;
const byName = (a: string, b: string) => collator.compare(nameOf(a), nameOf(b)) || (a < b ? -1 : a > b ? 1 : 0);

/** The list by file name (numbers by value, so IMG_9 comes before IMG_10). */
export function sortByName<T extends Listed>(files: readonly T[]): T[] {
  return [...files].sort((a, b) => byName(a.path, b.path));
}

/** The list by capture time, oldest first, equal times by file name (a burst
 * within one second keeps its frame order); photographs without a readable
 * time last, by name. Grouped by day. */
export function sortByTime<T extends Listed>(
  files: readonly T[],
  stamps: CaptureStamps
): { ordered: T[]; groups: Group[] } {
  const known = files.filter((file) => stamps[file.path]);
  // No time at all (nothing readable): the list as it is, not one day "No date".
  if (!known.length) {
    return { ordered: [...files], groups: [{ key: null, start: 0, count: files.length, fileDates: false }] };
  }
  const unknown = files.filter((file) => !stamps[file.path]);
  const time = (file: T) => sortKey(stamps[file.path]!);
  known.sort((a, b) => (time(a) < time(b) ? -1 : time(a) > time(b) ? 1 : byName(a.path, b.path)));
  unknown.sort((a, b) => byName(a.path, b.path));
  const ordered = [...known, ...unknown];
  const groups: Group[] = [];
  ordered.forEach((file, index) => {
    const stamp = stamps[file.path];
    const key = stamp ? stamp.time.slice(0, 10) : UNKNOWN_DAY;
    const last = groups[groups.length - 1];
    const fileDate = isFileDate(stamp);
    if (last && last.key === key) {
      last.count++;
      last.fileDates ||= fileDate;
    } else groups.push({ key, start: index, count: 1, fileDates: fileDate });
  });
  return { ordered, groups };
}

/** Day headers and photographs as rows of a grid `columns` wide. */
export type Row = { kind: 'head'; group: number } | { kind: 'tiles'; start: number; count: number };

export function buildRows(groups: Group[], columns: number): Row[] {
  const rows: Row[] = [];
  groups.forEach((group, g) => {
    if (group.key !== null) rows.push({ kind: 'head', group: g });
    for (let at = 0; at < group.count; at += columns) {
      rows.push({ kind: 'tiles', start: group.start + at, count: Math.min(columns, group.count - at) });
    }
  });
  return rows;
}

/** The day `2026-10-01` as text in the interface language. */
export function dayText(key: string, language?: string): string {
  const [year, month, day] = key.split('-').map(Number);
  if (!year || !month || !day) return key;
  try {
    return new Intl.DateTimeFormat(language, {
      weekday: 'long',
      year: 'numeric',
      month: 'long',
      day: 'numeric'
    }).format(new Date(year, month - 1, day, 12));
  } catch {
    return key;
  }
}

/** Checks every photograph of `paths` unless all are checked already, else
 * clears them: a day header's checkbox. The rest of the selection stays. */
export function toggleDay(selected: Set<string>, paths: string[]): Set<string> {
  const next = new Set(selected);
  const all = paths.every((path) => selected.has(path));
  for (const path of paths) {
    if (all) next.delete(path);
    else next.add(path);
  }
  return next;
}

/** Reads capture times in small batches (two at a time) in the background:
 * the grid shows at once and sorts when they are in. Returns `null` when
 * a newer scan superseded `generation`, so the caller keeps those paths
 * eligible for retry under the new generation. */
export async function loadCaptureTimes(paths: string[], generation = 0): Promise<(CaptureStamp | null)[] | null> {
  try {
    const stamps = await invoke<(CaptureStamp | null)[] | undefined>(Invokes.SessionIngestCaptureTimes, {
      paths,
      generation
    });
    return Array.isArray(stamps) ? stamps : [];
  } catch (err) {
    if (String(err).includes('stale')) return null;
    throw err;
  }
}

/** Small, so a read under way when the card is ejected is short. */
const BATCH = 16;
const PARALLEL = 2;

/** The capture times of `files`, read in the background in listed order;
 * `done` of them are in, `ready` when all are. A failed batch counts as not
 * readable. `stamps` only changes while `ready` is false. */
export function useCaptureTimes(
  files: readonly Listed[],
  load: (paths: string[], generation?: number) => Promise<(CaptureStamp | null)[] | null> = loadCaptureTimes,
  generation?: number
) {
  const known = useRef<CaptureStamps>({});
  const [, setVersion] = useState(0);

  useEffect(() => {
    const waiting = files.map((file) => file.path).filter((path) => !(path in known.current));
    if (!waiting.length) return;
    let stopped = false;
    const worker = async () => {
      while (!stopped) {
        const batch = waiting.splice(0, BATCH);
        if (!batch.length) return;
        const stamps = await load(batch, generation).catch(() => []);
        if (stopped || stamps === null) return;
        batch.forEach((path, i) => {
          known.current[path] = stamps[i] ?? null;
        });
        setVersion((v) => v + 1);
      }
    };
    void Promise.all(Array.from({ length: PARALLEL }, worker));
    return () => {
      stopped = true;
    };
  }, [files, load, generation]);

  const done = files.reduce((count, file) => count + (file.path in known.current ? 1 : 0), 0);
  return { stamps: known.current, done, ready: done === files.length };
}
