import { memo, useEffect, useLayoutEffect, useRef, useState, useMemo, type MouseEvent, type PointerEvent } from 'react';
import { Image as ImageIcon, Star, SlidersHorizontal, Flag, X, Unlink, Layers } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useProcessStore } from '../../store/useProcessStore';
import { searchTextFilter, useLibraryStore } from '../../store/useLibraryStore';
import { useUIStore } from '../../store/useUIStore';
import { EditedStatus, RawStatus, type ImageFile } from '../ui/AppProperties';
import { selectionCount } from '../../utils/librarySearch';
import { imageFlag } from '../../utils/culling';
import {
  PerfProfiler,
  performanceDiagnosticsEnabled,
  reportForcedLayout,
  reportPerformance
} from '../../hooks/usePerformanceDiagnostics';
import CachedThumbnail from '../ui/CachedThumbnail';
import { startTileDrag } from './tileDrag';
import { reportLibraryPresentation } from '../../utils/libraryListing';
import { noteFilterPaint, noteFilterStep } from '../../utils/filterClickTrace';
import { offlineTitle } from '../../utils/offline';
import { PhotoEyesBadge } from './StudioEyes';
import { PhotoCullBadge } from './StudioCulling';
import type { StackMark } from '../../store/useStackStore';
import { toggleStacks } from '../../utils/stacks';
import { copyOf, sourceFileName } from '../../entities/photo/photoRef';
import { dockExtent, wheelThumbnailSize } from '../../utils/filmstripDock';
import { useGridPinch } from './useGridPinch';
import { setGridInView } from '../../utils/gridInView';

export function visibleRange(count: number, offset: number, viewport: number, extent: number, columns = 1) {
  const start = Math.max(0, (Math.floor(offset / extent) - 1) * columns);
  return {
    start,
    end: Math.min(count, (Math.ceil((offset + viewport) / extent) + 1) * columns)
  };
}
/** The first photograph in view of the docked grid when it was last shown: hiding
 * the filmstrip (F6, full screen) and showing it again keeps the place. */
let dockFirstIndex = 0;
/** Pointer travel (px) up to which a press and release is a click. */
const CLICK_SLOP = 4;

/** Whether a press at (x, y) on `target` inside the browser `el` is on its
 * empty space: not on a photograph and not on a scroll bar. */
export function isEmptySpace(el: HTMLElement, target: Element | null, x: number, y: number) {
  if (!target || !el.contains(target) || target.closest('.studio-photo, button')) return false;
  const rect = el.getBoundingClientRect();
  // Scroll bars lie outside the client area (classic, always-shown ones).
  return x - rect.left < el.clientLeft + el.clientWidth && y - rect.top < el.clientTop + el.clientHeight;
}

const Tile = memo(function Tile({
  file,
  selected,
  current,
  onSelect,
  onOpen,
  onRate,
  onContextMenu,
  film,
  showName,
  stack
}: {
  file: ImageFile;
  selected: boolean;
  current: boolean;
  onSelect(path: string, event: MouseEvent): void;
  onOpen(path: string): void;
  onRate(rating: number, paths: string[]): void;
  onContextMenu(event: MouseEvent, path: string): void;
  film: boolean;
  /** The file name under the thumbnail of a docked filmstrip. */
  showName?: boolean;
  /** Its place in a stack shown in this listing. */
  stack?: StackMark;
}) {
  const { t } = useTranslation();
  const imageError = useProcessStore((s) => s.imageErrors[file.path]);
  const url = useProcessStore((s) => (film ? undefined : s.quickThumbnails[file.path]) ?? s.thumbnails[file.path]);
  const firstLoad = useRef({
    started: performanceDiagnosticsEnabled ? performance.now() : 0,
    cached: Boolean(url),
    reported: false
  });
  const rating = useLibraryStore((s) => s.imageRatings[file.path] ?? file.rating);
  const flag = useLibraryStore((s) => imageFlag(s.imageFlags, file.path));
  const color = file.tags
    ?.find((tag) => tag.startsWith('color:'))
    ?.slice(6)
    .toLowerCase();
  // A virtual copy's path carries "?vc=<id>"; show the file name and say it is a copy.
  // Library paths use either separator (Windows listings mix them).
  const fileName = sourceFileName(file.path);
  const copyId = copyOf(file.path);
  const label = copyId ? t('studio.library.browser.virtualCopyName', { name: fileName }) : fileName;
  const colorLabels = {
    red: t('studio.library.colorLabels.red'),
    yellow: t('studio.library.colorLabels.yellow'),
    green: t('studio.library.colorLabels.green'),
    blue: t('studio.library.colorLabels.blue'),
    purple: t('studio.library.colorLabels.purple')
  } as Record<string, string>;
  const colorNames: Record<string, string> = {
    red: t('studio.library.colors.red'),
    yellow: t('studio.library.colors.yellow'),
    green: t('studio.library.colors.green'),
    blue: t('studio.library.colors.blue'),
    purple: t('studio.library.colors.purple')
  };
  return (
    <div
      className={`studio-photo ${selected ? 'is-selected' : ''} ${current ? 'is-current' : ''} ${flag === -1 ? 'is-rejected' : ''} ${file.is_offline ? 'is-offline' : ''}${stack ? ` is-stacked is-stack-${stack.position}${stack.collapsed ? ' is-stack-collapsed' : ''}` : ''}`}
      data-stack={stack?.stackId}
      role="option"
      aria-selected={selected}
      aria-label={label}
      onContextMenu={(e) => onContextMenu(e, file.path)}
      onPointerDown={(e) => startTileDrag(e, file.path)}
    >
      <button
        className="studio-photo-open"
        // Tab on a selected photograph hides the panels (Lightroom); the
        // arrow keys move between photographs.
        data-panel-shortcut="true"
        onClick={(e) => onSelect(file.path, e)}
        onDoubleClick={() => onOpen(file.path)}
        title={film && imageError ? imageError : label}
      >
        <span className="studio-photo-image">
          {imageError ? (
            <span role="alert" className={film ? 'studio-photo-error-compact' : undefined}>
              {film ? t('studio.loadError.cannotOpen') : imageError}
            </span>
          ) : url ? (
            <CachedThumbnail
              sourcePath={file.path}
              src={url}
              alt=""
              draggable={false}
              decoding="async"
              onLoad={() => {
                if (!performanceDiagnosticsEnabled || firstLoad.current.reported) return;
                firstLoad.current.reported = true;
                reportPerformance('library_thumbnail_load', {
                  ms: performance.now() - firstLoad.current.started,
                  cached: Number(firstLoad.current.cached),
                  film: Number(film)
                });
              }}
            />
          ) : (
            <ImageIcon size={24} />
          )}
          <span className="studio-photo-type">
            {file.is_raw ? 'RAW' : (file.content_type ?? fileName.split('.').pop()?.toUpperCase())}
          </span>
          {file.is_edited && <SlidersHorizontal className="studio-photo-edited" size={12} />}
          <PhotoEyesBadge path={file.path} compact={film} />
          <PhotoCullBadge path={file.path} compact={film} />
          {stack && !stack.top && (
            // Expanded: its place in the stack, "3 of 5" on hover
            // (Lightroom); the top carries the badge.
            <span
              className="studio-photo-stack-place"
              role="img"
              aria-label={t('stacks.badge.place', { index: stack.index + 1, total: stack.count })}
              title={t('stacks.badge.place', { index: stack.index + 1, total: stack.count })}
            />
          )}
          {file.is_offline && (
            // The file is missing or its drive is disconnected (Lightroom's
            // "!" badge); right-click › Locate photo relinks it.
            <span
              className="studio-photo-offline"
              role="img"
              aria-label={t('offline.badge')}
              title={offlineTitle(t, file)}
            >
              <Unlink size={11} />
              {!film && <span>{t('offline.badge')}</span>}
            </span>
          )}
          {flag !== 0 && (
            <span
              className="studio-photo-flag"
              role="img"
              aria-label={flag === 1 ? t('studio.library.browser.picked') : t('studio.library.browser.rejected')}
              title={
                flag === 1 ? `${t('studio.library.browser.picked')} · P` : `${t('studio.library.browser.rejected')} · X`
              }
            >
              {flag === 1 ? <Flag size={12} fill="currentColor" /> : <X size={13} />}
            </span>
          )}
          {film && rating > 0 && (
            // The filmstrip shows thumbnails only (Lightroom); a rating stays
            // visible as a small badge.
            <span
              className="studio-photo-stars"
              role="img"
              aria-label={t('studio.library.browser.stars', { count: rating })}
            >
              {'★'.repeat(rating)}
            </span>
          )}
          {color && colorLabels[color] && (
            <span
              className={`studio-photo-color is-${color}`}
              role="img"
              aria-label={colorLabels[color]}
              title={colorLabels[color]}
            >
              {colorNames[color]}
            </span>
          )}
        </span>
        {(!film || showName) && (
          <span className="studio-photo-name">
            {fileName}
            {copyId && <span className="studio-photo-copy">{` · ${t('studio.library.browser.virtualCopy')}`}</span>}
          </span>
        )}
      </button>
      {stack?.top && (
        // Lightroom's stack badge: the count; a click collapses or expands.
        <button
          type="button"
          className="studio-photo-stack"
          aria-label={t(stack.collapsed ? 'stacks.badge.expand' : 'stacks.badge.collapse', { count: stack.count })}
          title={`${t(stack.collapsed ? 'stacks.badge.expand' : 'stacks.badge.collapse', { count: stack.count })} · S`}
          aria-expanded={!stack.collapsed}
          onClick={() => void toggleStacks([file.path])}
        >
          <Layers size={11} />
          <span>{stack.count}</span>
        </button>
      )}
      {!film && (
        <div className="studio-photo-rating" aria-label={t('studio.library.browser.rating')}>
          {[1, 2, 3, 4, 5].map((n) => (
            <button
              key={n}
              aria-label={t('studio.library.browser.rate', { name: label, count: n })}
              aria-pressed={rating >= n}
              onClick={() => onRate(rating === n ? 0 : n, [file.path])}
            >
              <Star size={film ? 9 : 11} fill={rating >= n ? 'currentColor' : 'none'} />
            </button>
          ))}
        </div>
      )}
    </div>
  );
});
export default function StudioBrowser({
  files,
  film = false,
  currentPath,
  revealPath = currentPath,
  onSelect,
  onOpen,
  onRate,
  onContextMenu,
  requestThumbnails,
  onClearSelection,
  onImport,
  size = 190,
  onSize,
  listing,
  stackMarks,
  dock
}: {
  files: ImageFile[];
  /** Photos shown as part of a stack, by path. */
  stackMarks?: Map<string, StackMark>;
  film?: boolean;
  /** The filmstrip as a vertical grid in a side column (with `film`): the
   * cell width, file names, and the size chosen by Ctrl/⌘ + wheel. */
  dock?: { size: number; names: boolean; onSize(size: number): void };
  /** Which listing `files` is (folder or album, search, filter, sort): a new
   * one starts at the top; photos added or removed keep the place. */
  listing?: string;
  currentPath?: string;
  revealPath?: string;
  onSelect(path: string, event: MouseEvent): void;
  onOpen(path: string): void;
  onRate(rating: number, paths: string[]): void;
  onContextMenu(event: MouseEvent, path: string): void;
  requestThumbnails(paths: string[]): void;
  /** A plain click on empty space (not a photograph, not a scroll bar)
   * clears the selection (Lightroom, Capture One). */
  onClearSelection?(): void;
  onImport?(): void;
  size?: number;
  /** The Library grid's thumbnail size chosen by a pinch or Ctrl/⌘ + wheel. */
  onSize?(size: number): void;
}) {
  const { t } = useTranslation();
  const ref = useRef<HTMLDivElement>(null);
  // The strip scrolls sideways; the docked grid and the Library grid down.
  const horizontal = film && !dock;
  const isDock = Boolean(dock);
  const onDockSize = dock?.onSize;
  const dockSize = dock?.size ?? 0;
  useEffect(() => {
    const el = ref.current;
    if (!dock || !el) return;
    const onWheel = (event: WheelEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.defaultPrevented || !event.cancelable) return;
      event.preventDefault();
      onDockSize?.(wheelThumbnailSize(dockSize, event.deltaY));
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, [dock, dockSize, onDockSize]);
  useEffect(() => {
    const el = ref.current;
    if (!horizontal || !el) return;
    const onWheel = (event: WheelEvent) => {
      if (
        event.defaultPrevented ||
        !event.cancelable ||
        event.shiftKey ||
        event.ctrlKey ||
        event.metaKey ||
        Math.abs(event.deltaY) <= Math.abs(event.deltaX) ||
        el.scrollHeight > el.clientHeight ||
        el.scrollWidth <= el.clientWidth
      )
        return;
      let unit = 1;
      if (event.deltaMode === WheelEvent.DOM_DELTA_LINE) {
        const style = getComputedStyle(el);
        // CSS "normal" has no pixel value; approximate it from the font size.
        unit = parseFloat(style.lineHeight) || (parseFloat(style.fontSize) || 16) * 1.2;
      } else if (event.deltaMode === WheelEvent.DOM_DELTA_PAGE) {
        unit = el.clientWidth;
      }
      event.preventDefault();
      el.scrollLeft = Math.max(0, Math.min(el.scrollWidth - el.clientWidth, el.scrollLeft + event.deltaY * unit));
    };
    // React's delegated wheel listener is passive; cancellation belongs here.
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, [horizontal]);
  const [box, setBox] = useState({ width: 800, height: 500 });
  const [measured, setMeasured] = useState(false);
  const restored = useRef(false);
  const wasHidden = useRef(false);
  const handledShown = useRef(0);
  const revealPending = useRef(false);
  const revealedShown = useRef(0);
  const [shown, setShown] = useState(0);
  const [offset, setOffset] = useState(0);
  const selected = useLibraryStore((s) => s.multiSelectedPaths);
  const filter = useLibraryStore((s) => s.filterCriteria);
  const search = useLibraryStore((s) => s.searchCriteria);
  const textFilter = useLibraryStore(searchTextFilter);
  const sessionDirectory = useLibraryStore((s) => s.sessionDirectory);
  const loading = useLibraryStore((s) => s.isViewLoading);
  const filtered =
    (filter.flag ?? 'all') !== 'all' ||
    filter.rating !== 0 ||
    filter.colors.length > 0 ||
    filter.rawStatus !== RawStatus.All ||
    (filter.editedStatus ?? EditedStatus.All) !== EditedStatus.All ||
    textFilter.trim() !== '' ||
    search.tags.length > 0 ||
    selectionCount(filter.metadata) > 0;
  const clearFilters = () => {
    const store = useLibraryStore.getState();
    store.setFilterCriteria({
      flag: 'all',
      rating: 0,
      colors: [],
      rawStatus: RawStatus.All,
      editedStatus: EditedStatus.All,
      metadata: {}
    });
    store.setSearchCriteria({ text: '', tags: [] });
  };
  const selectedSet = useMemo(() => new Set(selected), [selected]);
  // Where a press on empty space started; a click (press and release
  // there, no drag) clears the selection.
  const emptyPress = useRef<{ x: number; y: number } | null>(null);
  const onBackgroundDown = (e: PointerEvent<HTMLDivElement>) => {
    emptyPress.current = null;
    const el = ref.current;
    if (!onClearSelection || !el || e.button !== 0) return;
    if (e.shiftKey || e.metaKey || e.ctrlKey || e.altKey) return;
    if (isEmptySpace(el, e.target as Element, e.clientX, e.clientY))
      emptyPress.current = { x: e.clientX, y: e.clientY };
  };
  const onBackgroundUp = (e: PointerEvent<HTMLDivElement>) => {
    const press = emptyPress.current;
    emptyPress.current = null;
    const el = ref.current;
    if (!press || !el || !onClearSelection) return;
    if (Math.hypot(e.clientX - press.x, e.clientY - press.y) > CLICK_SLOP) return;
    if (!isEmptySpace(el, e.target as Element, e.clientX, e.clientY)) return;
    onClearSelection();
  };
  useEffect(() => {
    if (film) return;
    noteFilterStep('grid_commit', { grid_files: files.length });
    noteFilterPaint('grid_paint');
  }, [files, film]);
  useEffect(() => {
    if (!performanceDiagnosticsEnabled || film) return;
    const source = useLibraryStore.getState().imageList;
    const frame = requestAnimationFrame(() => {
      if (source === useLibraryStore.getState().imageList) reportLibraryPresentation(source, files.length);
    });
    return () => cancelAnimationFrame(frame);
  }, [files, film]);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    // Measured before the first paint: the guessed box drew the grid with
    // other columns for a frame when the Library came back from Develop.
    const style = getComputedStyle(el);
    const padding = (a: string, b: string) => (parseFloat(a) || 0) + (parseFloat(b) || 0);
    const width = el.clientWidth - padding(style.paddingLeft, style.paddingRight);
    const height = el.clientHeight - padding(style.paddingTop, style.paddingBottom);
    if (width > 0 && height > 0) {
      setBox({ width, height });
      setMeasured(true);
    }
    const observer = new ResizeObserver(([entry]) => {
      // Hidden (display: none, as in the photograph's full screen) it has no
      // size and the browser drops its scroll place: keep the box, and put the
      // place back when it shows again.
      if (!(entry.contentRect.width > 0)) {
        wasHidden.current = true;
        return;
      }
      setBox({
        width: entry.contentRect.width,
        height: entry.contentRect.height
      });
      if (wasHidden.current) {
        wasHidden.current = false;
        setShown((n) => n + 1);
      }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  const columns = dock
    ? Math.max(1, Math.floor(box.width / dock.size))
    : horizontal
      ? 1
      : Math.max(1, Math.floor(box.width / size));
  const extent = dock
    ? dockExtent(box.width / columns, dock.names)
    : horizontal
      ? 112
      : Math.round((box.width / columns) * 0.72) + 62;
  useGridPinch(ref, { columns, extent, count: files.length, size }, film ? undefined : onSize, setOffset);
  const range = visibleRange(files.length, offset, horizontal ? box.width : box.height, extent, columns);
  // The docked grid comes back where it was left (once the box is measured).
  useLayoutEffect(() => {
    const el = ref.current;
    if (!dock || !el || !measured || (restored.current && handledShown.current === shown)) return;
    restored.current = true;
    handledShown.current = shown;
    const top = Math.floor(dockFirstIndex / columns) * extent;
    if (top > 0) {
      el.scrollTop = top;
      setOffset(el.scrollTop);
    }
  }, [dock, columns, extent, measured, shown]);
  const mountedTiles = range.end - range.start;
  const measuredTiles = useRef(0);
  useLayoutEffect(() => {
    if (!performanceDiagnosticsEnabled || film || Math.abs(mountedTiles - measuredTiles.current) < 20) return;
    measuredTiles.current = mountedTiles;
    reportForcedLayout('grid_layout', { tiles: mountedTiles });
  }, [film, mountedTiles]);
  useEffect(() => {
    const paths = files.slice(range.start, range.end).map((f) => f.path);
    requestThumbnails(paths);
    if (!film) setGridInView(paths);
  }, [files, film, range.start, range.end, requestThumbnails]);
  useEffect(() => (film ? undefined : () => setGridInView([])), [film]);
  useEffect(() => {
    if (!horizontal || !revealPath || !ref.current) return;
    const index = files.findIndex((f) => f.path === revealPath);
    if (index < 0) return;
    const el = ref.current;
    const x = index * extent;
    if (x < el.scrollLeft || x + extent > el.scrollLeft + el.clientWidth)
      el.scrollLeft = Math.max(0, x - (el.clientWidth - extent) / 2);
  }, [revealPath, horizontal, files, extent, box.width]);
  useEffect(() => {
    if (!ref.current || film) return;
    ref.current.scrollTop = 0;
    ref.current.scrollLeft = 0;
    setOffset(0);
  }, [film, listing]);
  // Up/Down in the Library move a row of this grid (useKeyboardShortcuts).
  useEffect(() => {
    if (film) return;
    useUIStore.setState({ gridColumns: columns });
  }, [film, columns]);
  useEffect(
    () => () => {
      if (!film) useUIStore.setState({ gridColumns: 0 });
    },
    [film]
  );
  // A photograph picked by key (or a capture arriving) is scrolled into view:
  // the grid mounts only the tiles in view. Only when the photograph changes,
  // so scrolling away from it is not undone by photos arriving.
  const reveal = useRef({ files, extent, columns });
  reveal.current = { files, extent, columns };
  useEffect(() => {
    const el = ref.current;
    // The docked grid reveals only once measured (and put back in place).
    if (horizontal || !revealPath || !el || (isDock && !measured)) return;
    // Hidden (full screen): nothing can be revealed; do it when it shows again.
    if (isDock && el.clientWidth === 0) {
      revealPending.current = true;
      return;
    }
    if (isDock && shown !== revealedShown.current) {
      revealedShown.current = shown;
      if (!revealPending.current) return;
    }
    revealPending.current = false;
    const { files, extent, columns } = reveal.current;
    const index = files.findIndex((f) => f.path === revealPath);
    if (index < 0) return;
    const top = Math.floor(index / columns) * extent;
    if (top < el.scrollTop) el.scrollTop = top;
    else if (top + extent > el.scrollTop + el.clientHeight) el.scrollTop = Math.max(0, top + extent - el.clientHeight);
    else return;
    setOffset(el.scrollTop);
  }, [revealPath, horizontal, isDock, measured, shown]);
  return (
    <PerfProfiler id={film ? 'filmstrip' : 'grid'}>
      <div
        ref={ref}
        className={`studio-browser ${film ? 'is-filmstrip' : 'is-grid'}${dock ? ' is-dock' : ''}`}
        role="listbox"
        aria-label={film ? t('studio.library.browser.filmstrip') : t('studio.library.browser.photographs')}
        aria-multiselectable="true"
        onPointerDown={onBackgroundDown}
        onPointerUp={onBackgroundUp}
        onScroll={(e) => {
          setOffset(horizontal ? e.currentTarget.scrollLeft : e.currentTarget.scrollTop);
          if (dock && restored.current && e.currentTarget.clientWidth > 0)
            dockFirstIndex = Math.floor(e.currentTarget.scrollTop / extent) * columns;
        }}
      >
        {!files.length ? (
          <div className="studio-empty">
            <ImageIcon size={30} />
            <strong>{t('studio.library.browser.emptyTitle')}</strong>
            {!film && !loading && filtered ? (
              <button type="button" className="studio-empty-action" onClick={clearFilters}>
                {t('studio.library.filters.clearFilters')}
              </button>
            ) : !film && !loading && sessionDirectory && onImport ? (
              <button type="button" className="studio-empty-action" onClick={onImport}>
                {t('settings.keybinds.actions.import_photos')}
              </button>
            ) : (
              <span>{t('studio.library.browser.emptyHint')}</span>
            )}
          </div>
        ) : (
          <div
            style={{
              position: 'relative',
              width: horizontal ? files.length * extent : '100%',
              height: horizontal ? '100%' : Math.ceil(files.length / columns) * extent
            }}
          >
            {files.slice(range.start, range.end).map((file, i) => {
              const index = range.start + i;
              return (
                <div
                  key={file.path}
                  style={{
                    position: 'absolute',
                    left: horizontal ? index * extent : `${((index % columns) * 100) / columns}%`,
                    top: horizontal ? 0 : Math.floor(index / columns) * extent,
                    width: horizontal ? extent : `${100 / columns}%`,
                    height: horizontal ? '100%' : extent,
                    padding: dock ? '2px' : film ? '6px 2px' : '8px'
                  }}
                >
                  <Tile
                    file={file}
                    // In the grid the open photograph is outlined only while
                    // selected: an emptied selection shows no photograph marked.
                    current={file.path === currentPath && (film || selectedSet.has(file.path))}
                    selected={selectedSet.has(file.path)}
                    onSelect={onSelect}
                    onOpen={onOpen}
                    onRate={onRate}
                    onContextMenu={onContextMenu}
                    film={film}
                    showName={dock?.names}
                    stack={stackMarks?.get(file.path)}
                  />
                </div>
              );
            })}
          </div>
        )}
      </div>
    </PerfProfiler>
  );
}
