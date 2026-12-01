import { memo, useEffect, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import { Crosshair, X } from 'lucide-react';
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
import type { ScopeSample } from '../../utils/scopeSamples';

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
  const format = useSettingsStore((s) => sampleFormat(s.appSettings?.samplePointFormat));
  const unit = useSettingsStore((s) => (s.appSettings?.pointerReadoutUnit === 'percent' ? 'percent' : 'rgb255'));
  useSamplePointReadings(path, true);
  // Hiding the scopes (and this list with them) ends placing: the photo
  // must not keep catching clicks for a tool whose controls are gone.
  useEffect(() => () => useSamplePointsStore.getState().setPlacing(false), []);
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
  const full = points.length >= MAX_SAMPLE_POINTS;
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
      {points.length > 0 && (
        <ol className="studio-sample-list">
          {points.map((point) => {
            const sample = samples[point.id];
            const values = sample ? sampleValues(sample, format, unit) : null;
            return (
              <li key={point.id} data-point={point.id} className={selected === point.id ? 'is-selected' : undefined}>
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
    </section>
  );
});
