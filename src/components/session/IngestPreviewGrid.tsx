import { Invokes } from '../ui/AppProperties';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Check, Minus, Star } from 'lucide-react';
import { applyReviewKey, reviewKey } from './ingestReview';
import { useTranslation } from 'react-i18next';
import { formatBytes } from '../../utils/previews';
import type { Medium } from './ingestMode';
import IngestLoupe, { type LargePreview, type RegionPreview, type Size, type ZoomFocus } from './IngestLoupe';
import {
  UNKNOWN_DAY,
  buildRows,
  dayText,
  isFileDate,
  saveSort,
  sortByName,
  sortByTime,
  storedSort,
  toggleDay,
  useCaptureTimes,
  type CaptureStamp,
  type Group,
  type IngestSort
} from './ingestOrder';

/** Mirrors `session_bridge::IngestCandidate`. */
export interface IngestCandidate {
  path: string;
  size: number;
  /** The library already holds this photograph (same size and content). */
  duplicate: boolean;
  /** On a memory card or a drive (decides copy or add for a catalog). */
  medium?: Medium;
  /** Whether the backend considers this file a RAW (including TIFF-based RAWs by content). */
  isRaw?: boolean;
}

/** A source photograph's small preview (its embedded camera JPEG) as an
 * object URL, or null when there is none. */
export async function loadIngestThumbnail(path: string): Promise<string | null> {
  const bytes = await invoke<ArrayBuffer | number[]>(Invokes.SessionIngestThumbnail, { path });
  const data = bytes instanceof ArrayBuffer ? bytes : new Uint8Array(bytes ?? []).buffer;
  if (!data.byteLength) return null;
  return URL.createObjectURL(new Blob([data], { type: 'image/jpeg' }));
}

/** How many previews are made at once: one per core but one (the
 * interface's), 2 to 8. Each reads only its embedded JPEG and decodes it
 * scaled: from fast storage the cores set the pace (56 RAFs 0.75 s with 4,
 * 0.52 s with 8); a card's read speed caps it either way (2.65 s for both at
 * 90 MB/s; notes: benchmark-results/impv1-2026-12-05). */
export function thumbnailConcurrency(cores = globalThis.navigator?.hardwareConcurrency): number {
  return Math.min(8, Math.max(2, (cores || 4) - 1));
}

/** Previews are made a few at a time (each reads one file), visible tiles
 * first: a tile scrolled away before its turn is dropped from the queue. */
export function createThumbnailQueue(
  load: (path: string) => Promise<string | null>,
  concurrency = thumbnailConcurrency()
) {
  const waiting: { path: string; resolve: (url: string | null) => void }[] = [];
  let active = 0;
  const next = () => {
    while (active < concurrency && waiting.length) {
      const job = waiting.shift()!;
      active++;
      load(job.path)
        .catch(() => null)
        .then((url) => {
          active--;
          job.resolve(url);
          next();
        });
    }
  };
  return {
    request(path: string): Promise<string | null> {
      return new Promise((resolve) => {
        waiting.push({ path, resolve });
        next();
      });
    },
    /** Forgets a request that has not started. */
    release(path: string) {
      const index = waiting.findIndex((job) => job.path === path);
      if (index >= 0) waiting.splice(index, 1);
    }
  };
}

/** Tile sizes of the thumbnail size slider (small, medium, large). */
export const TILE_SIZES = [88, 112, 168] as const;
const TILE_SIZE_KEY = 'rawtonic.ingestTileSize';
const NAME = 22;
const GAP = 8;
/** A day header's height, with the gap below it. */
const HEAD = 32;
/** Rows drawn above and below the visible ones. */
const OVERSCAN = 2;

export const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path;

interface Props {
  files: IngestCandidate[];
  selected: Set<string>;
  onSelectedChange: (next: Set<string>) => void;
  /** Star ratings given before the import, by path (0 or missing: none). */
  ratings?: Record<string, number>;
  onRatingsChange?: (next: Record<string, number>) => void;
  /** Capture-time generation of the scan (`IngestScan.generation`). */
  generation?: number;
  /** For tests; defaults to `loadCaptureTimes`. */
  loadTimes?: (paths: string[], generation?: number) => Promise<(CaptureStamp | null)[] | null>;
  /** For tests; defaults to `loadIngestThumbnail`. */
  loadThumbnail?: (path: string) => Promise<string | null>;
  /** For tests; defaults to `loadIngestPreview`. */
  loadPreview?: (path: string) => Promise<LargePreview>;
  /** For tests; defaults to `loadIngestFullPreview`. */
  loadFullPreview?: (path: string) => Promise<LargePreview>;
  /** For tests; the large view's `loadSize`, `loadRegion` and `cancelRegion`. */
  loadFullSize?: (path: string) => Promise<Size | null>;
  loadRegion?: (path: string, focus: ZoomFocus, view: Size) => Promise<RegionPreview | null>;
  cancelRegion?: (path: string) => void;
  /** Tells the parent the photographs' shown order (capture time or file
   * name, whatever the sort chose; for the import's copy order and `{seq}`),
   * always in full, whenever it changes. Optional. */
  onOrderChange?: (order: string[]) => void;
}

const storedTileSize = () => {
  try {
    const stored = Number(window.localStorage?.getItem(TILE_SIZE_KEY) ?? 1);
    return Number.isInteger(stored) && stored >= 0 && stored < TILE_SIZES.length ? stored : 1;
  } catch {
    return 1;
  }
};

/** The import dialog's source photographs as a grid of previews with
 * checkboxes (Lightroom's and Capture One's import grid): select all or
 * none, Shift-click for a range; only checked photographs are imported.
 * Arrow keys move between photographs; a double-click, Space or Enter opens
 * the focused one large (`IngestLoupe`); P includes it, X leaves it out,
 * 0–5 rate it (the rating goes with the imported copy). Only the visible
 * rows are drawn, so hundreds of files stay light.
 *
 * The photographs are listed by capture time under a header per day (its
 * checkbox checks or clears the day), or by file name; the choice is kept.
 * Capture times are read in the background (`useCaptureTimes`): the grid
 * shows at once in the order of the list and sorts when they are all in. The
 * selection is by path, so it survives a re-sort. */
export default function IngestPreviewGrid({
  files: listed,
  selected,
  onSelectedChange,
  ratings = {},
  onRatingsChange,
  generation,
  loadTimes,
  loadThumbnail,
  loadPreview,
  loadFullPreview,
  loadFullSize,
  loadRegion,
  cancelRegion,
  onOrderChange
}: Props) {
  const { t, i18n } = useTranslation();
  const scroller = useRef<HTMLDivElement>(null);
  const [view, setView] = useState({ top: 0, width: 0, height: 0 });
  const [thumbs, setThumbs] = useState<Record<string, string | null>>({});
  const urls = useRef(new Set<string>());
  /** The photograph a Shift-click range starts from, by path (the order can change). */
  const anchor = useRef<string | null>(null);
  const [sort, setSort] = useState<IngestSort>(storedSort);
  const { stamps, done, ready } = useCaptureTimes(listed, loadTimes, generation);
  /** What is shown, last: while capture times are still being read, the
   * order stays as it is, new photographs after it. */
  const shownOrder = useRef<string[]>([]);
  const { files, groups } = useMemo(() => {
    let result: { ordered: IngestCandidate[]; groups: Group[] };
    if (sort === 'name') {
      result = {
        ordered: sortByName(listed),
        groups: [{ key: null, start: 0, count: listed.length, fileDates: false }]
      };
    } else if (ready) {
      result = sortByTime(listed, stamps);
    } else {
      const present = new Map(listed.map((file) => [file.path, file]));
      const kept = shownOrder.current.filter((path) => present.has(path));
      const keptSet = new Set(kept);
      const ordered = [...kept.map((path) => present.get(path)!), ...listed.filter((file) => !keptSet.has(file.path))];
      result = { ordered, groups: [{ key: null, start: 0, count: ordered.length, fileDates: false }] };
    }
    shownOrder.current = result.ordered.map((file) => file.path);
    return { files: result.ordered, groups: result.groups };
  }, [listed, sort, ready, stamps]);
  // The shown order is the order an import copies (and sequences) in; say it
  // whenever it changes, so the chosen photographs come off the card as shown.
  useEffect(() => {
    onOrderChange?.(files.map((file) => file.path));
  }, [files, onOrderChange]);
  const indexOf = useMemo(() => new Map(files.map((file, i) => [file.path, i])), [files]);
  const [tileSize, setTileSize] = useState(storedTileSize);
  // The large view holds its photograph by path: the order can change
  // (the sort finishing) while it is open, and it must stay on that photograph.
  const [loupePath, setLoupePath] = useState<string | null>(null);
  const loupe = loupePath === null ? null : (indexOf.get(loupePath) ?? null);
  const setLoupe = (index: number | null) => setLoupePath(index === null ? null : (files[index]?.path ?? null));
  /** A tile to focus once it is drawn (after scrolling to it). */
  const pendingFocus = useRef<number | null>(null);
  const [, redraw] = useState(0);
  const queue = useMemo(() => createThumbnailQueue(loadThumbnail ?? loadIngestThumbnail), [loadThumbnail]);

  useLayoutEffect(() => {
    const element = scroller.current;
    if (!element) return;
    const measure = () => setView({ top: element.scrollTop, width: element.clientWidth, height: element.clientHeight });
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    const owned = urls.current;
    return () => {
      for (const url of owned) URL.revokeObjectURL(url);
      owned.clear();
    };
  }, []);

  // Without layout (tests, a hidden dialog) a typical dialog's size.
  const width = view.width ? Math.max(0, view.width - 16) : 360;
  const height = view.height || 300;
  const TILE = TILE_SIZES[tileSize];
  const ROW = TILE + NAME + GAP;
  const columns = Math.max(1, Math.floor((width + GAP) / (TILE + GAP)));
  // Day headers and rows of photographs, each with its top; the rows in view
  // are found by search, so a long list stays light.
  const rows = useMemo(() => buildRows(groups, columns), [groups, columns]);
  const { tops, total, rowOf } = useMemo(() => {
    const tops: number[] = [];
    const rowOf: number[] = new Array(files.length);
    let at = 0;
    rows.forEach((row, r) => {
      tops.push(at);
      if (row.kind === 'head') at += HEAD;
      else {
        for (let i = 0; i < row.count; i++) rowOf[row.start + i] = r;
        at += ROW;
      }
    });
    return { tops, total: at, rowOf };
  }, [rows, ROW, files.length]);
  /** The first row that ends below `y`. */
  const rowAt = (y: number) => {
    let low = 0;
    let high = rows.length;
    while (low < high) {
      const mid = (low + high) >> 1;
      const bottom = tops[mid] + (rows[mid].kind === 'head' ? HEAD : ROW);
      if (bottom <= y) low = mid + 1;
      else high = mid;
    }
    return low;
  };
  const first = Math.max(0, rowAt(view.top) - OVERSCAN);
  const last = Math.min(rows.length, rowAt(view.top + height) + 1 + OVERSCAN);
  const shownRows = rows.slice(first, last);

  const wanted = useCallback(
    (path: string) => {
      // A preview that arrives after its tile scrolled away is kept for when
      // it comes back; one whose turn had not come is dropped.
      void queue.request(path).then((url) => {
        if (url) urls.current.add(url);
        setThumbs((current) => (path in current ? current : { ...current, [path]: url }));
      });
      return () => queue.release(path);
    },
    [queue]
  );

  useLayoutEffect(() => {
    const index = pendingFocus.current;
    if (index === null || loupe !== null) return;
    const tile = scroller.current?.querySelector<HTMLElement>(`[data-index="${index}"]`);
    if (tile) {
      pendingFocus.current = null;
      tile.focus({ preventScroll: true });
    }
  });

  /** Scrolls a photograph's row into view and focuses its tile. */
  const focusTile = (index: number) => {
    const element = scroller.current;
    if (element) {
      const top = tops[rowOf[index]] ?? 0;
      let scrollTop = element.scrollTop;
      if (top < scrollTop) scrollTop = top;
      else if (top + ROW > scrollTop + height) scrollTop = top + ROW - height;
      if (scrollTop !== element.scrollTop) {
        element.scrollTop = scrollTop;
        setView((current) => ({ ...current, top: scrollTop }));
      }
    }
    pendingFocus.current = index;
    // Draws again so the effect above can focus a tile that is already drawn.
    redraw((n) => n + 1);
  };

  const closeLoupe = () => {
    const index = loupe;
    setLoupe(null);
    if (index !== null) focusTile(index);
  };

  const toggle = (index: number, range: boolean) => {
    const next = new Set(selected);
    const path = files[index].path;
    const on = !selected.has(path);
    const from = anchor.current === null ? undefined : indexOf.get(anchor.current);
    if (range && from !== undefined) {
      for (let i = Math.min(from, index); i <= Math.max(from, index); i++) {
        if (on) next.add(files[i].path);
        else next.delete(files[i].path);
      }
    } else if (on) next.add(path);
    else next.delete(path);
    anchor.current = path;
    onSelectedChange(next);
  };

  /** The photograph above or below `index` in the same column (a day header
   * in between is skipped; a shorter row ends at its last photograph). */
  const vertical = (index: number, by: 1 | -1) => {
    const column = index - (rows[rowOf[index]] as { start: number }).start;
    let r = rowOf[index] + by;
    while (rows[r]?.kind === 'head') r += by;
    const row = rows[r];
    if (row?.kind !== 'tiles') return null;
    return row.start + Math.min(column, row.count - 1);
  };

  const chosen = files.filter((file) => selected.has(file.path));
  const bytes = chosen.reduce((sum, file) => sum + file.size, 0);
  const duplicates = files.filter((file) => file.duplicate).length;
  const reading = sort === 'time' && !ready && listed.length > 0;
  const dayState = (group: Group) => {
    let count = 0;
    for (let i = group.start; i < group.start + group.count; i++) if (selected.has(files[i].path)) count++;
    return count === 0 ? 'false' : count === group.count ? 'true' : 'mixed';
  };

  return (
    <div className="session-ingest-preview">
      <div className="session-ingest-preview-bar">
        <span role="status">
          {t('session.ingest.selectedOf', {
            count: files.length,
            selected: chosen.length.toLocaleString(),
            total: files.length.toLocaleString(),
            size: formatBytes(bytes)
          })}
          {duplicates > 0 && ` · ${t('session.ingest.duplicates', { count: duplicates })}`}
        </span>
        <button
          type="button"
          className="session-link-button"
          onClick={() => onSelectedChange(new Set(files.map((file) => file.path)))}
        >
          {t('session.ingest.selectAll')}
        </button>
        <button type="button" className="session-link-button" onClick={() => onSelectedChange(new Set())}>
          {t('session.ingest.selectNone')}
        </button>
        {reading && (
          <span className="session-ingest-reading">
            {t('session.ingest.readingTimes', {
              done: done.toLocaleString(),
              total: listed.length.toLocaleString()
            })}
          </span>
        )}
        <select
          className="session-ingest-sort"
          value={sort}
          aria-label={t('session.ingest.sortBy')}
          title={t('session.ingest.sortBy')}
          onChange={(e) => {
            const next = e.target.value === 'name' ? 'name' : 'time';
            setSort(next);
            saveSort(next);
          }}
        >
          <option value="time">{t('session.ingest.sortCaptureTime')}</option>
          <option value="name">{t('session.ingest.sortFileName')}</option>
        </select>
        <input
          type="range"
          className="session-ingest-size"
          min={0}
          max={TILE_SIZES.length - 1}
          step={1}
          value={tileSize}
          aria-label={t('session.ingest.thumbnailSize')}
          title={t('session.ingest.thumbnailSize')}
          onChange={(e) => {
            const size = Number(e.target.value);
            setTileSize(size);
            try {
              window.localStorage?.setItem(TILE_SIZE_KEY, String(size));
            } catch {
              // Not kept; the size still applies now.
            }
          }}
        />
      </div>
      <div
        ref={scroller}
        className="session-ingest-grid"
        role="group"
        aria-label={t('session.ingest.gridLabel')}
        style={{ ['--ingest-tile' as string]: `${TILE}px` }}
        onKeyDown={(e) => {
          const tile = (e.target as HTMLElement).closest<HTMLElement>('[data-index]');
          if (!tile || e.metaKey || e.ctrlKey || e.altKey) return;
          const index = Number(tile.dataset.index);
          const review = reviewKey(e);
          if (review) {
            e.preventDefault();
            const next = applyReviewKey(review, files[index].path, selected, ratings);
            if (next.selected !== selected) onSelectedChange(next.selected);
            if (next.ratings !== ratings) onRatingsChange?.(next.ratings);
            return;
          }
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            setLoupe(index);
            return;
          }
          const next =
            e.key === 'ArrowLeft'
              ? index - 1
              : e.key === 'ArrowRight'
                ? index + 1
                : e.key === 'ArrowUp'
                  ? vertical(index, -1)
                  : e.key === 'ArrowDown'
                    ? vertical(index, 1)
                    : undefined;
          if (next === undefined) return;
          e.preventDefault();
          if (next !== null && next >= 0 && next < files.length) focusTile(next);
        }}
        onKeyUp={(e) => {
          // Space opened the large view; it must not also tick the tile (a
          // day header's checkbox is ticked by it).
          if (e.key === ' ' && (e.target as HTMLElement).closest('[data-index]')) e.preventDefault();
        }}
        onScroll={(e) => {
          const top = e.currentTarget.scrollTop;
          setView((current) => (current.top === top ? current : { ...current, top }));
        }}
      >
        <div style={{ height: total, position: 'relative' }}>
          <div style={{ transform: `translateY(${tops[first] ?? 0}px)` }}>
            {shownRows.map((row) =>
              row.kind === 'head' ? (
                <DayHeader
                  key={`day-${row.group}`}
                  group={groups[row.group]}
                  label={
                    groups[row.group].key === UNKNOWN_DAY
                      ? t('session.ingest.noDate')
                      : dayText(groups[row.group].key!, i18n.language)
                  }
                  state={dayState(groups[row.group])}
                  onToggle={() =>
                    onSelectedChange(
                      toggleDay(
                        selected,
                        files
                          .slice(groups[row.group].start, groups[row.group].start + groups[row.group].count)
                          .map((file) => file.path)
                      )
                    )
                  }
                />
              ) : (
                <div
                  key={`row-${row.start}`}
                  className="session-ingest-tiles"
                  style={{ gridTemplateColumns: `repeat(${columns}, ${TILE}px)`, height: ROW }}
                >
                  {files.slice(row.start, row.start + row.count).map((file, n) => (
                    <IngestTile
                      key={file.path}
                      file={file}
                      index={row.start + n}
                      checked={selected.has(file.path)}
                      rating={ratings[file.path] ?? 0}
                      stamp={stamps[file.path]}
                      thumb={thumbs[file.path]}
                      loaded={file.path in thumbs}
                      want={wanted}
                      onToggle={toggle}
                      onOpen={setLoupe}
                    />
                  ))}
                </div>
              )
            )}
          </div>
        </div>
      </div>
      {loupe !== null && files[loupe] && (
        <IngestLoupe
          files={files}
          index={loupe}
          selected={selected}
          ratings={ratings}
          thumbnail={thumbs[files[loupe].path]}
          load={loadPreview}
          loadFull={loadFullPreview}
          loadSize={loadFullSize}
          loadRegion={loadRegion}
          cancelRegion={cancelRegion}
          onReview={(path, key) => onRatingsChange?.(applyReviewKey(key, path, selected, ratings).ratings)}
          onIndexChange={setLoupe}
          onToggle={(path) => {
            const next = new Set(selected);
            if (next.has(path)) next.delete(path);
            else next.add(path);
            onSelectedChange(next);
          }}
          onClose={closeLoupe}
        />
      )}
    </div>
  );
}

/** A day's header: a checkbox that checks all of its photographs, clears them
 * when all are checked, and shows a mix when only some are. */
function DayHeader({
  group,
  label,
  state,
  onToggle
}: {
  group: Group;
  label: string;
  state: 'true' | 'false' | 'mixed';
  onToggle: () => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="session-ingest-day" style={{ height: HEAD }}>
      <button
        type="button"
        role="checkbox"
        aria-checked={state}
        aria-label={
          group.key === UNKNOWN_DAY
            ? t('session.ingest.selectUnknownDay')
            : t('session.ingest.selectDay', { day: label })
        }
        className={`session-ingest-day-check${state === 'false' ? '' : ' is-checked'}`}
        onClick={onToggle}
      >
        <span className="session-ingest-check" aria-hidden>
          {state === 'true' && <Check size={12} strokeWidth={3} />}
          {state === 'mixed' && <Minus size={12} strokeWidth={3} />}
        </span>
        <span className="session-ingest-day-name">{label}</span>
      </button>
      <span className="session-ingest-day-count">{t('session.ingest.dayPhotos', { count: group.count })}</span>
      {group.fileDates && (
        <span className="session-ingest-day-note" title={t('session.ingest.dayFileDatesHint')}>
          {t('session.ingest.dayFileDates')}
        </span>
      )}
    </div>
  );
}

function IngestTile({
  file,
  index,
  checked,
  rating,
  stamp,
  thumb,
  loaded,
  want,
  onToggle,
  onOpen
}: {
  file: IngestCandidate;
  index: number;
  checked: boolean;
  rating: number;
  stamp: CaptureStamp | null | undefined;
  thumb: string | null | undefined;
  loaded: boolean;
  want: (path: string) => () => void;
  onToggle: (index: number, range: boolean) => void;
  onOpen: (index: number) => void;
}) {
  const { t } = useTranslation();
  const name = fileName(file.path);
  useEffect(() => (loaded ? undefined : want(file.path)), [file.path, loaded, want]);
  const extension = name.includes('.') ? name.split('.').pop()!.toUpperCase() : '';
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={checked}
      aria-label={name}
      data-index={index}
      title={`${file.path}\n${formatBytes(file.size)}${stamp ? `\n${t(isFileDate(stamp) ? 'session.ingest.fileDateAt' : 'session.ingest.capturedAt', { time: stamp.time.replace('T', ' ') })}` : ''}${file.duplicate ? `\n${t('session.ingest.inLibraryTitle')}` : ''}\n${t('session.ingest.viewLargeHint')}`}
      className={`session-ingest-tile${checked ? ' is-checked' : ''}${file.duplicate ? ' is-duplicate' : ''}`}
      onClick={(e) => onToggle(index, e.shiftKey)}
      onDoubleClick={() => onOpen(index)}
    >
      <span className="session-ingest-thumb">
        {thumb ? <img src={thumb} alt="" draggable={false} /> : <span>{loaded ? extension : ''}</span>}
        <span className="session-ingest-check" aria-hidden>
          {checked && <Check size={12} strokeWidth={3} />}
        </span>
        {file.duplicate && <span className="session-ingest-badge">{t('session.ingest.inLibrary')}</span>}
        {rating > 0 && (
          <span className="session-ingest-rating" aria-label={t('session.ingest.rateStars', { stars: rating })}>
            {Array.from({ length: rating }, (_, i) => (
              <Star key={i} size={9} fill="currentColor" aria-hidden />
            ))}
          </span>
        )}
      </span>
      <span className="session-ingest-name">{name}</span>
    </button>
  );
}
