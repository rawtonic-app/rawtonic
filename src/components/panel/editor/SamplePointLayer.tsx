import { useEffect, useRef, type CSSProperties, type PointerEvent as ReactPointerEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { pointsOf, useSamplePointsStore } from '../../../utils/samplePoints';
import { useScopeReferenceStore } from '../../../utils/scopeReference';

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
  const refPath = useScopeReferenceStore((s) => s.path);
  const referencePoint = useScopeReferenceStore((s) => s.referencePoint);
  const placingReference =
    useScopeReferenceStore((s) => s.placingReference) && interactive && refPath === path;
  const activePlacing = placing || placingReference;
  const showRefMarker = Boolean(referencePoint?.onReference && referencePoint.path === path);
  const layer = useRef<HTMLDivElement>(null);
  const dragging = useRef<{ kind: 'edit'; id: number; pointer: number } | { kind: 'ref'; pointer: number } | null>(
    null
  );

  // Delete removes the selected point (or reference point ×), Escape ends the
  // tool; never while typing in a field.
  useEffect(() => {
    if (!activePlacing) return;
    const onKey = (event: KeyboardEvent) => {
      const target = event.target instanceof Element ? event.target : null;
      if (target?.closest('input, textarea, select, [contenteditable="true"]')) return;
      if (placingReference) {
        const refStore = useScopeReferenceStore.getState();
        if (event.key === 'Escape') {
          refStore.setPlacingReference(false);
          event.preventDefault();
        } else if ((event.key === 'Delete' || event.key === 'Backspace') && refStore.referencePoint?.onReference) {
          refStore.clearReferencePoint();
          event.preventDefault();
          event.stopPropagation();
        }
        return;
      }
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
  }, [activePlacing, placingReference, path]);

  if (!visible && !activePlacing) return null;

  const at = (event: { clientX: number; clientY: number }) => {
    const rect = layer.current?.getBoundingClientRect();
    if (!rect || !(rect.width > 0 && rect.height > 0)) return null;
    return { x: (event.clientX - rect.left) / rect.width, y: (event.clientY - rect.top) / rect.height };
  };
  const startDrag = (event: ReactPointerEvent, id: number) => {
    dragging.current = { kind: 'edit', id, pointer: event.pointerId };
    layer.current?.setPointerCapture?.(event.pointerId);
  };
  const startRefDrag = (event: ReactPointerEvent) => {
    dragging.current = { kind: 'ref', pointer: event.pointerId };
    layer.current?.setPointerCapture?.(event.pointerId);
  };
  const onLayerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.stopPropagation();
    event.preventDefault();
    const point = at(event);
    if (!point) return;
    if (placingReference) {
      useScopeReferenceStore.getState().placeReferencePoint(path, point.x, point.y);
      startRefDrag(event);
      return;
    }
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
  const onRefMarkerDown = (event: ReactPointerEvent) => {
    if (!placingReference || event.button !== 0) return;
    event.stopPropagation();
    event.preventDefault();
    if (event.altKey) {
      useScopeReferenceStore.getState().clearReferencePoint();
      return;
    }
    startRefDrag(event);
  };
  const onMove = (event: ReactPointerEvent) => {
    const drag = dragging.current;
    if (!drag || drag.pointer !== event.pointerId) return;
    const point = at(event);
    if (!point) return;
    if (drag.kind === 'ref') useScopeReferenceStore.getState().placeReferencePoint(path, point.x, point.y);
    else useSamplePointsStore.getState().move(path, drag.id, point.x, point.y);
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
    pointerEvents: activePlacing ? 'auto' : 'none',
    cursor: activePlacing ? 'crosshair' : undefined,
    // Above the spot and mask overlays while placing.
    zIndex: activePlacing ? 7 : 5,
    touchAction: 'none'
  };
  return (
    <div
      ref={layer}
      className={`studio-sample-layer${activePlacing ? ' is-placing' : ''}`}
      style={style}
      data-testid="sample-point-layer"
      aria-label={
        placingReference
          ? t('studio.samplePoints.referenceLayerAria')
          : placing
            ? t('studio.samplePoints.layerAria')
            : undefined
      }
      onPointerDown={activePlacing ? onLayerDown : undefined}
      onPointerMove={onMove}
      onPointerUp={onUp}
      onPointerCancel={onUp}
    >
      {showRefMarker && referencePoint && (
        <div
          className="studio-sample-marker is-reference"
          data-reference-marker="true"
          style={{
            left: `${referencePoint.x * 100}%`,
            top: `${referencePoint.y * 100}%`,
            transform: `translate(-50%, -50%) scale(${1 / Math.max(scale, 1e-3)})`,
            pointerEvents: placingReference ? 'auto' : 'none'
          }}
          title={placingReference ? t('studio.samplePoints.referenceMarkerTitle') : undefined}
          onPointerDown={onRefMarkerDown}
        >
          <span>×</span>
        </div>
      )}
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
