import { useRef, useState } from 'react';
import { Pipette, Wand2 } from 'lucide-react';
import { notify } from '../../activity/notify';
import { useTranslation } from 'react-i18next';
import { useEditorStore } from '../../store/useEditorStore';
import { autoNegativePerFrame, useEditorActions } from '../../hooks/useEditorActions';
import { useLibraryStore } from '../../store/useLibraryStore';
import type { NegativeKind, NegativeSettings } from '../../utils/adjustments';
import {
  autoNegative,
  negativeAnalysisGeneration,
  sameAnalysisInputs,
  sameFilm,
  setFilmBasePicking
} from '../../utils/negative';
import AdjustmentControl from './AdjustmentControl';
import { ToolSliderOrder } from './ToolSliderOrder';

const CHANNELS = ['red', 'green', 'blue'] as const;

/** The film base as a swatch colour: its linear RGB scaled to its largest
 * channel, sRGB-encoded. */
export function baseSwatch([r, g, b]: [number, number, number]) {
  const top = Math.max(r, g, b, 1e-6);
  const encode = (v: number) => {
    const c = Math.max(0, Math.min(1, v / top));
    const s = c <= 0.0031308 ? 12.92 * c : 1.055 * Math.pow(c, 1 / 2.4) - 0.055;
    return Math.round(255 * s);
  };
  return `rgb(${encode(r)}, ${encode(g)}, ${encode(b)})`;
}

/**
 * The Negative tool: turns a scanned film negative into a positive at the
 * start of the pipeline (engine `negative.rs`), so white balance, tone and
 * curves work on the positive. Turning it on finds the film base on the
 * frame's border and the frame's highlight; the picker takes the base from
 * the unexposed film instead.
 */
export default function StudioNegative({
  disabled,
  onInteraction
}: {
  disabled: boolean;
  onInteraction(active: boolean): void;
}) {
  const { t } = useTranslation();
  const negative = useEditorStore((s) => s.adjustments.negative ?? null);
  const path = useEditorStore((s) => s.selectedImage?.path);
  const picking = useEditorStore((s) => s.filmBasePicking);
  const { setAdjustments } = useEditorActions();
  const [analysing, setAnalysing] = useState(false);
  const [levelling, setLevelling] = useState(false);
  const selected = useLibraryStore((s) => s.multiSelectedPaths);

  const runAutoPerFrame = async () => {
    setLevelling(true);
    try {
      const result = await autoNegativePerFrame(selected);
      const message = t('studio.develop.negative.autoPerFrameResult', result);
      if (result.skipped) notify.warn(message);
      else notify.info(message);
    } finally {
      setLevelling(false);
    }
  };

  const update = (patch: Partial<NegativeSettings>) =>
    setAdjustments((prev) => (prev.negative ? { ...prev, negative: { ...prev.negative, ...patch } } : prev));

  // Only the latest analysis lands, and only its film base and highlight:
  // controls moved meanwhile keep their values, a reset tool stays reset.
  const autoRequest = useRef(0);
  const runAuto = async (type?: NegativeKind) => {
    if (!path) return;
    const request = ++autoRequest.current;
    const generation = negativeAnalysisGeneration();
    const started = useEditorStore.getState().adjustments;
    const hadTool = !!started.negative;
    const stillCurrent = () =>
      request === autoRequest.current &&
      generation === negativeAnalysisGeneration() &&
      useEditorStore.getState().selectedImage?.path === path;
    setAnalysing(true);
    try {
      const next = await autoNegative(path, started, type);
      if (!stillCurrent()) return;
      if (!next) {
        const current = useEditorStore.getState().adjustments;
        if (
          current === started ||
          (sameAnalysisInputs(current, started) && sameFilm(current.negative, started.negative))
        ) {
          notify.warn(t('studio.develop.negative.noAnalysis'));
        }
        return;
      }
      setAdjustments((prev) => {
        // A first conversion lands only on the recipe it was asked for: a
        // reset or any other change meanwhile keeps the recipe as it is.
        if (!hadTool) return prev === started ? { ...prev, negative: next } : prev;
        // Then only while the photo is framed as analysed and nothing else
        // (a preset, a snapshot, the picker) set a film base meanwhile; the
        // print controls moved meanwhile keep their values.
        if (!prev.negative || !sameAnalysisInputs(prev, started) || !sameFilm(prev.negative, started.negative)) {
          return prev;
        }
        return { ...prev, negative: { ...prev.negative, base: next.base, highlight: next.highlight } };
      });
    } catch (error) {
      if (stillCurrent()) notify.error(t('studio.develop.negative.analyzeFailed', { error: String(error) }));
    } finally {
      if (request === autoRequest.current) setAnalysing(false);
    }
  };

  const analysisStatus = analysing && (
    <p className="studio-metadata-note" role="status">
      {t('studio.develop.negative.analysing')}
    </p>
  );

  if (!negative) {
    return (
      <>
        <div className="studio-inline">
          <span>{t('studio.develop.negative.off')}</span>
          <button disabled={disabled || analysing || !path} onClick={() => void runAuto('color')}>
            {t('studio.develop.negative.convertColor')}
          </button>
          <button disabled={disabled || analysing || !path} onClick={() => void runAuto('bw')}>
            {t('studio.develop.negative.convertBw')}
          </button>
        </div>
        {analysisStatus}
      </>
    );
  }

  const balanceLabel = {
    red: t('studio.develop.negative.balanceRed'),
    green: t('studio.develop.negative.balanceGreen'),
    blue: t('studio.develop.negative.balanceBlue')
  };
  return (
    <ToolSliderOrder>
      <label className="studio-inline">
        <span>{t('studio.develop.negative.type')}</span>
        <select
          aria-label={t('studio.develop.negative.type')}
          value={negative.type}
          disabled={disabled}
          onChange={(e) => update({ type: e.target.value as NegativeKind })}
        >
          <option value="color">{t('studio.develop.negative.color')}</option>
          <option value="bw">{t('studio.develop.negative.bw')}</option>
        </select>
      </label>
      <div className="studio-inline">
        <span>{t('studio.develop.negative.filmBase')}</span>
        <span
          className="studio-swatch"
          role="img"
          aria-label={t('studio.develop.negative.filmBase')}
          style={{
            background: baseSwatch(negative.base),
            display: 'inline-block',
            width: 18,
            height: 14,
            borderRadius: 2
          }}
        />
        <button
          aria-label={t('studio.develop.negative.pickBase')}
          title={t('studio.develop.negative.pickBase')}
          aria-pressed={picking}
          disabled={disabled}
          onClick={() => setFilmBasePicking(!picking)}
        >
          <Pipette size={15} />
        </button>
        <button
          aria-label={t('studio.develop.negative.auto')}
          title={t('studio.develop.negative.autoHint')}
          disabled={disabled || analysing || levelling}
          onClick={() => void runAuto()}
        >
          <Wand2 size={15} />
        </button>
      </div>
      {selected.length > 1 && (
        <button
          className="studio-inline"
          disabled={disabled || analysing || levelling}
          onClick={() => void runAutoPerFrame()}
        >
          {t(levelling ? 'studio.develop.negative.autoPerFrameRunning' : 'studio.develop.negative.autoPerFrame')}
        </button>
      )}
      {analysisStatus}
      <AdjustmentControl
        key="exposure"
        label={t('studio.develop.negative.printExposure')}
        value={negative.exposure}
        min={-3}
        max={3}
        step={0.01}
        defaultValue={0}
        disabled={disabled}
        onChange={(exposure) => update({ exposure })}
        onInteraction={onInteraction}
      />
      <AdjustmentControl
        key="grade"
        label={t('studio.develop.negative.printGrade')}
        value={negative.grade}
        min={-100}
        max={100}
        step={1}
        defaultValue={0}
        disabled={disabled}
        onChange={(grade) => update({ grade })}
        onInteraction={onInteraction}
      />
      <ToolSliderOrder group="densityBalance">
        <div className="studio-subheading">{t('studio.develop.negative.densityBalance')}</div>
        {CHANNELS.map((channel, index) => (
          <AdjustmentControl
            key={channel}
            label={balanceLabel[channel]}
            value={negative.balance[index]}
            min={-100}
            max={100}
            step={1}
            defaultValue={0}
            disabled={disabled}
            onChange={(value) =>
              setAdjustments((prev) => {
                if (!prev.negative) return prev;
                const balance = [...prev.negative.balance] as [number, number, number];
                balance[index] = value;
                return { ...prev, negative: { ...prev.negative, balance } };
              })
            }
            onInteraction={onInteraction}
          />
        ))}
      </ToolSliderOrder>
    </ToolSliderOrder>
  );
}
