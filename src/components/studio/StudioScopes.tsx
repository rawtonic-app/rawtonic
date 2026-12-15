import {
  memo,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
  type KeyboardEvent as ReactKeyboardEvent
} from 'react';
import { convertFileSrc } from '@tauri-apps/api/core';
import { X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useEditorStore } from '../../store/useEditorStore';
import { useEditorStoreDom } from '../../hooks/useEditorStoreDom';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useUIStore } from '../../store/useUIStore';
import { Panel, type WaveformData } from '../ui/AppProperties';
import {
  VECTOR_CENTER,
  VECTOR_RADIUS,
  useScopePointerStore,
  vectorscopeView,
  type ScopeSample
} from '../../utils/scopeSamples';
import { placeLabels, pointsOf, useSamplePointsStore } from '../../utils/samplePoints';
import { hasTemporaryDevelopPreview, useScopeReferenceStore } from '../../utils/scopeReference';

/** The scope modes, as `calculate_waveform_from_image` (scopes.rs) names them. */
export const SCOPE_MODES = ['luma', 'rgb', 'parade', 'vectorscope'] as const;
export type ScopeMode = (typeof SCOPE_MODES)[number];

/** Size of the scope images (`SCOPE_SIZE`). */
const SIZE = 256;
/** Parade strips (`PARADE_STRIP`, `PARADE_GAP`). */
const STRIP = 82;
const GAP = 5;

export function scopeMode(value: unknown): ScopeMode {
  return SCOPE_MODES.includes(value as ScopeMode) ? (value as ScopeMode) : 'luma';
}

/** The y of a code (0–255) in the scope image: row 0 is 255, centres at +0.5. */
export function waveformY(percent: number): number {
  return 255.5 - (percent / 100) * 255;
}

/** One scope image's URL (a PNG, `encode_scope_png` in scopes.rs, served by
 * id from the `rawtonic-scope` scheme, scope_images.rs), or null when it was
 * not computed. The `<img>` loads and decodes it off the main thread: the
 * image inside the event (base64) cost the main thread ~0.5 ms per RGB
 * update beside the drag's previews, unpacking raw RGBA here more. */
export function scopeImage(waveform: WaveformData | null, mode: ScopeMode): string | null {
  return waveform && hasScopeImage(waveform, mode) ? convertFileSrc(waveform[mode], 'rawtonic-scope') : null;
}

/** A scope image's id (a UUID, scope_images.rs). */
const SCOPE_ID = /^[\da-f]{8}-[\da-f]{4}-[\da-f]{4}-[\da-f]{4}-[\da-f]{12}$/i;

/** Whether `waveform` holds `mode`'s image (without building its URL). */
export function hasScopeImage(waveform: WaveformData | null, mode: ScopeMode): boolean {
  return !!waveform && SCOPE_ID.test(waveform[mode]) && waveform.width === SIZE && waveform.height === SIZE;
}

function WaveformGraticule({ parade }: { parade: boolean }) {
  return (
    <g className="studio-scope-graticule">
      {[0, 25, 50, 75, 100].map((p) => (
        <line key={p} x1="0" x2={SIZE} y1={waveformY(p)} y2={waveformY(p)} data-percent={p} />
      ))}
      {parade &&
        [STRIP + GAP / 2, 2 * STRIP + GAP * 1.5].map((x) => (
          <line key={x} className="studio-scope-divider" x1={x} x2={x} y1="0" y2={SIZE} />
        ))}
    </g>
  );
}

/** The point of the vectorscope image at `degrees` (counter-clockwise from
 * +Cb) and `radius` pixels from the centre. */
function polar(degrees: number, radius: number): [number, number] {
  const angle = (degrees * Math.PI) / 180;
  return [VECTOR_CENTER + radius * Math.cos(angle), VECTOR_CENTER - radius * Math.sin(angle)];
}

/** The skin range's sector: between its two hue angles, out to the radius
 * skin reaches at full luma. */
export function skinRangePath(range: NonNullable<WaveformData['skinRange']>, zoom: number): string {
  const radius = Math.min(VECTOR_RADIUS, range.radius * zoom);
  const [x1, y1] = polar(range.fromDegrees, radius);
  const [x2, y2] = polar(range.toDegrees, radius);
  // Counter-clockwise in the scope is counter-clockwise on screen: sweep 0.
  return `M${VECTOR_CENTER} ${VECTOR_CENTER} L${x1} ${y1} A${radius} ${radius} 0 0 0 ${x2} ${y2} Z`;
}

/** A rim segment lights from this share of the frame's pixels (1 in 10 000:
 * a 21 × 21 patch of a 4 MP preview) and is fully lit at 1 %. */
export const RIM_LIT_SHARE = 1e-4;
const RIM_FULL_SHARE = 1e-2;

/** The rim gauge's lit segments: per 5° bin whose clipped, saturated share
 * reaches `RIM_LIT_SHARE`, its arc on the rim and its strength (0.4–1). */
export function rimSegments(shares: readonly number[] | undefined): { bin: number; d: string; strength: number }[] {
  if (!shares?.length) return [];
  const step = 360 / shares.length;
  const radius = VECTOR_RADIUS - 1.5;
  return shares.flatMap((share, bin) => {
    if (!(share >= RIM_LIT_SHARE)) return [];
    const [x1, y1] = polar(bin * step, radius);
    const [x2, y2] = polar((bin + 1) * step, radius);
    const strength =
      0.4 + 0.6 * Math.min(1, Math.log10(share / RIM_LIT_SHARE) / Math.log10(RIM_FULL_SHARE / RIM_LIT_SHARE));
    return [{ bin, d: `M${x1} ${y1} A${radius} ${radius} 0 0 0 ${x2} ${y2}`, strength }];
  });
}

function VectorscopeGraticule({
  skinLineDegrees,
  skinRange,
  targets,
  zoom
}: {
  skinLineDegrees: number | undefined;
  /** The skin range to draw; undefined: off. */
  skinRange: WaveformData['skinRange'];
  targets: NonNullable<WaveformData['vectorscopeTargets']>;
  zoom: number;
}) {
  const c = SIZE / 2;
  const [skinX, skinY] = polar(skinLineDegrees ?? 123, 124);
  // Targets at the image's zoom; the ones beyond the shown circle are left
  // out (their direction is the colour labels' at 1×).
  const at = (v: number) => c + (v - c) * zoom;
  const shown = targets.filter((t) => Math.hypot(at(t.x) - c, at(t.y) - c) <= VECTOR_RADIUS);
  return (
    <g className="studio-scope-graticule">
      <line x1="0" x2={SIZE} y1={c} y2={c} />
      <line x1={c} x2={c} y1="0" y2={SIZE} />
      {skinRange && <path className="studio-scope-skin-range" d={skinRangePath(skinRange, zoom)} />}
      <line className="studio-scope-skin" data-degrees={skinLineDegrees} x1={c} y1={c} x2={skinX} y2={skinY} />
      {shown.map((t) => {
        const half = t.percent === 100 ? 4 : 3;
        const [x, y] = [at(t.x), at(t.y)];
        return (
          <g key={`${t.name}${t.percent}`} className={`studio-scope-target is-${t.percent}`}>
            <rect data-target={`${t.name}${t.percent}`} x={x - half} y={y - half} width={half * 2} height={half * 2} />
            {t.percent === 100 && (
              <text x={c + (x - c) * 1.09} y={c + (y - c) * 1.09} textAnchor="middle" dominantBaseline="middle">
                {t.name}
              </text>
            )}
          </g>
        );
      })}
    </g>
  );
}

/** The rim gauge: the hues in which saturated pixels clip. */
const RimGauge = memo(function RimGauge({ sharesKey }: { sharesKey: string }) {
  const segments = useMemo(() => rimSegments(JSON.parse(sharesKey) as number[]), [sharesKey]);
  return (
    <g className="studio-scope-rim">
      {segments.map((s) => (
        <path key={s.bin} data-rim-bin={s.bin} d={s.d} style={{ strokeOpacity: s.strength }} />
      ))}
    </g>
  );
});

interface ScopeImageFrame {
  generation: number | null;
  zoom: number;
  /** The PNG this frame was counted into. */
  src: string;
}

/** Keeps the plot's two layers in step with the PNGs the scopes send: the layer on screen
 * keeps its image, the other one takes the next PNG off screen, and once that PNG is
 * decoded one render puts it on screen and returns its frame. So a plot is only ever on
 * screen together with the frame the overlays are drawn for, whatever the browser does
 * with an image and its `load` event (measured: a PNG put into the visible element can be
 * on screen before the overlays follow it in 11 of 1231 painted frames over 200 plot
 * swaps; notes: benchmark-results/vscf3-2026-12-04/REPORT.md). Every mode goes through
 * this, so the image is put on screen here, not by a component of one mode. */
function useScopePlotFrame(
  layers: readonly RefObject<HTMLImageElement | null>[],
  pending: RefObject<ScopeImageFrame | null>,
  mountedMode: ScopeMode | null
): {
  frame: ScopeImageFrame | null;
  front: number;
  hidden: RefObject<number>;
  /** Set while a decoded frame is on its way to the screen: that layer must not take
   * another PNG before it is the one on screen. */
  frozen: RefObject<HTMLImageElement | null>;
} {
  const [front, setFront] = useState(0);
  const [frame, setFrame] = useState<ScopeImageFrame | null>(null);
  // The layer that is off screen, as committed: a write must never land in the layer that
  // is on screen, and this may only change once the new visibility is on screen too.
  const hidden = useRef(1);
  const frozen = useRef<HTMLImageElement | null>(null);
  useLayoutEffect(() => {
    hidden.current = 1 - front;
    frozen.current = null;
    // A PNG that arrived while that commit was on its way goes into the layer that is off
    // screen now, never into the one it just put on screen.
    const next = pending.current;
    const element = layers[hidden.current]?.current;
    if (next && element && element.getAttribute('src') !== next.src) element.src = next.src;
  }, [front, layers, pending]);
  useLayoutEffect(() => {
    // The image elements mount with the first PNG and are replaced when the mode changes.
    if (mountedMode === null) return;
    const elements = layers.map((ref) => ref.current).filter((element): element is HTMLImageElement => !!element);
    if (!elements.length) return;
    let active = true;
    let decodeAttempt = 0;
    const off = elements.map((element) => {
      const onLoad = () => {
        const next = pending.current;
        // Only the layer that took the newest PNG reports it; the layer on screen keeps
        // the plot the overlays were drawn for until this one is decoded.
        if (!next || element.getAttribute('src') !== next.src) return;
        const attempt = ++decodeAttempt;
        const commit = (decoded: ScopeImageFrame | null) => {
          if (!active || attempt !== decodeAttempt || pending.current !== next) return;
          setFrame(decoded);
          if (decoded) {
            // From here to the render that puts this layer on screen it takes no other
            // PNG (see `frozen`); that render is also the one that moves the overlays.
            frozen.current = element;
            setFront((shown) => 1 - shown);
          }
        };
        if (typeof element.decode === 'function') {
          void element.decode().then(
            () => commit(next),
            () => commit(null)
          );
        } else {
          commit(next);
        }
      };
      const onError = () => {
        decodeAttempt++;
        setFrame(null);
      };
      element.addEventListener('load', onLoad);
      element.addEventListener('error', onError);
      if (element.complete && element.naturalWidth > 0) onLoad();
      return () => {
        element.removeEventListener('load', onLoad);
        element.removeEventListener('error', onError);
      };
    });
    return () => {
      active = false;
      off.forEach((stop) => stop());
    };
  }, [layers, pending, mountedMode]);
  return { frame, front, hidden, frozen };
}

/** The ring at the pointer's colour on the photograph, or an arrow at the
 * rim in its direction when it lies beyond the zoomed view. */
const PointerRing = memo(function PointerRing({ frame }: { frame: ScopeImageFrame | null }) {
  const [shown, setShown] = useState<{ generation: number; sample: ScopeSample; zoom: number } | null>(null);
  const pointer = useScopePointerStore((s) => s.pointer);
  // Keep the matching sample and zoom together while the next PNG decodes.
  useLayoutEffect(() => {
    if (!pointer) {
      setShown(null);
    } else if (frame && frame.generation === pointer.generation) {
      setShown({ generation: pointer.generation, sample: pointer.sample, zoom: frame.zoom });
    }
  }, [frame, pointer]);
  if (!shown || !frame || shown.generation !== frame.generation) return null;
  const view = vectorscopeView(shown.sample.vector, shown.zoom);
  if (view.inside) {
    return (
      <g className="studio-scope-pointer" data-pointer="inside">
        <circle cx={view.x} cy={view.y} r={5} className="is-halo" />
        <circle cx={view.x} cy={view.y} r={5} />
      </g>
    );
  }
  const degrees = (view.angle * 180) / Math.PI;
  return (
    <g
      className="studio-scope-pointer"
      data-pointer="edge"
      transform={`translate(${view.x} ${view.y}) rotate(${degrees})`}
    >
      <polygon points="5,0 -3,-4 -3,4" />
    </g>
  );
});

/** The sample points' markers: each point where its colour lies, or at the
 * rim in its direction beyond a zoomed view, numbered. */
function SampleMarkers({ zoom }: { zoom: number }) {
  const path = useEditorStore((s) => s.selectedImage?.path);
  const points = useSamplePointsStore((s) => pointsOf(s, path));
  const samples = useSamplePointsStore((s) => s.samples);
  const marks = points.flatMap((point) => {
    const sample = samples[point.id];
    return sample ? [{ id: point.id, ...vectorscopeView(sample.vector, zoom) }] : [];
  });
  return (
    <g className="studio-scope-samples">
      {marks.map((mark) => (
        <g key={mark.id} data-sample={mark.id} data-inside={mark.inside}>
          {mark.inside ? (
            <circle cx={mark.x} cy={mark.y} r={3} />
          ) : (
            <polygon
              points="4,0 -3,-3.5 -3,3.5"
              transform={`translate(${mark.x} ${mark.y}) rotate(${(mark.angle * 180) / Math.PI})`}
            />
          )}
        </g>
      ))}
      {placeLabels(marks).map((label) => (
        <text key={label.ids.join('-')} data-label={label.lines.join('·')} textAnchor="start" dominantBaseline="middle">
          {label.lines.map((line, i) => (
            <tspan key={line} x={label.left} y={label.top + 5 + i * 10}>
              {line}
            </tspan>
          ))}
        </text>
      ))}
    </g>
  );
}

/** The pinned reference sample point (`×`) on the vectorscope, or an orange
 * arrow at the rim when it lies beyond a 2× view. */
function ReferenceMarker({ zoom }: { zoom: number }) {
  const sample = useScopeReferenceStore((s) => s.referencePoint?.sample ?? null);
  if (!sample) return null;
  const view = vectorscopeView(sample.vector, zoom);
  if (view.inside) {
    const r = 3.5;
    return (
      <g className="studio-scope-ref-marker" data-reference-sample="inside">
        <line className="is-halo" x1={view.x - r} y1={view.y - r} x2={view.x + r} y2={view.y + r} />
        <line className="is-halo" x1={view.x - r} y1={view.y + r} x2={view.x + r} y2={view.y - r} />
        <line x1={view.x - r} y1={view.y - r} x2={view.x + r} y2={view.y + r} />
        <line x1={view.x - r} y1={view.y + r} x2={view.x + r} y2={view.y - r} />
      </g>
    );
  }
  const degrees = (view.angle * 180) / Math.PI;
  return (
    <g
      className="studio-scope-ref-marker"
      data-reference-sample="edge"
      transform={`translate(${view.x} ${view.y}) rotate(${degrees})`}
    >
      <polygon points="5,0 -3,-3.5 -3,3.5" />
    </g>
  );
}

/** Vectorscope reference strip: pin the open photo as reference, show the
 * pinned photo with its azure/orange legend, or clear it. */
function ScopeReferenceBar({ onKeyDown }: { onKeyDown: (event: ReactKeyboardEvent) => void }) {
  const { t } = useTranslation();
  const selectedPath = useEditorStore((s) => s.selectedImage?.path ?? null);
  const refPath = useScopeReferenceStore((s) => s.path);
  const refName = useScopeReferenceStore((s) => s.name);
  const ready = useScopeReferenceStore((s) => s.ready);
  const error = useScopeReferenceStore((s) => s.error);
  const pinCurrent = () => {
    const editor = useEditorStore.getState();
    const isCropping = useUIStore.getState().activePanel === Panel.Crop;
    if (!editor.selectedImage) return;
    useScopeReferenceStore.getState().pin(editor.selectedImage.path, {
      adjustments: editor.adjustments as unknown as Record<string, unknown>,
      useShownFrame: !isCropping && !hasTemporaryDevelopPreview(editor)
    });
  };
  return (
    <div className="studio-scope-reference" data-testid="scope-reference-bar">
      {refPath ? (
        <>
          <span className="studio-scope-ref-legend" title={t('studio.scopes.referenceLegendTitle')} aria-hidden="true">
            <i className="is-edit" />
            <i className="is-ref" />
          </span>
          <span
            className={`studio-scope-ref-name${!ready ? ' is-loading' : ''}${error ? ' is-error' : ''}`}
            title={error ?? t('studio.scopes.referenceActiveTitle', { name: refName ?? '' })}
          >
            {t('studio.scopes.referenceName', { name: refName ?? '' })}
          </span>
          {selectedPath && selectedPath !== refPath && (
            <button
              type="button"
              className="studio-clipping-toggle"
              title={t('studio.scopes.referenceUseTitle')}
              onClick={pinCurrent}
              onKeyDown={onKeyDown}
            >
              {t('studio.scopes.referenceUseThis')}
            </button>
          )}
          <button
            type="button"
            className="studio-clipping-toggle studio-scope-ref-clear"
            aria-label={t('studio.scopes.referenceClear')}
            title={t('studio.scopes.referenceClear')}
            onClick={() => useScopeReferenceStore.getState().clear()}
            onKeyDown={onKeyDown}
          >
            <X size={11} aria-hidden="true" />
          </button>
        </>
      ) : (
        <>
          <span className="studio-scope-ref-label">{t('studio.scopes.reference')}</span>
          <button
            type="button"
            className="studio-clipping-toggle"
            disabled={!selectedPath}
            title={t('studio.scopes.referenceUseTitle')}
            onClick={pinCurrent}
            onKeyDown={onKeyDown}
          >
            {t('studio.scopes.referenceUseThis')}
          </button>
        </>
      )}
    </div>
  );
}

const selectWaveform = (s: ReturnType<typeof useEditorStore.getState>) => s.waveform;

/** Waveform, RGB waveform, parade and vectorscope of the shown frame, in its
 * output space (`analytics-update`). Shown with the Analysis shortcut. */
export default memo(function StudioScopes() {
  const { t } = useTranslation();
  const mode = scopeMode(useEditorStore((s) => s.activeWaveformChannel));
  const setEditor = useEditorStore((s) => s.setEditor);
  // Small, stable values only: the scope image itself goes to the <img>
  // without rendering (ten updates a second during drags, useEditorStoreDom).
  const hasImage = useEditorStore((s) => hasScopeImage(s.waveform, mode));
  const skinLineDegrees = useEditorStore((s) => s.waveform?.skinLineDegrees);
  const targetsKey = useEditorStore((s) => JSON.stringify(s.waveform?.vectorscopeTargets ?? []));
  const targets = useMemo(
    () => JSON.parse(targetsKey) as NonNullable<WaveformData['vectorscopeTargets']>,
    [targetsKey]
  );
  // The zoom the shown vectorscope image was counted at (the native side's,
  // which follows the setting): overlays are drawn at it.
  const imageZoom = useEditorStore((s) => s.waveform?.vectorscopeZoom ?? 1);
  const skinRangeKey = useEditorStore((s) => JSON.stringify(s.waveform?.skinRange ?? null));
  const skinRange = useMemo(() => JSON.parse(skinRangeKey) as WaveformData['skinRange'] | null, [skinRangeKey]);
  const rimKey = useEditorStore((s) => JSON.stringify(s.waveform?.rimClipping ?? []));
  const zoom = useSettingsStore((s) => (s.appSettings?.vectorscopeZoom === 2 ? 2 : 1));
  const showSkinRange = useSettingsStore((s) => s.appSettings?.vectorscopeSkinRange === true);
  // The plot's two layers, and the frame the layer on screen shows (useScopePlotFrame):
  // the overlays are drawn for that frame, not for the newest PNG the scopes sent.
  const layerA = useRef<HTMLImageElement>(null);
  const layerB = useRef<HTMLImageElement>(null);
  const layers = useMemo(() => [layerA, layerB], [layerA, layerB]);
  const pending = useRef<ScopeImageFrame | null>(null);
  const { frame, front, hidden, frozen } = useScopePlotFrame(layers, pending, hasImage ? mode : null);
  useEditorStoreDom(
    selectWaveform,
    (waveform) => {
      const src = scopeImage(waveform, mode);
      if (!src) return;
      // Keep the PNG's generation, zoom and URL until the layer carrying it is on screen.
      pending.current = {
        generation: waveform?.generation ?? null,
        zoom: waveform?.vectorscopeZoom ?? 1,
        src
      };
      // The layer holding a frame on its way to the screen takes no other PNG; the render
      // that puts it on screen writes this one into the layer that is off screen then.
      if (frozen.current) return;
      const element = layers[hidden.current].current;
      if (!element || element.getAttribute('src') === src) return;
      element.src = src;
    },
    [mode, hasImage, layers]
  );
  // The zoom the overlays are drawn at is the one of the plot on screen, not the one the
  // newest PNG was counted at: while a replacement loads (and after a failed one) the
  // plot on screen is still the old one.
  const plotZoom = frame?.zoom ?? imageZoom;

  const choose = (next: ScopeMode) => {
    setEditor({ activeWaveformChannel: next });
    const { appSettings, handleSettingsChange } = useSettingsStore.getState();
    if (appSettings) handleSettingsChange({ ...appSettings, activeWaveformChannel: next });
  };
  const setView = (change: { vectorscopeZoom?: number; vectorscopeSkinRange?: boolean }) => {
    const { appSettings, handleSettingsChange } = useSettingsStore.getState();
    if (appSettings) handleSettingsChange({ ...appSettings, ...change });
  };
  const toggleZoom = () => setView({ vectorscopeZoom: zoom === 2 ? 1 : 2 });
  const keepKeys = (event: ReactKeyboardEvent) => {
    // Space would otherwise reach the global zoom shortcut (window keydown):
    // keep native activation for Space/Enter.
    if (event.key === ' ' || event.key === 'Enter') event.stopPropagation();
  };
  const vectorscope = mode === 'vectorscope';
  const labels: Record<ScopeMode, [string, string]> = {
    luma: [t('studio.scopes.luma'), t('studio.scopes.lumaAria')],
    rgb: [t('studio.scopes.rgb'), t('studio.scopes.rgbAria')],
    parade: [t('studio.scopes.parade'), t('studio.scopes.paradeAria')],
    vectorscope: [t('studio.scopes.vectorscope'), t('studio.scopes.vectorscopeAria')]
  };

  return (
    <section className="studio-scopes" aria-label={t('studio.scopes.aria')}>
      <div className="studio-section-caption">
        <span>{t('studio.scopes.title')}</span>
        <span className="studio-scope-modes" role="group" aria-label={t('studio.scopes.mode')}>
          {SCOPE_MODES.map((m) => (
            <button
              key={m}
              type="button"
              className="studio-clipping-toggle"
              aria-pressed={mode === m}
              onClick={() => choose(m)}
              onKeyDown={keepKeys}
            >
              {labels[m][0]}
            </button>
          ))}
        </span>
      </div>
      <div
        className={`studio-scope-plot${vectorscope ? ' is-vectorscope' : ''}`}
        onDoubleClick={vectorscope ? toggleZoom : undefined}
      >
        {/* Keyed by mode: a switch never shows the last mode's image while
            the new one decodes; within a mode the layer on screen keeps its
            image until the next one has been decoded. */}
        {hasImage &&
          layers.map((ref, i) => (
            <img
              key={`${mode}-${i}`}
              ref={ref}
              alt=""
              decoding="async"
              draggable={false}
              aria-hidden="true"
              style={{ visibility: i === front ? 'visible' : 'hidden' }}
            />
          ))}
        <svg
          viewBox={`0 0 ${SIZE} ${SIZE}`}
          preserveAspectRatio="none"
          role="img"
          aria-label={hasImage ? labels[mode][1] : t('studio.scopes.empty')}
        >
          {vectorscope ? (
            <>
              <VectorscopeGraticule
                skinLineDegrees={skinLineDegrees}
                skinRange={showSkinRange ? (skinRange ?? undefined) : undefined}
                targets={targets}
                zoom={plotZoom}
              />
              <RimGauge sharesKey={rimKey} />
              <SampleMarkers zoom={plotZoom} />
              <ReferenceMarker zoom={plotZoom} />
              {hasImage && <PointerRing frame={frame} />}
            </>
          ) : (
            <WaveformGraticule parade={mode === 'parade'} />
          )}
        </svg>
        {vectorscope && (
          <>
            <button
              type="button"
              className="studio-clipping-toggle studio-scope-view-toggle is-left"
              aria-pressed={showSkinRange}
              title={t('studio.scopes.skinTitle')}
              onClick={() => setView({ vectorscopeSkinRange: !showSkinRange })}
              onKeyDown={keepKeys}
            >
              {t('studio.scopes.skin')}
            </button>
            <button
              type="button"
              className="studio-clipping-toggle studio-scope-view-toggle is-right"
              aria-pressed={zoom === 2}
              aria-label={t('studio.scopes.zoomAria')}
              title={t('studio.scopes.zoomTitle')}
              onClick={toggleZoom}
              onKeyDown={keepKeys}
            >
              {t('studio.scopes.zoom')}
            </button>
          </>
        )}
        {!vectorscope && (
          <div className="studio-scope-scale" aria-hidden="true">
            {[100, 50, 0].map((p) => (
              <span key={p} style={{ top: `${(waveformY(p) / SIZE) * 100}%` }}>
                {p}
              </span>
            ))}
          </div>
        )}
      </div>
      {vectorscope && <ScopeReferenceBar onKeyDown={keepKeys} />}
    </section>
  );
});
