import { Adjustments, INITIAL_ADJUSTMENTS, RAW_DETAIL_DEFAULTS } from './adjustments';

/**
 * Recipe keys that place the photograph in the frame: crop, orientation,
 * transform and lens geometry. The unedited view ("before") keeps them from
 * the edit so it shows the same framing. Must include SPLIT_FRAMING_KEYS
 * (src-tauri/src/editor_preview.rs) and GEOMETRY_KEYS
 * (crates/engine/src/cache_utils.rs): the native split draws the before only
 * beside frames whose keys match (checked by beforeAfter.test.ts).
 */
export const BEFORE_FRAMING_KEYS: Array<keyof Adjustments> = [
  'crop',
  'rotation',
  'flipHorizontal',
  'flipVertical',
  'orientationSteps',
  'aspectRatio',
  'transformDistortion',
  'perspectiveFocalLength',
  'transformVertical',
  'transformHorizontal',
  'transformRotate',
  'transformAspect',
  'transformScale',
  'transformXOffset',
  'transformYOffset',
  'lensDistortionAmount',
  'lensVignetteAmount',
  'lensManualVignetteAmount',
  'lensManualVignetteMidpoint',
  'lensTcaAmount',
  'lensDistortionParams',
  'lensCorrectionMode',
  'lensMaker',
  'lensModel',
  'lensDistortionEnabled',
  'lensTcaEnabled',
  'autoChromaticAberration',
  'autoCaVersion',
  'fringeVersion',
  'lensVignetteEnabled',
  'guidedPerspective',
  // The frame of the RAW (ADR 0020): both sides show the same source.
  'sourceFrameVersion'
];

/** Stable JSON of a value: object keys sorted, undefined as null. */
const stable = (value: unknown): string =>
  JSON.stringify(value ?? null, (_, v) =>
    v && typeof v === 'object' && !Array.isArray(v)
      ? Object.fromEntries(
          Object.keys(v)
            .sort()
            .map((k) => [k, v[k] ?? null])
        )
      : (v ?? null)
  );

/** How a recipe frames the photograph (its `BEFORE_FRAMING_KEYS`), as a
 * string: equal for recipes that place it alike. */
export function framingSignature(adjustments: Partial<Adjustments>): string {
  const record = adjustments as Record<string, unknown>;
  return stable(BEFORE_FRAMING_KEYS.map((key) => record[key]));
}

/** Framing keys that change only the brightness of the photograph's pixels
 * (lens and manual vignetting), not where they sit. The before keeps them
 * from the edit; a frame's placement leaves them out. Mirrors
 * BRIGHTNESS_ONLY_FRAMING_KEYS (src-tauri/src/editor_preview.rs). */
export const BRIGHTNESS_ONLY_FRAMING_KEYS: Array<keyof Adjustments> = [
  'lensVignetteAmount',
  'lensVignetteEnabled',
  'lensManualVignetteAmount',
  'lensManualVignetteMidpoint'
];

const PLACEMENT_KEYS = BEFORE_FRAMING_KEYS.filter((key) => !BRIGHTNESS_ONLY_FRAMING_KEYS.includes(key));

/** Where a recipe places the photograph's pixels (`framingSignature`
 * without the brightness-only keys; `placement_key` natively): a whole frame
 * is drawn beneath a region frame only with the same, so a flip, rotation,
 * crop or warp never pairs two framings, while vignetting (as an exposure
 * edit) keeps the whole frame beneath. */
export function placementSignature(adjustments: Partial<Adjustments>): string {
  const record = adjustments as Record<string, unknown>;
  return stable(PLACEMENT_KEYS.map((key) => record[key]));
}

/**
 * The recipe shown as "before": the photograph as imported (the defaults
 * with the edit's framing, so both sides show the same part of the
 * photograph; for a RAW with the import detail defaults, `RAW_DETAIL_DEFAULTS`:
 * capture sharpening and noise reduction, as Lightroom's and Capture One's
 * before), or a snapshot compared with (`snapshot`, framed like the edit:
 * `beforeSnapshot`; its AI bitmaps under ids of their own:
 * `beforeSnapshotAdjustments`).
 */
export function originalPreviewAdjustments(
  adjustments: Adjustments,
  snapshot?: Adjustments | null,
  isRaw = false
): Adjustments {
  const original: Adjustments = { ...(snapshot ?? INITIAL_ADJUSTMENTS) };
  const target = original as unknown as Record<string, unknown>;
  for (const key of BEFORE_FRAMING_KEYS) target[key] = adjustments[key];
  // The unedited photograph through the photo's render pipeline (warps keep
  // wide-gamut colour from 2), so before and after differ by the edit only;
  // a snapshot keeps its own, as it looked.
  if (!snapshot) {
    original.renderVersion = adjustments.renderVersion;
    // The colour noise version picks the decode too (multi-scale: no
    // decode-time chroma clean-up): with the edit's, the before develops from
    // the decode Develop holds, at full size on Linux too, where another
    // version decoded a quarter-size proxy for the 100 % before (LNX1).
    original.colorNoiseVersion = adjustments.colorNoiseVersion;
    if (isRaw) {
      // As imported: the detail the RAW got at import, through the edit's
      // algorithm versions, so the sides differ by the edit only.
      Object.assign(original, RAW_DETAIL_DEFAULTS);
      original.sharpenVersion = adjustments.sharpenVersion;
      original.lumaNoiseVersion = adjustments.lumaNoiseVersion;
    }
    // As imported includes the develop defaults its edit began with (its
    // record), never the defaults of today (src/utils/developDefaults.ts).
    const defaults = adjustments.developDefaults?.length ? adjustments.developDefaultsSettings : null;
    if (defaults) {
      Object.assign(original, structuredClone(defaults));
      // The decode stays Develop's (see above).
      original.colorNoiseVersion = adjustments.colorNoiseVersion;
    }
  }
  return original;
}

/** Where the split divider starts: the middle, as in Capture One and Lightroom. */
export const DEFAULT_SPLIT_POSITION = 0.5;
/** How before and after share the viewer: a divider over one photograph
 * (left-right, top-bottom) or two panes beside each other, each the whole
 * photograph at the same zoom and pan (side-by-side, Lightroom's Before/After
 * Left/Right). */
export type SplitOrientation = 'left-right' | 'top-bottom' | 'side-by-side';
export type CompareMode = 'off' | SplitOrientation;
/** The compare menu's entries and the cycle's order (Shift+Y). */
export const COMPARE_MODES: CompareMode[] = ['off', 'left-right', 'top-bottom', 'side-by-side'];

/** The shortcut that shows each mode directly (and turns it off again). */
export const COMPARE_MODE_ACTIONS: Record<SplitOrientation, string> = {
  'left-right': 'compare_left_right',
  'top-bottom': 'compare_top_bottom',
  'side-by-side': 'compare_side_by_side'
};

/** The mode after `mode` in the cycle: Off → left-right → top-bottom → side-by-side → Off. */
export function nextCompareMode(mode: CompareMode): CompareMode {
  return COMPARE_MODES[(COMPARE_MODES.indexOf(mode) + 1) % COMPARE_MODES.length];
}

/** A stored layout, or left-right for anything else. */
export function parseSplitOrientation(value: unknown): SplitOrientation {
  return value === 'top-bottom' || value === 'side-by-side' ? value : 'left-right';
}

/** A divider position as a share (0–1) of the viewer's width. */
export function clampSplitPosition(position: number): number {
  if (!Number.isFinite(position)) return DEFAULT_SPLIT_POSITION;
  return Math.min(1, Math.max(0, position));
}

/** The divider position for a pointer at `clientX` over a viewer at `rect`. */
export function splitPositionAt(clientX: number, rect: { left: number; width: number }): number {
  if (!(rect.width > 0)) return DEFAULT_SPLIT_POSITION;
  return clampSplitPosition((clientX - rect.left) / rect.width);
}

/**
 * The divider's screen x in device pixels for the native display (the unit
 * of its image rect). The divider belongs to the viewer, not the photograph:
 * it stays where it was put while the photograph is panned or zoomed.
 */
export function splitScreenX(rect: { left: number; width: number }, position: number, dpr: number): number {
  return (rect.left + clampSplitPosition(position) * rect.width) * dpr;
}

/** Viewer-fixed divider expressed in the browser image's local coordinates. */
export function browserSplitWidth(
  position: number,
  size: { containerWidth: number; offsetX: number; width: number },
  transform: { scale: number; positionX: number }
): number {
  if (!(transform.scale > 0)) return 0;
  return Math.max(
    0,
    Math.min(
      size.width,
      (clampSplitPosition(position) * size.containerWidth - transform.positionX) / transform.scale - size.offsetX
    )
  );
}

/**
 * Linux composes developed browser previews; other platforms use the native
 * GPU display for the split.
 */
export function splitViewAvailable(
  useWgpuRenderer: boolean | undefined | null,
  osPlatform: string | null | undefined
): boolean {
  return osPlatform === 'linux' || useWgpuRenderer !== false;
}

/** Arrow keys move a focused divider by a small step, Shift by a larger one. */
export function nudgeSplitPosition(
  position: number,
  key: string,
  shift: boolean,
  orientation: SplitOrientation = 'left-right'
): number | null {
  // Side by side has no divider to move.
  if (orientation === 'side-by-side') return null;
  const step = shift ? 0.1 : 0.01;
  const backward = orientation === 'top-bottom' ? 'ArrowUp' : 'ArrowLeft';
  const forward = orientation === 'top-bottom' ? 'ArrowDown' : 'ArrowRight';
  switch (key) {
    case backward:
      return clampSplitPosition(position - step);
    case forward:
      return clampSplitPosition(position + step);
    case 'Home':
      return 0;
    case 'End':
      return 1;
    default:
      return null;
  }
}

/** A fitted photograph in its viewer (useImageRenderSize's RenderSize). */
type FitSize = {
  width: number;
  height: number;
  offsetX: number;
  offsetY: number;
  containerWidth: number;
  containerHeight: number;
};

/**
 * The transform that shows the photograph at the same magnification (CSS
 * pixels per photo pixel) with the point `a`, `b` (shares of the photo) at
 * the viewer's centre, after its fit changed from `old` to `next`.
 */
export function keepMagnification(old: FitSize, next: FitSize, scale: number, a: number, b: number) {
  return anchoredAt(next, scale * (old.width / next.width), a, b);
}

/** The transform at `scale` with the photo point `a`, `b` (shares of the
 * photo) at the centre of the viewer `fit`. */
export function anchoredAt(fit: FitSize, scale: number, a: number, b: number) {
  return {
    scale,
    x: fit.containerWidth / 2 - scale * (fit.offsetX + a * fit.width),
    y: fit.containerHeight / 2 - scale * (fit.offsetY + b * fit.height)
  };
}
