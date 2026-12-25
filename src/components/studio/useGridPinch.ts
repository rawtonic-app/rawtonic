import { useEffect, useLayoutEffect, useRef, type RefObject } from 'react';
import { listenForPinch, wheelAction } from '../../utils/viewerWheel';
import { useSettingsStore } from '../../store/useSettingsStore';
import { GRID_THUMBNAIL_SIZE } from './useGridThumbnailSize';

/** A pause this long (ms) ends a turn of the wheel, which has no end of its
 * own: the next one takes a new anchor. A pinch keeps its anchor to its end. */
const WHEEL_PAUSE_MS = 300;

/** The photograph a gesture began on, and where in its row. */
interface Anchor {
  index: number;
  /** Place of the pointer in the row's height, 0 (top) to 1. */
  fraction: number;
  clientY: number;
  /** When the last change of the gesture came (performance.now). */
  at: number;
}

/** The photograph at (x, y) of the grid's content; beside or below the last
 * one the nearest. */
export function photoAt(x: number, y: number, width: number, columns: number, extent: number, count: number) {
  const column = Math.max(0, Math.min(columns - 1, Math.floor((x / width) * columns)));
  const row = Math.max(0, Math.floor(y / extent));
  return {
    index: Math.max(0, Math.min(count - 1, row * columns + column)),
    fraction: Math.max(0, Math.min(1, y / extent - row))
  };
}

/**
 * The Library grid's thumbnail size by a trackpad pinch: WebKit's gesture on
 * the Mac, a wheel with Ctrl elsewhere (what a touchpad pinch sends there),
 * and Ctrl/⌘ + wheel as in the docked filmstrip. The photograph under the
 * pointer keeps its height on screen while the columns change. Without
 * `onSize` nothing is listened to.
 */
export function useGridPinch(
  ref: RefObject<HTMLDivElement | null>,
  grid: { columns: number; extent: number; count: number; size: number },
  onSize: ((size: number) => void) | undefined,
  onScrolled: (scrollTop: number) => void
) {
  const { columns, extent, count, size } = grid;
  const latest = useRef({ columns, extent, count, onSize, onScrolled });
  latest.current = { columns, extent, count, onSize, onScrolled };
  // Unrounded, so that the small steps of a slow pinch add up.
  const exact = useRef(size);
  const anchor = useRef<Anchor | null>(null);
  const pinching = useRef(false);
  const enabled = Boolean(onSize);

  useEffect(() => {
    if (Math.round(exact.current) !== size) exact.current = size;
  }, [size]);

  useEffect(() => {
    const el = ref.current;
    if (!enabled || !el) return;
    let pointer: { x: number; y: number } | null = null;
    const move = (e: PointerEvent) => {
      pointer = { x: e.clientX, y: e.clientY };
    };
    const zoom = (factor: number, x: number, y: number) => {
      const { columns, extent, count, onSize } = latest.current;
      const content = el.firstElementChild;
      if (!content || count === 0) return;
      const now = performance.now();
      if (anchor.current && (pinching.current || now - anchor.current.at <= WHEEL_PAUSE_MS)) {
        anchor.current.at = now;
      } else {
        const rect = content.getBoundingClientRect();
        anchor.current = {
          ...photoAt(x - rect.left, y - rect.top, rect.width || 1, columns, extent, count),
          clientY: y,
          at: now
        };
      }
      const { min, max } = GRID_THUMBNAIL_SIZE;
      exact.current = Math.max(min, Math.min(max, exact.current * factor));
      onSize?.(Math.round(exact.current));
    };
    const pinchStart = () => {
      pinching.current = true;
      anchor.current = null;
    };
    const pinchEnd = () => {
      pinching.current = false;
    };
    const wheel = (e: WheelEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.defaultPrevented || !e.cancelable) return;
      e.preventDefault();
      const { deltaX, deltaY, shiftKey, altKey } = e;
      const mode = useSettingsStore.getState().appSettings?.canvasInputMode;
      const action = wheelAction({ deltaX, deltaY, shiftKey, altKey, ctrlKey: true }, mode);
      if (action.kind === 'zoom' && action.factor !== 1) zoom(action.factor, e.clientX, e.clientY);
    };
    el.addEventListener('pointermove', move, { passive: true });
    el.addEventListener('wheel', wheel, { passive: false });
    el.addEventListener('gesturestart', pinchStart);
    el.addEventListener('gestureend', pinchEnd);
    // The Controls zoom speed is the photograph's; here the size follows the fingers.
    const stopPinch = listenForPinch(
      el,
      zoom,
      () => pointer,
      () => 1
    );
    return () => {
      el.removeEventListener('pointermove', move);
      el.removeEventListener('wheel', wheel);
      el.removeEventListener('gesturestart', pinchStart);
      el.removeEventListener('gestureend', pinchEnd);
      pinching.current = false;
      stopPinch();
    };
  }, [ref, enabled]);

  useLayoutEffect(() => {
    const el = ref.current;
    const held = anchor.current;
    const content = el?.firstElementChild;
    if (!el || !content || !held) return;
    if (!pinching.current && performance.now() - held.at > WHEEL_PAUSE_MS) return;
    const y = (Math.floor(held.index / columns) + held.fraction) * extent;
    const before = el.scrollTop;
    el.scrollTop = Math.max(0, before + content.getBoundingClientRect().top + y - held.clientY);
    if (el.scrollTop !== before) latest.current.onScrolled(el.scrollTop);
  }, [ref, columns, extent]);
}
