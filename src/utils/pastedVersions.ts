/**
 * Version keys carried by pasted settings (tool copy, presets, Edit all
 * selected) as a photograph takes them: a version key goes with the values
 * it renders only when nothing the paste leaves on the photograph renders
 * with it; otherwise the photograph keeps its own and the pasted values are
 * re-expressed in that response. The editor's half of the backend's
 * `pasted_versions::express_pasted` (crates/engine/src/pasted_versions.rs);
 * both are checked against crates/engine/tests/data/pasted_versions.json.
 */
import {
  CLARITY_VERSION,
  COLOR_NOISE_VERSION,
  KEYLESS_EDIT_COLOR_NOISE_VERSION,
  DEFRINGE_VERSION,
  MANUAL_CA_VERSION,
  DEHAZE_VERSION,
  HSL_VERSION,
  COLOR_GRADING_VERSION,
  LUMA_NOISE_VERSION,
  SHARPEN_VERSION,
  STRUCTURE_VERSION,
  TEMPERATURE_VERSION,
  TINT_VERSION,
  TONE_VERSION,
  VIBRANCE_VERSION,
  SHADOWS_TRAVEL_TONE_VERSION,
  WHITES_EDGE_CAP_TONE_VERSION,
  PIXEL_ANCHOR_TONE_VERSION,
  HIGHLIGHTS_EDGE_FALLBACK_TONE_VERSION,
  EDGE_LEVEL_TONE_VERSION,
  SHADOWS_EXPOSURE_TONE_VERSION,
  SHADOWS_REGION_TONE_VERSION,
  SHADOWS_DEEP_TONE_VERSION,
  ADAPTIVE_WHITES_BLACKS_TONE_VERSION,
  HIGHLIGHTS_SHADOWS_TONE_VERSION,
  WHITES_TRAVEL_TONE_VERSION,
  isNewRecipe,
  shadowsAmountV21,
  shadowsValueV21,
  whitesAmountV17,
  whitesValueV17,
  withCarriedBlacksFor,
  withCarriedWhitesFor,
  type Adjustments
} from './adjustments';

/** The photograph pasted onto. */
export interface PasteTarget {
  /** Its recipe before the paste (a style it replaces taken back). */
  recipe: Partial<Adjustments> | null | undefined;
  /** A RAW file: Sharpening and Luminance noise reduction without a value are its defaults. */
  isRaw: boolean;
  /** Pasted layers replace all of its own (else they join them). */
  replaceLayers: boolean;
  /** It has no edit yet and takes every pasted version (default: `recipe` is none or a new recipe). */
  isNew?: boolean;
  /** A style: its nested settings join the photograph's own setting by
   * setting (a colour mixer's other colours stay) instead of replacing them. */
  mergeGroups?: boolean;
}

type Translate = (value: number, from: number, to: number, slider: string) => number;

interface VersionKey {
  key: string;
  /** The newest version this build renders (a recipe's is clamped to it). */
  newest: number;
  /** `always`: the key changes how the photograph renders without any slider. */
  users: 'always' | { global: string[]; layer: string[] };
  translated: string[];
  translate?: Translate;
}

/** Structure version 2's amount for the slider value (the engine's `structure_amount_v2`). */
export const structureAmountV2 = (value: number): number => {
  const v = Math.min(Math.max(value, -100), 100);
  const [a, b] = v >= 0 ? [0.45, -0.00155] : [0.6, -0.0019];
  return Math.sign(v) * (a * Math.abs(v) + b * v * v);
};

/** The version-2 Structure value whose amount is `amount` (the engine's `structure_value_v2`). */
export const structureValueV2 = (amount: number): number => {
  const [a, b, reach] =
    amount >= 0 ? [0.45, -0.00155, structureAmountV2(100)] : [0.6, -0.0019, -structureAmountV2(-100)];
  const target = Math.min(Math.abs(amount), reach);
  if (target === 0) return 0;
  const x = (-a + Math.sqrt(a * a + 4 * b * target)) / (2 * b);
  let value = Math.sign(amount) * Math.min(x, 100);
  const wanted = Math.fround(Math.sign(amount) * target);
  for (let i = 0; i < 8; i++) {
    const got = Math.fround(structureAmountV2(value));
    if (got === wanted) break;
    const step = Number.EPSILON * Math.max(Math.abs(value), 1);
    value += got < wanted ? step : -step;
  }
  return value;
};

const translateStructure: Translate = (value, from, to) => {
  if (from <= 1 === to <= 1) return value;
  const strength = from <= 1 ? value : structureAmountV2(value);
  return to <= 1 ? strength : structureValueV2(strength);
};

/** Whites and Shadows: the amount version `from` renders, as `to`'s slider
 * value. (Blacks travel as amounts, expressed once the keys are decided:
 * `withCarriedBlacksFor`.) */
const translateTone: Translate = (value, from, to, slider) => {
  if (slider === 'shadows') {
    const amount = from >= SHADOWS_TRAVEL_TONE_VERSION ? shadowsAmountV21(value) : value;
    return to >= SHADOWS_TRAVEL_TONE_VERSION ? shadowsValueV21(amount) : amount;
  }
  const amount = from >= WHITES_TRAVEL_TONE_VERSION ? whitesAmountV17(value) : value;
  return to >= WHITES_TRAVEL_TONE_VERSION ? whitesValueV17(amount) : amount;
};

/** Lightroom/Camera Raw raised Dehaze in Dehaze 5's and 3's (also 4's)
 * travel: (|Lightroom|, |Rawtonic|) knots, as the engine's
 * `LIGHTROOM_DEHAZE_V5` / `LIGHTROOM_DEHAZE_V3` (the importer's map). */
const LIGHTROOM_DEHAZE_V5: [number, number][] = [
  [50, 35],
  [100, 95]
];
const LIGHTROOM_DEHAZE_V3: [number, number][] = [
  [50, 30],
  [100, 65]
];

/** `x` through `knots` (rising pairs, piecewise linear through 0, the last
 * segment's slope beyond). */
const through = (knots: [number, number][], x: number): number => {
  let [x0, y0] = [0, 0];
  for (const [x1, y1] of knots) {
    if (x <= x1) return y0 + ((y1 - y0) * (x - x0)) / (x1 - x0);
    [x0, y0] = [x1, y1];
  }
  const [xa, ya] = knots[knots.length - 2];
  const [xb, yb] = knots[knots.length - 1];
  return yb + ((yb - ya) / (xb - xa)) * (x - xb);
};

/** Raised Dehaze of version 5 in an earlier version's travel (task DHZ3,
 * notes: benchmark-results/dhz3-2026-11-30): the value with the same Camera
 * Raw equivalent, through version 5's Lightroom map backwards and version
 * 3's forwards (Lightroom +100 is 5's +95 and 3's +65; imports gave
 * versions 1–4 version 3's map). Lowered Dehaze and other directions keep
 * the value. */
const translateDehaze: Translate = (value, from, to) => {
  if (value <= 0 || from < 5 || to >= 5) return value;
  const inverse = LIGHTROOM_DEHAZE_V5.map(([l, r]) => [r, l] as [number, number]);
  return Math.min(through(LIGHTROOM_DEHAZE_V3, through(inverse, value)), 100);
};

/** The pasted photo's or layers' Dehaze from version `from` in version
 * `to`'s travel (`translateDehaze`). Layers add to the photo's value before
 * the response (weighted, possibly overlapping), which no per-value map
 * keeps for every pixel, so a paste with both a photo value and layer Dehaze
 * keeps its values as they are (coordinator decision 2026-11-30). */
const expressDehaze = (out: Values, from: number, to: number): Values => {
  const layers = Array.isArray(out.masks) ? (out.masks as Layer[]) : [];
  const hasGlobal = typeof out.dehaze === 'number';
  const hasLayers = layers.some((layer) => typeof layer?.adjustments?.dehaze === 'number');
  if (hasGlobal && hasLayers) return out;
  let next = hasGlobal ? { ...out, dehaze: translateDehaze(out.dehaze as number, from, to, 'dehaze') } : out;
  if (hasLayers)
    next = {
      ...next,
      masks: layers.map((layer) =>
        typeof layer?.adjustments?.dehaze === 'number'
          ? {
              ...layer,
              adjustments: {
                ...layer.adjustments,
                dehaze: translateDehaze(layer.adjustments.dehaze as number, from, to, 'dehaze')
              }
            }
          : layer
      )
    };
  return next;
};

const translateTemperature: Translate = (value, from, to) => {
  if (value <= 0 || Math.min(from, 2) === Math.min(to, 2)) return value;
  if (to >= 2) return value >= 75 ? 100 : 200 - Math.sqrt(40000 - 400 * value);
  const s = Math.min(value, 100);
  return s - (s * s) / 400;
};

const translateTint: Translate = (value, from, to) => {
  if (Math.min(from, 2) === Math.min(to, 2)) return value;
  const factor = value > 0 ? 1.9 : 1.55;
  return to >= 2 ? value / factor : Math.min(Math.max(value * factor, -100), 100);
};

const sliders = (...names: string[]) => ({ global: names, layer: names });

const KEYS: VersionKey[] = [
  {
    key: 'toneVersion',
    newest: TONE_VERSION,
    users: 'always',
    translated: ['whites', 'shadows'],
    translate: translateTone
  },
  { key: 'colorNoiseVersion', newest: COLOR_NOISE_VERSION, users: 'always', translated: [] },
  { key: 'clarityVersion', newest: CLARITY_VERSION, users: sliders('clarity'), translated: [] },
  {
    key: 'structureVersion',
    newest: STRUCTURE_VERSION,
    users: sliders('structure'),
    translated: ['structure'],
    translate: translateStructure
  },
  {
    key: 'dehazeVersion',
    newest: DEHAZE_VERSION,
    users: sliders('dehaze'),
    translated: ['dehaze'],
    translate: translateDehaze
  },
  { key: 'vibranceVersion', newest: VIBRANCE_VERSION, users: sliders('vibrance'), translated: [] },
  {
    key: 'temperatureVersion',
    newest: TEMPERATURE_VERSION,
    users: sliders('temperature'),
    translated: ['temperature'],
    translate: translateTemperature
  },
  { key: 'tintVersion', newest: TINT_VERSION, users: sliders('tint'), translated: ['tint'], translate: translateTint },
  { key: 'hslVersion', newest: HSL_VERSION, users: sliders('hsl'), translated: [] },
  { key: 'colorGradingVersion', newest: COLOR_GRADING_VERSION, users: sliders('colorGrading'), translated: [] },
  { key: 'sharpenVersion', newest: SHARPEN_VERSION, users: sliders('sharpness'), translated: [] },
  { key: 'lumaNoiseVersion', newest: LUMA_NOISE_VERSION, users: sliders('lumaNoiseReduction'), translated: [] },
  {
    key: 'defringeVersion',
    newest: DEFRINGE_VERSION,
    users: { global: ['defringePurpleAmount', 'defringeGreenAmount'], layer: ['defringe'] },
    translated: []
  },
  {
    key: 'manualCaVersion',
    newest: MANUAL_CA_VERSION,
    users: { global: ['chromaticAberrationRedCyan', 'chromaticAberrationBlueYellow'], layer: [] },
    translated: []
  }
];

/** The tone version a Dynamic range reset leaves the photo with: a new
 * edit's `to`, unless photo Contrast, photo Clarity or a layer uses a response that
 * differs between the two (versions 20 and 21 differ only in Shadows' travel,
 * which `layersInToneVersion` re-expresses exactly; version 22 changes
 * lowered Whites, version 23 raised Shadows and lowered Highlights,
 * version 24 lowered Highlights, version 25 raised Blacks and lowered
 * Whites, version 26 raised Shadows after lowered Exposure, version 27
 * raised Shadows' level, version 28 raised Shadows' deep-shadow lift and
 * unbounded dark-area level, version 29 raised Whites and lowered Blacks
 * and version 30 lowered Highlights and raised Shadows, which no value
 * re-expresses): then the layers keep
 * rendering as they did under the photo's own version `from`. */
export function toneVersionAfterReset(
  masks: { adjustments?: object }[],
  from: number,
  to: number,
  photo?: Pick<Adjustments, 'contrast' | 'clarity'>
): number {
  if (from === to) return to;
  const across = (version: number) => Math.min(from, to) < version && Math.max(from, to) >= version;
  const contrastChanges = across(15); // The Camera Raw base look's Contrast curve.
  const clarityChanges = across(6); // Precision of the local base Clarity reads.
  if ((contrastChanges && moved(photo?.contrast)) || (clarityChanges && moved(photo?.clarity))) return from;
  const layerUses = (used: (slider: string, value: number) => boolean) =>
    masks.some((mask) => {
      const values = mask?.adjustments as Record<string, unknown> | undefined;
      return ['shadows', 'highlights', 'whites', 'blacks', 'clarity', 'contrast'].some(
        (slider) =>
          typeof values?.[slider] === 'number' && values[slider] !== 0 && used(slider, values[slider] as number)
      );
    });
  if (Math.min(from, to) >= 20) {
    const changed = (slider: string, value: number) =>
      (across(WHITES_EDGE_CAP_TONE_VERSION) && slider === 'whites' && value < 0) ||
      (across(PIXEL_ANCHOR_TONE_VERSION) &&
        ((slider === 'shadows' && value > 0) || (slider === 'highlights' && value < 0))) ||
      (across(HIGHLIGHTS_EDGE_FALLBACK_TONE_VERSION) && slider === 'highlights' && value < 0) ||
      (across(EDGE_LEVEL_TONE_VERSION) && ((slider === 'blacks' && value > 0) || (slider === 'whites' && value < 0))) ||
      (across(SHADOWS_EXPOSURE_TONE_VERSION) && slider === 'shadows' && value > 0) ||
      (across(SHADOWS_REGION_TONE_VERSION) && slider === 'shadows' && value > 0) ||
      (across(SHADOWS_DEEP_TONE_VERSION) && slider === 'shadows' && value > 0) ||
      (across(ADAPTIVE_WHITES_BLACKS_TONE_VERSION) &&
        ((slider === 'whites' && value > 0) || (slider === 'blacks' && value < 0))) ||
      (across(HIGHLIGHTS_SHADOWS_TONE_VERSION) &&
        ((slider === 'highlights' && value < 0) || (slider === 'shadows' && value > 0)));
    return layerUses(changed) ? from : to;
  }
  return layerUses((slider) => slider !== 'contrast' || contrastChanges) ? from : to;
}

/** `value` of `slider` (Whites or Shadows) at tone version `from` as the
 * slider value of version `to` that renders the same amount. */
export const toneSliderIn = (slider: 'whites' | 'shadows', value: number, from: number, to: number): number =>
  from === to ? value : translateTone(value, from, to, slider);

/** `masks` (a photo's layers) with their Whites and Shadows re-expressed from
 * tone version `from` to `to` (exact: the travel versions render the same
 * amount), so a layer renders as it did when the photo's `toneVersion`
 * changes under it (a reset of the photo's tone group). */
export function layersInToneVersion<T extends { adjustments?: object }>(masks: T[], from: number, to: number): T[] {
  if (from === to) return masks;
  return masks.map((mask) => {
    const values = mask?.adjustments as Record<string, unknown> | undefined;
    if (!values) return mask;
    let out = values;
    for (const slider of ['whites', 'shadows']) {
      const value = out[slider];
      if (typeof value !== 'number') continue;
      const expressed = translateTone(value, from, to, slider);
      if (expressed !== value) out = { ...out, [slider]: expressed };
    }
    return out === values ? mask : { ...mask, adjustments: out };
  });
}

/** The version keys a paste may keep as the photograph has them. */
export const PASTED_VERSION_KEYS: readonly string[] = KEYS.map((key) => key.key);

/** `before` (the photograph before a style, which a style's record keeps)
 * with each version key the paste kept (`expressed` states it otherwise
 * than `pasted`) as the paste stated it: the photograph renders the same
 * with either (the editor states a missing key's default its own way), and
 * the record must not switch it at the style's Amount's midpoint. */
export function withKeptVersions<T extends Partial<Adjustments>>(
  before: T,
  pasted: Partial<Adjustments>,
  expressed: Partial<Adjustments>
): T {
  const p = pasted as Values;
  const e = expressed as Values;
  const kept = PASTED_VERSION_KEYS.filter((key) => has(p, key) && has(e, key) && e[key] !== p[key]);
  return kept.length === 0 ? before : { ...before, ...Object.fromEntries(kept.map((key) => [key, e[key]])) };
}

const RAW_DEFAULTED = new Set(['sharpness', 'lumaNoiseReduction']);

type Values = Record<string, unknown>;
type Layer = { id?: unknown; adjustments?: Values };

const asVersion = (value: unknown): number | undefined =>
  typeof value === 'number' && Number.isInteger(value) && value >= 0 ? value : undefined;

const moved = (value: unknown): boolean => {
  if (typeof value === 'number') return value !== 0;
  if (value && typeof value === 'object' && !Array.isArray(value))
    return Object.values(value as Values).some(
      (channel) =>
        !!channel &&
        typeof channel === 'object' &&
        Object.values(channel as Values).some((v) => typeof v === 'number' && v !== 0)
    );
  return false;
};

const has = (values: Values, key: string) => Object.prototype.hasOwnProperty.call(values, key);

const isObject = (value: unknown): value is Values => !!value && typeof value === 'object' && !Array.isArray(value);

/** A number off 0 anywhere in `value`. */
const movedAnywhere = (value: unknown): boolean =>
  typeof value === 'number' ? value !== 0 : isObject(value) && Object.values(value).some(movedAnywhere);

/** Whether `own`, merged by setting with `pasted`, keeps a moved value the paste does not set. */
const keepsMovedLeaves = (own: unknown, pasted: unknown): boolean =>
  isObject(own) &&
  isObject(pasted) &&
  Object.entries(own).some(([key, value]) =>
    has(pasted, key) ? keepsMovedLeaves(value, pasted[key]) : movedAnywhere(value)
  );

/** The version `recipe` renders with (the engine's `recipe_versions`: its
 * default when missing, clamped to what this build knows). */
const effective = (key: VersionKey, recipe: Values, isRaw: boolean): number => {
  const own = asVersion(recipe[key.key]);
  if (own !== undefined) return Math.min(Math.max(own, 1), key.newest);
  if (key.key === 'colorNoiseVersion' && isRaw && recipe.colorNoiseReduction === undefined) {
    return isNewRecipe(recipe as Partial<Adjustments>) ? COLOR_NOISE_VERSION : KEYLESS_EDIT_COLOR_NOISE_VERSION;
  }
  return 1;
};

/** Every response version `recipe` renders with (a missing key's default
 * stated), by key: what a default made from it must carry. */
export function effectiveVersions(recipe: Partial<Adjustments>, isRaw: boolean): Record<string, number> {
  return Object.fromEntries(KEYS.map((key) => [key.key, effective(key, recipe as Values, isRaw)]));
}

/** The sliders the photo-wide response keys (`users: 'always'`) render
 * through: the tone sliders' travel and roll-offs (tone versions), the
 * colour noise amounts (the filter). */
const ALWAYS_SLIDERS: Record<string, string[]> = {
  toneVersion: ['whites', 'blacks', 'shadows', 'highlights', 'clarity'],
  colorNoiseVersion: ['colorNoiseReduction', 'colorNoiseDetail', 'colorNoiseSmoothness']
};

/** The response keys a photo slider `slider` renders through: what a
 * default of it must carry. */
export function versionKeysUsing(slider: string): string[] {
  return KEYS.filter((key) =>
    key.users === 'always' ? (ALWAYS_SLIDERS[key.key] ?? []).includes(slider) : key.users.global.includes(slider)
  ).map((key) => key.key);
}

const keptLayers = (pasted: Values, recipe: Values, replaceLayers: boolean): Layer[] => {
  const own = Array.isArray(recipe.masks) ? (recipe.masks as Layer[]) : [];
  if (!has(pasted, 'masks')) return own;
  if (replaceLayers) return [];
  const ids = new Set(
    (Array.isArray(pasted.masks) ? (pasted.masks as Layer[]) : [])
      .map((layer) => layer?.id)
      .filter((id) => typeof id === 'string')
  );
  return own.filter((layer) => typeof layer?.id !== 'string' || !ids.has(layer.id));
};

const usedByKept = (key: VersionKey, pasted: Values, recipe: Values, target: PasteTarget): boolean => {
  if (key.users === 'always') return true;
  const { global, layer } = key.users;
  return keptMoves(global, layer, pasted, recipe, target);
};

const versionOf = (recipe: Values, key: string, newest: number): number => {
  const own = asVersion(recipe[key]);
  return own === undefined ? 1 : Math.min(Math.max(own, 1), newest);
};
const olderClarity = (version: number) => version >= 2 && version <= 4;

/** Dehaze 4 reads the level fields that Clarity 2–4 leave no room for, so
 * beside them it renders as 3 (the backend's `state_dehaze_beside_clarity`):
 * a paste that would put the two together states Dehaze 3, unless the
 * destination keeps its own Dehaze 4 moved and the paste brings Clarity 2–4;
 * then the destination keeps its own Clarity key. */
const stateDehazeBesideClarity = (out: Values, recipe: Values, target: PasteTarget): Values => {
  const pastedClarity = asVersion(out.clarityVersion);
  const pastedDehaze = asVersion(out.dehazeVersion);
  if (pastedClarity === undefined && pastedDehaze === undefined) return out;
  // A photo without an edit renders a missing key as a new edit does.
  const fresh = (key: string) =>
    Boolean(target.isNew ?? (!target.recipe || isNewRecipe(target.recipe))) && !has(recipe, key);
  const ownClarity = fresh('clarityVersion') ? CLARITY_VERSION : versionOf(recipe, 'clarityVersion', CLARITY_VERSION);
  const ownDehaze = fresh('dehazeVersion') ? DEHAZE_VERSION : versionOf(recipe, 'dehazeVersion', DEHAZE_VERSION);
  const clarity = pastedClarity ?? ownClarity;
  const dehaze = pastedDehaze ?? ownDehaze;
  if (!(dehaze >= 4 && olderClarity(clarity))) return out;
  const keptDehaze =
    pastedClarity !== undefined &&
    ownDehaze >= 4 &&
    !olderClarity(ownClarity) &&
    keptMoves(['dehaze'], ['dehaze'], out, recipe, target);
  if (keptDehaze) return { ...out, clarityVersion: ownClarity };
  // The pasted values in the response the paste now states.
  const stated = { ...out, dehazeVersion: 3 };
  return pastedDehaze === undefined ? stated : expressDehaze(stated, pastedDehaze, 3);
};

const keptMoves = (global: string[], layer: string[], pasted: Values, recipe: Values, target: PasteTarget): boolean => {
  const globalUsed = global.some((slider) => {
    const own = recipe[slider];
    if (has(pasted, slider))
      return Boolean(target.mergeGroups) && own !== undefined && keepsMovedLeaves(own, pasted[slider]);
    return own !== undefined ? moved(own) : target.isRaw && RAW_DEFAULTED.has(slider);
  });
  return (
    globalUsed ||
    keptLayers(pasted, recipe, target.replaceLayers).some((own) =>
      layer.some((slider) => moved(own?.adjustments?.[slider]))
    )
  );
};

/**
 * `settings` (carried from another photograph, a preset, Edit all selected)
 * as `target` takes them: Whites and Shadows carried as their amount in its tone-slider
 * response (`withCarriedWhitesFor`), and every version key that something
 * `target` keeps renders with stated as `target` renders it, the pasted
 * values re-expressed in that response; then Blacks (always carried as
 * amounts) in the tone version and look the photograph ends up with
 * (`withCarriedBlacksFor`).
 */
/** Manual CA values without `manualCaVersion` (a RapidRAW style or preset,
 * settings from before the key) were made with whole-pixel sampling: the
 * paste states version 1, so the open photograph and the rest of a selection
 * render them alike (the backend's `state_keyless_manual_ca`). */
const withKeylessManualCa = <T extends Partial<Adjustments>>(settings: T): T => {
  const values = settings as unknown as Values;
  const moves = moved(values.chromaticAberrationRedCyan) || moved(values.chromaticAberrationBlueYellow);
  return moves && !('manualCaVersion' in values) ? ({ ...settings, manualCaVersion: 1 } as T) : settings;
};

export function expressPastedSettings<T extends Partial<Adjustments>>(pasted: T, target: PasteTarget): T {
  const settings = withKeylessManualCa(pasted);
  const recipe = (target.recipe ?? {}) as Values;
  const carried = withCarriedWhitesFor(settings, target.recipe ?? undefined);
  // A photo without an edit takes the paste's keys; its own new-edit
  // Dehaze 4 still meets a pasted Clarity 2–4.
  if (target.isNew ?? (!target.recipe || isNewRecipe(target.recipe)))
    return withCarriedBlacksFor(
      stateDehazeBesideClarity(carried as unknown as Values, recipe, target) as unknown as T,
      target.recipe ?? undefined,
      target.isRaw
    );
  let out = carried as unknown as Values;
  for (const key of KEYS) {
    const from = asVersion(out[key.key]);
    if (from === undefined) continue;
    const to = effective(key, recipe, target.isRaw);
    if (from === to || !usedByKept(key, out, recipe, target)) continue;
    // Stated, as the photograph renders it: a missing key may read otherwise
    // once pasted values join (colour noise without an amount).
    out = { ...out, [key.key]: to };
    if (key.key === 'dehazeVersion') {
      out = expressDehaze(out, from, to);
      continue;
    }
    const translate = key.translate;
    if (!translate) continue;
    for (const slider of key.translated) {
      const express = (value: unknown) => (typeof value === 'number' ? translate(value, from, to, slider) : value);
      if (has(out, slider)) out = { ...out, [slider]: express(out[slider]) };
      if (Array.isArray(out.masks))
        out = {
          ...out,
          masks: (out.masks as Layer[]).map((layer) =>
            layer?.adjustments && has(layer.adjustments, slider)
              ? { ...layer, adjustments: { ...layer.adjustments, [slider]: express(layer.adjustments[slider]) } }
              : layer
          )
        };
    }
  }
  out = stateDehazeBesideClarity(out, recipe, target);
  // Blacks (amounts) in the response the photograph now has.
  return withCarriedBlacksFor(out as unknown as T, target.recipe ?? undefined, target.isRaw);
}
