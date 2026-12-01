import { useEffect, useRef, type CSSProperties, type PointerEvent as ReactPointerEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { pointsOf, useSamplePointsStore } from '../../../utils/samplePoints';

/** The sample points on the photo (VSC1), in the photo's box (`box`, the
 * same place and size as its frames) inside the zoomed canvas: numbered
 * markers at their places, drawn at the same size on screen at every zoom
 * (`scale`, the canvas's). While the tool is on, a press on the photo
 * places a point (and drags it until the release), a press on a marker
 * drags it, Alt and a press removes it, and Delete removes the selected
 * one; Escape ends the tool. */
export function SamplePointLayer({
  path,
  box,
  scale,
  visible,
  interactive = true
}: {
  path: string;
  box: { left: number; top: number; width: number; height: number };
  scale: number;
  /** The markers are shown (the tool is on, or the scopes are). */
  visible: boolean;
  /** False while another canvas tool takes the photo's pointer. */
  interactive?: boolean;
}) {
  const { t } = useTranslation();
  const points = useSamplePointsStore((s) => pointsOf(s, path));
  const placing = useSamplePointsStore((s) => s.placing) && interactive;
  // The selection is the photo's: Delete never removes another photo's point.
  const selected = useSamplePointsStore((s) => (s.selected && s.selected.path === path ? s.selected.id : null));
  const layer = useRef<HTMLDivElement>(null);
  const dragging = useRef<{ id: number; pointer: number } | null>(null);

  // Delete removes the selected point, Escape ends the tool; never while
  // typing in a field.
  useEffect(() => {
    if (!placing) return;
    const onKey = (event: KeyboardEvent) => {
      const target = event.target instanceof Element ? event.target : null;
      if (target?.closest('input, textarea, select, [contenteditable="true"]')) return;
      const store = useSamplePointsStore.getState();
      if (event.key === 'Escape') {
        store.setPlacing(false);
        event.preventDefault();
      } else if ((event.key === 'Delete' || event.key === 'Backspace') && store.selected?.path === path) {
        store.remove(path, store.selected.id);
        event.preventDefault();
        event.stopPropagation();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [placing, path]);

  if (!visible && !placing) return null;

  const at = (event: { clientX: number; clientY: number }) => {
    const rect = layer.current?.getBoundingClientRect();
    if (!rect || !(rect.width > 0 && rect.height > 0)) return null;
    return { x: (event.clientX - rect.left) / rect.width, y: (event.clientY - rect.top) / rect.height };
  };
  const startDrag = (event: ReactPointerEvent, id: number) => {
    dragging.current = { id, pointer: event.pointerId };
    layer.current?.setPointerCapture?.(event.pointerId);
  };
  const onLayerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.stopPropagation();
    event.preventDefault();
    const point = at(event);
    if (!point) return;
    const id = useSamplePointsStore.getState().add(path, point.x, point.y);
    if (id !== null) startDrag(event, id);
  };
  const onMarkerDown = (event: ReactPointerEvent, id: number) => {
    if (!placing || event.button !== 0) return;
    event.stopPropagation();
    event.preventDefault();
    const store = useSamplePointsStore.getState();
    if (event.altKey) {
      store.remove(path, id);
      return;
    }
    store.select(path, id);
    startDrag(event, id);
  };
  const onMove = (event: ReactPointerEvent) => {
    const drag = dragging.current;
    if (!drag || drag.pointer !== event.pointerId) return;
    const point = at(event);
    if (point) useSamplePointsStore.getState().move(path, drag.id, point.x, point.y);
  };
  const onUp = (event: ReactPointerEvent) => {
    if (dragging.current?.pointer === event.pointerId) dragging.current = null;
  };

  const style: CSSProperties = {
    position: 'absolute',
    left: `${box.left}px`,
    top: `${box.top}px`,
    width: `${box.width}px`,
    height: `${box.height}px`,
    pointerEvents: placing ? 'auto' : 'none',
    cursor: placing ? 'crosshair' : undefined,
    // Above the spot and mask overlays while placing.
    zIndex: placing ? 7 : 5,
    touchAction: 'none'
  };
  return (
    <div
      ref={layer}
      className={`studio-sample-layer${placing ? ' is-placing' : ''}`}
      style={style}
      data-testid="sample-point-layer"
      aria-label={placing ? t('studio.samplePoints.layerAria') : undefined}
      onPointerDown={placing ? onLayerDown : undefined}
      onPointerMove={onMove}
      onPointerUp={onUp}
      onPointerCancel={onUp}
    >
      {points.map((point) => (
        <div
          key={point.id}
          className={`studio-sample-marker${selected === point.id ? ' is-selected' : ''}`}
          data-point={point.id}
          style={{
            left: `${point.x * 100}%`,
            top: `${point.y * 100}%`,
            transform: `translate(-50%, -50%) scale(${1 / Math.max(scale, 1e-3)})`,
            pointerEvents: placing ? 'auto' : 'none'
          }}
          title={placing ? t('studio.samplePoints.markerTitle', { number: point.id }) : undefined}
          onPointerDown={(event) => onMarkerDown(event, point.id)}
        >
          <span>{point.id}</span>
        </div>
      ))}
    </div>
  );
}
