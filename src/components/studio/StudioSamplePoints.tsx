import { memo, useEffect, useMemo, useRef, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import { Crosshair, Pin, X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useEditorStore } from '../../store/useEditorStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { readoutValues } from '../../utils/pointerSample';
import { createScopeSampler } from '../../utils/scopeSamples';
import {
  MAX_SAMPLE_POINTS,
  SAMPLE_FORMATS,
  SAMPLE_RADIUS,
  hsl,
  pointsOf,
  sampleFormat,
  useSamplePointsStore,
  type SampleFormat
} from '../../utils/samplePoints';
import { hasTemporaryDevelopPreview, useScopeReferenceStore } from '../../utils/scopeReference';
import { formatSigned, sampleDifference, skinLineDistance, type HueDirection } from '../../utils/scopeDiff';
import type { ScopeSample } from '../../utils/scopeSamples';
import type { VectorscopeTarget } from '../ui/AppProperties';

/** Keeps the shown photo's sample points' readings current: one request for
 * all of them whenever a point moves or the scopes count a new frame (the
 * shown image: an edit, the before view). */
export function useSamplePointReadings(path: string | undefined, enabled: boolean) {
  useEffect(() => {
    const store = useSamplePointsStore;
    if (!enabled || !path) return;
    const sampler = createScopeSampler((samples, request) => {
      const ids = request.ids ?? [];
      store.getState().setSamples(Object.fromEntries(ids.map((id, i) => [id, samples?.[i] ?? null])));
    });
    const ask = () => {
      const points = pointsOf(store.getState(), path);
      if (!points.length) {
        sampler.cancel();
        store.getState().setSamples({});
        return;
      }
      sampler.request({
        path,
        points: points.map((p) => [p.x, p.y] as const),
        radius: SAMPLE_RADIUS,
        ids: points.map((p) => p.id)
      });
    };
    ask();
    const offPoints = store.subscribe((state, previous) => {
      if (state.points !== previous.points) ask();
    });
    const offScopes = useEditorStore.subscribe((state, previous) => {
      if (state.histogram !== previous.histogram || state.waveform !== previous.waveform) ask();
    });
    return () => {
      offPoints();
      offScopes();
      sampler.cancel();
      store.getState().setSamples({});
    };
  }, [path, enabled]);
}

const round1 = (v: number) => (Math.round(v * 10) / 10).toFixed(1);

/** A sample's three values and their letters in `format` (RGB in the pointer
 * readout's unit, sRGB as it shows them). */
export function sampleValues(
  sample: ScopeSample,
  format: SampleFormat,
  unit: 'rgb255' | 'percent'
): [string, string][] {
  if (format === 'lab') {
    const [l, a, b] = sample.lab;
    return [
      ['L', round1(l)],
      ['a', round1(a)],
      ['b', round1(b)]
    ];
  }
  if (format === 'hsl') {
    const [h, s, l] = hsl(sample.srgb);
    return [
      ['H', `${Math.round(h) % 360}°`],
      ['S', `${Math.round(s)}`],
      ['L', `${Math.round(l)}`]
    ];
  }
  const [r, g, b] = readoutValues(sample.srgb, unit);
  return [
    ['R', r],
    ['G', g],
    ['B', b]
  ];
}

/** The sample points' list: per point its number, colour and values in one
 * format (RGB, Lab or HSL, one click apart), and its luma; the tool that
 * places them. Part of the scopes panel. */
export default memo(function StudioSamplePoints() {
  const { t } = useTranslation();
  const path = useEditorStore((s) => s.selectedImage?.path);
  const points = useSamplePointsStore((s) => pointsOf(s, path));
  const samples = useSamplePointsStore((s) => s.samples);
  const placing = useSamplePointsStore((s) => s.placing);
  const blocked = useSamplePointsStore((s) => s.blocked);
  const selected = useSamplePointsStore((s) => (s.selected && s.selected.path === path ? s.selected.id : null));
  const refPath = useScopeReferenceStore((s) => s.path);
  const referencePoint = useScopeReferenceStore((s) => s.referencePoint);
  const placingReference = useScopeReferenceStore((s) => s.placingReference);
  const refReady = useScopeReferenceStore((s) => s.ready);
  const softProof = useEditorStore((s) => s.softProof);
  const softProofSpace = useEditorStore((s) => s.softProofSpace);
  const softProofWarning = useEditorStore((s) => s.softProofWarning);
  const temporaryPreview = useEditorStore((s) => hasTemporaryDevelopPreview(s));
  const scopesGeneration = useEditorStore((s) => s.scopesGeneration);
  const skinLineDegrees = useEditorStore((s) => s.waveform?.skinLineDegrees);
  const targetsKey = useEditorStore((s) => JSON.stringify(s.waveform?.vectorscopeTargets ?? []));
  const targets = useMemo(() => JSON.parse(targetsKey) as VectorscopeTarget[], [targetsKey]);
  const format = useSettingsStore((s) => sampleFormat(s.appSettings?.samplePointFormat));
  const unit = useSettingsStore((s) => (s.appSettings?.pointerReadoutUnit === 'percent' ? 'percent' : 'rgb255'));
  useSamplePointReadings(path, true);
  const onReferencePhoto = Boolean(path && refPath && path === refPath);
  const refFrameGeneration = onReferencePhoto && !temporaryPreview ? scopesGeneration : null;
  const prevSoftProof = useRef([softProof, softProofSpace, softProofWarning] as const);
  // Re-sample an on-reference point when the active scope colour/proof state
  // changes, or when returning to the reference photo's own settled Develop
  // frame (never during temporary preview overrides like Before or holding a
  // slider label, and never while dragging sliders on another photo).
  useEffect(() => {
    const proofChanged =
      prevSoftProof.current[0] !== softProof ||
      prevSoftProof.current[1] !== softProofSpace ||
      prevSoftProof.current[2] !== softProofWarning;
    prevSoftProof.current = [softProof, softProofSpace, softProofWarning];
    if (!referencePoint?.onReference || !refReady) return;
    if (onReferencePhoto && temporaryPreview) return;
    if (proofChanged || refFrameGeneration !== null) {
      useScopeReferenceStore.getState().refreshReferenceSample();
    }
  }, [
    referencePoint?.onReference,
    refReady,
    onReferencePhoto,
    temporaryPreview,
    softProof,
    softProofSpace,
    softProofWarning,
    refFrameGeneration
  ]);
  // Leaving the reference photo ends reference-point placement.
  useEffect(() => {
    if (placingReference && (!path || path !== refPath)) {
      useScopeReferenceStore.getState().setPlacingReference(false);
    }
  }, [placingReference, path, refPath]);
  // Hiding the scopes (and this list with them) ends placing: the photo
  // must not keep catching clicks for a tool whose controls are gone.
  useEffect(
    () => () => {
      useSamplePointsStore.getState().setPlacing(false);
      useScopeReferenceStore.getState().setPlacingReference(false);
    },
    []
  );
  const keepKeys = (event: ReactKeyboardEvent) => {
    // Space would otherwise reach the global zoom shortcut.
    if (event.key === ' ' || event.key === 'Enter') event.stopPropagation();
  };
  const chooseFormat = (next: SampleFormat) => {
    const { appSettings, handleSettingsChange } = useSettingsStore.getState();
    if (appSettings) void handleSettingsChange({ ...appSettings, samplePointFormat: next });
  };
  const labels: Record<SampleFormat, string> = {
    rgb: t('studio.samplePoints.rgb'),
    lab: t('studio.samplePoints.lab'),
    hsl: t('studio.samplePoints.hsl')
  };
  const hueLabels: Record<HueDirection, string> = {
    red: t('studio.samplePoints.hue.red'),
    orange: t('studio.samplePoints.hue.orange'),
    yellow: t('studio.samplePoints.hue.yellow'),
    green: t('studio.samplePoints.hue.green'),
    cyan: t('studio.samplePoints.hue.cyan'),
    blue: t('studio.samplePoints.hue.blue'),
    magenta: t('studio.samplePoints.hue.magenta')
  };
  const full = points.length >= MAX_SAMPLE_POINTS;
  const activePoint = points.length > 0 ? (points.find((p) => p.id === selected) ?? points[0]) : null;
  const activeSample = activePoint ? (samples[activePoint.id] ?? null) : null;
  const diff =
    referencePoint?.sample && activeSample ? sampleDifference(activeSample, referencePoint.sample, targets) : null;
  const skinDiff =
    !referencePoint && points.length === 1 && activeSample
      ? skinLineDistance(activeSample, skinLineDegrees ?? 123, targets)
      : null;
  const refValues = referencePoint?.sample ? sampleValues(referencePoint.sample, format, unit) : null;
  return (
    <section className="studio-sample-points" aria-label={t('studio.samplePoints.aria')}>
      <div className="studio-section-caption">
        <span>{t('studio.samplePoints.title')}</span>
        <span className="studio-scope-modes" role="group" aria-label={t('studio.samplePoints.format')}>
          {SAMPLE_FORMATS.map((f) => (
            <button
              key={f}
              type="button"
              className="studio-clipping-toggle"
              aria-pressed={format === f}
              onClick={() => chooseFormat(f)}
              onKeyDown={keepKeys}
            >
              {labels[f]}
            </button>
          ))}
        </span>
      </div>
      <div className="studio-sample-tools">
        <button
          type="button"
          className="studio-clipping-toggle"
          aria-pressed={placing}
          title={
            blocked
              ? t('studio.samplePoints.blockedTitle')
              : t('studio.samplePoints.placeTitle', { max: MAX_SAMPLE_POINTS })
          }
          disabled={!path || blocked}
          onClick={() => useSamplePointsStore.getState().setPlacing(!placing)}
          onKeyDown={keepKeys}
        >
          <Crosshair size={12} aria-hidden="true" />
          {t('studio.samplePoints.place')}
        </button>
        {onReferencePhoto && (
          <button
            type="button"
            className="studio-clipping-toggle"
            aria-pressed={placingReference}
            title={blocked ? t('studio.samplePoints.blockedTitle') : t('studio.samplePoints.placeReferenceTitle')}
            disabled={blocked}
            onClick={() => useScopeReferenceStore.getState().setPlacingReference(!placingReference)}
            onKeyDown={keepKeys}
          >
            <span aria-hidden="true">×</span>
            {t('studio.scopes.reference')}
          </button>
        )}
        <span className="studio-sample-count" aria-live="polite">
          {full
            ? t('studio.samplePoints.full', { max: MAX_SAMPLE_POINTS })
            : t('studio.samplePoints.count', { placed: points.length, max: MAX_SAMPLE_POINTS })}
        </span>
        <button
          type="button"
          className="studio-clipping-toggle"
          disabled={!path || points.length === 0}
          onClick={() => path && useSamplePointsStore.getState().clear(path)}
          onKeyDown={keepKeys}
        >
          {t('studio.samplePoints.clear')}
        </button>
      </div>
      {(points.length > 0 || referencePoint) && (
        <ol className="studio-sample-list">
          {referencePoint && (
            <li key="reference" data-reference-point="true" className="is-reference">
              <span className="studio-sample-number is-reference" title={t('studio.samplePoints.referencePointTitle')}>
                ×
              </span>
              <span
                className="studio-sample-swatch"
                aria-hidden="true"
                style={
                  referencePoint.sample
                    ? { background: `rgb(${referencePoint.sample.srgb.map((v) => Math.round(v)).join(' ')})` }
                    : undefined
                }
              />
              {refValues && referencePoint.sample ? (
                <>
                  {refValues.map(([letter, value]) => (
                    <span key={letter} className="studio-sample-value">
                      <small>{letter}</small>
                      {value}
                    </span>
                  ))}
                  <span className="studio-sample-value" title={t('studio.samplePoints.lumaTitle')}>
                    <small>{t('studio.samplePoints.luma')}</small>
                    {Math.round((referencePoint.sample.luma / 255) * 100)}
                  </span>
                </>
              ) : (
                <span className="studio-sample-value is-empty">{t('studio.samplePoints.noValue')}</span>
              )}
              <button
                type="button"
                className="studio-sample-remove"
                aria-label={t('studio.samplePoints.removeReference')}
                onClick={(event) => {
                  event.stopPropagation();
                  useScopeReferenceStore.getState().clearReferencePoint();
                }}
                onKeyDown={keepKeys}
              >
                <X size={11} aria-hidden="true" />
              </button>
            </li>
          )}
          {points.map((point) => {
            const sample = samples[point.id];
            const values = sample ? sampleValues(sample, format, unit) : null;
            return (
              <li
                key={point.id}
                data-point={point.id}
                className={selected === point.id ? 'is-selected' : undefined}
                onClick={() => path && useSamplePointsStore.getState().select(path, point.id)}
              >
                <span className="studio-sample-number">{point.id}</span>
                <span
                  className="studio-sample-swatch"
                  aria-hidden="true"
                  style={sample ? { background: `rgb(${sample.srgb.map((v) => Math.round(v)).join(' ')})` } : undefined}
                />
                {values ? (
                  <>
                    {values.map(([letter, value]) => (
                      <span key={letter} className="studio-sample-value">
                        <small>{letter}</small>
                        {value}
                      </span>
                    ))}
                    <span className="studio-sample-value" title={t('studio.samplePoints.lumaTitle')}>
                      <small>{t('studio.samplePoints.luma')}</small>
                      {Math.round((sample!.luma / 255) * 100)}
                    </span>
                  </>
                ) : (
                  <span className="studio-sample-value is-empty">{t('studio.samplePoints.noValue')}</span>
                )}
                {sample && path && (
                  <button
                    type="button"
                    className="studio-sample-remove studio-sample-pin"
                    aria-label={t('studio.samplePoints.pinReference', { number: point.id })}
                    title={t('studio.samplePoints.pinReferenceTitle')}
                    onClick={(event) => {
                      event.stopPropagation();
                      useScopeReferenceStore.getState().pinSampleAsReference(path, point.x, point.y, sample);
                    }}
                    onKeyDown={keepKeys}
                  >
                    <Pin size={10} aria-hidden="true" />
                  </button>
                )}
                <button
                  type="button"
                  className="studio-sample-remove"
                  aria-label={t('studio.samplePoints.remove', { number: point.id })}
                  onClick={(event) => {
                    event.stopPropagation();
                    if (path) useSamplePointsStore.getState().remove(path, point.id);
                  }}
                  onKeyDown={keepKeys}
                >
                  <X size={11} aria-hidden="true" />
                </button>
              </li>
            );
          })}
        </ol>
      )}
      {diff && activePoint && (
        <div className="studio-sample-diff" data-testid="sample-diff">
          <span className="studio-sample-diff-pair">{`${activePoint.id} \u2212 \u00d7`}</span>
          <span title={t('studio.samplePoints.deltaLumaTitle')}>
            <small>{`\u0394${t('studio.samplePoints.luma')}`}</small>
            {formatSigned(diff.deltaLuma)}
          </span>
          <span title={t('studio.samplePoints.deltaSatTitle')}>
            <small>{'\u0394S'}</small>
            {formatSigned(diff.deltaSaturation)}
          </span>
          <span className="studio-sample-diff-hue" title={t('studio.samplePoints.deltaHueTitle')}>
            <small>{'\u0394H'}</small>
            {diff.deltaHue !== null
              ? diff.direction
                ? t('studio.samplePoints.hueShift', {
                    degrees: `${formatSigned(diff.deltaHue)}°`,
                    colour: hueLabels[diff.direction]
                  })
                : `${formatSigned(diff.deltaHue)}°`
              : '—'}
          </span>
        </div>
      )}
      {skinDiff && (
        <div className="studio-sample-diff is-skin" data-testid="skin-line-diff">
          <span className="studio-sample-diff-pair">{t('studio.scopes.skin')}</span>
          <span className="studio-sample-diff-hue">
            {skinDiff.direction
              ? t('studio.samplePoints.hueShift', {
                  degrees: `${formatSigned(skinDiff.deltaDegrees)}°`,
                  colour: hueLabels[skinDiff.direction]
                })
              : `${formatSigned(skinDiff.deltaDegrees)}°`}
          </span>
        </div>
      )}
    </section>
  );
});
