import { EyeToggle } from './EyeToggle';
import { platformLabel } from '../../utils/platformLabels';
import { cropResetValues } from '../../utils/cameraCrop';
import { useToolBeforeHold } from '../../hooks/useToolBeforeHold';
import { memo, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useShallow } from 'zustand/react/shallow';
import { useTranslation } from 'react-i18next';
import {
  ChevronDown,
  RotateCcw,
  Pipette,
  SlidersHorizontal,
  Palette,
  Focus,
  Crop,
  Layers,
  Eye,
  Sparkles,
  GripVertical,
  Ellipsis,
  Crosshair,
  ScanFace
} from 'lucide-react';
import { debouncedSetHistory, panelsShowReady, useEditorStore } from '../../store/useEditorStore';
import { sharpenViewFor } from '../../utils/sharpenView';
import { clippingViewFor } from '../../utils/clippingView';
import { layersInToneVersion, toneSliderIn, toneVersionAfterReset } from '../../utils/pastedVersions';
import { storedSliderValue, withAiDenoiseQualityOnTurnOn, withXTransAiDenoiseVersion } from '../../utils/aiDenoise';
import { useRawSensorKind } from '../../hooks/useRawSensorKind';
import { useAiDenoiseDefaultQuality } from '../../hooks/useAiDenoiseDefaultQuality';
import { useAiDenoiseFullMemory } from '../../hooks/useAiDenoiseFullMemory';
import { useAiDenoiseFullOnCpu } from '../../hooks/useAiDenoiseFullOnCpu';
import type { AiDenoiseQuality } from '../ui/AppProperties';
import { useUIStore } from '../../store/useUIStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useEditorActions } from '../../hooks/useEditorActions';
import { useDragSend } from '../../hooks/useDragSend';
import { openMaskingTools } from '../../hooks/useAiMasking';
import { useSliderDraft } from '../../utils/sliderDraft';
import {
  INITIAL_ADJUSTMENTS,
  initialAdjustmentsFor,
  BRIGHTNESS_CONTROL,
  MAX_CURVE_POINTS,
  INITIAL_REGION_CURVE,
  LONG_CURVE_VERSION,
  editedCurvesVersion,
  type Adjustments,
  type Coord,
  type Curves,
  type GrainStructure,
  GRAIN_KEYS,
  effectiveGrainStructure,
  isFilmGrain,
  withNewGrainStructure,
  layersUseDehaze,
  layersUseStructure,
  layersUseWhiteBalance,
  layersUseGrading,
  layersUseMixer,
  layersUseVibrance,
  LUT_VERSION,
  type RegionCurve
} from '../../utils/adjustments';
import { withDevelopDefaults } from '../../utils/developDefaults';
import { resetToolToUserDefaults, useOpenPhotoCamera } from '../../hooks/developDefaultsActions';
import { toolDefaultItems } from './developDefaultsMenus';
import { Panel, type AppSettings, type MaskDisplay } from '../ui/AppProperties';
import {
  DEFAULT_MASK_OPACITY,
  MASK_COLOR_PRESETS,
  MASK_DISPLAY_OPTIONS,
  chooseMaskDisplay,
  maskColorOf,
  maskDisplayOf,
  maskOpacityOf
} from '../../utils/maskDisplay';
import { EXPOSURE_KEYS, HSL_TRAVEL_PT } from './sliderFeel';
import { SLIDER_KEYS } from './sliderKeys';
import { useKelvinTarget } from './useKelvinTarget';
import AdjustmentControl from './AdjustmentControl';
import StudioProfileBrowser from './StudioProfileBrowser';
import StudioWhiteBalance from './StudioWhiteBalance';
import type { CurveChannel, TatTarget } from '../../utils/targetedAdjustment';
import { pointCurveValue, renderedLuminancePoints, renderedPoints } from '../../utils/pointCurve';
import StudioHistogram, { displayHistogramBins } from './StudioHistogram';
import { useEditorStoreDom } from '../../hooks/useEditorStoreDom';
import StudioScopes from './StudioScopes';
import StudioSamplePoints from './StudioSamplePoints';
import { PerfProfiler } from '../../hooks/usePerformanceDiagnostics';
import StudioLayers, { NewLayerButton } from './StudioLayers';
import StudioLut from './StudioLut';
import StudioNegative from './StudioNegative';
import { cancelNegativeAnalysis } from '../../utils/negative';
import StudioRelight from './StudioRelight';
import { setRelightPanelOpen } from '../../store/useRelightStore';
import StudioCropControls from './StudioCropControls';
import StudioPresets from './StudioPresets';
import StudioLensCorrection from './StudioLensCorrection';
import StudioUpright from './StudioUpright';
import StudioFaceRetouch from './StudioFaceRetouch';
import { StudioSpotPanel, resetSpotSettings } from './StudioSpotControls';
import StudioToolCopy, { type ToolParams } from './StudioToolCopy';
import StudioToolPresets from './StudioToolPresets';
import { PRESET_TOOLS } from './toolPresets';
import { resetGroup } from './groupReset';
import {
  restoreDevelopOrder,
  ToolColumn,
  useToolArrangement,
  useToolMenu,
  useToolOpen,
  useToolOpenOnly
} from './toolLayout';
import { ToolOrderButtons } from './ToolOrderButtons';
import { hasToolSliderOrder, ToolSliderContent, ToolSliderOrder, ToolSliderScope } from './ToolSliderOrder';
import StudioHistory from './StudioHistory';
import StudioSnapshots from './StudioSnapshots';
import { StudioBlackAndWhite, StudioCalibration, StudioColorGrading } from './StudioColorTools';
import { RegionCurveControls, StudioDefringe } from './StudioToneTools';
import { StudioLevels } from './StudioLevels';
import StudioColorEditor from './StudioColorEditor';
import { isNeutralRegionCurve, regionCurveValue } from '../../utils/regionCurve';
import { curvePointerPosition } from '../../utils/curvePointer';
import { selectOnFocus } from '../../utils/selectOnFocus';
import { copyCurve, copiedCurve } from '../../utils/curveClipboard';
import { useContextMenu } from '../../context/ContextMenuContext';

export function ToolGroup({
  title,
  label,
  children,
  open = true,
  onReset,
  before = true,
  copy,
  toggle,
  actions,
  onOpenChange,
  onUserOpen,
  expand
}: {
  /** Stable id of the tool (remembered open state and order, copy/apply,
   * `data-tool-title`); never translated. */
  title: string;
  onOpenChange?: (open: boolean) => void;
  /** The user unfolded the group (its header), not a remembered or
   * programmatic open. */
  onUserOpen?: () => void;
  /** The shown, translated name; `title` when absent. */
  label?: string;
  children: ReactNode;
  /** Extra header buttons (before reset). */
  actions?: ReactNode;
  open?: boolean;
  onReset?: () => void;
  /** Holding the reset (⌥ + press, or a long press) shows the photograph
   * without this tool (`useToolBeforeHold`); false for tools whose reset is
   * no look (settings, framing). */
  before?: boolean;
  /** Parameters for Capture One's per-tool copy/apply (photo only); tools
   * in `PRESET_TOOLS` also get a preset menu for them. */
  copy?: ToolParams;
  /** Lightroom's eye: the tool's effect on or off without losing values. */
  toggle?: { enabled: boolean; onToggle(): void };
  /** Opens the group (remembered) when it turns true: its cursor tool was
   * chosen from the keyboard or the tool bar. */
  expand?: boolean;
}) {
  const { t } = useTranslation();
  const name = label ?? title;
  const { arranging, section, develop: developColumn } = useToolArrangement();
  const [arrangeOpen, setArrangeOpen] = useState(title === 'Exposure');
  const [isOpen, setOpen] = useToolOpen(title, open);
  useEffect(() => {
    if (expand && !isOpen) setOpen(true);
    // Only the change of `expand` opens it: the user may close it again.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [expand]);
  useEffect(() => {
    onOpenChange?.(isOpen && !arranging);
    return () => onOpenChange?.(false);
  }, [arranging, isOpen, onOpenChange]);
  const menu = useToolMenu();
  const openOnly = useToolOpenOnly();
  // The photo's tools reset to the user's develop defaults for it.
  const resetToDefaults =
    onReset && copy
      ? () => {
          onReset();
          resetToolToUserDefaults(copy.map(([key]) => key));
        }
      : onReset;
  const resetNamed = resetToDefaults ? () => resetGroup(resetToDefaults, name) : undefined;
  const hold = useToolBeforeHold(name, before ? onReset : undefined, resetNamed);
  const showMenu = (e: React.MouseEvent | React.KeyboardEvent) =>
    menu?.(e, resetNamed, copy ? toolDefaultItems(name, copy) : undefined);
  if (arranging && section) {
    const hasSliders = hasToolSliderOrder(children);
    return (
      <section className="studio-arrange-section" aria-label={name}>
        <div className="studio-arrange-row">
          {hasSliders ? (
            <button
              type="button"
              className="studio-arrange-expand"
              aria-expanded={arrangeOpen}
              onClick={() => setArrangeOpen(!arrangeOpen)}
            >
              <ChevronDown size={14} />
              {name}
            </button>
          ) : (
            <span>{name}</span>
          )}
          <ToolOrderButtons {...section} label={name} />
        </div>
        {hasSliders && arrangeOpen && (
          <ToolSliderScope.Provider value={title}>
            <ToolSliderOrder>{children}</ToolSliderOrder>
          </ToolSliderScope.Provider>
        )}
      </section>
    );
  }
  return (
    <details
      className={`studio-tool-group ${toggle && !toggle.enabled ? 'is-off' : ''}`}
      open={isOpen}
      data-tool-title={title}
      onToggle={(e) => {
        // Native toggles (header clicks) are remembered for this column.
        if (e.currentTarget.open !== isOpen) {
          setOpen(e.currentTarget.open);
          if (e.currentTarget.open) onUserOpen?.();
        }
      }}
    >
      <summary
        aria-keyshortcuts={openOnly ? 'Alt+Enter Shift+F10' : undefined}
        onContextMenu={showMenu}
        onKeyDown={(e) => {
          if (e.target !== e.currentTarget) return;
          if (e.key === 'ContextMenu' || (e.shiftKey && e.key === 'F10')) showMenu(e);
          if (e.altKey && (e.key === 'Enter' || e.key === ' ') && openOnly) {
            e.preventDefault();
            openOnly(title);
          }
        }}
        onClick={(e) => {
          if (!e.altKey || !openOnly || e.defaultPrevented || (e.target as Element).closest('button')) return;
          e.preventDefault();
          openOnly(title);
        }}
      >
        {toggle && (
          <EyeToggle
            on={toggle.enabled}
            className="studio-tool-eye"
            title={
              toggle.enabled
                ? t('studio.develop.toolGroup.turnOff', { tool: name })
                : t('studio.develop.toolGroup.turnOn', { tool: name })
            }
            aria-label={t('studio.develop.toolGroup.isOn', { tool: name })}
            aria-pressed={toggle.enabled}
            onClick={(e) => {
              e.preventDefault();
              toggle.onToggle();
            }}
          />
        )}
        {menu && !arranging && !developColumn && (
          // Tools in a column move by dragging their header.
          <GripVertical className="studio-tool-grip" size={11} aria-hidden />
        )}
        <ChevronDown size={12} />
        <span className="studio-tool-name" title={openOnly ? t('studio.develop.toolGroup.openOnlyHint') : undefined}>
          {name}
        </span>
        {copy && PRESET_TOOLS.has(title) && <StudioToolPresets tool={title} label={name} params={copy} />}
        {copy && <StudioToolCopy tool={title} label={name} params={copy} />}
        {actions}
        {onReset && (
          <button
            type="button"
            className="studio-tool-reset"
            title={
              before
                ? t('studio.develop.toolGroup.resetOrHold', { tool: name })
                : t('studio.develop.toolGroup.reset', { tool: name })
            }
            aria-label={t('studio.develop.toolGroup.reset', { tool: name })}
            {...(before
              ? hold
              : {
                  onClick: (e: React.MouseEvent) => {
                    e.preventDefault();
                    resetNamed?.();
                  }
                })}
          >
            <RotateCcw size={12} />
          </button>
        )}
      </summary>
      <div className="studio-tool-body">
        <PerfProfiler id={`tool:${title}`}>
          <ToolSliderScope.Provider value={developColumn ? title : null}>
            <ToolSliderOrder>{children}</ToolSliderOrder>
          </ToolSliderScope.Provider>
        </PerfProfiler>
      </div>
    </details>
  );
}

/** The region curve under the luma curve; a region slider's drag draws it
 * at every move (from the drag's draft), re-rendering only this line; a
 * point drag does not re-render it. */
const RegionCurveLine = memo(function RegionCurveLine({ region }: { region: RegionCurve }) {
  const path = useEditorStore((s) => s.selectedImage?.path);
  const dragged = useSliderDraft(path, (adjustments) => adjustments.regionCurve as RegionCurve | undefined);
  const shown = dragged ? { ...INITIAL_REGION_CURVE, ...dragged } : region;
  if (isNeutralRegionCurve(shown)) return null;
  return (
    <polyline
      points={Array.from({ length: 65 }, (_, i) => {
        const x = i / 64;
        return `${x * 255},${255 - regionCurveValue(shown, x) * 255}`;
      }).join(' ')}
      fill="none"
      className="curve-region"
    />
  );
});

/** The region curve's split points (percent of the input) and their ranges,
 * as the sliders they replace had them. */
type SplitKey = 'shadowSplit' | 'midtoneSplit' | 'highlightSplit';
const SPLIT_KEYS: SplitKey[] = ['shadowSplit', 'midtoneSplit', 'highlightSplit'];
const SPLIT_RANGES: Record<SplitKey, [number, number]> = {
  shadowSplit: [5, 45],
  midtoneSplit: [25, 75],
  highlightSplit: [55, 95]
};
const SPLIT_LABELS = {
  shadowSplit: 'studio.tone.regionCurve.aria.shadowSplit',
  midtoneSplit: 'studio.tone.regionCurve.aria.midtoneSplit',
  highlightSplit: 'studio.tone.regionCurve.aria.highlightSplit'
} as const;
/** Height of the split handles' strip under the plot, in curve units. */
const SPLIT_STRIP = 16;
/** Grab radius in screen pixels, independent of the plot size. */
const CURVE_GRAB_PX = 12;
/** A neutral curve: its two endpoints, as `getDefaultCurves` gives them. */
const neutralCurve = (): Coord[] => [
  { x: 0, y: 0 },
  { x: 255, y: 255 }
];
/** Whether `points` is already the neutral curve: a reset would change
 * nothing, and writing the curves anyway advances their version (G53). */
const isNeutralCurve = (points: Coord[]): boolean =>
  points.length === 2 && points[0].x === 0 && points[0].y === 0 && points[1].x === 255 && points[1].y === 255;
const CURVE_ARROW_KEYS = ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'];

const selectHistogram = (s: ReturnType<typeof useEditorStore.getState>) => s.histogram;

const RGB_CHANNELS = ['red', 'green', 'blue'] as const;

const histogramChannel = (channel: string) => RGB_CHANNELS.find((c) => c === channel) ?? 'luma';

/** A filled outline of `values` in the 255 × 240 plot, square-root scale
 * against `max`. */
function histogramOutline(values: number[], max: number): string {
  const last = Math.max(1, values.length - 1);
  return `M0 255 ${values
    .map((v, i) => `L${((i * 255) / last).toFixed(2)} ${(255 - Math.sqrt(Math.max(0, v) / max) * 240).toFixed(2)}`)
    .join(' ')} L255 255 Z`;
}

/** The photo's histogram behind the curve. `fill` is the shown channel's
 * (the Luminance curve shows the luminance one); the RGB curve shows the
 * luminance fill with the red, green and blue channels as `lines` over it,
 * as Capture One does. The scopes put every channel on one scale
 * (scopes.rs), so their heights compare. Nulls where a channel is missing. */
export function curveHistogramPaths(
  histogram: unknown,
  channel: string
): { fill: string | null; lines: (string | null)[] } {
  const data = histogram as Record<string, unknown> | null;
  const fill = data ? displayHistogramBins(data, histogramChannel(channel)) : [];
  const lines = data && channel === 'luma' ? RGB_CHANNELS.map((c) => displayHistogramBins(data, c)) : [];
  // The scopes' scale as it comes (bins up to 1), as the histogram draws it.
  const max = Math.max(1, ...fill, ...lines.flat());
  const outline = (values: number[]) => (values.length ? histogramOutline(values, max) : null);
  return { fill: outline(fill), lines: RGB_CHANNELS.map((_, i) => outline(lines[i] ?? [])) };
}

/** The photo's histogram behind the curve (both reference editors), drawn
 * from the store without rendering the curve: scope updates arrive ten
 * times a second during drags (useEditorStoreDom). */
const CurveHistogram = memo(function CurveHistogram({ channel }: { channel: string }) {
  const fill = useRef<SVGPathElement>(null);
  const lines = useRef<(SVGPathElement | null)[]>([]);
  const draw = (path: SVGPathElement | null | undefined, d: string | null) => {
    if (d) path?.setAttribute('d', d);
    else path?.removeAttribute('d');
  };
  useEditorStoreDom(
    selectHistogram,
    (histogram) => {
      const paths = curveHistogramPaths(histogram, channel);
      draw(fill.current, paths.fill);
      paths.lines.forEach((d, i) => draw(lines.current[i], d));
    },
    [channel]
  );
  return (
    <>
      <path ref={fill} className="curve-histogram" data-channel={channel === 'luminance' ? 'luma' : channel} />
      {channel === 'luma' &&
        RGB_CHANNELS.map((c, i) => (
          <path
            key={c}
            ref={(el) => {
              lines.current[i] = el;
            }}
            className="curve-histogram-line"
            data-channel={c}
          />
        ))}
    </>
  );
});

function CurveHoverReadout({ channel, input, output }: { channel: CurveChannel; input: number; output: number }) {
  const { t, i18n } = useTranslation();
  const level = useEditorStore((s) => {
    const bins = displayHistogramBins(s.histogram, histogramChannel(channel));
    return bins[Math.round((input * (bins.length - 1)) / 255)];
  });
  return (
    <>
      <span title={`${t('studio.develop.curve.input')} → ${t('studio.develop.curve.output')}`}>
        {input} → {output}
      </span>
      {level !== undefined && (
        <span>
          {t('studio.histogram.title')}{' '}
          {new Intl.NumberFormat(i18n.resolvedLanguage, { style: 'percent', maximumFractionDigits: 1 }).format(level)}
        </span>
      )}
    </>
  );
}

export function PointCurve({
  curves,
  region,
  onChange,
  disabled,
  onInteraction,
  wholeCurves = false,
  allowLongPaste = false,
  targeted = false,
  onRegionChange
}: {
  curves: Curves;
  /** Lightroom's region curve, drawn under the luma curve when set. */
  region?: RegionCurve;
  /** With `region`: its three split points as handles under the RGB curve. */
  onRegionChange?(region: RegionCurve): void;
  onChange(curves: Curves): void;
  disabled: boolean;
  onInteraction(active: boolean): void;
  /** Curves beyond 16 points render whole (the photo's curves at version 2). */
  wholeCurves?: boolean;
  /** A global curve edit can render imported points beyond the layer limit. */
  allowLongPaste?: boolean;
  /** The targeted curve acts on these curves: its input level under the
   * pointer is marked. */
  targeted?: boolean;
}) {
  const { t } = useTranslation();
  // The curve's own context menu: the two resets, copy and paste (G53).
  const { showContextMenu } = useContextMenu();
  // The channel is the store's: the targeted curve moves the one shown.
  const channel = useEditorStore((s) => s.curveChannel);
  // The marked input was the previous channel's: the next hover marks anew.
  const setChannel = (curveChannel: CurveChannel) =>
    useEditorStore.getState().setEditor({ curveChannel, tatCurveMarker: null });
  const marker = useEditorStore((s) => (targeted && s.tatTarget === 'curve' ? s.tatCurveMarker : null));
  const [selected, setSelected] = useState<number | null>(null);
  const [hoverInput, setHoverInput] = useState<number | null>(null);
  const [nudgeAnnouncement, setNudgeAnnouncement] = useState('');
  // A drag draws its points as they move, like a slider its knob; the
  // store gets them at the slider cadence and commits every
  // COMMIT_INTERVAL_MS (sliderDraft.ts), too seldom to draw from.
  const [dragged, setDragged] = useState<Coord[] | null>(null);
  // The split point being dragged, and the one whose exact value is typed.
  const [splitDrag, setSplitDrag] = useState<SplitKey | null>(null);
  // Its value while it moves: the handle draws from this, not from the
  // committed draft that lags up to COMMIT_INTERVAL_MS behind.
  const [splitLive, setSplitLive] = useState<number | null>(null);
  // A split drag still running when the curve unmounts (another photo or tool)
  // must give the interaction back.
  const splitLastValue = useRef<number | null>(null);
  const interactionRef = useRef(onInteraction);
  interactionRef.current = onInteraction;
  useEffect(
    () => () => {
      if (splitLastValue.current !== null) {
        splitLastValue.current = null;
        interactionRef.current(false);
      }
    },
    []
  );
  const endSplit = () => {
    if (splitLastValue.current === null) return;
    splitLastValue.current = null;
    setSplitDrag(null);
    setSplitLive(null);
    onInteraction(false);
  };
  const [splitEdit, setSplitEdit] = useState<SplitKey | null>(null);
  // Curves without a Luminance curve start it neutral.
  const points = dragged ?? curves[channel] ?? neutralCurve();
  const latest = useRef(points);
  latest.current = points;
  const send = useDragSend((next: Coord[]) => onChange({ ...curves, [channel]: next }));
  const svgRef = useRef<SVGSVGElement>(null);
  const dragging = useRef(false);
  const dragPointer = useRef<Coord | null>(null);
  const dragTarget = useRef<Coord | null>(null);
  const interaction = useRef(onInteraction);
  interaction.current = onInteraction;
  useEffect(() => {
    const svg = svgRef.current;
    const endKeyboardGroup = () => {
      if (svg) debouncedSetHistory.endGroup(svg);
    };
    window.addEventListener('blur', endKeyboardGroup);
    return () => {
      window.removeEventListener('blur', endKeyboardGroup);
      endKeyboardGroup();
      send.flush();
      if (dragging.current) interaction.current(false);
    };
  }, [send]);
  const end = () => {
    send.flush();
    if (dragging.current) interaction.current(false);
    dragging.current = false;
    setDragged(null);
  };
  const rendered = useMemo(
    () => (channel === 'luminance' ? renderedLuminancePoints(points) : renderedPoints(points, wholeCurves)),
    [channel, points, wholeCurves]
  );
  const drawn = useMemo(
    () =>
      Array.from({ length: 129 }, (_, i) => {
        const x = i * (255 / 128);
        return `${x},${255 - pointCurveValue(rendered, x)}`;
      }).join(' '),
    [rendered]
  );
  const splits = channel === 'luma' && region && onRegionChange ? region : null;
  const hoverOutput = hoverInput === null ? null : Math.round(pointCurveValue(rendered, hoverInput));
  const setSplit = (key: SplitKey, value: number) => {
    if (!region || !onRegionChange) return;
    const [min, max] = SPLIT_RANGES[key];
    const next = Math.max(min, Math.min(max, Math.round(value)));
    const previous = splitDrag === key ? splitLastValue.current : null;
    if (next === (previous ?? region[key])) return;
    if (previous !== null) {
      // The pointer can return to the committed value while the draft differs.
      splitLastValue.current = next;
      setSplitLive(next);
    }
    onRegionChange({ ...region, [key]: next });
  };
  const position = (event: React.PointerEvent<SVGSVGElement>) => {
    const matrix = event.currentTarget.getScreenCTM();
    return matrix ? curvePointerPosition(event.clientX, event.clientY, matrix.inverse()) : null;
  };
  /** A curve edit of its own as one history step: an edit settling under the
   * debounce (a slider, another point) is its own step before it. */
  const commitCurves = (next: Curves) => {
    debouncedSetHistory.flush();
    onChange(next);
    debouncedSetHistory.flush();
  };
  const keyboardChange = (next: Coord[]) => commitCurves({ ...curves, [channel]: next });
  /** The curve's context menu at (x, y) (G53): a channel or every channel
   * back to neutral, and the clipboard for a curve between the channels (or
   * photographs, as a copy of the settings is). Its edits are one history
   * step of their own (`commitCurves`). */
  const curveMenuAt = (x: number, y: number, focusFirst = false) => {
    const pasted = copiedCurve();
    const tooManyPoints = pasted && pasted.length > MAX_CURVE_POINTS && (!allowLongPaste || channel === 'luminance');
    /** The point that had the focus goes with the reset: the curve's first
     * point takes it, so the arrow keys keep editing (a menu opened from the
     * keyboard). */
    const keepFocus = () => {
      if (focusFirst) focusPoint(0);
    };
    showContextMenu(
      x,
      y,
      [
        {
          label: t('studio.develop.curve.menu.resetChannel'),
          onClick: () => {
            // Nothing to reset: the recipe stays as it is. (A reset would
            // write the curves, which advances their version: a legacy edit's
            // long RGB curve would then render whole and the photo change.)
            if (isNeutralCurve(points)) return;
            setSelected(null);
            keyboardChange(neutralCurve());
            keepFocus();
          }
        },
        {
          label: t('studio.develop.curve.menu.resetAll'),
          onClick: () => {
            const next = { ...curves };
            let changed = false;
            for (const key of ['luma', 'luminance', 'red', 'green', 'blue'] as const) {
              if (next[key] && !isNeutralCurve(next[key])) {
                next[key] = neutralCurve();
                changed = true;
              }
            }
            if (!changed) return;
            setSelected(null);
            commitCurves(next);
            keepFocus();
          }
        },
        { label: t('studio.develop.curve.menu.copy'), onClick: () => copyCurve(points) },
        {
          label: t('studio.develop.curve.menu.paste'),
          disabled: !pasted || Boolean(tooManyPoints),
          title: tooManyPoints ? t('studio.develop.curve.maxPoints', { max: MAX_CURVE_POINTS }) : undefined,
          onClick: () => {
            if (pasted && !tooManyPoints) keyboardChange(pasted);
          }
        }
      ],
      // Opened from the keyboard, its first row takes the focus (the menu's
      // keys act on the row that has it).
      { focusFirst }
    );
  };
  /** The same menu on a right-click, and on the keyboard's menu key (as the
   * tool headers take it: ContextMenu or ⇧F10). */
  const curveMenu = (event: React.MouseEvent) => {
    event.preventDefault();
    if (disabled) return;
    curveMenuAt(event.clientX, event.clientY);
  };
  const focusPoint = (index: number) => {
    requestAnimationFrame(() => svgRef.current?.querySelector<SVGElement>(`[data-curve-point="${index}"]`)?.focus());
  };
  return (
    <div className="studio-curve">
      <div className="studio-segments" aria-label={t('studio.develop.curve.channel')}>
        {(
          [
            ['luma', t('adjustments.curves.channels.luma')],
            ['luminance', t('adjustments.curves.channels.luminance')],
            ['red', 'R'],
            ['green', 'G'],
            ['blue', 'B']
          ] as const
        ).map(([key, label]) => (
          <button
            key={key}
            aria-pressed={channel === key}
            onClick={() => {
              if (key !== channel && svgRef.current) debouncedSetHistory.endGroup(svgRef.current);
              setChannel(key);
              setSelected(null);
              setNudgeAnnouncement('');
            }}
          >
            {label}
          </button>
        ))}
      </div>
      <svg
        onContextMenu={curveMenu}
        onKeyDown={(e) => {
          // The menu key of Windows and KDE menus, as the tool headers take
          // it (⇧F10 or the ContextMenu key with a point focused).
          if (e.key !== 'ContextMenu' && !(e.shiftKey && e.key === 'F10')) return;
          e.preventDefault();
          if (disabled) return;
          const rect = e.currentTarget.getBoundingClientRect();
          curveMenuAt(rect.left, rect.bottom, true);
        }}
        ref={svgRef}
        viewBox={splits ? `0 0 255 ${255 + SPLIT_STRIP}` : '0 0 255 255'}
        role="group"
        aria-label={t('studio.develop.curve.aria', {
          channel: t(`studio.develop.curve.ariaChannels.${channel}`)
        })}
        onKeyUp={(e) => {
          if (CURVE_ARROW_KEYS.includes(e.key) && e.target instanceof Element) {
            debouncedSetHistory.releaseGroup(e.target);
          }
        }}
        onPointerDown={(e) => {
          if (disabled || e.button !== 0) return;
          // The split strip under the plot adds no curve points.
          if ((e.target as Element).closest?.('.curve-split, .curve-split-track')) return;
          // A drag of its own: no text selection, whose autoscroll moved the
          // tool column under a drag that left its visible part, and no
          // native focus that scrolls a half-hidden point into view.
          e.preventDefault();
          const p = position(e);
          if (!p) return;
          // A point is grabbed within the same screen distance at any plot
          // size: a larger plot places points more finely.
          const scale = e.currentTarget.getScreenCTM()?.a || 1;
          const reach = CURVE_GRAB_PX / scale;
          let nearest = -1;
          let bestDistance = reach;
          for (let i = 0; i < points.length; i++) {
            const distance = Math.hypot(points[i].x - p.x, points[i].y - p.y);
            if (distance <= reach && (nearest === -1 || distance < bestDistance)) {
              nearest = i;
              bestDistance = distance;
            }
          }
          // No two points share an input level: a press on a point's level
          // but out of its reach neither adds nor grabs one.
          if (nearest === -1 && points.some((q) => Math.abs(q.x - p.x) < 1)) return;
          if (nearest === -1 && points.length >= MAX_CURVE_POINTS) return;
          // ⌥ places the point on the curve at that input instead of at the
          // pointer's height, so the line does not jump under the click
          // (Lightroom); the drag that may follow moves it finely. Adding a
          // point refits the neighbouring tangents like any other point
          // does, so the curve can move elsewhere too. Without ⌥ the point
          // goes where the pointer is.
          const placed = nearest === -1 && e.altKey ? { x: p.x, y: pointCurveValue(rendered, p.x) } : p;
          const next = nearest === -1 ? [...points, placed].sort((a, b) => a.x - b.x) : points;
          const index = nearest === -1 ? next.indexOf(placed) : nearest;
          setSelected(index);
          setNudgeAnnouncement('');
          // The keyboard (arrows, Delete) acts on it, without scrolling.
          requestAnimationFrame(() =>
            svgRef.current?.querySelector<SVGElement>(`[data-curve-point="${index}"]`)?.focus({ preventScroll: true })
          );
          if (nearest === -1) onChange({ ...curves, [channel]: next });
          latest.current = next;
          dragPointer.current = p;
          dragTarget.current = next[index];
          dragging.current = true;
          onInteraction(true);
          e.currentTarget.setPointerCapture(e.pointerId);
        }}
        onPointerMove={(e) => {
          const p = position(e);
          if (!p) return;
          const overSplit = (e.target as Element).closest?.('.curve-split, .curve-split-track');
          setHoverInput(overSplit || e.buttons ? null : Math.round(p.x));
          if (disabled || !dragging.current || !e.buttons || selected === null) return;
          const points = latest.current;
          const previous = dragPointer.current ?? p;
          dragPointer.current = p;
          // ⌥ is the fine drag (a fifth of the pointer's travel); ⇧ holds the
          // input, so the point moves up and down only (Lightroom).
          const speed = e.altKey ? 0.2 : 1;
          const anchor = dragTarget.current ?? points[selected];
          const target = {
            x: e.shiftKey ? anchor.x : anchor.x + (p.x - previous.x) * speed,
            y: anchor.y + (p.y - previous.y) * speed
          };
          // Retain overshoot so reversing the pointer follows its original path.
          dragTarget.current = target;
          const next = points.map((q, i) =>
            i === selected
              ? {
                  x:
                    i === 0
                      ? 0
                      : i === points.length - 1
                        ? 255
                        : Math.max(points[i - 1].x + 1, Math.min(points[i + 1].x - 1, target.x)),
                  y: Math.max(0, Math.min(255, target.y))
                }
              : q
          );
          latest.current = next;
          setDragged(next);
          send.push(next);
        }}
        onPointerLeave={() => setHoverInput(null)}
        onPointerUp={(e) => {
          if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
          end();
        }}
        onPointerCancel={() => {
          setHoverInput(null);
          end();
        }}
        onLostPointerCapture={end}
      >
        <CurveHistogram channel={channel} />
        {[64, 128, 192].map((p) => (
          <g key={p} className="curve-grid">
            <line x1={p} x2={p} y1="0" y2="255" />
            <line y1={p} y2={p} x1="0" x2="255" />
          </g>
        ))}
        <line x1="0" y1="255" x2="255" y2="0" className="curve-reference" />
        {channel === 'luma' && region && <RegionCurveLine region={region} />}
        <polyline points={drawn} fill="none" className={`curve-line curve-${channel}`} />
        {hoverInput !== null && hoverOutput !== null && (
          <g className="curve-hover-line" aria-hidden>
            <line x1={hoverInput} x2={hoverInput} y1="0" y2="255" />
            <line x1="0" x2="255" y1={255 - hoverOutput} y2={255 - hoverOutput} />
          </g>
        )}
        {marker !== null && (
          <g className="curve-target" data-testid="curve-target-marker">
            <line x1={marker} x2={marker} y1="0" y2="255" />
            <circle cx={marker} cy={255 - pointCurveValue(rendered, marker)} r={3.5} />
          </g>
        )}
        {dragged && selected !== null && points[selected] && (
          // Capture One's crosshair through the dragged point.
          <g className="curve-crosshair">
            <line x1={points[selected].x} x2={points[selected].x} y1="0" y2="255" />
            <line x1="0" x2="255" y1={255 - points[selected].y} y2={255 - points[selected].y} />
          </g>
        )}
        {splits && (
          <>
            <rect className="curve-split-track" x="0" y={258} width="255" height={SPLIT_STRIP - 3} />
            {SPLIT_KEYS.map((key) => {
              const [min, max] = SPLIT_RANGES[key];
              const value = splitDrag === key && splitLive !== null ? splitLive : splits[key];
              const name = t(SPLIT_LABELS[key]);
              return (
                <g
                  key={key}
                  role="slider"
                  tabIndex={disabled ? -1 : 0}
                  aria-label={name}
                  aria-valuemin={min}
                  aria-valuemax={max}
                  aria-valuenow={value}
                  aria-disabled={disabled || undefined}
                  className={`curve-split ${splitDrag === key ? 'is-dragging' : ''}`}
                  transform={`translate(${(value * 255) / 100} 0)`}
                  onPointerDown={(e) => {
                    if (disabled || e.button !== 0) return;
                    e.stopPropagation();
                    // As the curve's points: no selection autoscroll.
                    e.preventDefault();
                    e.currentTarget.focus({ preventScroll: true });
                    e.currentTarget.setPointerCapture(e.pointerId);
                    splitLastValue.current = splits[key];
                    setSplitDrag(key);
                    setSplitLive(splits[key]);
                    onInteraction(true);
                  }}
                  onPointerMove={(e) => {
                    if (splitDrag !== key || !e.buttons) return;
                    const matrix = svgRef.current?.getScreenCTM();
                    if (!matrix) return;
                    const { x } = curvePointerPosition(e.clientX, e.clientY, matrix.inverse());
                    setSplit(key, (x * 100) / 255);
                  }}
                  onPointerUp={(e) => {
                    if (splitDrag !== key) return;
                    e.stopPropagation();
                    if (e.currentTarget.hasPointerCapture(e.pointerId))
                      e.currentTarget.releasePointerCapture(e.pointerId);
                    endSplit();
                  }}
                  onPointerCancel={() => splitDrag === key && endSplit()}
                  onLostPointerCapture={() => splitDrag === key && endSplit()}
                  onBlur={(e) => debouncedSetHistory.endGroup(e.currentTarget)}
                  onKeyDown={(e) => {
                    if (disabled) return;
                    const step = e.shiftKey ? 10 : 1;
                    const next =
                      e.key === 'ArrowLeft' || e.key === 'ArrowDown'
                        ? value - step
                        : e.key === 'ArrowRight' || e.key === 'ArrowUp'
                          ? value + step
                          : e.key === 'Home'
                            ? min
                            : e.key === 'End'
                              ? max
                              : null;
                    if (e.key === 'Enter') {
                      // The exact value, typed.
                      e.preventDefault();
                      e.stopPropagation();
                      setSplitEdit(key);
                      return;
                    }
                    if (next === null) return;
                    e.preventDefault();
                    e.stopPropagation();
                    if (e.key === 'Home' || e.key === 'End') {
                      debouncedSetHistory.flush();
                      setSplit(key, next);
                      debouncedSetHistory.flush();
                    } else {
                      debouncedSetHistory.group(e.currentTarget, () => setSplit(key, next));
                    }
                  }}
                  onDoubleClick={(e) => {
                    // Back to its default, as a slider's double-click does.
                    e.stopPropagation();
                    if (disabled) return;
                    debouncedSetHistory.flush();
                    setSplit(key, INITIAL_REGION_CURVE[key]);
                    debouncedSetHistory.flush();
                  }}
                >
                  <title>{t('studio.tone.regionCurve.splitHint', { name, value })}</title>
                  <path d={`M0 ${259} L-5 ${255 + SPLIT_STRIP} L5 ${255 + SPLIT_STRIP} Z`} />
                  <text className="curve-split-value" x="0" y="251" textAnchor="middle">
                    {value}
                  </text>
                </g>
              );
            })}
          </>
        )}
        {points.map((p, i) => (
          <circle
            key={i}
            cx={p.x}
            cy={255 - p.y}
            r={selected === i ? 4.5 : 3}
            className="curve-point"
            data-curve-point={i}
            tabIndex={disabled ? -1 : 0}
            role="button"
            aria-disabled={disabled || undefined}
            aria-label={t('studio.develop.curve.point', {
              index: i + 1,
              input: Math.round(p.x),
              output: Math.round(p.y)
            })}
            onFocus={() => {
              if (!disabled) setSelected(i);
            }}
            onBlur={(e) => {
              debouncedSetHistory.endGroup(e.currentTarget);
              setNudgeAnnouncement('');
            }}
            onKeyDown={(e) => {
              if (disabled || e.metaKey || e.ctrlKey || e.altKey) return;
              if (e.key === 'Delete' || e.key === 'Backspace') {
                e.preventDefault();
                if (i === 0 || i === points.length - 1) return;
                keyboardChange(points.filter((_, n) => n !== i));
                setSelected(i - 1);
                focusPoint(i - 1);
              } else if (e.key.toLowerCase() === 'a') {
                e.preventDefault();
                if (points.length >= MAX_CURVE_POINTS) return;
                const left = i === points.length - 1 ? i - 1 : i;
                const x = (points[left].x + points[left + 1].x) / 2;
                if (x - points[left].x < 1 || points[left + 1].x - x < 1) return;
                const curve =
                  channel === 'luminance' ? renderedLuminancePoints(points) : renderedPoints(points, wholeCurves);
                const next = [...points];
                next.splice(left + 1, 0, { x, y: pointCurveValue(curve, x) });
                keyboardChange(next);
                setSelected(left + 1);
                focusPoint(left + 1);
              } else if (CURVE_ARROW_KEYS.includes(e.key)) {
                e.preventDefault();
                const dx = e.key === 'ArrowLeft' ? -1 : e.key === 'ArrowRight' ? 1 : 0;
                const dy = e.key === 'ArrowDown' ? -1 : e.key === 'ArrowUp' ? 1 : 0;
                const x =
                  i === 0 || i === points.length - 1
                    ? p.x
                    : Math.max(points[i - 1].x + 1, Math.min(points[i + 1].x - 1, p.x + dx));
                const y = Math.max(0, Math.min(255, p.y + dy));
                debouncedSetHistory.group(e.currentTarget, () => {
                  if (x !== p.x || y !== p.y) {
                    onChange({ ...curves, [channel]: points.map((q, n) => (n === i ? { x, y } : q)) });
                  }
                });
                // Focus already reads the point's name and key hints.
                const input = Math.round(x);
                const output = Math.round(y);
                if (input !== Math.round(p.x) || output !== Math.round(p.y)) {
                  setNudgeAnnouncement(
                    `${t('studio.develop.curve.input')} ${input}, ${t('studio.develop.curve.output')} ${output}`
                  );
                }
              }
            }}
            onDoubleClick={(e) => {
              e.stopPropagation();
              if (!disabled && i > 0 && i < points.length - 1) {
                onChange({
                  ...curves,
                  [channel]: points.filter((_, n) => n !== i)
                });
                setSelected(null);
              }
            }}
          />
        ))}
      </svg>
      <div className="curve-hover-values">
        {hoverInput !== null && hoverOutput !== null && (
          <CurveHoverReadout channel={channel} input={hoverInput} output={hoverOutput} />
        )}
      </div>
      {splits && splitEdit && (
        <label className="curve-split-entry">
          {t(SPLIT_LABELS[splitEdit])}
          <input
            type="number"
            aria-label={t(SPLIT_LABELS[splitEdit])}
            min={SPLIT_RANGES[splitEdit][0]}
            max={SPLIT_RANGES[splitEdit][1]}
            defaultValue={splits[splitEdit]}
            autoFocus
            onFocus={(e) => e.currentTarget.select()}
            onKeyDown={(e) => {
              e.stopPropagation();
              // Accepted or cancelled, the keyboard goes back to the handle
              // (arrows fine-tune it; on the page they would change photos).
              const back = () => {
                const name = t(SPLIT_LABELS[splitEdit]);
                setSplitEdit(null);
                requestAnimationFrame(() =>
                  svgRef.current
                    ?.querySelector<SVGElement>(`.curve-split[aria-label="${CSS.escape(name)}"]`)
                    ?.focus({ preventScroll: true })
                );
              };
              if (e.key === 'Enter') {
                const value = Number(e.currentTarget.value);
                if (e.currentTarget.value.trim() && Number.isFinite(value)) setSplit(splitEdit, value);
                back();
              } else if (e.key === 'Escape') {
                back();
              }
            }}
            onBlur={(e) => {
              const value = Number(e.currentTarget.value);
              if (e.currentTarget.value.trim() && Number.isFinite(value)) setSplit(splitEdit, value);
              setSplitEdit(null);
            }}
          />
        </label>
      )}
      <span className="sr-only" aria-live="polite" aria-atomic="true">
        {!disabled && nudgeAnnouncement}
      </span>
      {selected !== null && points[selected] && (
        <div className="curve-coordinate">
          <label>
            {t('studio.develop.curve.input')}{' '}
            <input
              {...selectOnFocus}
              type="number"
              min="0"
              max="255"
              value={Math.round(points[selected].x)}
              disabled={disabled || selected === 0 || selected === points.length - 1}
              onChange={(e) => {
                const value = Number(e.target.value);
                onChange({
                  ...curves,
                  [channel]: points.map((p, i) =>
                    i === selected
                      ? {
                          ...p,
                          x: Math.max(points[i - 1].x + 1, Math.min(points[i + 1].x - 1, value))
                        }
                      : p
                  )
                });
              }}
            />
          </label>
          <label>
            {t('studio.develop.curve.output')}{' '}
            <input
              {...selectOnFocus}
              type="number"
              min="0"
              max="255"
              value={Math.round(points[selected].y)}
              disabled={disabled}
              onChange={(e) =>
                onChange({
                  ...curves,
                  [channel]: points.map((p, i) =>
                    i === selected
                      ? {
                          ...p,
                          y: Math.max(0, Math.min(255, Number(e.target.value)))
                        }
                      : p
                  )
                })
              }
            />
          </label>
        </div>
      )}
      {points.length >= MAX_CURVE_POINTS && (
        <p className="studio-help">{t('studio.develop.curve.maxPoints', { max: MAX_CURVE_POINTS })}</p>
      )}
    </div>
  );
}

export default function StudioDevelop() {
  const { t, i18n } = useTranslation();
  // The open photo's camera, for the "Set as default for <camera>" menus.
  useOpenPhotoCamera();
  const appSettings = useSettingsStore((s) => s.appSettings);
  const handleSettingsChange = useSettingsStore((s) => s.handleSettingsChange);
  const setAppSettings = useSettingsStore((s) => s.setAppSettings);
  const osPlatform = useSettingsStore((s) => s.osPlatform);
  const maskDisplay = maskDisplayOf(appSettings);
  const maskDisplayLabel = t('studio.develop.maskOverlay.currentMode', {
    mode: t(`studio.develop.maskOverlay.modes.${maskDisplay}`)
  });
  const maskColor = maskColorOf(appSettings);
  // Names of the overlay swatches (MASK_COLOR_PRESETS keeps English ids).
  const maskColorName = (name: string) =>
    ({
      Red: t('studio.develop.maskOverlay.colors.red'),
      Green: t('studio.develop.maskOverlay.colors.green'),
      White: t('studio.develop.maskOverlay.colors.white'),
      Black: t('studio.develop.maskOverlay.colors.black')
    })[name] ?? name;
  const maskOpacity = maskOpacityOf(appSettings);
  // Overlay colour/opacity apply at once while dragging; the settings file is
  // written once the value settles instead of on every frame.
  const settingsSave = useRef<number | null>(null);
  const saveSettingsNow = () => {
    if (settingsSave.current === null) return;
    window.clearTimeout(settingsSave.current);
    settingsSave.current = null;
    const latest = useSettingsStore.getState().appSettings;
    if (latest) void useSettingsStore.getState().handleSettingsChange(latest);
  };
  const saveSettingsNowRef = useRef(saveSettingsNow);
  saveSettingsNowRef.current = saveSettingsNow;
  useEffect(() => () => saveSettingsNowRef.current(), []);
  const previewSettings = (patch: Partial<AppSettings>) => {
    const current = useSettingsStore.getState().appSettings;
    if (!current) return;
    setAppSettings({ ...current, ...patch });
    if (settingsSave.current !== null) window.clearTimeout(settingsSave.current);
    settingsSave.current = window.setTimeout(saveSettingsNow, 300);
  };
  const { adjustments, selectedImage, activeMaskContainerId, isWbPickerActive, aiDenoiseBusy, setEditor } =
    useEditorStore(
      useShallow((s) => ({
        adjustments: s.adjustments,
        selectedImage: s.selectedImage,
        activeMaskContainerId: s.activeMaskContainerId,
        isWbPickerActive: s.isWbPickerActive,
        aiDenoiseBusy: s.aiDenoiseBusy,
        setEditor: s.setEditor
      }))
    );
  // The next photograph loading after a ready one: the controls keep their
  // look (the tools are inert meanwhile) and take its values in place.
  const panelsReady = useEditorStore(panelsShowReady);
  const { setAdjustments, handleAutoAdjustments, handleAutoWhiteBalance } = useEditorActions();
  const activePanel = useUIStore((s) => s.activePanel);
  const [tab, setTab] = useState('all');
  const arranging = useUIStore((s) => s.arrangingDevelop);
  const setUI = useUIStore((s) => s.setUI);
  useEffect(() => () => setUI({ arrangingDevelop: false }), [setUI]);
  const arrangeMenu = useRef<HTMLDetailsElement>(null);
  const arrangeTrigger = useRef<HTMLElement>(null);
  const arrangeDone = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!arranging) return;
    arrangeDone.current?.focus();
    const onEscape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return;
      event.preventDefault();
      setUI({ arrangingDevelop: false });
      requestAnimationFrame(() => arrangeTrigger.current?.focus());
    };
    window.addEventListener('keydown', onEscape, true);
    return () => window.removeEventListener('keydown', onEscape, true);
  }, [arranging, setUI]);
  useEffect(() => {
    if (activePanel === Panel.Crop) setTab('geometry');
    // Capture One keeps Layers on top of the Adjustments tab: selecting a
    // layer there keeps the tab and the tools act on the layer.
    else if (activePanel === Panel.Masks) setTab((current) => (current === 'all' ? 'all' : 'layers'));
    else if (activePanel === Panel.Adjustments)
      setTab((current) => (current === 'geometry' || current === 'layers' ? 'all' : current));
  }, [activePanel]);
  // Lightroom opens the Remove tool's panel with the tool: the spot tool
  // opens the Retouch tab, which holds its settings, and ending it returns
  // to the tab it was started from unless another tab was chosen meanwhile.
  // The tool ends cropping and layer editing, so from Crop or Layers it
  // returns to Adjust, as the panel change above does.
  const isSpotToolActive = useEditorStore((s) => s.isSpotToolActive);
  // The scopes (Analysis shortcut, A) below the histogram.
  const scopesVisible = useEditorStore((s) => s.isWaveformVisible);
  const tabRef = useRef(tab);
  tabRef.current = tab;
  const tabBeforeSpot = useRef<string | null>(null);
  useEffect(() => {
    if (isSpotToolActive) {
      const current = tabRef.current;
      if (current !== 'retouch')
        tabBeforeSpot.current = current === 'geometry' || current === 'layers' ? 'all' : current;
      setTab('retouch');
      return;
    }
    const before = tabBeforeSpot.current;
    tabBeforeSpot.current = null;
    if (before) setTab((current) => (current === 'retouch' ? before : current));
  }, [isSpotToolActive]);
  // A layer's mask overlay belongs to the tabs that edit masks (Adjust,
  // Layers), as Lightroom shows it only in the Masking panel: elsewhere it
  // shows only while a mask is drawn.
  const maskTab = tab === 'all' || tab === 'layers';
  useEffect(() => {
    setEditor({ maskOverlayOutsideMaskTab: !maskTab });
  }, [maskTab, setEditor]);
  useEffect(() => () => setEditor({ maskOverlayOutsideMaskTab: false }), [setEditor]);
  const [hsl, setHsl] = useState('reds');
  // Targeted Adjustment Tool (Lightroom's TAT): one target at a time; the
  // colour mixer follows the channel a drag acts on most.
  const { tatTarget, tatFocus } = useEditorStore(useShallow((s) => ({ tatTarget: s.tatTarget, tatFocus: s.tatFocus })));
  useEffect(() => {
    if (tatFocus) setHsl(tatFocus);
  }, [tatFocus]);
  const targetToggle = (target: TatTarget, label: string, text?: string) => (
    <button
      type="button"
      className={text ? 'studio-tat-button' : undefined}
      aria-label={label}
      aria-pressed={tatTarget === target}
      title={t('studio.develop.targeted.hint', { tool: label })}
      disabled={!panelsReady}
      onClick={(e) => {
        e.preventDefault();
        setEditor({
          tatTarget: tatTarget === target ? null : target,
          isWbPickerActive: false,
          colorPickerTarget: null,
          filmBasePicking: false
        });
      }}
    >
      {text ?? <Crosshair size={12} />}
    </button>
  );
  // Overlay display settings stay folded away until asked for.
  const [maskOptions, setMaskOptions] = useState(false);
  const layer = activePanel === Panel.Masks ? adjustments.masks.find((m) => m.id === activeMaskContainerId) : undefined;
  const values = layer?.adjustments || adjustments;
  const onInteraction = useCallback(
    (active: boolean) => useEditorStore.getState().setEditor({ isSliderDragging: active }),
    []
  );
  const onGrainAmountInteraction = useCallback(
    (active: boolean) =>
      useEditorStore.getState().setEditor({ isSliderDragging: active, grainSliderDrag: active ? 'amount' : null }),
    []
  );
  const onGrainDetailInteraction = useCallback(
    (active: boolean) =>
      useEditorStore.getState().setEditor({ isSliderDragging: active, grainSliderDrag: active ? 'detail' : null }),
    []
  );
  const aiDenoiseDefault = useAiDenoiseDefaultQuality(selectedImage?.path);
  const offline = Boolean(selectedImage?.offline);
  const sensor = useRawSensorKind(selectedImage?.path, selectedImage?.isRaw, offline);
  // Slider Keys: T and Tint move the Kelvin balance the white balance tool shows.
  useKelvinTarget(selectedImage?.path, selectedImage?.isRaw && !offline, adjustments);
  // Offline, the session or catalog answers with the kind it remembered;
  // until it has, AI Denoise waits (a move now could keep a version the
  // remembered sensor would change).
  const sensorDeferred = offline && sensor === 'unknown';
  const aiDenoiseEditable = sensor === 'bayer' || sensor === 'xTrans' || sensorDeferred;
  const change = (patch: Partial<Adjustments>) =>
    selectedImage?.isReady &&
    setAdjustments((prev) =>
      layer
        ? {
            ...prev,
            masks: prev.masks.map((m) =>
              m.id === layer.id ? { ...m, adjustments: { ...m.adjustments, ...patch } } : m
            )
          }
        : withXTransAiDenoiseVersion(
            prev,
            withAiDenoiseQualityOnTurnOn(
              prev,
              withNewGrainStructure(prev, { ...prev, ...patch }),
              aiDenoiseDefault,
              patch
            ),
            sensorDeferred ? 'deferred' : sensor,
            patch
          )
    );
  // The quality control shows the recipe's; a recipe already using AI Denoise
  // without one renders Full; otherwise what turning it on will give.
  const shownAiDenoiseQuality: AiDenoiseQuality =
    adjustments.aiDenoiseQuality ?? ((adjustments.aiDenoise ?? 0) > 0 ? 'full' : (aiDenoiseDefault ?? 'full'));
  // The quality choice on a Bayer RAW: told when Full would need more memory
  // than is free now (WINMEM1), whichever quality is chosen, so Fast can be
  // kept or picked before choosing Full starts the run. The version is the
  // one the decode runs (`useImageProcessing`: 1 without the key).
  const { memory: fullDenoiseMemory, refresh: refreshFullDenoiseMemory } = useAiDenoiseFullMemory(
    selectedImage?.path,
    adjustments.aiDenoiseVersion ?? 1,
    Boolean(selectedImage?.isRaw) && sensor === 'bayer'
  );
  // Full on the processor takes minutes (GPUCHK1): told beside the choice.
  const fullDenoiseOnCpu = useAiDenoiseFullOnCpu(
    selectedImage?.path,
    Boolean(selectedImage?.isRaw) && sensor === 'bayer'
  );
  // Asked again when the noise controls show (WINMEM1 review r2).
  useEffect(() => {
    if (tab === 'detail' || tab === 'all') void refreshFullDenoiseMemory();
  }, [tab, refreshFullDenoiseMemory]);
  const gigabytes = (mb: number) => (mb / 1000).toLocaleString(i18n.language, { maximumFractionDigits: 1 });
  // One callback per value for the sliders, calling this render's `change`:
  // the memoized controls then skip re-rendering while another slider moves.
  const latestChange = useRef(change);
  latestChange.current = change;
  const keyedChanges = useRef(new Map<string, (value: number) => void>());
  const changeOf = (key: string) => {
    let onChange = keyedChanges.current.get(key);
    if (!onChange) {
      onChange = (value: number) => latestChange.current({ [key]: storedSliderValue(key, value) });
      keyedChanges.current.set(key, onChange);
    }
    return onChange;
  };
  // Option while dragging a Sharpening slider shows the sharpening view
  // (utils/sharpenView), while dragging Exposure, Highlights, Whites,
  // Shadows or Blacks the clipping view (utils/clippingView); one object per
  // slider and hint, so the memoized controls keep it between renders. On
  // these sliders Option no longer slows the drag (as in Lightroom): moving
  // the pointer away from the track does (`dragPrecision`), and the arrow
  // keys step finely.
  const optionViews = useRef(new Map<string, { onChange(shown: boolean): void; hint: string }>());
  const displayVariants = osPlatform === 'linux' || appSettings?.useWgpuRenderer !== false;
  const optionViewOf = (key: string) => {
    const sharpen = layer ? null : sharpenViewFor(key);
    // The clipping view needs the display variants: without the native
    // renderer (macOS, Windows) Develop renders with the export shader, which
    // would show only the warning, so Option keeps slowing the drag there.
    const clipping = layer || sharpen || !displayVariants ? null : clippingViewFor(key);
    if (!sharpen && !clipping) return undefined;
    const hint = t(
      sharpen === 'mask'
        ? 'studio.adjustment.trackHintSharpenMask'
        : sharpen
          ? 'studio.adjustment.trackHintSharpenGrey'
          : clipping === 'highlights'
            ? 'studio.adjustment.trackHintClipHighlights'
            : 'studio.adjustment.trackHintClipShadows'
    );
    const cached = optionViews.current.get(key);
    if (cached?.hint === hint) return cached;
    const next = {
      hint,
      onChange: (shown: boolean) =>
        useEditorStore
          .getState()
          .setEditor(sharpen ? { sharpenView: shown ? sharpen : null } : { clippingView: shown ? clipping : null })
    };
    optionViews.current.set(key, next);
    return next;
  };
  // Layers start neutral; the photo itself starts from the RAW defaults and
  // the user's develop defaults for it, where a reset goes back to.
  const photoIsRaw = !!selectedImage?.isRaw;
  const userDefaults = selectedImage?.photoDefaults?.resolved;
  const photoDefaults = useMemo(
    () => withDevelopDefaults(initialAdjustmentsFor(photoIsRaw), userDefaults),
    [photoIsRaw, userDefaults]
  );
  // A slider's default on an edit of another tone version: Whites and
  // Shadows as the slider value that renders the default's amount there.
  const editTone = adjustments.toneVersion ?? 1;
  const photoDefaultsHere = useMemo(() => {
    const from = (photoDefaults.toneVersion ?? 1) as number;
    if (from === editTone) return photoDefaults;
    const here = { ...photoDefaults };
    for (const slider of ['whites', 'shadows'] as const)
      if (typeof here[slider] === 'number') here[slider] = toneSliderIn(slider, here[slider], from, editTone);
    return here;
  }, [photoDefaults, editTone]);
  const defaults = layer ? INITIAL_ADJUSTMENTS : photoDefaultsHere;
  const reset = (keys: string[]) =>
    change(Object.fromEntries(keys.map((key) => [key, structuredClone(defaults[key])])));
  const control = (
    label: string,
    key: string,
    min = -100,
    max = 100,
    step = 1,
    track?: 'temperature' | 'tint' | 'hue',
    // Slider Keys: the letter that holds this control (not the relative
    // white balance rows beside a Kelvin one).
    keyed = true
  ) => (
    <AdjustmentControl
      key={key}
      label={label}
      value={(values[key] ?? defaults[key] ?? 0) as number}
      wholeSteps={key === 'aiDenoise'}
      min={min}
      max={max}
      step={step}
      defaultValue={(defaults[key] ?? 0) as number}
      disabled={!panelsReady || (key === 'aiDenoise' && !aiDenoiseEditable)}
      track={track}
      keys={key === 'exposure' ? EXPOSURE_KEYS : undefined}
      optionView={optionViewOf(key)}
      // AI Denoise lives in the RAW's decode: no held look. (Others whose
      // default would need the RAW developed again are refused at the hold.)
      peek={key !== 'aiDenoise'}
      sliderKey={keyed && SLIDER_KEYS.some((spec) => spec.key === key) ? key : undefined}
      onChange={changeOf(key)}
      onInteraction={
        key === 'grainAmount'
          ? onGrainAmountInteraction
          : GRAIN_KEYS.some((grainKey) => grainKey === key)
            ? onGrainDetailInteraction
            : onInteraction
      }
    />
  );
  // Relative Temperature/Tint: JPEGs, layers and RAW edits made before the
  // Kelvin white balance (shown while they hold a correction).
  // The picker sits in the WB row beside the presets (Lightroom and Capture
  // One); without absolute white balance (layers, files without camera
  // calibration) it heads the relative sliders.
  const wbPicker = (
    <button
      type="button"
      aria-label={t('studio.develop.whiteBalance.picker')}
      aria-pressed={isWbPickerActive}
      disabled={!panelsReady || !!layer}
      title={layer ? t('studio.develop.whiteBalance.pickerOnBackground') : t('studio.develop.whiteBalance.pickNeutral')}
      onClick={() => setEditor({ isWbPickerActive: !isWbPickerActive, filmBasePicking: false })}
    >
      <Pipette size={15} />
    </button>
  );
  const relativePickerRow = (
    <div className="studio-inline">
      <span>{t('studio.develop.whiteBalance.relative')}</span>
      {wbPicker}
    </div>
  );
  const relativeWhiteBalance = (keyed: boolean) => (
    <ToolSliderOrder group="relativeWhiteBalance">
      {control(t('adjustments.color.temperature'), 'temperature', -100, 100, 1, 'temperature', keyed)}
      {control(t('adjustments.color.tint'), 'tint', -100, 100, 1, 'tint', keyed)}
    </ToolSliderOrder>
  );
  // A refinement under its amount (Lightroom's Detail, Contrast,
  // Smoothness): 0–100 with its own default, idle while the amount is 0.
  const refinement = (label: string, key: string, fallback: number, ariaLabel: string, idle: boolean) => (
    <AdjustmentControl
      key={key}
      label={label}
      ariaLabel={ariaLabel}
      value={(values[key] ?? fallback) as number}
      min={0}
      max={100}
      step={1}
      defaultValue={fallback}
      disabled={!panelsReady || idle}
      peek
      onChange={changeOf(key)}
      onInteraction={onInteraction}
    />
  );
  // A tab chooses tools, not what they act on: a selected layer stays the
  // target in every tab but Crop (as Capture One's layer selector does);
  // tools the layer cannot take are hidden there.
  const selectTab = (next: string) => {
    tabBeforeSpot.current = null;
    setTab(next);
    const keepLayer = !!layer && next !== 'geometry';
    useUIStore
      .getState()
      .setPanel(next === 'layers' || keepLayer ? Panel.Masks : next === 'geometry' ? Panel.Crop : Panel.Adjustments);
    if (next !== 'layers' && !keepLayer) setEditor({ activeMaskContainerId: null, activeMaskId: null });
    setEditor({ isWbPickerActive: false, filmBasePicking: false });
  };
  const editBackground = () => {
    setEditor({ activeMaskContainerId: null, activeMaskId: null, focusedMaskComponentId: null, layerSolo: null });
    useUIStore.getState().setPanel(Panel.Adjustments);
  };
  const inTab = (...names: string[]) => names.includes(tab);
  // Copy/apply works on the photograph's own values, not a layer's.
  const photoOnly = (params: ToolParams) => (layer ? undefined : params);
  // Per-tool switch in sectionVisibility (missing = on).
  const toolSwitch = (section: string) => ({
    enabled: values.sectionVisibility?.[section] !== false,
    onToggle: () =>
      change({
        sectionVisibility: {
          ...values.sectionVisibility,
          [section]: values.sectionVisibility?.[section] === false
        }
      })
  });
  // Before Exposure for the photograph, after it for a layer.
  const whiteBalanceGroup = inTab('all', 'layers') && (
    <ToolGroup
      key="whiteBalance"
      title="White balance"
      label={t('studio.develop.groups.whiteBalance')}
      onReset={() =>
        reset(
          layer
            ? ['temperature', 'tint']
            : // The photo's Temperature and Tint responses go back to a new edit's,
              // each only while no layer uses that slider (the layers follow it).
              [
                'temperature',
                'tint',
                'whiteBalance',
                'wbTemperature',
                'wbTint',
                ...(layersUseWhiteBalance(adjustments, 'temperature') ? [] : ['temperatureVersion']),
                ...(layersUseWhiteBalance(adjustments, 'tint') ? [] : ['tintVersion'])
              ]
        )
      }
      copy={photoOnly([
        ['whiteBalance', t('studio.develop.groups.whiteBalance')],
        ['wbTemperature', t('studio.develop.whiteBalance.temp')],
        ['wbTint', t('adjustments.color.tint')],
        ['temperature', t('studio.develop.whiteBalance.relativeTemperature')],
        ['tint', t('studio.develop.whiteBalance.relativeTint')]
      ])}
      toggle={toolSwitch('whiteBalance')}
      actions={
        !layer && (
          <button
            type="button"
            className="studio-tool-auto"
            disabled={!panelsReady}
            aria-label={t('studio.develop.whiteBalance.auto')}
            title={t('studio.develop.whiteBalance.autoTitle', { shortcut: platformLabel('⌘⇧U', osPlatform) })}
            onClick={(e) => {
              e.preventDefault();
              void handleAutoWhiteBalance();
            }}
          >
            <Sparkles size={12} />
            {t('studio.develop.auto.label')}
          </button>
        )
      }
    >
      {selectedImage?.isRaw && !layer ? (
        <ToolSliderContent>
          <StudioWhiteBalance
            values={adjustments}
            imagePath={selectedImage.path}
            disabled={!panelsReady}
            onChange={change}
            onAuto={() => void handleAutoWhiteBalance()}
            onInteraction={onInteraction}
            picker={wbPicker}
            fallback={
              <>
                {relativePickerRow}
                {relativeWhiteBalance(true)}
              </>
            }
          />
        </ToolSliderContent>
      ) : (
        <>
          {relativePickerRow}
          {relativeWhiteBalance(true)}
        </>
      )}
      {selectedImage?.isRaw &&
        !layer &&
        (!!adjustments.temperature || !!adjustments.tint) &&
        relativeWhiteBalance(false)}
    </ToolGroup>
  );

  return (
    <div className="studio-develop" data-arranging={arranging || undefined}>
      <PerfProfiler id="histogram">
        <StudioHistogram />
      </PerfProfiler>
      {scopesVisible && (
        <PerfProfiler id="scopes">
          <StudioScopes />
          <StudioSamplePoints />
        </PerfProfiler>
      )}
      <div className="studio-develop-header">
        <nav className="studio-tool-tabs" aria-label={t('studio.develop.tabs.aria')}>
          {[
            ['all', t('studio.develop.tabs.adjust'), t('studio.develop.tabs.adjustTitle'), SlidersHorizontal],
            ['color', t('studio.develop.tabs.color'), t('studio.develop.tabs.color'), Palette],
            ['detail', t('studio.develop.tabs.detail'), t('studio.develop.tabs.detail'), Focus],
            ['geometry', t('studio.develop.tabs.crop'), t('studio.develop.tabs.cropTitle'), Crop],
            ['retouch', t('studio.develop.tabs.retouch'), t('studio.develop.tabs.retouch'), ScanFace],
            ['layers', t('studio.develop.tabs.layers'), t('studio.develop.tabs.layersTitle'), Layers]
          ].map(([id, label, title, Icon]) => {
            const ToolIcon = Icon as typeof Focus;
            return (
              <button
                key={id as string}
                title={title as string}
                aria-label={title as string}
                aria-pressed={tab === id}
                // The Layers tab starts Subject on the press, not the release.
                onPointerDown={id === 'layers' && !arranging ? () => openMaskingTools() : undefined}
                onClick={(event) => {
                  if (id === 'layers' && event.detail === 0 && !arranging) openMaskingTools();
                  if (arranging) setTab(id as string);
                  else selectTab(id as string);
                }}
              >
                <ToolIcon size={16} />
                <span>{label as string}</span>
              </button>
            );
          })}
        </nav>
        <details ref={arrangeMenu} className="studio-arrange-menu" hidden={arranging}>
          <summary ref={arrangeTrigger} aria-label={t('studio.develop.layout.menu')}>
            <Ellipsis size={16} />
          </summary>
          <button
            type="button"
            disabled={!appSettings}
            onClick={() => {
              if (arrangeMenu.current) arrangeMenu.current.open = false;
              setUI({ arrangingDevelop: true });
            }}
          >
            {t('studio.develop.layout.arrange')}
          </button>
        </details>
      </div>
      {arranging && (
        <div className="studio-arrange-banner">
          <p role="status">{t('studio.develop.layout.arrangeHint')}</p>
          <div>
            <button type="button" onClick={restoreDevelopOrder}>
              {t('studio.develop.layout.restoreAll')}
            </button>
            <button
              type="button"
              ref={arrangeDone}
              onClick={() => {
                setUI({ arrangingDevelop: false });
                requestAnimationFrame(() => arrangeTrigger.current?.focus());
              }}
            >
              {t('studio.develop.layout.done')}
            </button>
          </div>
        </div>
      )}
      {!arranging && selectedImage && (layer || adjustments.masks.length > 0 || tab === 'layers') && (
        <div className="studio-target">
          <Layers size={13} aria-hidden />
          <span role="status" title={layer?.name}>
            {t('studio.develop.target.layer', { name: layer?.name ?? t('studio.layers.select.background') })}
          </span>
          {layer && (
            <button type="button" onClick={editBackground}>
              {t('studio.develop.target.background')}
            </button>
          )}
        </div>
      )}
      <div className="studio-tools-scroll" inert={!arranging && Boolean(selectedImage && !selectedImage.isReady)}>
        {!arranging && selectedImage && !layer && inTab('all', 'detail') && (
          <div className="studio-effects-master">
            <EyeToggle
              on={values.sectionVisibility?.effects !== false}
              aria-label={t('studio.develop.groups.effects')}
              aria-pressed={values.sectionVisibility?.effects !== false}
              disabled={!panelsReady}
              title={t(
                values.sectionVisibility?.effects !== false
                  ? 'studio.develop.toolGroup.turnOff'
                  : 'studio.develop.toolGroup.turnOn',
                { tool: t('studio.develop.groups.effects') }
              )}
              onClick={toolSwitch('effects').onToggle}
            >
              <span>{t('studio.develop.groups.effects')}</span>
            </EyeToggle>
            <span>
              {[
                t('adjustments.effects.vignette'),
                t('adjustments.effects.grain'),
                t('studio.develop.groups.lightEffects'),
                t('adjustments.effects.lut')
              ].join(' · ')}
            </span>
          </div>
        )}
        {!selectedImage && <p className="studio-help">{t('studio.develop.noPhoto')}</p>}
        {!arranging &&
          selectedImage &&
          // Sections without their own eye in a tool header (inherited
          // master switches); the others show their state in the header.
          (
            [
              ['color', t('studio.develop.tabs.color')],
              ['details', t('studio.develop.tabs.detail')]
            ] as const
          )
            .filter(([key]) => values.sectionVisibility?.[key] === false)
            .map(([key, label]) => (
              <div className="studio-inline" key={key}>
                <span>{t('studio.develop.bypass.bypassed', { section: label })}</span>
                <button
                  aria-label={t('studio.develop.bypass.enableSection', {
                    section: label
                  })}
                  onClick={() =>
                    change({
                      sectionVisibility: {
                        ...values.sectionVisibility,
                        [key]: true
                      }
                    })
                  }
                >
                  <Eye size={14} /> {t('studio.develop.bypass.enable')}
                </button>
              </div>
            ))}
        {layer && tab === 'retouch' && <p className="studio-help">{t('studio.develop.target.photoOnly')}</p>}
        <ToolColumn key={tab} scope={`develop:${tab}`} arrangeable>
          {(tab === 'layers' || tab === 'all') && (
            <ToolGroup
              key="layers"
              title="Layers & masks"
              label={t('studio.develop.groups.layersMasks')}
              // In Adjust an empty list starts folded, so White balance and
              // Exposure are in view on a laptop (Lightroom keeps masking
              // out of the Basic panel); a photo with layers opens it.
              open={tab === 'layers' || adjustments.masks.length > 0}
              // Unfolding it is reaching for the masking tools, as the
              // Layers tab is: Subject starts at once (`openMaskingTools`).
              onUserOpen={openMaskingTools}
              actions={
                <>
                  <button
                    type="button"
                    className="studio-mask-display-button"
                    aria-label={maskDisplay === 'always' ? t('studio.develop.maskOverlay.button') : maskDisplayLabel}
                    aria-pressed={maskOptions}
                    title={maskDisplay === 'always' ? t('studio.develop.maskOverlay.title') : maskDisplayLabel}
                    onClick={(e) => {
                      e.preventDefault();
                      setMaskOptions(!maskOptions);
                    }}
                  >
                    <Eye size={12} />
                    {maskDisplay !== 'always' && <span className="studio-mask-display-dot" aria-hidden="true" />}
                  </button>
                  <NewLayerButton />
                </>
              }
            >
              {maskOptions && (
                <div className="studio-mask-options">
                  <div className="studio-inline">
                    <label
                      title={t('studio.develop.maskOverlay.showMaskTitle', {
                        key: platformLabel('⌥M', osPlatform)
                      })}
                    >
                      {t('studio.develop.maskOverlay.showMask')}
                      <select
                        aria-label={t('studio.develop.maskOverlay.display')}
                        value={maskDisplayOf(appSettings)}
                        disabled={!appSettings}
                        onChange={(e) => {
                          if (!appSettings) return;
                          handleSettingsChange({
                            ...appSettings,
                            ...chooseMaskDisplay(appSettings, e.target.value as MaskDisplay)
                          });
                          // A mode chosen here shows the overlay, also after the
                          // layer's first adjustment switched it off.
                          setEditor({ maskOverlayAuto: 'pinned' });
                        }}
                      >
                        {MASK_DISPLAY_OPTIONS.map(([mode]) => (
                          <option key={mode} value={mode}>
                            {t(`studio.develop.maskOverlay.modes.${mode}`)}
                          </option>
                        ))}
                      </select>
                    </label>
                  </div>
                  <div className="studio-inline">
                    <span>{t('studio.develop.maskOverlay.color')}</span>
                    <div className="studio-mask-colors" role="group" aria-label={t('studio.develop.maskOverlay.color')}>
                      {MASK_COLOR_PRESETS.map(([color, name]) => (
                        <button
                          key={color}
                          type="button"
                          className="studio-mask-swatch"
                          style={{ background: color }}
                          title={maskColorName(name)}
                          aria-label={t('studio.develop.maskOverlay.colorMask', {
                            color: maskColorName(name)
                          })}
                          aria-pressed={maskColor === color}
                          disabled={!appSettings}
                          onClick={() => previewSettings({ maskColor: color })}
                        />
                      ))}
                      <input
                        type="color"
                        className="studio-mask-picker"
                        title={t('studio.develop.maskOverlay.custom')}
                        aria-label={t('studio.develop.maskOverlay.custom')}
                        value={maskColor}
                        disabled={!appSettings}
                        onChange={(e) => previewSettings({ maskColor: e.target.value })}
                      />
                    </div>
                  </div>
                  <AdjustmentControl
                    label={t('studio.develop.maskOverlay.opacity')}
                    min={0}
                    max={100}
                    unit="%"
                    value={maskOpacity}
                    defaultValue={DEFAULT_MASK_OPACITY}
                    disabled={!appSettings}
                    onChange={(maskOpacity) => previewSettings({ maskOpacity })}
                  />
                </div>
              )}
              <StudioLayers compact={tab === 'all'} />
            </ToolGroup>
          )}
          {tab === 'all' && selectedImage && <StudioPresets key="presets" />}
          {inTab('all') && selectedImage && !layer && (
            <ToolGroup
              key="profile"
              title="Profile"
              label={t('studio.develop.groups.profile')}
              copy={photoOnly([
                ...(selectedImage.isRaw
                  ? ([['cameraProfile', t('studio.develop.baseCurve.profile')]] as ToolParams)
                  : []),
                ['lutPath', 'LUT'],
                ['lutIntensity', t('studio.develop.params.lutAmount')],
                // The browser's black-and-white mixes.
                ['blackAndWhite', t('studio.develop.params.blackAndWhite')],
                ['grayMixer', t('studio.develop.params.bwMix')]
              ])}
              onReset={() =>
                change({
                  cameraProfile: undefined,
                  blackAndWhite: false,
                  grayMixer: { ...INITIAL_ADJUSTMENTS.grayMixer! },
                  lutPath: null,
                  lutName: null,
                  lutData: null,
                  lutSize: 0,
                  lutIntensity: 100,
                  lutIsSceneReferred: false,
                  lutVersion: LUT_VERSION
                })
              }
            >
              <StudioProfileBrowser disabled={!panelsReady} onInteraction={onInteraction} />
            </ToolGroup>
          )}
          {inTab('all') && selectedImage?.isRaw && !layer && (
            <ToolGroup
              key="baseCharacteristics"
              title="Base characteristics"
              label={t('studio.develop.groups.baseCharacteristics')}
              copy={photoOnly([['baseCurve', t('studio.develop.baseCurve.curve')]])}
              onReset={() => change({ baseCurve: 'standard' })}
            >
              <label className="studio-inline">
                <span>{t('studio.develop.baseCurve.curve')}</span>
                <select
                  aria-label={t('studio.develop.baseCurve.curve')}
                  value={adjustments.baseCurve ?? 'standard'}
                  disabled={!panelsReady}
                  onChange={(e) =>
                    change({
                      baseCurve: e.target.value as Adjustments['baseCurve']
                    })
                  }
                >
                  <option value="standard">{t('studio.develop.baseCurve.standard')}</option>
                  <option value="highContrast">{t('studio.develop.baseCurve.highContrast')}</option>
                  <option value="extraShadow">{t('studio.develop.baseCurve.extraShadow')}</option>
                  <option value="linear">{t('studio.develop.baseCurve.linear')}</option>
                </select>
              </label>
            </ToolGroup>
          )}
          {inTab('all') && selectedImage && !layer && (
            // A film negative turned positive first, so every tool below
            // works on the positive (Capture One's film negative mode).
            <ToolGroup
              key="negative"
              title="Negative"
              label={t('studio.develop.negative.title')}
              open={!!adjustments.negative}
              toggle={
                adjustments.negative
                  ? {
                      enabled: adjustments.negative.enabled,
                      onToggle: () =>
                        change({
                          negative: {
                            ...adjustments.negative!,
                            enabled: !adjustments.negative!.enabled
                          }
                        })
                    }
                  : undefined
              }
              copy={photoOnly([['negative', t('studio.develop.negative.title')]])}
              onReset={() => {
                cancelNegativeAnalysis();
                setEditor({ filmBasePicking: false });
                change({ negative: undefined });
              }}
            >
              <ToolSliderContent>
                <StudioNegative disabled={!panelsReady} onInteraction={onInteraction} />
              </ToolSliderContent>
            </ToolGroup>
          )}
          {!layer && whiteBalanceGroup}
          {inTab('all', 'layers') && (
            <ToolGroup
              key="exposure"
              title="Exposure"
              label={t('studio.develop.groups.exposure')}
              toggle={toolSwitch('basic')}
              actions={
                !layer && (
                  <button
                    type="button"
                    className="studio-tool-auto"
                    disabled={!panelsReady}
                    title={t('studio.develop.auto.title', { shortcut: platformLabel('⌘L', osPlatform) })}
                    onClick={(e) => {
                      e.preventDefault();
                      handleAutoAdjustments();
                    }}
                  >
                    <Sparkles size={12} />
                    {t('studio.develop.auto.label')}
                  </button>
                )
              }
              copy={photoOnly([
                ['exposure', t('studio.develop.sliders.exposure')],
                ['contrast', t('studio.develop.sliders.contrast')],
                ['brightness', t('studio.develop.sliders.brightness')]
              ])}
              onReset={() => reset(['exposure', 'contrast', 'brightness'])}
            >
              {control(t('studio.develop.sliders.exposure'), 'exposure', -5, 5, 0.01)}
              {control(t('studio.develop.sliders.contrast'), 'contrast')}
              {control(
                t('studio.develop.sliders.brightness'),
                'brightness',
                BRIGHTNESS_CONTROL.min,
                BRIGHTNESS_CONTROL.max,
                BRIGHTNESS_CONTROL.step
              )}
            </ToolGroup>
          )}
          {inTab('all', 'layers') && (
            <ToolGroup
              key="dynamicRange"
              title="Dynamic range"
              label={t('studio.develop.groups.dynamicRange')}
              toggle={toolSwitch('basic')}
              copy={photoOnly([
                ['highlights', t('studio.develop.sliders.highlights')],
                ['shadows', t('studio.develop.sliders.shadows')],
                ['whites', t('studio.develop.sliders.whites')],
                ['blacks', t('studio.develop.sliders.blacks')]
              ])}
              onReset={() => {
                const keys = ['highlights', 'shadows', 'whites', 'blacks'];
                if (layer) return reset(keys);
                // The photo's tone-slider response goes back to a new edit's,
                // unless its layers render with the photo's own
                // (`toneVersionAfterReset`); their Whites and Shadows keep the
                // amount they render, and so do the defaults reset to.
                const fresh = (photoDefaults.toneVersion ?? 1) as number;
                if (!selectedImage?.isReady) return;
                setAdjustments((prev) => {
                  const from = prev.toneVersion ?? 1;
                  const to = toneVersionAfterReset(prev.masks, from, fresh);
                  const reset = Object.fromEntries(keys.map((key) => [key, structuredClone(photoDefaults[key])]));
                  for (const slider of ['whites', 'shadows'] as const)
                    if (typeof reset[slider] === 'number')
                      reset[slider] = toneSliderIn(slider, reset[slider], fresh, to);
                  return withNewGrainStructure(prev, {
                    ...prev,
                    ...reset,
                    toneVersion: to,
                    masks: layersInToneVersion(prev.masks, from, to)
                  });
                });
              }}
            >
              {control(t('studio.develop.sliders.highlights'), 'highlights')}
              {control(t('studio.develop.sliders.shadows'), 'shadows')}
              {control(t('studio.develop.sliders.whites'), 'whites')}
              {control(t('studio.develop.sliders.blacks'), 'blacks')}
            </ToolGroup>
          )}
          {/* For a layer Exposure comes first (dodge and burn, Lightroom's
              masks); White balance follows it. */}
          {layer && whiteBalanceGroup}
          {inTab('all', 'layers') && (
            <ToolGroup
              key="presence"
              title="Presence"
              label={t('studio.develop.groups.presence')}
              toggle={toolSwitch('presence')}
              copy={photoOnly([
                ['clarity', t('adjustments.details.clarity')],
                ['structure', t('adjustments.details.structure')],
                ['dehaze', t('adjustments.details.dehaze')],
                ['vibrance', t('adjustments.color.vibrance')],
                ['saturation', t('adjustments.color.saturation')]
              ])}
              onReset={() =>
                reset([
                  'clarity',
                  'structure',
                  'dehaze',
                  'vibrance',
                  'saturation',
                  // The photo's Clarity, Vibrance and Dehaze responses and Structure travel go back to a new edit's;
                  // Vibrance, Structure and Dehaze only while no layer uses them (the layers follow the photo's).
                  ...(layer
                    ? ['hue']
                    : [
                        'clarityVersion',
                        ...(layersUseVibrance(adjustments) ? [] : ['vibranceVersion']),
                        ...(layersUseStructure(adjustments) ? [] : ['structureVersion']),
                        ...(layersUseDehaze(adjustments) ? [] : ['dehazeVersion'])
                      ])
                ])
              }
            >
              {control(t('adjustments.details.clarity'), 'clarity')}
              {control(t('adjustments.details.structure'), 'structure')}
              {control(t('adjustments.details.dehaze'), 'dehaze')}
              {control(t('adjustments.color.vibrance'), 'vibrance')}
              {control(t('adjustments.color.saturation'), 'saturation')}
              {/* Lightroom's local Hue: turns the layer's colours (Oklab LCh,
                  lightness and chroma kept). */}
              {layer && control(t('adjustments.color.hue'), 'hue', -180, 180, 1, 'hue')}
            </ToolGroup>
          )}
          {inTab('all') && (
            <ToolGroup
              key="toneCurve"
              title="Tone curve"
              label={t('studio.develop.groups.toneCurve')}
              toggle={toolSwitch('curves')}
              actions={!layer && targetToggle('curve', t('studio.develop.targeted.toneCurve'))}
              copy={photoOnly([
                ['curves', t('studio.develop.params.curves')],
                ['regionCurve', t('studio.develop.params.regionCurve')]
              ])}
              open={false}
              onReset={() =>
                change({
                  curves: structuredClone(INITIAL_ADJUSTMENTS.curves),
                  pointCurves: structuredClone(INITIAL_ADJUSTMENTS.curves),
                  parametricCurve: structuredClone(INITIAL_ADJUSTMENTS.parametricCurve),
                  curveMode: 'point',
                  ...(layer ? {} : { regionCurve: { ...INITIAL_REGION_CURVE } })
                })
              }
            >
              <PointCurve
                curves={values.curves}
                wholeCurves={!layer && (values.curves.version ?? 1) >= LONG_CURVE_VERSION}
                allowLongPaste={!layer}
                targeted={!layer}
                region={
                  layer
                    ? undefined
                    : {
                        ...INITIAL_REGION_CURVE,
                        ...(values.regionCurve as RegionCurve | undefined)
                      }
                }
                onRegionChange={layer ? undefined : (regionCurve) => change({ regionCurve })}
                disabled={!panelsReady}
                onInteraction={onInteraction}
                onChange={(curves) =>
                  change({
                    // An edit renders the whole curve (curves.version).
                    curves: {
                      ...curves,
                      version: editedCurvesVersion(values.curves)
                    },
                    pointCurves: curves,
                    curveMode: 'point'
                  })
                }
              />
              {!layer && (
                <ToolSliderContent>
                  <RegionCurveControls
                    targeted={targetToggle('regionCurve', t('studio.develop.targeted.regionCurve'))}
                    value={{
                      ...INITIAL_REGION_CURVE,
                      ...(values.regionCurve as RegionCurve | undefined)
                    }}
                    disabled={!panelsReady}
                    onInteraction={onInteraction}
                    onChange={(regionCurve) => change({ regionCurve })}
                  />
                </ToolSliderContent>
              )}
            </ToolGroup>
          )}
          {inTab('all') && !layer && (
            <StudioLevels
              key="levels"
              values={values}
              disabled={!panelsReady}
              change={change}
              onInteraction={onInteraction}
              toggle={toolSwitch('levels')}
              copy={photoOnly([['levels', t('studio.develop.params.levels')]])}
            />
          )}
          {inTab('color') && (
            <ToolGroup
              key="colorMixer"
              title="Color mixer"
              label={t('studio.develop.groups.colorMixer')}
              toggle={toolSwitch('colorMixer')}
              copy={photoOnly([['hsl', t('studio.develop.params.hsl')]])}
              open
              // Every slider at 0 renders alike in every mixer response: the
              // photo's reset takes a new edit's, unless a layer uses the
              // mixer (the layers follow the photo's response).
              onReset={() => reset(layer || layersUseMixer(adjustments) ? ['hsl'] : ['hsl', 'hslVersion'])}
            >
              {!layer && (
                <div className="studio-inline studio-tat-row">
                  <span>
                    <Crosshair size={12} /> {t('studio.develop.targeted.label')}
                  </span>
                  <span className="studio-tat-group">
                    {targetToggle('hue', t('studio.develop.targeted.hue'), 'H')}
                    {targetToggle('saturation', t('studio.develop.targeted.saturation'), 'S')}
                    {targetToggle('luminance', t('studio.develop.targeted.luminance'), 'L')}
                  </span>
                </div>
              )}
              <div className="studio-color-channels">
                {(
                  [
                    ['reds', '#dd6767'],
                    ['oranges', '#e6a461'],
                    ['yellows', '#dac878'],
                    ['greens', '#86bb77'],
                    ['aquas', '#72b9b9'],
                    ['blues', '#6d9cc9'],
                    ['purples', '#a18ac5'],
                    ['magentas', '#ca83b0']
                  ] as const
                ).map(([key, color]) => (
                  <button
                    key={key}
                    aria-label={t(`studio.develop.colorMixer.select.${key}`)}
                    aria-pressed={hsl === key}
                    style={{ '--swatch': color } as React.CSSProperties}
                    onClick={() => setHsl(key)}
                  />
                ))}
              </div>
              {(['hue', 'saturation', 'luminance'] as const).map((key) => (
                <AdjustmentControl
                  key={key}
                  label={t(`adjustments.color.${key}`)}
                  value={values.hsl[hsl][key]}
                  minTravel={HSL_TRAVEL_PT}
                  disabled={!panelsReady}
                  onInteraction={onInteraction}
                  peek
                  onChange={(v) =>
                    change({
                      hsl: {
                        ...values.hsl,
                        [hsl]: { ...values.hsl[hsl], [key]: v }
                      }
                    })
                  }
                />
              ))}
            </ToolGroup>
          )}
          {inTab('color', 'layers') && (
            <StudioColorEditor
              key="colorEditor"
              values={values}
              layerId={layer?.id}
              disabled={!panelsReady}
              change={change}
              onInteraction={onInteraction}
              toggle={toolSwitch('colorEditor')}
              copy={photoOnly([['colorRanges', t('studio.develop.params.colorRanges')]])}
            />
          )}
          {inTab('color', 'layers') && (
            <StudioColorGrading
              key="colorGrading"
              values={values}
              disabled={!panelsReady}
              change={change}
              onInteraction={onInteraction}
              toggle={toolSwitch('colorGrading')}
              copy={photoOnly([['colorGrading', t('studio.develop.params.colorGrading')]])}
              resetsResponse={!layer && !layersUseGrading(adjustments)}
            />
          )}
          {inTab('color') && !layer && (
            <StudioBlackAndWhite
              key="blackAndWhite"
              targeted={targetToggle('grayMixer', t('studio.develop.targeted.bwMix'))}
              values={values}
              disabled={!panelsReady}
              change={change}
              onInteraction={onInteraction}
              copy={photoOnly([
                ['blackAndWhite', t('studio.develop.params.blackAndWhite')],
                ['grayMixer', t('studio.develop.params.bwMix')],
                ['blackAndWhiteToning', t('studio.develop.params.bwToning')]
              ])}
            />
          )}
          {inTab('color') && !layer && (
            <StudioCalibration
              key="calibration"
              values={adjustments}
              disabled={!panelsReady}
              change={change}
              onInteraction={onInteraction}
              toggle={toolSwitch('calibration')}
              copy={photoOnly([['colorCalibration', t('studio.develop.params.calibration')]])}
            />
          )}
          {tab === 'retouch' && !layer && selectedImage && (
            <ToolGroup
              key="spotRemoval"
              title="Spot removal"
              label={t('studio.tools.bar.spot.label')}
              open
              expand={isSpotToolActive}
              onReset={resetSpotSettings}
              before={false}
            >
              <StudioSpotPanel />
            </ToolGroup>
          )}
          {tab === 'retouch' && !layer && (
            // Capture One's Retouch Faces (Skin): per face or all faces.
            // Only in its own tab: showing it finds the photo's faces.
            <ToolGroup
              key="faceRetouch"
              title="Face retouch"
              label={t('studio.develop.groups.faceRetouch')}
              open
              onReset={() => change({ faceRetouch: null })}
            >
              <StudioFaceRetouch onInteraction={onInteraction} />
            </ToolGroup>
          )}
          {inTab('detail') && (
            <ToolGroup
              key="sharpening"
              title="Sharpening"
              label={t('adjustments.details.sharpening')}
              toggle={toolSwitch('sharpening')}
              open
              copy={photoOnly([
                ['sharpness', t('adjustments.effects.amount')],
                ['sharpenRadius', t('studio.develop.sliders.radius')],
                ['sharpenDetail', t('studio.develop.sliders.detail')],
                ['sharpenMasking', t('studio.develop.sliders.masking')],
                ['sharpnessThreshold', t('adjustments.details.threshold')],
                ['sharpnessFalloff', t('studio.develop.sliders.falloff')]
              ])}
              onReset={() =>
                reset(
                  layer
                    ? ['sharpness', 'sharpnessThreshold']
                    : [
                        'sharpness',
                        'sharpenRadius',
                        'sharpenDetail',
                        'sharpenMasking',
                        'sharpnessThreshold',
                        'sharpnessFalloff',
                        // The photo's sharpening response goes back to a new edit's.
                        'sharpenVersion'
                      ]
                )
              }
            >
              {/* Lightroom's range (to 150) from response 2 on, which is
                  measured against Camera Raw up to 150; response 1's halos
                  grew with the amount. Layers add -100 to 100. */}
              {control(
                t('adjustments.effects.amount'),
                'sharpness',
                -100,
                !layer && ((values.sharpenVersion as number | undefined) ?? 1) >= 2 ? 150 : 100
              )}
              {/* Lightroom's Radius / Detail / Masking act on the whole photo. */}
              {!layer && control(t('studio.develop.sliders.radius'), 'sharpenRadius', 0.5, 3, 0.1)}
              {!layer && control(t('studio.develop.sliders.detail'), 'sharpenDetail', 0, 100)}
              {!layer && control(t('studio.develop.sliders.masking'), 'sharpenMasking', 0, 100)}
              {control(t('adjustments.details.threshold'), 'sharpnessThreshold', 0, 80)}
              {/* Capture One's Sharpness Falloff, for softer lens corners. */}
              {!layer && control(t('studio.develop.sliders.falloff'), 'sharpnessFalloff', 0, 100)}
            </ToolGroup>
          )}
          {inTab('detail') && (
            <ToolGroup
              key="noiseReduction"
              title="Noise reduction"
              label={t('studio.develop.groups.noiseReduction')}
              toggle={toolSwitch('noiseReduction')}
              open
              onUserOpen={() => void refreshFullDenoiseMemory()}
              copy={photoOnly([
                ['aiDenoise', t('studio.develop.sliders.aiDenoise')],
                ['lumaNoiseReduction', t('adjustments.details.luminance')],
                ['lumaNoiseDetail', t('studio.develop.params.lumaDetail')],
                ['lumaNoiseContrast', t('studio.develop.params.lumaContrast')],
                ['colorNoiseReduction', t('adjustments.details.color')],
                ['colorNoiseDetail', t('studio.develop.params.colorDetail')],
                ['colorNoiseSmoothness', t('studio.develop.params.colorSmoothness')]
              ])}
              onReset={() =>
                reset([
                  'aiDenoise',
                  'lumaNoiseReduction',
                  'colorNoiseReduction',
                  'lumaNoiseDetail',
                  'lumaNoiseContrast',
                  'colorNoiseDetail',
                  'colorNoiseSmoothness',
                  // The photo's colour and luminance noise filters and AI
                  // Denoise version go back to a new edit's.
                  ...(layer ? [] : ['colorNoiseVersion', 'lumaNoiseVersion', 'aiDenoiseVersion', 'aiDenoiseQuality'])
                ])
              }
            >
              {/* AI Denoise works on the RAW mosaic before demosaicing, so it
                  is photo-wide and develops the photograph again. */}
              {!layer && selectedImage?.isRaw && (
                <>
                  {control(t('studio.develop.sliders.aiDenoise'), 'aiDenoise', 0, 100)}
                  {/* Which network: stored in the recipe, so every export
                      renders it; a photo without the key renders Full.
                      X-Trans photos have one network, so no choice. */}
                  {sensorDeferred && (
                    <p className="studio-help" role="status">
                      {t('studio.develop.noise.sensorDeferred')}
                    </p>
                  )}
                  {sensor === 'unknown' && !offline && (
                    <p className="studio-help" role="status">
                      {t('studio.develop.noise.sensorReadFailed')}
                    </p>
                  )}
                  {sensor === 'xTrans' && <p className="studio-help">{t('studio.develop.noise.xtransHint')}</p>}
                  {(sensor === 'bayer' || sensorDeferred) && (
                    <>
                      <label className="studio-inline">
                        <span>{t('studio.develop.noise.quality')}</span>
                        <select
                          aria-label={t('studio.develop.noise.qualityAria')}
                          value={shownAiDenoiseQuality}
                          disabled={!panelsReady}
                          onChange={(e) => {
                            const quality = e.target.value as AiDenoiseQuality;
                            if (quality !== 'full') {
                              change({ aiDenoiseQuality: quality });
                              return;
                            }
                            // Choosing Full starts its run at once: its
                            // memory note is asked and shown first (WINMEM1).
                            const path = selectedImage?.path;
                            void refreshFullDenoiseMemory().then(() => {
                              if (useEditorStore.getState().selectedImage?.path === path) {
                                latestChange.current({ aiDenoiseQuality: 'full' });
                              }
                            });
                          }}
                        >
                          <option value="full">{t('studio.develop.noise.qualityFull')}</option>
                          <option value="fast">{t('studio.develop.noise.qualityFast')}</option>
                        </select>
                      </label>
                      {!sensorDeferred && (
                        <p className="studio-help">
                          {t(
                            shownAiDenoiseQuality === 'fast'
                              ? 'studio.develop.noise.qualityFastHint'
                              : 'studio.develop.noise.qualityFullHint'
                          )}
                        </p>
                      )}
                      {!sensorDeferred && fullDenoiseOnCpu && shownAiDenoiseQuality === 'full' && (
                        <p className="studio-help" role="status">
                          {t('studio.develop.noise.fullOnCpuHint')}
                        </p>
                      )}
                      {!sensorDeferred && fullDenoiseMemory && (
                        <p className="studio-help" role="status">
                          {t('studio.develop.noise.fullMemoryHint', {
                            need: gigabytes(fullDenoiseMemory.needMb),
                            free: gigabytes(fullDenoiseMemory.availableMb)
                          })}
                        </p>
                      )}
                    </>
                  )}
                  {aiDenoiseBusy && (
                    <p className="studio-help" role="status">
                      {t('studio.develop.noise.denoising')}
                    </p>
                  )}
                </>
              )}
              {control(t('adjustments.details.luminance'), 'lumaNoiseReduction', 0)}
              {/* Lightroom's refinements, photo-wide (layers have amounts). */}
              {!layer && (
                <ToolSliderOrder className="studio-subcontrols" group="lumaNoise">
                  {refinement(
                    t('studio.develop.sliders.detail'),
                    'lumaNoiseDetail',
                    50,
                    t('studio.develop.noise.lumaDetailAria'),
                    !values.lumaNoiseReduction
                  )}
                  {refinement(
                    t('studio.develop.sliders.contrast'),
                    'lumaNoiseContrast',
                    0,
                    t('studio.develop.noise.lumaContrastAria'),
                    !values.lumaNoiseReduction
                  )}
                </ToolSliderOrder>
              )}
              {control(t('adjustments.details.color'), 'colorNoiseReduction', 0)}
              {!layer && (
                <ToolSliderOrder className="studio-subcontrols" group="colorNoise">
                  {refinement(
                    t('studio.develop.sliders.detail'),
                    'colorNoiseDetail',
                    50,
                    t('studio.develop.noise.colorDetailAria'),
                    !values.colorNoiseReduction
                  )}
                  {refinement(
                    t('studio.develop.sliders.smoothness'),
                    'colorNoiseSmoothness',
                    50,
                    t('studio.develop.noise.colorSmoothnessAria'),
                    !values.colorNoiseReduction
                  )}
                </ToolSliderOrder>
              )}
            </ToolGroup>
          )}
          {inTab('detail') && !layer && (
            <ToolGroup
              key="grain"
              title="Grain"
              label={t('adjustments.effects.grain')}
              open={false}
              copy={photoOnly([
                ['grainAmount', t('adjustments.effects.grain')],
                ['grainSize', t('studio.develop.params.grainSize')],
                ['grainRoughness', t('adjustments.effects.roughness')],
                ['grainStructure', t('studio.develop.effects.grainStructure')],
                ['grainColor', t('studio.develop.effects.grainColor')]
              ])}
              onReset={() =>
                reset(['grainAmount', 'grainSize', 'grainRoughness', 'grainStructure', 'grainColor', 'grainVersion'])
              }
            >
              {control(t('adjustments.effects.grain'), 'grainAmount', 0)}
              {control(t('adjustments.effects.size'), 'grainSize', 0)}
              {control(t('adjustments.effects.roughness'), 'grainRoughness', 0)}
              {/* Film grain (version 3, notes: reference/grain.md): Colour
                  sets how independent the dye layers' grain is. */}
              {isFilmGrain(values as Partial<Adjustments>) &&
                control(t('studio.develop.effects.grainColor'), 'grainColor', 0, 100)}
              {/* Grain structures (notes: reference/grain.md): Even is the
                  original grain; the others are own procedural grains that
                  cover characters Lightroom's sliders cannot reach. */}
              {!isFilmGrain(values as Partial<Adjustments>) && (
                <label className="studio-inline">
                  <span>{t('studio.develop.effects.grainStructure')}</span>
                  <select
                    aria-label={t('studio.develop.effects.grainStructure')}
                    value={effectiveGrainStructure(values as Partial<Adjustments>)}
                    disabled={!panelsReady}
                    onChange={(e) =>
                      change({
                        grainStructure: e.target.value as GrainStructure
                      })
                    }
                  >
                    <option value="even">{t('studio.develop.effects.grainStructures.even')}</option>
                    <option value="soft">{t('studio.develop.effects.grainStructures.soft')}</option>
                    <option value="clumped">{t('studio.develop.effects.grainStructures.clumped')}</option>
                    <option value="speckled">{t('studio.develop.effects.grainStructures.speckled')}</option>
                    <option value="gritty">{t('studio.develop.effects.grainStructures.gritty')}</option>
                  </select>
                </label>
              )}
            </ToolGroup>
          )}
          {inTab('detail') && !layer && (
            <StudioDefringe
              key="defringe"
              values={values}
              disabled={!panelsReady}
              change={change}
              onInteraction={onInteraction}
              copy={photoOnly([
                ['defringePurpleAmount', t('studio.develop.params.purpleAmount')],
                ['defringePurpleHueLo', t('studio.develop.params.purpleHueFrom')],
                ['defringePurpleHueHi', t('studio.develop.params.purpleHueTo')],
                ['defringeGreenAmount', t('studio.develop.params.greenAmount')],
                ['defringeGreenHueLo', t('studio.develop.params.greenHueFrom')],
                ['defringeGreenHueHi', t('studio.develop.params.greenHueTo')]
              ])}
            />
          )}
          {inTab('detail') && layer && (
            // Lightroom's local Defringe: above 0 colour fringes along edges
            // lose their colour (any hue; a coloured object keeps its edge),
            // below 0 the photo's Defringe is held back here.
            <ToolGroup
              key="layerDefringe"
              title="Defringe"
              label={t('studio.develop.groups.defringe')}
              onReset={() => reset(['defringe'])}
            >
              {control(t('studio.develop.groups.defringe'), 'defringe')}
            </ToolGroup>
          )}
          {inTab('detail') && (
            <ToolGroup
              key="moire"
              title="Moiré"
              label={t('studio.develop.groups.moire')}
              open={false}
              copy={photoOnly([
                ['moireAmount', t('adjustments.effects.amount')],
                ['moirePattern', t('studio.develop.sliders.pattern')]
              ])}
              onReset={() => reset(['moireAmount', 'moirePattern'])}
            >
              {control(t('adjustments.effects.amount'), 'moireAmount', 0)}
              {control(t('studio.develop.sliders.pattern'), 'moirePattern', 0)}
            </ToolGroup>
          )}
          {tab === 'geometry' && (
            <ToolGroup
              key="crop"
              title="Crop"
              label={t('studio.develop.groups.crop')}
              before={false}
              onReset={() =>
                change({
                  ...Object.fromEntries(
                    ['rotation', 'orientationSteps', 'flipHorizontal', 'flipVertical'].map((key) => [
                      key,
                      structuredClone(defaults[key])
                    ])
                  ),
                  // The camera's crop, unturned (src/utils/cameraCrop.ts).
                  ...cropResetValues(selectedImage, values.sourceFrameVersion as number | undefined, 0)
                })
              }
            >
              <StudioCropControls />
            </ToolGroup>
          )}
          {tab === 'geometry' && (
            <ToolGroup
              key="geometry"
              title="Geometry"
              label={t('studio.develop.groups.geometry')}
              onReset={() =>
                reset([
                  'transformDistortion',
                  'transformVertical',
                  'transformHorizontal',
                  'transformRotate',
                  'transformScale',
                  'transformAspect',
                  'transformXOffset',
                  'transformYOffset',
                  'guidedPerspective'
                ])
              }
            >
              <StudioUpright />
              {/* Lightroom's manual Transform sliders, on top of Upright. */}
              <div className="studio-subheading">{t('studio.develop.geometry.transform')}</div>
              {/* Lightroom's manual Distortion, fitted to Camera Raw; the frame
                  is filled without blank corners (Capture One). */}
              {control(t('studio.develop.sliders.distortion'), 'transformDistortion')}
              {control(t('studio.develop.sliders.vertical'), 'transformVertical')}
              {control(t('studio.develop.sliders.horizontal'), 'transformHorizontal')}
              {control(t('studio.develop.sliders.rotation'), 'transformRotate', -45, 45, 0.1)}
              {control(t('studio.develop.sliders.aspect'), 'transformAspect')}
              {control(t('studio.develop.sliders.scale'), 'transformScale', 50, 150)}
              {control(t('studio.develop.sliders.offsetX'), 'transformXOffset')}
              {control(t('studio.develop.sliders.offsetY'), 'transformYOffset')}
            </ToolGroup>
          )}
          {tab === 'geometry' && <StudioLensCorrection key="lens" />}
          {inTab('all') && !layer && (
            <ToolGroup
              key="vignette"
              title="Vignette"
              label={t('adjustments.effects.vignette')}
              open={false}
              copy={photoOnly([
                ['vignetteAmount', t('adjustments.effects.vignette')],
                ['vignetteMidpoint', t('adjustments.effects.midpoint')],
                ['vignetteRoundness', t('adjustments.effects.roundness')],
                ['vignetteFeather', t('adjustments.effects.feather')],
                ['vignetteStyle', t('studio.develop.effects.style')],
                ['vignetteHighlights', t('studio.develop.sliders.highlights')]
              ])}
              onReset={() =>
                reset([
                  'vignetteAmount',
                  'vignetteMidpoint',
                  'vignetteRoundness',
                  'vignetteFeather',
                  'vignetteStyle',
                  'vignetteHighlights'
                ])
              }
            >
              {control(t('adjustments.effects.vignette'), 'vignetteAmount')}
              {control(t('adjustments.effects.midpoint'), 'vignetteMidpoint', 0)}
              {control(t('adjustments.effects.roundness'), 'vignetteRoundness')}
              {control(t('adjustments.effects.feather'), 'vignetteFeather', 0)}
              <label className="studio-inline">
                <span>{t('studio.develop.effects.style')}</span>
                <select
                  aria-label={t('studio.develop.effects.vignetteStyle')}
                  value={(values.vignetteStyle as string) ?? 'highlightPriority'}
                  disabled={!panelsReady}
                  onChange={(e) =>
                    change({
                      vignetteStyle: e.target.value as Adjustments['vignetteStyle']
                    })
                  }
                >
                  <option value="highlightPriority">{t('studio.develop.effects.styles.highlightPriority')}</option>
                  <option value="colorPriority">{t('studio.develop.effects.styles.colorPriority')}</option>
                  <option value="paintOverlay">{t('studio.develop.effects.styles.paintOverlay')}</option>
                </select>
              </label>
              {values.vignetteStyle !== 'paintOverlay' &&
                control(t('studio.develop.sliders.highlights'), 'vignetteHighlights', 0)}
            </ToolGroup>
          )}
          {inTab('all') && !layer && (
            <ToolGroup
              key="lightEffects"
              title="Light effects"
              label={t('studio.develop.groups.lightEffects')}
              open={false}
              copy={photoOnly([
                ['glowAmount', t('adjustments.effects.glow')],
                ['halationAmount', t('adjustments.effects.halation')],
                ['flareAmount', t('studio.develop.sliders.lightFlare')]
              ])}
              onReset={() => reset(['glowAmount', 'halationAmount', 'flareAmount'])}
            >
              {control(t('adjustments.effects.glow'), 'glowAmount', 0)}
              {control(t('adjustments.effects.halation'), 'halationAmount', 0)}
              {control(t('studio.develop.sliders.lightFlare'), 'flareAmount', 0)}
            </ToolGroup>
          )}
          {inTab('all') && !layer && (
            <ToolGroup
              key="lut"
              title="LUT"
              label={t('adjustments.effects.lut')}
              open={false}
              copy={photoOnly([
                ['lutPath', 'LUT'],
                ['lutIntensity', t('studio.develop.params.lutAmount')]
              ])}
              onReset={() =>
                reset(['lutPath', 'lutName', 'lutSize', 'lutData', 'lutIntensity', 'lutIsSceneReferred', 'lutVersion'])
              }
            >
              <StudioLut disabled={!panelsReady} onInteraction={onInteraction} />
            </ToolGroup>
          )}
          {inTab('all') && !layer && (
            <ToolGroup
              key="relight"
              title="Relight"
              onOpenChange={setRelightPanelOpen}
              label={t('studio.relight.title')}
              open={false}
              toggle={toolSwitch('relight')}
              copy={photoOnly([
                ['relightLights', t('studio.relight.title')],
                ['relightOriginalLight', t('studio.relight.originalLight')],
                ['relightDepthAmount', t('studio.relight.depthAmount')],
                ['relightSkinReflections', t('studio.relight.skinReflections')]
              ])}
              onReset={() =>
                change({
                  relightLights: [],
                  relightDepth: undefined,
                  relightDepthAmount: 60,
                  relightSkinReflections: undefined,
                  relightOriginalLight: 100
                })
              }
            >
              <StudioRelight key={selectedImage?.path} disabled={!panelsReady} onInteraction={onInteraction} />
            </ToolGroup>
          )}
        </ToolColumn>
      </div>
      {/* Snapshots and History stay in reach in every tab, under the tools
          that scroll (Lightroom keeps them in Develop's left column; the UT
          use test found them folded at the end of a long tab). */}
      <div className="studio-develop-dock" inert={!arranging && Boolean(selectedImage && !selectedImage.isReady)}>
        <ToolColumn scope="develop:dock" arrangeable>
          <StudioSnapshots key="snapshots" />
          <StudioHistory key="history" />
        </ToolColumn>
      </div>
    </div>
  );
}
