import { normalizeRelight, type RelightLight, type RelightDepth } from './relight';
import { v4 as uuidv4 } from 'uuid';
import { SubMask, SubMaskMode } from '../components/panel/right/Masks';
export type { SubMask } from '../components/panel/right/Masks';
import type { AdjustmentLayout, AppSettings } from '../components/ui/AppProperties';
import type { GrainStructure, MaskLocalKeys, MaskContainerKeys, RecipeKeys } from '../generated/recipeKeys';

export type { Crop } from 'react-image-crop';

export enum ActiveChannel {
  Blue = 'blue',
  Green = 'green',
  Luma = 'luma',
  Red = 'red'
}

export enum DisplayMode {
  Luma = 'luma',
  Rgb = 'rgb',
  Parade = 'parade',
  Vectorscope = 'vectorscope',
  Histogram = 'histogram'
}

export enum PasteMode {
  Merge = 'merge',
  Replace = 'replace'
}

export interface CopyPasteSettings {
  mode: PasteMode;
  includedAdjustments: Array<string>;
  knownAdjustments: Array<string>;
}

export enum BasicAdjustment {
  Blacks = 'blacks',
  Brightness = 'brightness',
  Contrast = 'contrast',
  Exposure = 'exposure',
  Highlights = 'highlights',
  Shadows = 'shadows',
  Whites = 'whites'
}

// Stored brightness uses the engine's exposure-like units, not percentages.
// Keep both editing surfaces in sync without reinterpreting existing recipes.
// ±2 (+26 L* on a portrait at 2, notes: reference/slider-precision-2026-11-01.md)
// covers Capture One's whole Brightness (±50 = ±1.15 here, its style import);
// ±5 clipped half the photo at 5 and made every pixel of the track 2.5×
// coarser. A stored value beyond it renders as before and shows in the field.
export const BRIGHTNESS_CONTROL = { min: -2, max: 2, step: 0.01 } as const;
export const MAX_CURVE_POINTS = 16;

export enum ColorAdjustment {
  ColorGrading = 'colorGrading',
  Hsl = 'hsl',
  Hue = 'hue',
  Luminance = 'luminance',
  Saturation = 'saturation',
  Temperature = 'temperature',
  Tint = 'tint',
  Vibrance = 'vibrance'
}

export enum ColorGrading {
  Balance = 'balance',
  Blending = 'blending',
  Global = 'global',
  Highlights = 'highlights',
  Midtones = 'midtones',
  Shadows = 'shadows'
}

export enum DetailsAdjustment {
  Clarity = 'clarity',
  Dehaze = 'dehaze',
  Structure = 'structure',
  Centré = 'centré',
  ColorNoiseReduction = 'colorNoiseReduction',
  LumaNoiseReduction = 'lumaNoiseReduction',
  Sharpness = 'sharpness',
  SharpnessThreshold = 'sharpnessThreshold',
  SharpenRadius = 'sharpenRadius',
  SharpenDetail = 'sharpenDetail',
  SharpenMasking = 'sharpenMasking',
  ChromaticAberrationRedCyan = 'chromaticAberrationRedCyan',
  ChromaticAberrationBlueYellow = 'chromaticAberrationBlueYellow'
}

export enum Effect {
  GrainAmount = 'grainAmount',
  GrainRoughness = 'grainRoughness',
  GrainSize = 'grainSize',
  LutData = 'lutData',
  LutIntensity = 'lutIntensity',
  LutName = 'lutName',
  LutPath = 'lutPath',
  LutSize = 'lutSize',
  LutIsSceneReferred = 'lutIsSceneReferred',
  VignetteAmount = 'vignetteAmount',
  VignetteFeather = 'vignetteFeather',
  VignetteMidpoint = 'vignetteMidpoint',
  VignetteRoundness = 'vignetteRoundness',
  LensBlurEnabled = 'lensBlurEnabled',
  LensBlurAmount = 'lensBlurAmount',
  lensBlurDiffusion = 'lensBlurDiffusion',
  LensBlurShape = 'lensBlurShape',
  LensBlurDepthMap = 'lensBlurDepthMap',
  LensBlurMinDepth = 'lensBlurMinDepth',
  LensBlurMaxDepth = 'lensBlurMaxDepth',
  LensBlurMinFade = 'lensBlurMinFade',
  LensBlurMaxFade = 'lensBlurMaxFade'
}

export enum CreativeAdjustment {
  GlowAmount = 'glowAmount',
  HalationAmount = 'halationAmount',
  FlareAmount = 'flareAmount'
}

enum TransformAdjustment {
  TransformDistortion = 'transformDistortion',
  TransformVertical = 'transformVertical',
  TransformHorizontal = 'transformHorizontal',
  TransformRotate = 'transformRotate',
  TransformAspect = 'transformAspect',
  TransformScale = 'transformScale',
  TransformXOffset = 'transformXOffset',
  TransformYOffset = 'transformYOffset'
}

export enum LensAdjustment {
  LensCorrectionMode = 'lensCorrectionMode',
  LensMaker = 'lensMaker',
  LensModel = 'lensModel',
  LensDistortionAmount = 'lensDistortionAmount',
  LensVignetteAmount = 'lensVignetteAmount',
  LensTcaAmount = 'lensTcaAmount',
  LensDistortionEnabled = 'lensDistortionEnabled',
  LensTcaEnabled = 'lensTcaEnabled',
  LensVignetteEnabled = 'lensVignetteEnabled'
}

export type GuideOrientation = 'vertical' | 'horizontal';

export interface GuideLine {
  id: string;
  type: GuideOrientation;
  p1: Coord;
  p2: Coord;
}

/** Lightroom's Upright modes; "guided" uses drawn lines, the others lines
 * found in the photo (upright.rs). */
export type UprightMode = 'off' | 'auto' | 'level' | 'vertical' | 'full' | 'guided';

export interface GuidedPerspective {
  enabled: boolean;
  lines: GuideLine[];
  autoCrop: boolean;
  upright?: UprightMode;
}

export interface ColorCalibration {
  shadowsTint: number;
  redHue: number;
  redSaturation: number;
  greenHue: number;
  greenSaturation: number;
  blueHue: number;
  blueSaturation: number;
}

export interface ParametricCurveSettings {
  darks: number;
  shadows: number;
  highlights: number;
  lights: number;
  whiteLevel: number;
  blackLevel: number;
  split1: number;
  split2: number;
  split3: number;
}

export interface ParametricCurve {
  [index: string]: ParametricCurveSettings;
  blue: ParametricCurveSettings;
  green: ParametricCurveSettings;
  luma: ParametricCurveSettings;
  red: ParametricCurveSettings;
}

/** Lightroom's B&W mix channels (crs:GrayMixerRed …), −100…100. */
export interface GrayMixer {
  [index: string]: number;
  red: number;
  orange: number;
  yellow: number;
  green: number;
  aqua: number;
  blue: number;
  purple: number;
  magenta: number;
}

/** One tone of B&W Toning: hue 0–359 (the slider's colour), saturation
 * 0–100, density 0–100 (how much the tint darkens, 0 keeps lightness). */
export interface ToneBand {
  hue: number;
  saturation: number;
  density: number;
}

/** B&W Toning (crates/engine/src/bw_toning.rs): the tint the black & white
 * grey takes by its lightness. Balance −100…100 moves where the highlights
 * tone starts; Paper 0…100 lets it reach into white. */
export interface BwToning {
  shadows: ToneBand;
  highlights: ToneBand;
  balance: number;
  paper: number;
}

export const GRAY_MIXER_CHANNELS = ['red', 'orange', 'yellow', 'green', 'aqua', 'blue', 'purple', 'magenta'] as const;

/** One channel of Capture One's Levels: levels 0–255, gamma 0.1–10. */
export interface Level {
  inBlack: number;
  inWhite: number;
  gamma: number;
  outBlack: number;
  outWhite: number;
}

export interface Levels {
  [index: string]: Level;
  rgb: Level;
  red: Level;
  green: Level;
  blue: Level;
}

const IDENTITY_LEVEL: Level = { inBlack: 0, inWhite: 255, gamma: 1, outBlack: 0, outWhite: 255 };

export const INITIAL_LEVELS: Levels = {
  rgb: { ...IDENTITY_LEVEL },
  red: { ...IDENTITY_LEVEL },
  green: { ...IDENTITY_LEVEL },
  blue: { ...IDENTITY_LEVEL }
};

/**
 * One range of the colour editor (Capture One's Advanced Color Editor,
 * Lightroom's Point Color): a sampled display colour in Oklab with the
 * range around it and what happens to the colours inside.
 */
export interface ColorRange {
  id: string;
  /** "skin": the colour editor's skin tone range (at most one per recipe or
   * layer; shown in the Skin tone mode). The renderer treats it like any
   * other range. */
  kind?: 'skin';
  /** Sampled colour: Oklab hue (degrees), chroma and lightness. */
  hue: number;
  chroma: number;
  lightness: number;
  /** Half-width of the hue range in degrees (5–90). */
  hueRange: number;
  /** Chroma range as a fraction below/above the sample (0–100). */
  chromaRange: number;
  /** Lightness range around the sample (0–100, 100 = all). */
  lightnessRange: number;
  /** Softness of the range edges (0–100). */
  smoothness: number;
  /** Hue shift (−100…100 = ±50°), saturation and lightness (−100…100;
   * lightness scales: ±100 = ×1.4 / ×0.6, so dark tones of the range are
   * lifted less than light ones, as in Lightroom). */
  hueShift: number;
  saturation: number;
  lightnessShift: number;
  /** Capture One's uniformity: pull hue, chroma and lightness of the range
   * towards the sample (0–100), e.g. to even out skin. */
  hueUniformity: number;
  saturationUniformity: number;
  lightnessUniformity: number;
}

/** Ranges the photo and each mask layer hold (Lightroom's Point Color takes
 * up to eight swatches per photo and per mask). */
export const MAX_COLOR_RANGES = 8;

export function newColorRange(hue: number, chroma: number, lightness: number, kind?: 'skin'): ColorRange {
  return {
    id: uuidv4(),
    ...(kind ? { kind } : {}),
    hue,
    chroma,
    lightness,
    hueRange: 25,
    chromaRange: 70,
    lightnessRange: 100,
    smoothness: 50,
    hueShift: 0,
    saturation: 0,
    lightnessShift: 0,
    hueUniformity: 0,
    saturationUniformity: 0,
    lightnessUniformity: 0
  };
}

/** Lightroom's region tone curve (crs:Parametric*): −100…100, splits 0–100. */
export interface RegionCurve {
  shadows: number;
  darks: number;
  lights: number;
  highlights: number;
  shadowSplit: number;
  midtoneSplit: number;
  highlightSplit: number;
}

export const INITIAL_REGION_CURVE: RegionCurve = {
  shadows: 0,
  darks: 0,
  lights: 0,
  highlights: 0,
  shadowSplit: 25,
  midtoneSplit: 50,
  highlightSplit: 75
};

export type { WhiteBalanceMode } from '../generated/recipeKeys';

/** Face retouch sliders (Capture One's Retouch Faces), 0–100; Texture
 * −100–100. A face's own values override those for all faces. */
export interface FaceRetouchSettings {
  impact?: number;
  blemishes?: number;
  evenSkin?: number;
  texture?: number;
  darkCircles?: number;
  shine?: number;
  contouring?: number;
  /** Blemishes, even skin and texture on the neck too. */
  includeNeck?: boolean;
  /** Eyes, 0–100, both eyes; the `Left`/`Right` values (−100–100) are
   * added for the eye on the left or right of the photo. */
  iris?: number;
  sclera?: number;
  irisLeft?: number;
  irisRight?: number;
  scleraLeft?: number;
  scleraRight?: number;
  /** Teeth, 0–100. */
  teethBrightness?: number;
  teethWhiten?: number;
}

/** An eye of a face as the analysis found it (mask-frame pixels): the
 * fitted iris circle [x, y, r] and the lid opening. */
export interface RetouchEye {
  iris: number[];
  lid: number[][];
  /** The eye and teeth parser's eye opening and its wider opening for the
   * iris (closed outlines, mask-frame pixels); missing where the masks come
   * from `lid` (eyes found before the parser, or an eye it missed). */
  parsedEye?: number[][][];
  parsedIris?: number[][][];
}

/** A blemish found on a face (mask-frame pixels; `score`: prominence). */
export interface RetouchBlemish {
  id: number;
  x: number;
  y: number;
  r: number;
  score: number;
  /** On the neck: healed only with `includeNeck`. */
  neck?: boolean;
}

/** One face of the face retouch, as `analyze_face_retouch` makes it
 * (crates/engine/src/face_retouch.rs reads it). */
export interface RetouchFace {
  id: string;
  crop: number[];
  size: number;
  eyeDistance: number;
  skin: string;
  underEyes: string | null;
  /** Neck skin below the chin (PNG data URL), if visible. */
  neck?: string | null;
  blemishes: RetouchBlemish[];
  /** The eyes on the left and right of the photo (`null`: not seen);
   * missing on faces found before Eyes and Teeth. */
  eyes?: (RetouchEye | null)[];
  /** Inner lip outline of an open mouth (mask-frame pixels). */
  mouth?: number[][] | null;
  /** The eye and teeth parser's teeth outlines; present (maybe empty) on
   * faces it looked at, missing on faces whose Eyes and Teeth keep the
   * Face Mesh outlines (edits made before it). */
  parsedTeeth?: number[][][];

  /** Blemishes (ids) the user keeps. */
  kept: number[];
  /** Blemishes (ids) the user heals below the slider's reach. */
  added?: number[];
  settings: FaceRetouchSettings;
  enabled: boolean;
  /** Face box (mask frame) and a small JPEG for the panel. */
  box: number[];
  thumbnail?: string;
}

/** A stroke of the face retouch's protection brush: the area it covers
 * keeps its pixels from before the retouch (mask-frame pixels, full
 * resolution, in the geometry of the faces). */
export interface FaceProtectStroke {
  /** The brush centre's path; one point is a dab. */
  points: { x: number; y: number }[];
  radius: number;
  /** Soft edge, 0–100 % of the radius. */
  feather: number;
  /** Takes protection away. */
  erase?: boolean;
}

export interface FaceRetouch {
  settings: FaceRetouchSettings;
  faces: RetouchFace[];
  /** The backend's key of the geometry the faces were found in. */
  frame: string;
  /** The same for the panel: the transform adjustments it analysed with. */
  geometry: string;
  enabled?: boolean;
  /** The protection brush's strokes, in the order painted (for every face). */
  protect?: FaceProtectStroke[];
  /** The share of the iris radius the Iris mask's disk reaches on the
   * parser's eyes (0.9 since 2026-11-22), set when the retouch is made from
   * faces the parser looked at; missing on retouches made before, which
   * keep the full circle. Faces found again keep the retouch's value. */
  irisDisk?: number;
}

/** Grain structures (shader `grain_structure_noise`, notes: reference/grain.md). */
export type { GrainStructure } from '../generated/recipeKeys';

/** The structure grain gets when it is turned on in a recipe without one (user decision 2026-10-12). */
export const NEW_GRAIN_STRUCTURE: GrainStructure = 'clumped';

/** The structure a recipe's grain renders with: recipes without the key
 * render Even (the original grain); grain not yet turned on will start as
 * Clumped. */
export const effectiveGrainStructure = (adjustments: Partial<Adjustments>): GrainStructure =>
  adjustments.grainStructure ?? ((adjustments.grainAmount ?? 0) > 0 ? 'even' : NEW_GRAIN_STRUCTURE);

/** The film negative conversion new edits get (`negative::VERSION`). */
export const NEGATIVE_VERSION = 1;

export type NegativeKind = 'color' | 'bw';

/** `adjustments.negative`: the film base and the frame's highlight as
 * linear RGB of the base image, Density balance per channel (−100…100),
 * Print exposure (EV) and Print grade (−100…100). */
export interface NegativeSettings {
  version: number;
  enabled: boolean;
  type: NegativeKind;
  base: [number, number, number];
  highlight: [number, number, number];
  balance: [number, number, number];
  exposure: number;
  grade: number;
}

/** A new conversion from an analysis of the photo (`analyze_negative`). */
export const newNegative = (
  base: [number, number, number],
  highlight: [number, number, number],
  type: NegativeKind = 'color'
): NegativeSettings => ({
  version: NEGATIVE_VERSION,
  enabled: true,
  type,
  base,
  highlight,
  balance: [0, 0, 0],
  exposure: 0,
  grade: 0
});

/** Whether the recipe converts the photo from a negative. */
export const isNegativeActive = (adjustments: { negative?: NegativeSettings | null }) =>
  !!adjustments.negative?.enabled;

/** The grain new edits get (`image_processing::GRAIN_VERSION`): 4 is film
 * grain with as many dark as bright grains and stronger shadows, 3 film
 * grain (grains per dye layer in the negative's density, printed; Colour
 * instead of a structure), 2 the portable grain, the same on every GPU; 1
 * (missing key) the earlier one. */
export const GRAIN_VERSION = 4;

/** How a recipe reads its .cube (crates/engine/src/lut.rs `LUT_VERSION`): 4
 * as 3, and a built-in look on a colour photo comes before colour grading and
 * vignetting, which follow it instead of being replaced by it; 3 as 2, and a
 * built-in look on a black-and-white photo tints its grey (colour grading
 * after it) instead of bringing the colour back; 2 over the domain the file
 * names (`DOMAIN_MIN`/`DOMAIN_MAX`, `LUT_3D_INPUT_RANGE`) and through a shaper
 * before `LUT_3D_SIZE`; 1 (missing key) a 3D table over 0–1 as the earlier
 * reader did. Other LUTs render alike in all. */
export const LUT_VERSION = 4;

/** The LUT reading goes with its LUT wherever one is copied (paste, presets,
 * Edit all selected): the source's, else — presets and recipes from before
 * the key — the earlier reading (1). */
export const withLutVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'lutVersion'> => {
  if (!picked.lutPath || (picked.lutVersion !== undefined && picked.lutVersion !== null)) return picked;
  return { ...picked, lutVersion: source?.lutVersion ?? 1 };
};

/** The settings that make up one LUT choice: its file, name, table, input
 * space and reading. They go together (Edit all selected, style take-back:
 * `applied_style::LUT_SELECTION`). */
export const LUT_SELECTION_KEYS = [
  'lutPath',
  'lutName',
  'lutSize',
  'lutData',
  'lutIsSceneReferred',
  'lutVersion'
] as const;

/** `changed` with the whole LUT choice of `source` when it changes a part of
 * it: a reading changed on its own (the same LUT chosen again, or undone)
 * describes the source's LUT, never another photo's. */
export const withLutSelection = <T extends Partial<Adjustments>>(
  changed: T,
  source: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, (typeof LUT_SELECTION_KEYS)[number]> => {
  if (!LUT_SELECTION_KEYS.some((key) => Object.prototype.hasOwnProperty.call(changed, key))) return changed;
  const out: Record<string, unknown> = { ...changed };
  for (const key of LUT_SELECTION_KEYS) out[key] = source[key] ?? null;
  return withLutVersion(out as T, source);
};

/** Film grain (version 3) has no structures; its Colour sets how independent
 * the dye layers are. */
export const isFilmGrain = (adjustments: Partial<Adjustments>): boolean =>
  (adjustments.grainVersion ?? ((adjustments.grainAmount ?? 0) > 0 ? 1 : GRAIN_VERSION)) >= 3;

/** Writes Even into grain that has none (recipes and presets from before the
 * structure choice), so it keeps rendering Even when copied, pasted, saved as
 * a preset or turned off and on again. */
export const withGrainStructure = <T extends Partial<Adjustments>>(adjustments: T): T =>
  adjustments.grainStructure === undefined && (adjustments.grainAmount ?? 0) > 0
    ? { ...adjustments, grainStructure: 'even' }
    : adjustments;

/** Writes grain version 1 into grain that has no version (recipes and
 * presets from before the key), so it keeps its pattern. Not for settings
 * chosen in the Copy/Sync picker: there the version is a processing version
 * and the destination keeps its own unless it is chosen. */
export const withLegacyGrainVersion = <T extends Partial<Adjustments>>(adjustments: T): T =>
  adjustments.grainVersion == null && (adjustments.grainAmount ?? 0) > 0
    ? { ...adjustments, grainVersion: 1 }
    : adjustments;

/** AI Denoise's amount means what its version and quality make of it, so
 * wherever an amount is copied (paste, tool copy, presets) they go along: the
 * source's version, else — presets and recipes from before the key — version
 * 1 for an amount above 0 and the current one for 0, which renders the same;
 * for an amount above 0 the source's quality, else Full (what a recipe
 * without `aiDenoiseQuality` renders), so a destination never keeps a quality
 * of its own under the copied amount. */
export const withAiDenoiseVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'aiDenoiseVersion' | 'aiDenoiseQuality'> => {
  if (picked.aiDenoise === undefined) return picked;
  const withQuality =
    (picked.aiDenoise ?? 0) > 0 && !picked.aiDenoiseQuality
      ? { ...picked, aiDenoiseQuality: source?.aiDenoiseQuality === 'fast' ? ('fast' as const) : ('full' as const) }
      : picked;
  if (picked.aiDenoiseVersion !== undefined && picked.aiDenoiseVersion !== null) return withQuality;
  const version = source?.aiDenoiseVersion ?? ((picked.aiDenoise ?? 0) > 0 ? 1 : AI_DENOISE_VERSION);
  return { ...withQuality, aiDenoiseVersion: version };
};

/** diffraction.rs VERSION for a request made now. */
export const DIFFRACTION_VERSION = 3;

/** The diffraction correction's crop-factor lookup depends on its version,
 * so wherever the switch is copied (paste, presets) its version goes along:
 * the source's, else — presets and recipes from before the key — version 1
 * for a correction that is on. */
export const withDiffractionVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'diffractionVersion'> => {
  if (
    picked.diffractionCorrection !== true ||
    (picked.diffractionVersion !== undefined && picked.diffractionVersion !== null)
  ) {
    return picked;
  }
  return { ...picked, diffractionVersion: source?.diffractionVersion ?? 1 };
};

/** `next` after an edit of `previous`: grain turned on in a recipe without a
 * structure starts as Clumped, without a grain version as the newest. */
export const withNewGrainStructure = <T extends Partial<Adjustments>>(previous: Partial<Adjustments>, next: T): T => {
  if ((previous.grainAmount ?? 0) > 0 || (next.grainAmount ?? 0) <= 0) return next;
  let grain = next;
  if (grain.grainStructure === undefined) grain = { ...grain, grainStructure: NEW_GRAIN_STRUCTURE };
  if (grain.grainVersion == null) grain = { ...grain, grainVersion: GRAIN_VERSION };
  return grain;
};

/** Colour grading that changes the photo (engine `Grading::is_neutral`). */
const gradesColour = (grading?: Partial<ColorGradingProps> | null): boolean =>
  !!grading &&
  (['shadows', 'midtones', 'highlights', 'global'] as const).some((wheel) => {
    const value = grading[wheel] as HueSatLum | undefined;
    return !!value && ((value.saturation ?? 0) > 0 || (value.luminance ?? 0) !== 0);
  });

/** Whether `recipe`'s built-in look has an older reading that renders it
 * exactly as the current one (engine `recipe_versions::look_reading_promotable`):
 * no black and white, colour grading neutral on the photo and every layer,
 * no vignette. */
export const lookReadingPromotable = (recipe: Partial<Adjustments>): boolean =>
  !!recipe.lutPath &&
  !!recipe.lutIsSceneReferred &&
  (recipe.lutVersion ?? 1) < LUT_VERSION &&
  !recipe.blackAndWhite &&
  !gradesColour(recipe.colorGrading) &&
  !(recipe.masks ?? []).some((layer) => gradesColour(layer.adjustments?.colorGrading)) &&
  (recipe.vignetteAmount ?? 0) === 0;

/** LOOKGR2: `recipe` with its built-in look moved to the current reading
 * where that renders it alike (`lookReadingPromotable`), before an edit,
 * paste, preset, style or preview applies to it, so black and white, grading
 * and a vignette set afterwards render as on a new edit; the photograph never
 * changes on its own. The backend applies the same rule to the photographs
 * it writes (engine `recipe_versions::promote_look_reading`). */
export const promoteLookReading = <T extends Partial<Adjustments>>(recipe: T): T =>
  lookReadingPromotable(recipe) ? { ...recipe, lutVersion: LUT_VERSION } : recipe;

/** Whether `a` and `b` differ in their LUT only by the reading
 * `promoteLookReading` moves between them, in either direction (the edit
 * after it, or its undo): no LUT choice of its own, so Edit all selected
 * sends the edit and each other photograph moves its own look by the same
 * rule, never the primary's look or reading. */
export const onlyLookReadingMoved = (a: Partial<Adjustments>, b: Partial<Adjustments>): boolean => {
  const moved = (from: Partial<Adjustments>, to: Partial<Adjustments>) =>
    to.lutVersion === LUT_VERSION &&
    LUT_SELECTION_KEYS.every((key) => key === 'lutVersion' || sameAdjustmentValue(to[key], from[key])) &&
    lookReadingPromotable(from);
  return moved(a, b) || moved(b, a);
};

/** The generated recipe keys (`RecipeKeys`) every `Adjustments` object holds
 * (`INITIAL_ADJUSTMENTS` sets them); the others stay optional, as saved. */
type HeldRecipeKey =
  | 'exposure'
  | 'contrast'
  | 'highlights'
  | 'shadows'
  | 'whites'
  | 'blacks'
  | 'brightness'
  | 'centré'
  | 'temperature'
  | 'tint'
  | 'vibrance'
  | 'saturation'
  | 'hue'
  | 'hsl'
  | 'colorGrading'
  | 'colorCalibration'
  | 'sharpness'
  | 'sharpnessThreshold'
  | 'sharpenRadius'
  | 'sharpenDetail'
  | 'sharpenMasking'
  | 'lumaNoiseReduction'
  | 'colorNoiseReduction'
  | 'clarity'
  | 'dehaze'
  | 'structure'
  | 'chromaticAberrationRedCyan'
  | 'chromaticAberrationBlueYellow'
  | 'crop'
  | 'aspectRatio'
  | 'rotation'
  | 'orientationSteps'
  | 'flipHorizontal'
  | 'flipVertical'
  | 'transformDistortion'
  | 'transformVertical'
  | 'transformHorizontal'
  | 'transformRotate'
  | 'transformAspect'
  | 'transformScale'
  | 'transformXOffset'
  | 'transformYOffset'
  | 'guidedPerspective'
  | 'vignetteAmount'
  | 'vignetteMidpoint'
  | 'vignetteRoundness'
  | 'vignetteFeather'
  | 'grainAmount'
  | 'grainSize'
  | 'grainRoughness'
  | 'glowAmount'
  | 'halationAmount'
  | 'flareAmount'
  | 'lensBlurAmount'
  | 'lensBlurDiffusion'
  | 'lensBlurMinDepth'
  | 'lensBlurMaxDepth'
  | 'lensBlurMinFade'
  | 'lensBlurMaxFade'
  | 'lensBlurShape'
  | 'lensBlurEnabled'
  | 'lensBlurDepthMap'
  | 'lensCorrectionMode'
  | 'lensDistortionAmount'
  | 'lensVignetteAmount'
  | 'lensTcaAmount'
  | 'lensDistortionEnabled'
  | 'lensTcaEnabled'
  | 'lensVignetteEnabled'
  | 'lensDistortionParams'
  | 'lensMaker'
  | 'lensModel'
  | 'masks';

/** The lens profile numbers of a recipe (`lensDistortionParams`, crates/recipe/src/lens.rs). */
export interface LensDistortionParams {
  k1: number;
  k2: number;
  k3: number;
  model: number;
  tca_vr: number;
  tca_vb: number;
  vig_k1: number;
  vig_k2: number;
  vig_k3: number;
  /** Lens model 2: the distortion factor at uniform knots from the
   * centre to `table_end` (lens_correction.rs `RadialTable`). */
  table?: number[];
  table_end?: number;
  /** Lens model 3: the radii of `table`'s knots, linear in r² between
   * them (lens_correction.rs `RadialTable::knots`). */
  table_radii?: number[];
  /** The distortion's centre, offset from the frame's centre relative to
   * its half diagonal (Nikon Z's per-shot optical centre). */
  centre_x?: number;
  centre_y?: number;
  /** Growth of the red and blue scales with the radius itself (lensfun's
   * poly3 lateral CA linear term). */
  tca_vr1?: number;
  tca_vb1?: number;
  /** How a lensfun profile was resolved: 1 = lensfun's own conventions
   * (lens_correction/lensfun_profile.rs); absent = earlier resolutions. */
  convention?: number;
}

/** The develop recipe as the frontend holds it. The keys of the sections in
 * the recipe crate come from its registry (`src/generated/recipeKeys.ts`);
 * the remaining sections are written here. */
export interface Adjustments extends Omit<RecipeKeys, HeldRecipeKey>, Required<Pick<RecipeKeys, HeldRecipeKey>> {
  [index: string]: unknown;
  aiPatches: Array<AiPatch>;
  /** Spot removal (heal/clone circles), applied in full precision to the
   * base image before every adjustment (crates/engine/src/spot_removal.rs). */
  spots: Array<Spot>;
  /** Red eye and pet eye corrections, applied to the base image before the
   * spots (crates/engine/src/red_eye.rs). */
  redEyes?: Array<RedEye>;
  /** Face retouch (Capture One's Retouch Faces), applied after the spots. */
  faceRetouch?: FaceRetouch | null;
  /** Capture One's Levels (display values, before the curve). */
  levels?: Levels;
  /** Lightroom's region curve, before the point curve. */
  regionCurve?: RegionCurve;
  /** AI Denoise of the RAW mosaic, 0 … 100 (applied when the photo is developed). */
  aiDenoise?: number;
  /** How AI Denoise reads its amount (crates/engine/src/image_loader.rs
   * `ai_denoise_settings`): 2 = 50 has about Camera Raw Denoise's default
   * effect; 3 = the same on the faster model; missing = 1 (recipes from
   * before it). */
  aiDenoiseVersion?: number;
  /** Which network AI Denoise runs (crates/engine/src/recipe_versions.rs
   * `AiDenoiseQuality`): 'fast' the smaller one, 'full' or missing
   * MatchFilter (every recipe from before the key). Stored per photo, so an
   * export renders it on every machine. */
  aiDenoiseQuality?: 'full' | 'fast';
  curves: Curves;
  pointCurves?: Curves;
  parametricCurve?: ParametricCurve;
  curveMode?: 'point' | 'parametric';
  /** diffraction.rs VERSION, written when the correction is switched on;
   * missing = 1 (crop factors without the bodies the 2026-10-18 database
   * update added). */
  diffractionVersion?: number;
  /** Colour noise reduction filter: 12 = version 11 with the filtered colour
   * built on the luminance exactly (saturated colours beyond sRGB keep their
   * brightness, no blotches or halos; `Tuning::exact_luma_base`);
   * 11 = version 10's filter built and
   * measured on the GPU (crates/engine/src/color_noise.rs
   * `Tuning::gpu_pyramid`; faster exports, previews and exports alike);
   * 10 = multi-scale, measured per photo
   * (crates/engine/src/color_noise.rs), each pixel's filtered colour kept
   * within its neighbourhood's plain filtered colours plus about the noise
   * (fewer colour specks at Color 25); 9 = the same filter with the pixel's
   * own edge-aware colour in that range and a wider margin (fewer colour
   * specks along edges); 8 = the same filter without the range, an
   * isolated off-colour pixel's
   * finest detail taken from its 3 × 3 median chroma unless the luminance
   * noise reduction keeps it brighter or darker than its neighbours (fewer
   * isolated colour specks); 7 = the same filter judging that brightness
   * before the luminance noise reduction; 6 = the same filter without the
   * median chroma, the finest detail measured against
   * the same edge-aware expansion as the reconstruction (no halos or
   * blotchy rims along colour edges); 5 = the same filter without that, a
   * pixel whose colour is an outlier among its 3 × 3 neighbours keeps to
   * their side of a colour edge (fewer isolated colour specks); 4 = the
   * same filter without that, its scales
   * built from linear mean colours (dark noisy colours keep their hue); 3 = the same filter on
   * square-root means, keeping more 8–30 px colour texture where those
   * scales are quiet; 2 = the same filter before that; 1 or missing on
   * recipes that set `colorNoiseReduction` = the earlier cross-bilateral
   * filter. */
  colorNoiseVersion?: number;
  /** Tone-slider response (crates/engine/src/image_processing.rs
   * `TONE_VERSION`): 2 = Shadows above +50 reaches further into the
   * quarter-tones and lowered Highlights is refitted; 3 = lowered
   * Highlights also adapts to the image key (reaches further in dark
   * frames); 4 = and lowers less on frames of bright key (snow, overcast
   * skies, white rooms); 5 = and keeps the detail of lowered bright areas
   * (clouds, lit walls); 6 = and raised Shadows keeps the local contrast of
   * the shadows it lifts; 7 = and lowered Highlights stays between Capture
   * One's and Camera Raw's reach on night frames; 8 = and raised Whites
   * sets the white point (brightest tones to white, midtones barely
   * lifted); 9 = and lowered Blacks sets a black point on the display
   * lightness (the darks keep their texture, tones above L* 30 stay);
   * 10 = and lowered Whites keeps the bright areas' texture (gain at an
   * edge-aware local base level); 11 = and the RAW look's brightest tones
   * approach white gradually instead of clipping to it (the RAW's top EVs
   * keep their gradation); 12 = and lowered Whites reaches only the bright
   * tones (L* 40 and up, weighted towards white); 13 = and raised Shadows
   * lifts the midtones less and keeps the shadows' texture as it is (no
   * texture boost); 14 = and lowered Highlights leaves no light rim at
   * strong edges (its local base is edge-aware); 15 = and Contrast's
   * pivot sits lower (raising darkens the lower midtones less, lowering
   * lifts L* 40–50 less); 16 = and lowered Blacks'
   * black point reaches into the midtones (fading out by L* 80), as
   * Capture One's Black does; 17 = and raised Whites move at the reference
   * editors' pace (+50 as their +50); 18 = and lowered Blacks move at
   * Capture One's pace on the RAW look (−50 as before, −100 reaches its
   * −100, version 16's −100 at −72); 19 = and raised Shadows leaves no
   * light rim on the bright side of strong edges (its level does not fall
   * below the tonal blur's); 1 or missing on
   * recipes that used either before it = the earlier response. Photo-wide
   * (layers follow it). */
  toneVersion?: number;
  /** Clarity response (crates/engine/src/image_processing.rs
   * `CLARITY_VERSION`): 2 = the medium-scale band against an edge-aware base
   * (fewer dark halos beside narrow bright edges); 3 = that base also follows
   * the small blur on the pixel's own side (no light halo beside strong dark
   * edges); 4 = version 3's response with its large-scale base from a reduced
   * grid (faster exports); 5 = against the surroundings' clipped offsets from
   * the pixel's level (level fields): no rims or noisy bands on lit posts,
   * twigs and other narrow structures next to dark; inside wide bright areas
   * a soft brightening within version 4's (up to 2.8 L* at +100 on the test
   * charts, version 4 3.8); 1 or missing on recipes
   * that used Clarity before it = the band against a plain blur. Photo-wide
   * (layers follow it). */
  clarityVersion?: number;
  /** Temperature response (crates/engine/src/image_processing.rs
   * `TEMPERATURE_VERSION`): 2 = brightness and magenta coupled to Temperature
   * as in Capture One's and Camera Raw's white balance, +100 at their warmest
   * setting; 1 or missing on recipes that used Temperature before it =
   * luminance kept. Photo-wide (layers follow it). */
  temperatureVersion?: number;
  /** Tint response (crates/engine/src/image_processing.rs `TINT_VERSION`):
   * 2 = Camera Raw's travel (±100 reaches its ±150); 1 or missing on recipes
   * that used Tint before it = about half that. Its own key, so a
   * Temperature-only preset never changes the Tint. Photo-wide (layers follow it). */
  tintVersion?: number;
  /** Vibrance response (crates/engine/src/image_processing.rs
   * `VIBRANCE_VERSION`): 2 = Oklab chroma scaled at constant hue and
   * luminance, weighted by hue and chroma as Camera Raw's Vibrance is; 3 =
   * as 2, raising stopping softly at the working gamut (ProPhoto); 1 or
   * missing on recipes that used Vibrance before it = the HSV-weighted mix.
   * Photo-wide (layers follow it). */
  vibranceVersion?: number;
  /** Structure travel (crates/engine/src/image_processing.rs
   * `STRUCTURE_VERSION`): 2 = the slider's strength per unit follows Camera
   * Raw's Texture (version 1's ±50 already went beyond Camera Raw's ±100);
   * 3 = that travel, the fine band against an edge-aware base (no dark rims
   * beside bright edges); 4 = fixed-in-pixels two-scale edge-aware high-pass
   * (fine 7 × 7 + medium σ 17 px level fields), a fixed pixel scale across image
   * sizes and closer to Camera Raw's Texture frequency response (not equal:
   * measured 4 px detail gain at +100 1.48× vs 1.71×, at −100 0.59× vs 0.39×); 1 or missing on recipes that used
   * Structure before it = the slider value is the amount. Photo-wide (layers
   * follow it). */
  structureVersion?: number;
  /** Dehaze response (crates/engine/src/image_processing.rs
   * `DEHAZE_VERSION`): 6 = as 5, and where Clarity (version 5) and Dehaze
   * are both raised on a RAW under the Camera Raw look, L* 10–60 darken as
   * Camera Raw's combination does (more than its two parts; measured only at
   * +50 / +50); 5 = as 4, with raising's colour boost at 0.6 of its
   * strength for colours of little chroma, saturated ones keeping all of it
   * (warm-lit near-neutral walls no longer go mustard or olive), and its
   * darkening refitted to Camera Raw's tone bands (it darkened the light half
   * more); beside Clarity 2–4 it renders as 3;
   * 4 = as 3, with the local band and the regional haze
   * measured against the surroundings' clipped offsets from the pixel's level
   * (Clarity 5's level fields): no dark halo beside clipped white, no rims on
   * narrow bars (beside Clarity versions 2–4 it renders as 3);
   * 3 = as 2, but the veil goes towards the photo's own
   * airlight (measured once on the decode; below white on frames without
   * near-white areas) and raising fades its darkening relative to it;
   * 2 = lowering lays a veil as Camera Raw's negative Dehaze does (blacks
   * rise too, local contrast keeps falling to −100); 1 or missing on recipes
   * that lowered Dehaze before it = the first response. Raising is the same
   * in 1 and 2. Photo-wide (layers follow it). */
  dehazeVersion?: number;
  /** Edge-fringe pass (crates/engine/src/edge_fringe.rs `VERSION`): 1 =
   * colour along strong luminance edges that neither side explains
   * (demosaic false colour, lateral CA rests) is removed after the lens
   * correction; missing = none (recipes from before it). New RAW edits only. */
  fringeVersion?: number;
  /** Defringe's fringe detector (crates/engine/src/image_processing.rs
   * `DEFRINGE_VERSION`): 2 = only colour the edge across it does not explain
   * (beyond the mix of its two sides) moves to that mix, for the photo's and
   * the layers' Defringe; 1 or missing on recipes that used Defringe before
   * it = every colour in range near an edge loses chroma. Photo-wide. */
  defringeVersion?: number;
  /** How the manual chromatic aberration sliders sample red and blue
   * (crates/engine/src/image_processing.rs `MANUAL_CA_VERSION`): 2 = bilinearly
   * at the shifted position; 1 or missing on recipes that used them before
   * it = at that position rounded to a whole pixel. Photo-wide. */
  manualCaVersion?: number;
  /** B&W mix response (crates/engine/src/image_processing.rs
   * `BW_VERSION`): 2 = each channel lowers more strongly the further it is
   * pulled, windows and gains fitted to Camera Raw on 15 photographs; the
   * conversion at 0 is version 1's. 1 or missing on recipes that converted
   * to black and white before it. */
  bwVersion?: number;
  /** Colour mixer response (crates/engine/src/image_processing.rs
   * `HSL_VERSION`): 2 = each channel's Hue, Saturation and Luminance with
   * its own hue window, gains and slider curve fitted to Camera Raw (the
   * same slider value moves colours as Camera Raw does); 3 = 2 with Blues
   * and Purples Saturation refitted on more photographs (flat-topped
   * windows, falloff per slider direction); every slider at 0
   * renders as version 1. 1 or missing on recipes that used the mixer before
   * it. Photo-wide: the layers' mixer renders with the photo's. */
  hslVersion?: number;
  /** Colour grading response (crates/engine/src/image_processing.rs
   * `COLOR_GRADING_VERSION`): 2 = the Shadows and Highlights wheels with
   * their own hue directions and ranges, Balance per wheel and a Highlights
   * luminance that keeps white, fitted to Camera Raw (the same wheel values
   * tint as Camera Raw does); 3 = the graded colour limited per channel to
   * sRGB, the Luminance sliders as a curve per channel, what Camera Raw
   * changes in Shadows and Highlights tints above saturation 50, own hue
   * tables for Midtones and Global; 4 = version 3 with part of the tint
   * applied to each channel by its own lightness, so a tint depends on the
   * colour it lands on as Camera Raw's does. Wheels without saturation and
   * luminance render alike in all. 1 or missing on recipes that graded before it. Photo-wide:
   * the layers' grading renders with the photo's. */
  colorGradingVersion?: number;
  /** Sharpening response (crates/engine/src/image_processing.rs
   * `SHARPEN_VERSION`): 9 = 8 with half the dark halo beside highlights rendered at or near white
   * (whose light half does not show; RAW photos with a measured noise level); 8 = 7 with a noise gate on RAW photos at every Masking value (what stands no more
   * than the photo's measured noise out of its neighbourhood is not sharpened; renders as 7 on non-RAW photos and
   * without a measured noise level); 7 = 6 with Masking reading the neighbourhood as it shows on RAW photos (the photo's noise
   * taken out, bright flat noise no longer kept as texture; renders as 6 without Masking and on non-RAW photos);
   * 6 = 5, and for JPEGs and other non-RAW photos
   * stronger above Amount 40 (closer to Camera Raw's; RAW photos render as 5); 5 = 4 with Masking's ramp after Camera Raw's (wider:
   * more moderate texture, no more flat noise; renders as 4 without Masking); 4 = 3 with Radius and Masking after Camera Raw's
   * (renders as 3 from Radius 1 up without Masking); 3 = 2 weighted by lightness (little sharpening in
   * the shadows, more in the highlights, as Camera Raw's); 2 = halos nearly
   * constant over the amount, gain and Detail tilt after Camera Raw at high
   * amounts; 1 or missing on recipes that sharpened before 3 = the earliest
   * response (1 and 2 are the same at Amount 40 with Radius, Detail and
   * Masking at their defaults). Photo-wide (layers follow it). */
  sharpenVersion?: number;
  /** Luminance noise reduction (crates/engine/src/image_processing.rs
   * `LUMA_NOISE_VERSION`): 3 = set by the noise of the photo's flattest
   * blocks (every pixel) instead of single-pixel samples, so busy frames are
   * no longer smoothed as if their texture were noise; 2 = noisy photos also
   * lose isolated luminance specks (single pixels darker or brighter than all
   * their neighbours, which the sharpening no longer lifts); 1 or missing on recipes that
   * reduced luminance noise before it = the earlier filter (both are the
   * same without luminance noise reduction). Photo-wide (layers follow it). */
  lumaNoiseVersion?: number;
  /** Render pipeline fixes (crates/engine/src/image_processing.rs
   * `RENDER_VERSION`): 2 = warps and straightening keep negative (wide-gamut)
   * channels, Clarity/Dehaze/Glow's large blur has its whole radius at tile
   * edges, and the Classic/AgX looks' Color Grading and Calibration follow
   * their switches; 3 = a RAW photosite counts as dead only when it is also
   * darker than its adjacent samples of the other colours, so thin dark
   * lines keep their colour; 4 = colours outside the output space keep
   * their own hue when clipped to it; 5 = exports render with the shader
   * variant specialized for the recipe's features; 12 = saturated colours
   * near the output space's edge are eased towards it before the clip, so
   * they keep their gradation; 13 = exports compute noise reduction and
   * sharpening in a pass of their own (faster); 14 = a DNG's embedded lens
   * warp moves each camera plane by its own coefficients, as the DNG
   * specification defines them; 1 or missing = before.
   * Per photo, never copied. */
  renderVersion?: number;
  /** The frame of the RAW the recipe develops (crates/rawdecode/src/source_frame.rs,
   * ADR 0020): 1 = a CR3's active area holds the crop the camera records
   * (EOS R5 Mark II APS-C: 5088 × 3392 instead of 4970 × 3392); missing =
   * 0, the frame earlier edits were made on. Per photo, never copied, and
   * never changed once the photo is edited (Reset, paste and presets keep
   * it): a photo keeps the size it was edited in (src/utils/sourceFrame.ts). */
  sourceFrameVersion?: number;
  /** The photo's own size (full resolution, before orientation) the
   * recipe's pixel geometry (crop, spots, AI bitmaps) was made on
   * (crates/engine/src/recipe_frame.rs): stamped by every editor save
   * (src/utils/frameSize.ts). Missing: the photo's size now, except a camera
   * TIFF's edit from before 0.1.0-alpha.17.1, made on its embedded thumbnail
   * and moved to the full frame when it opens. Per photo, never copied. */
  frameSize?: { width: number; height: number };
  /** The levels of the user's develop defaults the photo's new edit started
   * with, most general first ('global', 'camera', 'body'); [] for none (Reset
   * to neutral). Missing: started before develop defaults, or none set.
   * Per photo, never copied (src/utils/developDefaults.ts). */
  developDefaults?: string[];
  /** The settings those defaults gave it, for its Before (never copied). */
  developDefaultsSettings?: Record<string, unknown>;
  sectionVisibility: SectionVisibility;
  /** View state, never saved (`NON_COPYABLE_ADJUSTMENT_KEYS`): the
   * renderer's clipping warnings, `showClippingValue`
   * (utils/clippingWarnings). */
  showClipping: boolean | number;
  // 'standard' is Capture One's base look (new edits); 'basic' the inherited
  // tone mapper that existing edits keep.
  toneMapper: 'agx' | 'basic' | 'standard';
  // Capture One's curve choice (Base Characteristics) on top of the base
  // look, RAW only; the backend reads it as `baseCurve`.
  baseCurve: 'standard' | 'highContrast' | 'extraShadow' | 'linear';
  /** A DCP camera profile the photographer chose (camera_profile.rs):
   * `profiles/Name.dcp` inside the session, an absolute path outside one;
   * unset = Rawtonic's own colour. */
  cameraProfile?: string;
  /** Film negative conversion (`rawtonic_engine::negative`); missing or
   * null = the photo as it is (docs/RECIPE_SCHEMA.md). */
  negative?: NegativeSettings | null;
  relightLights?: RelightLight[];
  relightDepth?: RelightDepth;
  relightDepthAmount?: number;
  relightSkinReflections?: number;
  relightOriginalLight?: number;
}

/** What `setAdjustments` accepts: a patch merged into the current adjustments, or an updater. */
export type AdjustmentsUpdate = Partial<Adjustments> | ((prev: Adjustments) => Adjustments);

/** Pixels generated for an AI patch (`inpainting.rs`): base64 PNG colour and mask plus placement. */
export interface AiPatchData {
  color: string;
  mask: string;
  offsetX: number;
  offsetY: number;
  width: number;
  height: number;
  isSrgbEncoded: boolean;
  /** The model that guided the fill (`provenance::fill_model`); missing on
   * fills made before it was recorded. */
  model?: 'moebius' | 'mi-gan' | 'external';
}

/** One spot of the spot removal tool, in mask coordinates (the photo after
 * orientation and straightening, before the crop). */
export interface Spot {
  id: string;
  mode: 'heal' | 'clone';
  x: number;
  y: number;
  radius: number;
  sourceX: number;
  sourceY: number;
  /** Soft edge, 0–100 % of the radius. */
  feather: number;
  /** 0–100. */
  opacity: number;
  visible: boolean;
  /** A brush stroke: the path the brush of `radius` followed. `x`/`y` is its
   * first point and `sourceX`/`sourceY` where that point copies from.
   * Absent (or one point): a circle. */
  points?: Array<{ x: number; y: number }>;
  /** Made by Find Dust: where the dust sits on the sensor (normalised in
   * the unrotated raw), which "Sync dust" and later runs use to recognise
   * the same dust (crates/engine/src/dust.rs). */
  dust?: { x: number; y: number };
}

/** A red eye or pet eye correction (Lightroom's Red Eye tool, Capture One's
 * Remove Red Eye): the pupil's ellipse in mask-frame pixels, found by a
 * click (crates/engine/src/red_eye.rs `detect`) and applied to the base
 * image before the spots. */
export interface RedEye {
  id: string;
  /** The render version (`red_eye::VERSION`). */
  version: number;
  kind: 'red' | 'pet';
  x: number;
  y: number;
  radiusX: number;
  radiusY: number;
  /** Degrees from the x axis towards the y axis. */
  angle: number;
  /** 0–100, 50 = the found pupil. */
  pupilSize: number;
  /** 0–100. */
  darken: number;
  /** Pet eye: a catchlight at `catchlightX`/`catchlightY` from the centre,
   * in units of the pupil's mean radius. */
  catchlight: boolean;
  catchlightX: number;
  catchlightY: number;
  visible: boolean;
}

export interface AiPatch {
  id: string;
  isLoading: boolean;
  invert: boolean;
  /** false: no model made the pixels (Fill edges); exports are not marked. */
  generated?: boolean;
  /** A removal the heal tool chose instead of a heal spot, because the area
   * crosses strong edges: the spot list shows it as Fill and turns it back
   * into a heal. */
  fromHeal?: boolean;
  name: string;
  patchData: AiPatchData | null;
  prompt: string;
  subMasks: Array<SubMask>;
  visible: boolean;
}

export interface Color {
  color: string;
  name: string;
}

export interface ColorGradingProps {
  [index: string]: number | HueSatLum;
  balance: number;
  blending: number;
  global: HueSatLum;
  highlights: HueSatLum;
  midtones: HueSatLum;
  shadows: HueSatLum;
}

export interface Coord {
  x: number;
  y: number;
}

export interface Curves {
  [index: string]: Array<Coord> | number | undefined;
  blue: Array<Coord>;
  green: Array<Coord>;
  /** The RGB curve: every channel through it (labelled RGB). */
  luma: Array<Coord>;
  red: Array<Coord>;
  /** The Luminance curve, after the others: the colour's luminance
   * through it, its saturation and hue kept (shader
   * `apply_luminance_curve`). Missing on curves that never had one. */
  luminance?: Array<Coord>;
  /** crates/engine/src/point_curve.rs: 2 (`LONG_CURVE_VERSION`) = the
   * photo's curves with more than 16 points render whole; 3
   * (`WIDE_CURVE_VERSION`) = the curves act in the wide working space, as
   * Camera Raw's do. Missing on curves saved before 2, which render their
   * first 16 points on display values. Part of the curves, so it travels
   * wherever they do; a curve edit writes `editedCurvesVersion`. */
  version?: number;
}

/** Point curves render whole beyond 16 points (`Curves.version`). */
export const LONG_CURVE_VERSION = 2;
/** The current curves version: whole curves in the wide working space. */
export const CURVE_VERSION = 3;

export interface HueSatLum {
  hue: number;
  saturation: number;
  luminance: number;
}

export interface Hsl {
  [index: string]: HueSatLum;
  aquas: HueSatLum;
  blues: HueSatLum;
  greens: HueSatLum;
  magentas: HueSatLum;
  oranges: HueSatLum;
  purples: HueSatLum;
  reds: HueSatLum;
  yellows: HueSatLum;
}

/** The local object's required fields; saved partial recipes may omit them. */
type RequiredMaskKey =
  | 'sectionVisibility'
  | 'blacks'
  | 'brightness'
  | 'clarity'
  | 'colorGrading'
  | 'colorNoiseReduction'
  | 'contrast'
  | 'curves'
  | 'dehaze'
  | 'exposure'
  | 'flareAmount'
  | 'glowAmount'
  | 'halationAmount'
  | 'highlights'
  | 'hsl'
  | 'hue'
  | 'lumaNoiseReduction'
  | 'saturation'
  | 'shadows'
  | 'sharpness'
  | 'sharpnessThreshold'
  | 'structure'
  | 'temperature'
  | 'tint'
  | 'vibrance'
  | 'whites';

export interface MaskAdjustments
  extends Omit<MaskLocalKeys, RequiredMaskKey>, Required<Pick<MaskLocalKeys, RequiredMaskKey>> {
  [index: string]: unknown;
}

type RequiredMaskContainerKey = 'adjustments' | 'id' | 'invert' | 'name' | 'opacity' | 'subMasks' | 'visible';
export interface MaskContainer
  extends
    Omit<MaskContainerKeys, RequiredMaskContainerKey>,
    Required<Pick<MaskContainerKeys, RequiredMaskContainerKey>> {}

/** The mask version new layers get (crates/engine/src/recipe_versions.rs
 * `mask`): 5 adds components as a + b − a·b and intersects them as a·b; 6
 * compares an AI mask's recorded lens and transform warp with the current
 * one by geometry only, so a mask made in the current lens profile
 * correction is not mapped through it again. */
export const MASK_VERSION = 6;

/** The version Refine edge moves an older layer to: the 16-bit mask with
 * the current Refine edge, keeping how its components combine (version 5
 * changes that, so it is only for new layers). */
export const REFINE_EDGE_MASK_VERSION = 4;

export interface Sections {
  [index: string]: Array<string>;
  basic: Array<string>;
  curves: Array<string>;
  color: Array<string>;
  details: Array<string>;
  effects: Array<string>;
}

export interface SectionVisibility {
  [index: string]: boolean;
  basic: boolean;
  curves: boolean;
  color: boolean;
  details: boolean;
  effects: boolean;
}

export const COLOR_LABELS: Array<Color> = [
  { name: 'red', color: '#ef4444' },
  { name: 'yellow', color: '#facc15' },
  { name: 'green', color: '#4ade80' },
  { name: 'blue', color: '#60a5fa' },
  { name: 'purple', color: '#a78bfa' }
];

const INITIAL_COLOR_GRADING: ColorGradingProps = {
  balance: 0,
  blending: 50,
  global: { hue: 0, saturation: 0, luminance: 0 },
  highlights: { hue: 0, saturation: 0, luminance: 0 },
  midtones: { hue: 0, saturation: 0, luminance: 0 },
  shadows: { hue: 0, saturation: 0, luminance: 0 }
};

const INITIAL_COLOR_CALIBRATION: ColorCalibration = {
  shadowsTint: 0,
  redHue: 0,
  redSaturation: 0,
  greenHue: 0,
  greenSaturation: 0,
  blueHue: 0,
  blueSaturation: 0
};

export const DEFAULT_PARAMETRIC_CURVE_SETTINGS: ParametricCurveSettings = {
  darks: 0,
  shadows: 0,
  highlights: 0,
  lights: 0,
  whiteLevel: 0,
  blackLevel: 0,
  split1: 25,
  split2: 50,
  split3: 75
};

const getDefaultParametricCurve = (): ParametricCurve => ({
  luma: { ...DEFAULT_PARAMETRIC_CURVE_SETTINGS },
  red: { ...DEFAULT_PARAMETRIC_CURVE_SETTINGS },
  green: { ...DEFAULT_PARAMETRIC_CURVE_SETTINGS },
  blue: { ...DEFAULT_PARAMETRIC_CURVE_SETTINGS }
});

export const getDefaultCurves = (): Curves => ({
  blue: [
    { x: 0, y: 0 },
    { x: 255, y: 255 }
  ],
  green: [
    { x: 0, y: 0 },
    { x: 255, y: 255 }
  ],
  luma: [
    { x: 0, y: 0 },
    { x: 255, y: 255 }
  ],
  red: [
    { x: 0, y: 0 },
    { x: 255, y: 255 }
  ],
  version: CURVE_VERSION
});

export const DEFAULT_PARAMETRIC_CURVE = getDefaultParametricCurve();

export const INITIAL_MASK_ADJUSTMENTS: MaskAdjustments = {
  blacks: 0,
  brightness: 0,
  clarity: 0,
  colorGrading: { ...INITIAL_COLOR_GRADING },
  colorNoiseReduction: 0,
  contrast: 0,
  curves: getDefaultCurves(),
  pointCurves: getDefaultCurves(),
  parametricCurve: getDefaultParametricCurve(),
  curveMode: 'point',
  dehaze: 0,
  exposure: 0,
  flareAmount: 0,
  glowAmount: 0,
  halationAmount: 0,
  highlights: 0,
  hsl: {
    aquas: { hue: 0, saturation: 0, luminance: 0 },
    blues: { hue: 0, saturation: 0, luminance: 0 },
    greens: { hue: 0, saturation: 0, luminance: 0 },
    magentas: { hue: 0, saturation: 0, luminance: 0 },
    oranges: { hue: 0, saturation: 0, luminance: 0 },
    purples: { hue: 0, saturation: 0, luminance: 0 },
    reds: { hue: 0, saturation: 0, luminance: 0 },
    yellows: { hue: 0, saturation: 0, luminance: 0 }
  },
  hue: 0,
  lumaNoiseReduction: 0,
  moireAmount: 0,
  moirePattern: 30,
  saturation: 0,
  sectionVisibility: {
    basic: true,
    curves: true,
    color: true,
    details: true,
    effects: true
  },
  shadows: 0,
  sharpness: 0,
  sharpnessThreshold: 15,
  structure: 0,
  temperature: 0,
  tint: 0,
  vibrance: 0,
  whites: 0
};

export const INITIAL_MASK_CONTAINER: Omit<MaskContainer, 'id'> = {
  adjustments: INITIAL_MASK_ADJUSTMENTS,
  invert: false,
  name: 'New Mask',
  opacity: 100,
  subMasks: [],
  visible: true
};

export const INITIAL_GRAY_MIXER: GrayMixer = {
  red: 0,
  orange: 0,
  yellow: 0,
  green: 0,
  aqua: 0,
  blue: 0,
  purple: 0,
  magenta: 0
};

export const INITIAL_BW_TONING: BwToning = {
  shadows: { hue: 40, saturation: 0, density: 0 },
  highlights: { hue: 40, saturation: 0, density: 0 },
  balance: 0,
  paper: 0
};

export const INITIAL_ADJUSTMENTS: Adjustments = {
  aiPatches: [],
  spots: [],
  redEyes: [],
  faceRetouch: null,
  aspectRatio: null,
  blackAndWhite: false,
  grayMixer: { ...INITIAL_GRAY_MIXER },
  levels: structuredClone(INITIAL_LEVELS),
  regionCurve: { ...INITIAL_REGION_CURVE },
  colorRanges: [],
  defringePurpleAmount: 0,
  defringePurpleHueLo: 30,
  defringePurpleHueHi: 70,
  defringeGreenAmount: 0,
  defringeGreenHueLo: 40,
  defringeGreenHueHi: 60,
  moireAmount: 0,
  moirePattern: 30,
  blacks: 0,
  brightness: 0,
  centré: 0,
  clarity: 0,
  chromaticAberrationBlueYellow: 0,
  chromaticAberrationRedCyan: 0,
  colorCalibration: { ...INITIAL_COLOR_CALIBRATION },
  colorGrading: { ...INITIAL_COLOR_GRADING },
  colorNoiseReduction: 0,
  aiDenoise: 0,
  contrast: 0,
  crop: null,
  curves: getDefaultCurves(),
  pointCurves: getDefaultCurves(),
  parametricCurve: getDefaultParametricCurve(),
  curveMode: 'point',
  dehaze: 0,
  exposure: 0,
  flipHorizontal: false,
  flipVertical: false,
  flareAmount: 0,
  glowAmount: 0,
  grainAmount: 0,
  grainRoughness: 50,
  grainSize: 25,
  guidedPerspective: { enabled: false, lines: [], autoCrop: true },
  halationAmount: 0,
  highlights: 0,
  hsl: {
    aquas: { hue: 0, saturation: 0, luminance: 0 },
    blues: { hue: 0, saturation: 0, luminance: 0 },
    greens: { hue: 0, saturation: 0, luminance: 0 },
    magentas: { hue: 0, saturation: 0, luminance: 0 },
    oranges: { hue: 0, saturation: 0, luminance: 0 },
    purples: { hue: 0, saturation: 0, luminance: 0 },
    reds: { hue: 0, saturation: 0, luminance: 0 },
    yellows: { hue: 0, saturation: 0, luminance: 0 }
  },
  hue: 0,
  lensBlurAmount: 40,
  lensBlurDiffusion: 0,
  lensBlurShape: 'circle',
  lensBlurDepthMap: null,
  lensBlurEnabled: false,
  lensBlurMaxDepth: 100,
  lensBlurMaxFade: 20,
  lensBlurMinDepth: 20,
  lensBlurMinFade: 20,
  lensCorrectionMode: 'manual',
  lensDistortionAmount: 100,
  lensVignetteAmount: 100,
  lensTcaAmount: 100,
  lensDistortionEnabled: true,
  lensTcaEnabled: true,
  lensVignetteEnabled: true,
  lensDistortionParams: null,
  lensMaker: null,
  lensModel: null,
  lumaNoiseReduction: 0,
  lutData: null,
  lutIntensity: 100,
  lutName: null,
  lutPath: null,
  lutSize: 0,
  lutIsSceneReferred: false,
  masks: [],
  orientationSteps: 0,
  rotation: 0,
  saturation: 0,
  sectionVisibility: {
    basic: true,
    curves: true,
    color: true,
    details: true,
    effects: true
  },
  shadows: 0,
  sharpness: 0,
  sharpnessThreshold: 15,
  sharpenRadius: 1,
  sharpenDetail: 25,
  sharpenMasking: 0,
  sharpnessFalloff: 0,
  showClipping: false,
  structure: 0,
  temperature: 0,
  tint: 0,
  toneMapper: 'standard',
  baseCurve: 'standard',
  transformDistortion: 0,
  transformVertical: 0,
  transformHorizontal: 0,
  transformRotate: 0,
  transformAspect: 0,
  transformScale: 100,
  transformXOffset: 0,
  transformYOffset: 0,
  vibrance: 0,
  vignetteAmount: 0,
  vignetteFeather: 50,
  vignetteMidpoint: 50,
  vignetteRoundness: 0,
  vignetteStyle: 'highlightPriority',
  vignetteHighlights: 0,
  whites: 0
};

const deepCloneCurves = (curves: Partial<Curves> | undefined): Curves => ({
  blue: curves?.blue?.map((p: Coord) => ({ ...p })) || [
    { x: 0, y: 0 },
    { x: 255, y: 255 }
  ],
  green: curves?.green?.map((p: Coord) => ({ ...p })) || [
    { x: 0, y: 0 },
    { x: 255, y: 255 }
  ],
  luma: curves?.luma?.map((p: Coord) => ({ ...p })) || [
    { x: 0, y: 0 },
    { x: 255, y: 255 }
  ],
  red: curves?.red?.map((p: Coord) => ({ ...p })) || [
    { x: 0, y: 0 },
    { x: 255, y: 255 }
  ],
  ...(curves?.luminance ? { luminance: curves.luminance.map((p: Coord) => ({ ...p })) } : {}),
  ...(curves?.version !== undefined ? { version: curves.version } : {})
});

/** A style's settings with its curves as loading fills them in (every
 * channel; the version as it is), so that the record of an applied style
 * still matches the curves after the photo is opened again. */
export function withLoadedCurves<T extends { curves?: Partial<Curves> }>(values: T): T {
  return values.curves ? { ...values, curves: deepCloneCurves(values.curves) } : values;
}

const deepCloneParametric = (pCurve: Partial<ParametricCurve> | undefined): ParametricCurve => ({
  luma: { ...DEFAULT_PARAMETRIC_CURVE_SETTINGS, ...(pCurve?.luma || {}) },
  red: { ...DEFAULT_PARAMETRIC_CURVE_SETTINGS, ...(pCurve?.red || {}) },
  green: { ...DEFAULT_PARAMETRIC_CURVE_SETTINGS, ...(pCurve?.green || {}) },
  blue: { ...DEFAULT_PARAMETRIC_CURVE_SETTINGS, ...(pCurve?.blue || {}) }
});

/** A saved object whose fields `K` may be missing in recipes written by older versions. */
type Stored<T, K extends keyof T> = Omit<T, K> & Partial<Pick<T, K>>;

type StoredSubMask = Stored<SubMask, 'visible' | 'mode' | 'invert' | 'opacity'>;

/**
 * Import defaults for RAW files: Lightroom's capture sharpening and colour
 * noise reduction, plus a light luminance noise reduction (notes: reference/detail.md). The backend starts new
 * edits with the same values (`NEW_RAW_EDIT_LUMA_NOISE_REDUCTION`, `RAW_DEFAULT_*` in crates/recipe/src/detail.rs).
 */
export const RAW_DETAIL_DEFAULTS = {
  sharpness: 40,
  colorNoiseReduction: 25,
  // A light luminance noise reduction: about Camera Raw's and Capture One's
  // default noise (their pipelines are cleaner before any slider).
  lumaNoiseReduction: 15
} as const;

/** The luminance noise reduction a saved RAW recipe without the key renders
 * with (`RAW_DEFAULT_LUMA_NOISE_REDUCTION` in crates/recipe/src/detail.rs):
 * new edits state theirs (`RAW_DETAIL_DEFAULTS`), older ones keep this. */
export const KEYLESS_RAW_LUMA_NOISE_REDUCTION = 15;

/** The luminance noise reduction a saved recipe renders with: its own, a new
 * recipe's (`isNewRecipe`) a new edit's, else the one pinned for it. */
const loadedLumaNoiseReduction = (loaded: Partial<Adjustments>, isRaw: boolean): number => {
  if (loaded.lumaNoiseReduction !== undefined && loaded.lumaNoiseReduction !== null) return loaded.lumaNoiseReduction;
  if (!isRaw) return INITIAL_ADJUSTMENTS.lumaNoiseReduction;
  return isNewRecipe(loaded) ? RAW_DETAIL_DEFAULTS.lumaNoiseReduction : KEYLESS_RAW_LUMA_NOISE_REDUCTION;
};

/** The colour noise reduction new edits start with (notes: reference/detail.md,
 * reference/color-noise-reference.md). */
export const COLOR_NOISE_VERSION = 12;

/** The colour noise filter of a saved RAW recipe without colour noise
 * settings that is not new (`color_noise::KEYLESS_EDIT_VERSION`): the
 * newest before 12, so such edits keep their exports. */
export const KEYLESS_EDIT_COLOR_NOISE_VERSION = 11;

/** The first colour noise version that is the multi-scale filter; versions
 * from it on share its base image (no decode-time chroma clean-up). */
export const MULTISCALE_COLOR_NOISE_VERSION = 2;

/** The tone-slider response new edits start with (notes: reference/highlight-recovery-gfx.md). */
export const TONE_VERSION = 30;

/** The tone-slider response from which raised Whites move at the reference
 * editors' pace (`whites_amount_v17` in crates/engine/src/image_processing.rs). */
export const WHITES_TRAVEL_TONE_VERSION = 17;

/** The Whites amount version 17 renders for the slider value `value` (as the
 * engine's `whites_amount_v17`: lowered Whites as the value, raised through a
 * monotone cubic through (0, 0), (50, 74), (100, 100)). */
export function whitesAmountV17(value: number): number {
  if (value <= 0) return value;
  const v = Math.min(value, 100);
  const [x0, y0, m0, y1, m1] = v <= 50 ? [0, 0, 1.96, 74, 0.77] : [50, 74, 0.77, 100, 0.26];
  const h = 50;
  const t = (v - x0) / h;
  const t2 = t * t;
  const t3 = t * t * t;
  return (2 * t3 - 3 * t2 + 1) * y0 + (t3 - 2 * t2 + t) * h * m0 + (-2 * t3 + 3 * t2) * y1 + (t3 - t2) * h * m1;
}

/** The version-17 slider value that renders the Whites amount `amount` (the
 * engine's `whites_value_v17`). */
export function whitesValueV17(amount: number): number {
  if (amount <= 0) return amount;
  const target = Math.min(amount, 100);
  let lo = 0;
  let hi = 100;
  for (let i = 0; i < 64; i++) {
    const mid = 0.5 * (lo + hi);
    if (whitesAmountV17(mid) < target) lo = mid;
    else hi = mid;
  }
  // A slider value copied back onto its own response comes back exactly.
  const value = 0.5 * (lo + hi);
  const rounded = Math.round(value * 1e6) / 1e6;
  return Math.abs(whitesAmountV17(rounded) - target) <= 1e-9 ? rounded : value;
}

/** The tone-slider response from which raised Shadows move at Camera Raw's
 * pace (`shadows_amount_v21` in crates/engine/src/image_processing.rs). */
export const SHADOWS_TRAVEL_TONE_VERSION = 21;

/** The tone-slider response from which lowered Whites cap a pixel's offset
 * above its base (`WHITES_EDGE_CAP_TONE_VERSION` in
 * crates/engine/src/recipe_versions.rs). */
export const WHITES_EDGE_CAP_TONE_VERSION = 22;

/** The tone-slider response from which raised Shadows and lowered
 * Highlights add a per-pixel anchor term to their gain
 * (`PIXEL_ANCHOR_TONE_VERSION` in crates/engine/src/recipe_versions.rs). */
export const PIXEL_ANCHOR_TONE_VERSION = 23;

/** The tone-slider response from which lowered Highlights fall back to its
 * per-pixel response beside strong edges, so lit shapes on a dark ground keep
 * no rim (`HIGHLIGHTS_EDGE_FALLBACK_TONE_VERSION` in
 * crates/engine/src/recipe_versions.rs). */
export const HIGHLIGHTS_EDGE_FALLBACK_TONE_VERSION = 24;

/** The tone-slider response from which raised Blacks and lowered Whites read
 * their level beside strong edges from the pixel's own side
 * (`EDGE_LEVEL_TONE_VERSION` in crates/engine/src/recipe_versions.rs). */
export const EDGE_LEVEL_TONE_VERSION = 25;

/** The tone-slider response from which raised Shadows lifts less after
 * lowered Exposure (`SHADOWS_EXPOSURE_TONE_VERSION` in
 * crates/engine/src/recipe_versions.rs). */
export const SHADOWS_EXPOSURE_TONE_VERSION = 26;

/** The tone-slider response from which raised Shadows reads its level with
 * the pixel's surroundings in view (`SHADOWS_REGION_TONE_VERSION` in
 * crates/engine/src/recipe_versions.rs). */
export const SHADOWS_REGION_TONE_VERSION = 27;

/** The tone-slider response from which raised Shadows uses version 28's
 * deep-shadow lift, median-key adaptation and unbounded dark-area level
 * (`SHADOWS_DEEP_TONE_VERSION` in crates/engine/src/recipe_versions.rs). */
export const SHADOWS_DEEP_TONE_VERSION = 28;

/** The tone-slider response from which the RAW look's raised Whites and
 * lowered Blacks use version 29's adaptive per-channel model
 * (`ADAPTIVE_WHITES_BLACKS_TONE_VERSION` in crates/engine/src/recipe_versions.rs). */
export const ADAPTIVE_WHITES_BLACKS_TONE_VERSION = 29;
/** Tone version from which the RAW look's lowered Highlights and raised
 * Shadows get a global correction towards Camera Raw
 * (`HIGHLIGHTS_SHADOWS_TONE_VERSION` in crates/engine/src/recipe_versions.rs). */
export const HIGHLIGHTS_SHADOWS_TONE_VERSION = 30;

const SHADOWS_V21_KNOTS: [number, number, number][] = [
  [0, 0, 1.61],
  [25, 35.4, 1.19],
  [50, 61, 0.95],
  [75, 83, 0.77],
  [100, 100, 0.58]
];

/** The Shadows amount version 21 renders for the slider value `value` (as the
 * engine's `shadows_amount_v21`: lowered Shadows as the value, raised through
 * a monotone cubic through (0, 0), (25, 35.4), (50, 61), (75, 83), (100, 100)). */
export function shadowsAmountV21(value: number): number {
  if (value <= 0) return value;
  const v = Math.min(value, 100);
  const i = Math.min(Math.floor(v / 25), 3);
  const [x0, y0, m0] = SHADOWS_V21_KNOTS[i];
  const [x1, y1, m1] = SHADOWS_V21_KNOTS[i + 1];
  const h = x1 - x0;
  const t = (v - x0) / h;
  const t2 = t * t;
  const t3 = t * t * t;
  return (2 * t3 - 3 * t2 + 1) * y0 + (t3 - 2 * t2 + t) * h * m0 + (-2 * t3 + 3 * t2) * y1 + (t3 - t2) * h * m1;
}

/** The version-21 slider value that renders the Shadows amount `amount` (the
 * engine's `shadows_value_v21`). */
export function shadowsValueV21(amount: number): number {
  if (amount <= 0) return amount;
  const target = Math.min(amount, 100);
  let lo = 0;
  let hi = 100;
  for (let i = 0; i < 64; i++) {
    const mid = 0.5 * (lo + hi);
    if (shadowsAmountV21(mid) < target) lo = mid;
    else hi = mid;
  }
  // A slider value copied back onto its own response comes back exactly.
  const value = 0.5 * (lo + hi);
  const rounded = Math.round(value * 1e6) / 1e6;
  return Math.abs(shadowsAmountV21(rounded) - target) <= 1e-9 ? rounded : value;
}

/** The tone-slider response from which lowered Blacks move at Capture One's
 * pace on the RAW look (`blacks_amount_v18` in crates/engine/src/image_processing.rs). */
export const BLACKS_TRAVEL_TONE_VERSION = 18;

const BLACKS_V16_EASE = 2.32;

/** The Blacks amount version 18 renders for the slider value `value` on the
 * RAW look (as the engine's `blacks_amount_v18`: version 16's slider value,
 * −200 at the end of its reach; raised Blacks as the value). */
export function blacksAmountV18(value: number): number {
  if (value >= 0) return value;
  const a = Math.min(-value / 100, 1);
  const half = 1 - Math.pow(0.5, BLACKS_V16_EASE);
  const pace = BLACKS_V16_EASE * Math.pow(0.5, BLACKS_V16_EASE - 1);
  const whole = 0.5 + (1 - half) / pace;
  let amount: number;
  if (a <= 0.5) amount = a;
  else if (a <= whole) amount = 1 - Math.pow(1 - Math.min(half + pace * (a - 0.5), 1), 1 / BLACKS_V16_EASE);
  else amount = 1 + (a - whole) / (1 - whole);
  return -100 * amount;
}

/** The version-18 slider value that renders the Blacks amount `amount` (the
 * engine's `blacks_value_v18`). */
export function blacksValueV18(amount: number): number {
  if (amount >= 0) return amount;
  const target = Math.max(amount, -200);
  let lo = -100;
  let hi = 0;
  for (let i = 0; i < 64; i++) {
    const mid = 0.5 * (lo + hi);
    if (blacksAmountV18(mid) > target) hi = mid;
    else lo = mid;
  }
  // A slider value copied back onto its own response comes back exactly.
  const value = 0.5 * (lo + hi);
  const rounded = Math.round(value * 1e6) / 1e6;
  return Math.abs(blacksAmountV18(rounded) - target) <= 1e-9 ? rounded : value;
}

/** The Blacks amount tone version `tone` renders for `value` (the engine's `ToneVersion::blacks_amount`). */
export const blacksAmount = (value: number, tone: number): number =>
  tone >= BLACKS_TRAVEL_TONE_VERSION ? blacksAmountV18(value) : value;

/** The slider value tone version `tone` renders the Blacks amount `amount`
 * with (the engine's `ToneVersion::blacks_value`; deeper than its reach: −100). */
export const blacksValue = (amount: number, tone: number): number =>
  tone >= BLACKS_TRAVEL_TONE_VERSION ? blacksValueV18(amount) : Math.max(amount, -100);

const toneOf = (recipe?: Partial<Adjustments>) => recipe?.toneVersion ?? 1;

/** Whether Blacks on a photo with `recipe` sets the RAW look's black point,
 * the response whose travel tone version 18 changes (the engine's
 * `blacks_set_the_black_point`): a RAW with the Standard tone mapper, which
 * its base look turns into the Camera Raw look. Elsewhere (JPEG/TIFF, AgX,
 * Classic) the slider value is the amount at every version. */
export const blacksSetBlackPoint = (recipe: Partial<Adjustments> | undefined, isRaw: boolean): boolean =>
  isRaw && (recipe?.toneMapper ?? 'standard') === 'standard';

/** `settings` with its own and its layers' `slider` passed through `map`. */
const mapSlider = <T extends Partial<Adjustments>>(
  settings: T,
  slider: 'whites' | 'blacks' | 'shadows',
  map: (value: number) => number
): T => {
  let out = settings;
  if (typeof out[slider] === 'number' && map(out[slider] as number) !== out[slider])
    out = { ...out, [slider]: map(out[slider] as number) };
  if ((out.masks ?? []).some((mask) => typeof mask?.adjustments?.[slider] === 'number'))
    out = {
      ...out,
      masks: out.masks!.map((mask) =>
        typeof mask?.adjustments?.[slider] === 'number' &&
        map(mask.adjustments[slider] as number) !== mask.adjustments[slider]
          ? { ...mask, adjustments: { ...mask.adjustments, [slider]: map(mask.adjustments[slider] as number) } }
          : mask
      )
    };
  return out;
};

/** Settings leaving `source` (copy, presets, Edit all selected; `sourceIsRaw`:
 * the source photo is a RAW file) carry Blacks, the photo's and its
 * layers', as the amount they render: version 16's slider value, down to
 * −200 (`blacksAmount` of the version the settings name, else the
 * source's), where the source's Blacks sets the RAW look's black point, and
 * the slider value elsewhere (presets from before version 18 hold that
 * already). Without their own `toneVersion` they carry Whites and Shadows
 * as the amount too (version 16's / version 20's slider value), so applying
 * them changes no photo-wide key (`withCarriedWhitesFor`,
 * `withCarriedBlacksFor`). */
export const withPortableWhites = <T extends Partial<Adjustments>>(
  settings: T,
  source: Partial<Adjustments> | undefined,
  sourceIsRaw: boolean
): T => {
  const keyed = Object.prototype.hasOwnProperty.call(settings, 'toneVersion');
  const tone = keyed ? toneOf(settings) : toneOf(source);
  const blackPoint = blacksSetBlackPoint({ toneMapper: settings.toneMapper ?? source?.toneMapper }, sourceIsRaw);
  const out = blackPoint ? mapSlider(settings, 'blacks', (value) => blacksAmount(value, tone)) : settings;
  if (keyed) return out;
  const whites = tone < WHITES_TRAVEL_TONE_VERSION ? out : mapSlider(out, 'whites', whitesAmountV17);
  return tone < SHADOWS_TRAVEL_TONE_VERSION ? whites : mapSlider(whites, 'shadows', shadowsAmountV21);
};

/** Carried settings (`withPortableWhites`) as `destination` reads them: its
 * own and its layers' Whites and Shadows re-expressed in its tone-slider
 * response (as the engine's `express_pasted_whites` does for the photos it
 * writes); settings that name their `toneVersion` mean that version's. */
export const withCarriedWhitesFor = <T extends Partial<Adjustments>>(
  settings: T,
  destination?: Partial<Adjustments>
): T => {
  if (Object.prototype.hasOwnProperty.call(settings, 'toneVersion')) return settings;
  const tone = toneOf(destination);
  const whites = tone < WHITES_TRAVEL_TONE_VERSION ? settings : mapSlider(settings, 'whites', whitesValueV17);
  return tone < SHADOWS_TRAVEL_TONE_VERSION ? whites : mapSlider(whites, 'shadows', shadowsValueV21);
};

/** Carried settings' Blacks (amounts, `withPortableWhites`) as the photo
 * `destination` (`destinationIsRaw`: a RAW file) renders them once they are
 * applied: in the tone version and look the photo then has (the settings'
 * own if they name one, else its own), as the slider value of that
 * version's travel where Blacks sets the RAW look's black point, else the
 * amount itself (at most −100) (the engine's `express_pasted_blacks`). */
export const withCarriedBlacksFor = <T extends Partial<Adjustments>>(
  settings: T,
  destination: Partial<Adjustments> | undefined,
  destinationIsRaw: boolean
): T => {
  const tone = Object.prototype.hasOwnProperty.call(settings, 'toneVersion') ? toneOf(settings) : toneOf(destination);
  const blackPoint = blacksSetBlackPoint(
    { toneMapper: settings.toneMapper ?? destination?.toneMapper },
    destinationIsRaw
  );
  return mapSlider(settings, 'blacks', (value) => (blackPoint ? blacksValue(value, tone) : Math.max(value, -100)));
};

/** The response a recipe without `toneVersion` takes when nothing in it
 * renders differently: 5, the last that leaves Whites, Blacks and Clarity
 * as they were. The engine adds Whites, Blacks and Clarity of its own to
 * some phone DNGs (Camera Raw's phone defaults, `baseline_exposure.rs`),
 * which the recipe does not show; version 6 reads Clarity's base more
 * precisely, 8 and 9 change raised Whites and lowered Blacks (versions 6 and
 * 7 otherwise change only raised Shadows and lowered Highlights). */
export const KEYLESS_TONE_VERSION = 5;

/** The Clarity response new edits start with (notes: parity-gaps/G06-presence.md). */
export const CLARITY_VERSION = 5;

/** The Temperature response new edits start with (notes: parity-gaps/G01-base-profiles.md). */
export const TEMPERATURE_VERSION = 2;
/** The Tint response new edits start with (notes: benchmark-results/atf7-slider-travel-2026-11-08). */
export const TINT_VERSION = 2;
/** The Vibrance response new edits start with (notes: parity-gaps/G06-presence.md). */
export const VIBRANCE_VERSION = 3;
/** The Structure response new edits start with (notes: benchmark-results/atf7-slider-travel-2026-11-08,
 * benchmark-results/atf9-clarity-texture-halo-2026-11-09, benchmark-results/tex1-2026-12-11). */
export const STRUCTURE_VERSION = 4;
/** The Dehaze response new edits start with (notes: benchmark-results/atf1-dehaze-negative-2026-11-10,
 * benchmark-results/dhz3-dehaze-airlight-2026-11-12, benchmark-results/dhh1-2026-11-29,
 * benchmark-results/dhcast1-2026-11-30, benchmark-results/dhz3-2026-11-30, benchmark-results/cldh3-2026-12-06). */
export const DEHAZE_VERSION = 6;

/** The edge-fringe pass new RAW edits start with (notes: reference/edge-fringes.md):
 * 5 = version 4's pass computed on the GPU; 6 = 7 × 7 windows on moderately noisy photos too;
 * 7 = its luminance and colour-line stages keep each pixel's luminance. */
export const FRINGE_VERSION = 7;

/** The edge-fringe pass of a never-edited RAW's recipe that is not new (a batch
 * edit or Auto of a never-opened photo, without the key; `edge_fringe::KEYLESS_EDIT_VERSION`):
 * the newest before 7, so such edits keep their exports. */
export const KEYLESS_EDIT_FRINGE_VERSION = 6;

/** The Defringe detector new edits start with (notes: reference/defringe.md). */
export const DEFRINGE_VERSION = 2;

/** The manual chromatic aberration sampling new edits start with (notes:
 * benchmark-results/g20ca1-2026-12-07). */
export const MANUAL_CA_VERSION = 2;

/** The B&W mix response new edits start with (notes:
 * benchmark-results/bw2-black-white-2026-11-03). */
export const BW_VERSION = 2;

/** The colour mixer response new edits start with (notes:
 * benchmark-results/atf8-hsl-shapes-2026-11-09,
 * benchmark-results/hsl4-blue-purple-2026-11-15). */
export const HSL_VERSION = 3;

/** The colour grading response new edits start with (notes:
 * benchmark-results/cg3-2026-11-17). */
export const COLOR_GRADING_VERSION = 4;

/** The sharpening response new edits start with (notes: reference/detail.md). */
export const SHARPEN_VERSION = 9;

/** The luminance noise reduction new edits start with (notes: reference/luma-noise-reference.md). */
export const LUMA_NOISE_VERSION = 3;

/** The render pipeline fixes new edits start with (`renderVersion`). */
export const RENDER_VERSION = 26;

/** The frame new edits develop (`sourceFrameVersion`,
 * crates/rawdecode/src/source_frame.rs `VERSION`). */
export const SOURCE_FRAME_VERSION = 4;

/** The render version from which a RAW is developed with the second
 * dead-photosite test (crates/engine/src/image_loader.rs
 * `DEAD_TEST_RENDER_VERSION`). */
export const DEAD_PIXEL_RENDER_VERSION = 3;

/** Whether a recipe's RAW is developed with the second dead-photosite test,
 * as the backend decides (`image_loader::decode_variant`; the editor's
 * recipe of a never-edited photo already carries `RENDER_VERSION`). */
export const deadPixelAdjacent = (adjustments: Pick<Partial<Adjustments>, 'renderVersion'>): boolean =>
  (adjustments.renderVersion ?? 1) >= DEAD_PIXEL_RENDER_VERSION;

/** The render version from which a RAW's hot and dead photosites are found
 * by their isolation from the 5 × 5 neighbourhood
 * (crates/engine/src/image_loader.rs `ISOLATED_DEFECT_RENDER_VERSION`). */
export const ISOLATED_DEFECT_RENDER_VERSION = 15;

/** Whether a recipe's RAW is developed with that isolation test, as the
 * backend decides (`image_loader::decode_variant`). */
export const defectsIsolated = (adjustments: Pick<Partial<Adjustments>, 'renderVersion'>): boolean =>
  (adjustments.renderVersion ?? 1) >= ISOLATED_DEFECT_RENDER_VERSION;

/** The render version from which that isolation test also repairs dead
 * photosites in busy texture (crates/engine/src/image_loader.rs
 * `TEXTURE_DEAD_RENDER_VERSION`). */
export const TEXTURE_DEAD_RENDER_VERSION = 16;

/** Whether a recipe's RAW is developed with that texture rule, as the
 * backend decides (`image_loader::decode_variant`). */
export const defectsTexture = (adjustments: Pick<Partial<Adjustments>, 'renderVersion'>): boolean =>
  (adjustments.renderVersion ?? 1) >= TEXTURE_DEAD_RENDER_VERSION;

/** The render version from which dead photosites at black in dark texture
 * are repaired too where their neighbours stand clear of the photo's noise,
 * and dead photosites take their neighbours' colour ratio
 * (crates/engine/src/image_loader.rs `BLACK_DEAD_RENDER_VERSION`). */
export const BLACK_DEAD_RENDER_VERSION = 17;

/** Whether a recipe's RAW is developed with those rules, as the backend
 * decides (`image_loader::decode_variant`). */
export const defectsBlack = (adjustments: Pick<Partial<Adjustments>, 'renderVersion'>): boolean =>
  (adjustments.renderVersion ?? 1) >= BLACK_DEAD_RENDER_VERSION;

/** The render version from which the rule for dead photosites at black
 * takes a looser line guard and dead green photosites take the other
 * colours' ratio (crates/engine/src/image_loader.rs
 * `CROSS_DEAD_RENDER_VERSION`). */
export const CROSS_DEAD_RENDER_VERSION = 18;

/** Whether a recipe's RAW is developed with those rules, as the backend
 * decides (`image_loader::decode_variant`). */
export const defectsCross = (adjustments: Pick<Partial<Adjustments>, 'renderVersion'>): boolean =>
  (adjustments.renderVersion ?? 1) >= CROSS_DEAD_RENDER_VERSION;

/** The render version from which a dead photosite takes the median of three
 * repairs (crates/engine/src/image_loader.rs `MEDIAN_DEAD_RENDER_VERSION`). */
export const MEDIAN_DEAD_RENDER_VERSION = 19;

/** Whether a recipe's RAW is developed with that repair, as the backend
 * decides (`image_loader::decode_variant`). */
export const defectsMedian = (adjustments: Pick<Partial<Adjustments>, 'renderVersion'>): boolean =>
  (adjustments.renderVersion ?? 1) >= MEDIAN_DEAD_RENDER_VERSION;

/** The render version from which a RAW's shadows keep their means through
 * the black clip and the demosaic (crates/engine/src/image_loader.rs
 * `BLACK_RENDER_VERSION`). */
export const UNBIASED_BLACK_RENDER_VERSION = 8;

/** Whether a recipe's RAW is developed with unbiased blacks, as the backend
 * decides (`image_loader::decode_variant`). */
export const unbiasedBlack = (adjustments: Pick<Partial<Adjustments>, 'renderVersion'>): boolean =>
  (adjustments.renderVersion ?? 1) >= UNBIASED_BLACK_RENDER_VERSION;

/** The render version from which the masked sensor border's black replaces
 * a decoder's that spreads over the 2 × 2 positions more than 3 levels
 * beyond the border's (crates/engine/src/image_loader.rs
 * `BORDER_BLACK_RENDER_VERSION`). */
export const BORDER_BLACK_RENDER_VERSION = 11;

/** Whether a recipe's RAW is developed with that border black, as the
 * backend decides (`image_loader::decode_variant`). */
export const borderBlack = (adjustments: Pick<Partial<Adjustments>, 'renderVersion'>): boolean =>
  (adjustments.renderVersion ?? 1) >= BORDER_BLACK_RENDER_VERSION;

/** The render version from which RAW shadows keep their means over 13 × 13
 * blocks (crates/engine/src/image_loader.rs `WIDE_BLACK_RENDER_VERSION`). */
export const WIDE_BLACK_RENDER_VERSION = 26;

/** Whether a recipe's RAW is developed with those wide shadow means, as the
 * backend decides (`image_loader::decode_variant`). */
export const wideBlack = (adjustments: Pick<Partial<Adjustments>, 'renderVersion'>): boolean =>
  (adjustments.renderVersion ?? 1) >= WIDE_BLACK_RENDER_VERSION;

/** The render version from which clipped colours inside larger partly
 * clipped areas are rebuilt from colour ratios (crates/engine/src/image_loader.rs
 * `HIGHLIGHT_RENDER_VERSION`). */
export const HIGHLIGHT_RATIOS_RENDER_VERSION = 9;

/** Whether a recipe's RAW is developed with the ratio highlight rebuild, as
 * the backend decides (`image_loader::decode_variant`). */
export const highlightRatios = (adjustments: Pick<Partial<Adjustments>, 'renderVersion'>): boolean =>
  (adjustments.renderVersion ?? 1) >= HIGHLIGHT_RATIOS_RENDER_VERSION;

/** The render version from which a DNG's embedded lens warp moves each
 * camera plane by its own coefficients (crates/engine/src/image_loader.rs
 * `CAMERA_PLANE_WARP_RENDER_VERSION`). */
export const CAMERA_PLANE_WARP_RENDER_VERSION = 14;

/** Whether a recipe's DNG is developed with that lens warp, as the backend
 * decides (`image_loader::decode_variant`; reported only where it changes
 * the decode, src/utils/aiDenoise.ts `warpPlanesMatter`). */
export const cameraPlaneWarp = (adjustments: Pick<Partial<Adjustments>, 'renderVersion'>): boolean =>
  (adjustments.renderVersion ?? 1) >= CAMERA_PLANE_WARP_RENDER_VERSION;

/** The AI Denoise version new edits start with (`aiDenoiseVersion`; notes:
 * benchmark-results/ai-denoise-mac-2026-10-18, dnz1-2026-11-19): 6 is 5 on
 * Bayer sensors and denoises X-Trans ones (xtsh1-2026-11-25). */
export const AI_DENOISE_VERSION = 6;
/** The first AI Denoise version that denoises X-Trans sensors
 * (`XTRANS_AI_DENOISE_VERSION` in crates/engine/src/recipe_versions.rs). */
export const XTRANS_AI_DENOISE_VERSION = 6;

/** The cameras' CA data new edits read in camera lens mode (notes: reference/lateral-ca.md). */
export const CAMERA_CA_VERSION = 1;
/** How new edits read the camera data's geometry in camera lens mode (notes: parity-gaps/G71). */
export const CAMERA_GEOMETRY_VERSION = 11;
/** The automatic lateral CA new RAW edits start with (notes: reference/lateral-ca.md). */
export const AUTO_CA_VERSION = 3;
/** The versions a never-edited RAW's recipe that is not new (a batch edit or
 * Auto of a never-opened photo: no lens mode) renders with when it names none
 * (or, for the camera's, an older one): those of 2026-11-29, when VKEY1 pinned
 * them, so a later version leaves such edits' exports as they are
 * (`lateral_ca::KEYLESS_EDIT_VERSION`, `embedded_lens::KEYLESS_EDIT_CA_VERSION`,
 * `KEYLESS_EDIT_GEOMETRY_VERSION`; crates/engine/tests/fixtures/version-keys.json). */
export const KEYLESS_EDIT_AUTO_CA_VERSION = 3;
export const KEYLESS_EDIT_CAMERA_CA_VERSION = 1;
export const KEYLESS_EDIT_CAMERA_GEOMETRY_VERSION = 11;

/** Whether the automatic lateral CA correction is on for a recipe, as the
 * renderer decides (lateral_ca.rs `applies`, `competes`): its switch when
 * set, else on from `autoCaVersion` 2 when the lens data has no CA
 * correction of its own, and from 3 also when it has one at its default
 * amount (the measurement then replaces it only where it leaves clearly
 * fewer fringes). */
export const autoCaOn = (adjustments: Partial<Adjustments>): boolean => {
  if (adjustments.autoChromaticAberration !== undefined && adjustments.autoChromaticAberration !== null) {
    return adjustments.autoChromaticAberration;
  }
  const version = adjustments.autoCaVersion ?? 1;
  if (version < 2) return false;
  const params = adjustments.lensDistortionParams as Record<string, unknown> | null | undefined;
  const value = (key: string, fallback: number) =>
    typeof params?.[key] === 'number' ? (params[key] as number) : fallback;
  const ownTca =
    adjustments.lensTcaEnabled !== false &&
    (Math.abs(value('tca_vr', 1) - 1) > 1e-6 ||
      Math.abs(value('tca_vb', 1) - 1) > 1e-6 ||
      Math.abs(value('tca_vr2', 0)) > 1e-9 ||
      Math.abs(value('tca_vb2', 0)) > 1e-9 ||
      Math.abs(value('tca_vr1', 0)) > 1e-9 ||
      Math.abs(value('tca_vb1', 0)) > 1e-9);
  if (!ownTca) return true;
  return version >= 3 && Math.abs((adjustments.lensTcaAmount ?? 100) - 100) < 1e-2;
};

/** Starting adjustments for a photo that has no saved edit. */
export const initialAdjustmentsFor = (isRaw: boolean): Adjustments =>
  isRaw
    ? {
        ...INITIAL_ADJUSTMENTS,
        ...RAW_DETAIL_DEFAULTS,
        colorNoiseVersion: COLOR_NOISE_VERSION,
        toneVersion: TONE_VERSION,
        clarityVersion: CLARITY_VERSION,
        temperatureVersion: TEMPERATURE_VERSION,
        tintVersion: TINT_VERSION,
        vibranceVersion: VIBRANCE_VERSION,
        structureVersion: STRUCTURE_VERSION,
        dehazeVersion: DEHAZE_VERSION,
        fringeVersion: FRINGE_VERSION,
        cameraCaVersion: CAMERA_CA_VERSION,
        cameraGeometryVersion: CAMERA_GEOMETRY_VERSION,
        autoCaVersion: AUTO_CA_VERSION,
        defringeVersion: DEFRINGE_VERSION,
        manualCaVersion: MANUAL_CA_VERSION,
        bwVersion: BW_VERSION,
        hslVersion: HSL_VERSION,
        colorGradingVersion: COLOR_GRADING_VERSION,
        sharpenVersion: SHARPEN_VERSION,
        lumaNoiseVersion: LUMA_NOISE_VERSION,
        aiDenoiseVersion: AI_DENOISE_VERSION,
        renderVersion: RENDER_VERSION,
        sourceFrameVersion: SOURCE_FRAME_VERSION,
        grainVersion: GRAIN_VERSION,
        lutVersion: LUT_VERSION
      }
    : {
        ...INITIAL_ADJUSTMENTS,
        colorNoiseVersion: COLOR_NOISE_VERSION,
        toneVersion: TONE_VERSION,
        clarityVersion: CLARITY_VERSION,
        temperatureVersion: TEMPERATURE_VERSION,
        tintVersion: TINT_VERSION,
        vibranceVersion: VIBRANCE_VERSION,
        structureVersion: STRUCTURE_VERSION,
        dehazeVersion: DEHAZE_VERSION,
        defringeVersion: DEFRINGE_VERSION,
        manualCaVersion: MANUAL_CA_VERSION,
        bwVersion: BW_VERSION,
        hslVersion: HSL_VERSION,
        colorGradingVersion: COLOR_GRADING_VERSION,
        sharpenVersion: SHARPEN_VERSION,
        lumaNoiseVersion: LUMA_NOISE_VERSION,
        renderVersion: RENDER_VERSION,
        sourceFrameVersion: SOURCE_FRAME_VERSION,
        grainVersion: GRAIN_VERSION,
        lutVersion: LUT_VERSION
      };

/** Whether a saved recipe is new: empty (Library Reset saves `{}`, or only
 * the photo's frame; loading adds only `lensProfileFor`, and a library read
 * only its colour label, `colorLabel`). It renders as a new edit, as the
 * backend does (`image_processing::is_new_recipe`,
 * `embedded_lens::apply_default`). */
export const isNewRecipe = (loaded: Partial<Adjustments>): boolean =>
  Object.keys(loaded).every(
    (key) =>
      key === 'lensProfileFor' || key === 'sourceFrameVersion' || key === 'colorLabel' || key === 'developDefaults'
  );

/** The render version of a saved recipe: its own; the current one for a new
 * recipe; else the first (missing key). */
const loadedRenderVersion = (loaded: Partial<Adjustments>): number | undefined => {
  if (loaded.renderVersion !== undefined && loaded.renderVersion !== null) {
    return loaded.renderVersion;
  }
  return isNewRecipe(loaded) ? RENDER_VERSION : undefined;
};

/** The frame a saved recipe develops: its own; the current one for a new
 * recipe; else the first (missing key), as the backend reads it
 * (`source_frame::requested`). */
const loadedSourceFrameVersion = (loaded: Partial<Adjustments>): number | undefined => {
  if (loaded.sourceFrameVersion !== undefined && loaded.sourceFrameVersion !== null) {
    return loaded.sourceFrameVersion;
  }
  return isNewRecipe(loaded) ? SOURCE_FRAME_VERSION : undefined;
};

/** The Defringe detector of a saved recipe: its own; else the current one
 * when the recipe does not use Defringe (no purple or green amount, no layer
 * with a Defringe above 0), the earlier one otherwise (missing key). */
const loadedDefringeVersion = (loaded: Partial<Adjustments>): number | undefined => {
  if (loaded.defringeVersion !== undefined && loaded.defringeVersion !== null) {
    return loaded.defringeVersion;
  }
  const used =
    (loaded.defringePurpleAmount ?? 0) > 0 ||
    (loaded.defringeGreenAmount ?? 0) > 0 ||
    (loaded.masks ?? []).some((mask) => ((mask?.adjustments?.defringe as number | undefined) ?? 0) > 0);
  return used ? undefined : DEFRINGE_VERSION;
};

/** The manual chromatic aberration sampling of a saved recipe: its own; else
 * the current one when the recipe does not use the sliders, the earlier one
 * otherwise (missing key). */
const loadedManualCaVersion = (loaded: Partial<Adjustments>): number | undefined => {
  if (loaded.manualCaVersion !== undefined && loaded.manualCaVersion !== null) {
    return loaded.manualCaVersion;
  }
  const used = (loaded.chromaticAberrationRedCyan ?? 0) !== 0 || (loaded.chromaticAberrationBlueYellow ?? 0) !== 0;
  return used ? undefined : MANUAL_CA_VERSION;
};

/** The B&W mix response of a saved recipe: its own; else the current one
 * when the recipe does not use the mix (not converted, every slider at 0:
 * both responses render it alike), the first one otherwise (missing key). */
const loadedBwVersion = (loaded: Partial<Adjustments>): number | undefined => {
  if (loaded.bwVersion !== undefined && loaded.bwVersion !== null) {
    return loaded.bwVersion;
  }
  const mixed = Object.values(loaded.grayMixer ?? {}).some((v) => (v ?? 0) !== 0);
  return loaded.blackAndWhite && mixed ? undefined : BW_VERSION;
};

/** Whether any colour mixer slider of `hsl` is off 0. */
const mixerMoved = (hsl: unknown): boolean =>
  Object.values((hsl ?? {}) as Record<string, Record<string, number | undefined> | undefined>).some((channel) =>
    Object.values(channel ?? {}).some((v) => (v ?? 0) !== 0)
  );

/** The colour mixer response of a saved recipe: its own; else the current
 * one when no mixer slider (photo or layer) is off 0 (every response renders
 * it alike), the first one otherwise (missing key). */
const loadedHslVersion = (loaded: Partial<Adjustments>): number | undefined => {
  if (loaded.hslVersion !== undefined && loaded.hslVersion !== null) {
    return loaded.hslVersion;
  }
  const used = mixerMoved(loaded.hsl) || layersUseMixer(loaded);
  return used ? undefined : HSL_VERSION;
};

/** Whether a wheel of `grading` tints or changes luminance (Blending and
 * Balance alone render nothing). */
const gradingMoved = (grading: unknown): boolean =>
  Object.values((grading ?? {}) as Record<string, unknown>).some(
    (wheel) =>
      typeof wheel === 'object' &&
      wheel !== null &&
      (((wheel as Record<string, number | undefined>).saturation ?? 0) > 0 ||
        ((wheel as Record<string, number | undefined>).luminance ?? 0) !== 0)
  );

/** The colour grading response of a saved recipe: its own; else the current
 * one when no wheel (photo or layer) grades (every response renders it
 * alike), the first one otherwise (missing key). */
const loadedColorGradingVersion = (loaded: Partial<Adjustments>): number | undefined => {
  if (loaded.colorGradingVersion !== undefined && loaded.colorGradingVersion !== null) {
    return loaded.colorGradingVersion;
  }
  const used = gradingMoved(loaded.colorGrading) || layersUseGrading(loaded);
  return used ? undefined : COLOR_GRADING_VERSION;
};

/** Whether a recipe renders the same with every sharpening response: no
 * sharpening (photo or layer); response 3 differs from 1 at every amount. */
const sharpensAlikeInEveryVersion = (values: Partial<Adjustments>, isRaw: boolean): boolean => {
  // RAW recipes without an amount sharpen at the RAW default (40).
  const amount = values.sharpness ?? (isRaw ? RAW_DETAIL_DEFAULTS.sharpness : 0);
  const layerSharpens = (values.masks ?? []).some(
    (mask) => ((mask?.adjustments?.sharpness as number | undefined) ?? 0) !== 0
  );
  return amount <= 0 && !layerSharpens;
};

/** The sharpening response of a saved recipe: its own; else the current one
 * when it is new (as the backend's `apply_render_default`) or renders the
 * same with it, the earliest one otherwise (missing key). */
const loadedSharpenVersion = (loaded: Partial<Adjustments>, isRaw: boolean): number | undefined => {
  if (loaded.sharpenVersion !== undefined && loaded.sharpenVersion !== null) {
    return loaded.sharpenVersion;
  }
  return isNewRecipe(loaded) || sharpensAlikeInEveryVersion(loaded, isRaw) ? SHARPEN_VERSION : undefined;
};

/** What a paste applies from the clipboard: the included keys, in Merge mode
 * only those that differ from a new edit's. The sharpening response is not
 * filtered on its own (a new edit has no key, so it would always survive):
 * it goes along only with sharpening values that do (`withSharpenVersion`). */
export const pastedAdjustments = (
  copied: Partial<Adjustments>,
  includedAdjustments: string[],
  mode: PasteMode
): Partial<Adjustments> => {
  const picked: Partial<Adjustments> = {};
  for (const key of includedAdjustments) {
    if (
      key === 'sharpenVersion' ||
      key === 'lumaNoiseVersion' ||
      key === 'grainVersion' ||
      key === 'clarityVersion' ||
      key === 'temperatureVersion' ||
      key === 'tintVersion' ||
      key === 'vibranceVersion' ||
      key === 'structureVersion' ||
      key === 'dehazeVersion' ||
      key === 'bwVersion' ||
      key === 'hslVersion' ||
      key === 'colorGradingVersion' ||
      !Object.prototype.hasOwnProperty.call(copied, key)
    ) {
      continue;
    }
    const value = copied[key as keyof Adjustments];
    if (mode === PasteMode.Merge && sameAdjustmentValue(value, INITIAL_ADJUSTMENTS[key as keyof Adjustments])) continue;
    (picked as Record<string, unknown>)[key] = value;
  }
  return withColorGradingVersion(
    withHslVersion(
      withBwVersion(
        withVibranceVersion(
          withDetailVersions(
            withGrainVersion(
              withLumaNoiseVersion(withWhiteBalanceVersions(withSharpenVersion(picked, copied), copied), copied),
              copied
            ),
            copied
          ),
          copied
        ),
        copied
      ),
      copied
    ),
    copied
  );
};

/** Keys whose values mean what the sharpening response makes of them. */
const SHARPEN_RESPONSE_KEYS = [
  'sharpness',
  'sharpnessThreshold',
  'sharpenRadius',
  'sharpenDetail',
  'sharpenMasking',
  'sharpnessFalloff'
] as const;

/** Sharpening values mean what their response makes of them, so wherever they
 * are copied (paste, tool copy, Edit all selected, presets) the response goes
 * along explicitly — a missing key would vanish in JSON and the target would
 * keep its own: the source's, else 1 (a source or preset from before the key;
 * partial values cannot tell whether the target would render the same).
 * Layers count when their sharpening amount is set. */
export const withSharpenVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'sharpenVersion'> => {
  // A change back to a missing key (an undo to a recipe from before it) would
  // vanish in JSON too: it is response 1.
  if (Object.prototype.hasOwnProperty.call(picked, 'sharpenVersion') && picked.sharpenVersion == null) {
    return { ...picked, sharpenVersion: 1 };
  }
  const sharpens =
    SHARPEN_RESPONSE_KEYS.some((key) => picked[key] !== undefined) ||
    (picked.masks ?? []).some((mask) => ((mask?.adjustments?.sharpness as number | undefined) ?? 0) !== 0);
  if (!sharpens || (picked.sharpenVersion !== undefined && picked.sharpenVersion !== null)) {
    return picked;
  }
  return { ...picked, sharpenVersion: source?.sharpenVersion ?? 1 };
};

/** The luminance noise reduction of a saved recipe: its own; else the
 * current one when it is new (none or a Reset's, as the backend renders it:
 * `new_edit_responses`) or reduces no luminance noise (photo or layer), the
 * earlier one otherwise (missing key). */
const loadedLumaNoiseVersion = (loaded: Partial<Adjustments>, isRaw: boolean): number | undefined => {
  if (loaded.lumaNoiseVersion !== undefined && loaded.lumaNoiseVersion !== null) {
    return loaded.lumaNoiseVersion;
  }
  if (isNewRecipe(loaded)) return LUMA_NOISE_VERSION;
  const amount = loadedLumaNoiseReduction(loaded, isRaw);
  const layerReduces = (loaded.masks ?? []).some(
    (mask) => ((mask?.adjustments?.lumaNoiseReduction as number | undefined) ?? 0) !== 0
  );
  return amount <= 0 && !layerReduces ? LUMA_NOISE_VERSION : undefined;
};

/** Keys whose values mean what the luminance noise reduction version makes of them. */
const LUMA_NOISE_KEYS = ['lumaNoiseReduction', 'lumaNoiseDetail', 'lumaNoiseContrast'] as const;

/** As `withSharpenVersion` for the luminance noise reduction: wherever
 * luminance values are copied (paste, tool copy, Edit all selected, presets)
 * its version goes along explicitly — the source's, else 1 (a source or
 * preset from before the key). Layers count when their luminance amount is
 * set. */
export const withLumaNoiseVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'lumaNoiseVersion'> => {
  // A change back to a missing key (an undo to a recipe from before it)
  // would vanish in JSON too: it is version 1.
  if (Object.prototype.hasOwnProperty.call(picked, 'lumaNoiseVersion') && picked.lumaNoiseVersion == null) {
    return { ...picked, lumaNoiseVersion: 1 };
  }
  const reduces =
    LUMA_NOISE_KEYS.some((key) => picked[key] !== undefined) ||
    (picked.masks ?? []).some((mask) => ((mask?.adjustments?.lumaNoiseReduction as number | undefined) ?? 0) !== 0);
  if (!reduces || (picked.lumaNoiseVersion !== undefined && picked.lumaNoiseVersion !== null)) {
    return picked;
  }
  return { ...picked, lumaNoiseVersion: source?.lumaNoiseVersion ?? 1 };
};

/** As `withSharpenVersion` for Clarity: wherever Clarity values are copied
 * (paste, tool copy, Edit all selected, presets) the Clarity response goes
 * along explicitly — the source's, else 1 (a source or preset from before
 * the key), never on its own. Layers with Clarity count only when the source
 * recipe is known: an update of layers alone (an AI detection refresh) keeps
 * the destination's response. */
export const withClarityVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'clarityVersion'> => {
  // A change back to a missing key (an undo to a recipe from before it)
  // would vanish in JSON too: it is version 1.
  if (Object.prototype.hasOwnProperty.call(picked, 'clarityVersion') && picked.clarityVersion == null) {
    return { ...picked, clarityVersion: 1 };
  }
  const clarity =
    picked.clarity !== undefined ||
    (source !== undefined &&
      (picked.masks ?? []).some((mask) => ((mask?.adjustments?.clarity as number | undefined) ?? 0) !== 0));
  if (!clarity || picked.clarityVersion != null) {
    return picked;
  }
  return { ...picked, clarityVersion: source?.clarityVersion ?? 1 };
};

const WHITE_BALANCE_VERSION_KEYS = { temperature: 'temperatureVersion', tint: 'tintVersion' } as const;

/** Whether a layer of the recipe uses `slider` (its response follows the photo's version key). */
export const layersUseWhiteBalance = (adjustments: Partial<Adjustments>, slider: 'temperature' | 'tint'): boolean =>
  (adjustments.masks ?? []).some((mask) => ((mask?.adjustments?.[slider] as number | undefined) ?? 0) !== 0);

/** As `withClarityVersion` for the white balance sliders, each on its own:
 * wherever Temperature values are copied their response (`temperatureVersion`)
 * goes along explicitly, wherever Tint values are its (`tintVersion`) — the
 * source's, else 1 (a source or preset from before the key), never on its
 * own; so a Temperature-only preset never changes how the Tint renders. */
export const withWhiteBalanceVersions = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'temperatureVersion' | 'tintVersion'> => {
  let out: T & Pick<Partial<Adjustments>, 'temperatureVersion' | 'tintVersion'> = picked;
  for (const slider of ['temperature', 'tint'] as const) {
    const key = WHITE_BALANCE_VERSION_KEYS[slider];
    // A change back to a missing key (an undo to a recipe from before it)
    // would vanish in JSON too: it is version 1.
    if (Object.prototype.hasOwnProperty.call(out, key) && out[key] == null) {
      out = { ...out, [key]: 1 };
      continue;
    }
    const uses = out[slider] !== undefined || (source !== undefined && layersUseWhiteBalance(out, slider));
    if (uses && out[key] == null) out = { ...out, [key]: source?.[key] ?? 1 };
  }
  return out;
};

/** As `withClarityVersion` for Vibrance: wherever Vibrance values are copied
 * the Vibrance response goes along explicitly — the source's, else 1. */
export const withVibranceVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'vibranceVersion'> => {
  // A change back to a missing key (an undo to a recipe from before it)
  // would vanish in JSON too: it is version 1.
  if (Object.prototype.hasOwnProperty.call(picked, 'vibranceVersion') && picked.vibranceVersion == null) {
    return { ...picked, vibranceVersion: 1 };
  }
  const vibrance =
    picked.vibrance !== undefined ||
    (source !== undefined &&
      (picked.masks ?? []).some((mask) => ((mask?.adjustments?.vibrance as number | undefined) ?? 0) !== 0));
  if (!vibrance || picked.vibranceVersion != null) {
    return picked;
  }
  return { ...picked, vibranceVersion: source?.vibranceVersion ?? 1 };
};

/** As `withClarityVersion` for Structure: wherever Structure values are
 * copied its travel goes along explicitly — the source's, else 1 (a source or
 * preset from before the key), never on its own. */
export const withStructureVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'structureVersion'> => {
  // A change back to a missing key (an undo to a recipe from before it)
  // would vanish in JSON too: it is version 1.
  if (Object.prototype.hasOwnProperty.call(picked, 'structureVersion') && picked.structureVersion == null) {
    return { ...picked, structureVersion: 1 };
  }
  const structure =
    picked.structure !== undefined ||
    (source !== undefined &&
      (picked.masks ?? []).some((mask) => ((mask?.adjustments?.structure as number | undefined) ?? 0) !== 0));
  if (!structure || picked.structureVersion != null) {
    return picked;
  }
  return { ...picked, structureVersion: source?.structureVersion ?? 1 };
};

/** As `withClarityVersion` for Dehaze: wherever Dehaze values are copied its
 * response goes along explicitly — the source's, else 1 (a source or preset
 * from before the key), never on its own. */
export const withDehazeVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'dehazeVersion'> => {
  // A change back to a missing key (an undo to a recipe from before it)
  // would vanish in JSON too: it is version 1.
  if (Object.prototype.hasOwnProperty.call(picked, 'dehazeVersion') && picked.dehazeVersion == null) {
    return { ...picked, dehazeVersion: 1 };
  }
  const dehaze =
    picked.dehaze !== undefined ||
    (source !== undefined &&
      (picked.masks ?? []).some((mask) => ((mask?.adjustments?.dehaze as number | undefined) ?? 0) !== 0));
  if (!dehaze || picked.dehazeVersion != null) {
    return picked;
  }
  return { ...picked, dehazeVersion: source?.dehazeVersion ?? 1 };
};

/** Whether a layer of the recipe uses Vibrance (its response follows the photo's `vibranceVersion`). */
export const layersUseVibrance = (adjustments: Partial<Adjustments>): boolean =>
  (adjustments.masks ?? []).some((mask) => ((mask?.adjustments?.vibrance as number | undefined) ?? 0) !== 0);

/** Whether a layer of the recipe moves a colour mixer slider (its mixer follows the photo's `hslVersion`). */
export const layersUseMixer = (adjustments: Partial<Adjustments>): boolean =>
  (adjustments.masks ?? []).some((mask) => mixerMoved(mask?.adjustments?.hsl));

/** Whether a layer of the recipe grades (its grading follows the photo's `colorGradingVersion`). */
export const layersUseGrading = (adjustments: Partial<Adjustments>): boolean =>
  (adjustments.masks ?? []).some((mask) => gradingMoved(mask?.adjustments?.colorGrading));

/** Whether a layer of the recipe uses Structure (its travel follows the photo's `structureVersion`). */
export const layersUseStructure = (adjustments: Partial<Adjustments>): boolean =>
  (adjustments.masks ?? []).some((mask) => ((mask?.adjustments?.structure as number | undefined) ?? 0) !== 0);

/** Whether a layer of the recipe uses Dehaze (its response follows the photo's `dehazeVersion`). */
export const layersUseDehaze = (adjustments: Partial<Adjustments>): boolean =>
  (adjustments.masks ?? []).some((mask) => ((mask?.adjustments?.dehaze as number | undefined) ?? 0) !== 0);

/** The Clarity and Dehaze responses and the Structure travel, each going along with its values. */
export const withDetailVersions = <T extends Partial<Adjustments>>(picked: T, source?: Partial<Adjustments>) =>
  withDehazeVersion(withStructureVersion(withClarityVersion(picked, source), source), source);

/** As `withBwVersion` for manual chromatic aberration: values saved without
 * their sampling would read as whole-pixel wherever applied (a paste states
 * version 1 for them, `withKeylessManualCa`), also when the source samples
 * between pixels, so a tool preset ("only changed settings" leaves out the
 * new edit's own version) states the source's, else 1. */
export const withManualCaVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'manualCaVersion'> => {
  const moves = (picked.chromaticAberrationRedCyan ?? 0) !== 0 || (picked.chromaticAberrationBlueYellow ?? 0) !== 0;
  if (!moves || picked.manualCaVersion != null) return picked;
  return { ...picked, manualCaVersion: source?.manualCaVersion ?? 1 };
};

/** As `withSharpenVersion` for the black & white mix: wherever mix values
 * are copied (paste, tool copy, Edit all selected, presets) the mix response
 * goes along explicitly — the source's, else 1 (a source or preset from
 * before the key) — so the copy renders the mix as the source does. */
export const withBwVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'bwVersion'> => {
  // A change back to a missing key (an undo to a recipe from before it)
  // would vanish in JSON too: it is version 1.
  if (Object.prototype.hasOwnProperty.call(picked, 'bwVersion') && picked.bwVersion == null) {
    return { ...picked, bwVersion: 1 };
  }
  if (picked.grayMixer === undefined || picked.bwVersion != null) {
    return picked;
  }
  return { ...picked, bwVersion: source?.bwVersion ?? 1 };
};

/** As `withBwVersion` for the colour mixer: wherever mixer values are
 * copied the mixer response goes along explicitly — the source's, else 1 (a
 * source or preset from before the key) — so the copy renders the mixer as
 * the source does. */
export const withHslVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'hslVersion'> => {
  // A change back to a missing key (an undo to a recipe from before it)
  // would vanish in JSON too: it is version 1.
  if (Object.prototype.hasOwnProperty.call(picked, 'hslVersion') && picked.hslVersion == null) {
    return { ...picked, hslVersion: 1 };
  }
  // Layers' mixer renders with the photo's response, so copied layers that
  // use it carry it too.
  const mixer = picked.hsl !== undefined || (source !== undefined && layersUseMixer(picked));
  if (!mixer || picked.hslVersion != null) {
    return picked;
  }
  return { ...picked, hslVersion: source?.hslVersion ?? 1 };
};

/** As `withHslVersion` for colour grading: wherever grading values are
 * copied the grading response goes along explicitly — the source's, else 1
 * (a source or preset from before the key) — so the copy tints as the
 * source does. */
export const withColorGradingVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'colorGradingVersion'> => {
  // A change back to a missing key (an undo to a recipe from before it)
  // would vanish in JSON too: it is version 1.
  if (Object.prototype.hasOwnProperty.call(picked, 'colorGradingVersion') && picked.colorGradingVersion == null) {
    return { ...picked, colorGradingVersion: 1 };
  }
  // Layers' grading renders with the photo's response, so copied layers
  // that grade carry it too.
  const grading = picked.colorGrading !== undefined || (source !== undefined && layersUseGrading(picked));
  if (!grading || picked.colorGradingVersion != null) {
    return picked;
  }
  return { ...picked, colorGradingVersion: source?.colorGradingVersion ?? 1 };
};

/** The colour mixer and colour grading responses, each going along with its values. */
export const withColourVersions = <T extends Partial<Adjustments>>(picked: T, source?: Partial<Adjustments>) =>
  withColorGradingVersion(withHslVersion(picked, source), source);

/** A preset's settings with its Clarity and B&W mix responses stated: the
 * preset is its own source, so Clarity on its layers alone or a mix from
 * before the keys renders with version 1 wherever it is previewed or
 * applied. */
export const withPresetVersions = <T extends Partial<Adjustments>>(preset: T) =>
  withLutVersion(
    withColorGradingVersion(
      withHslVersion(
        withBwVersion(
          withVibranceVersion(withDetailVersions(withWhiteBalanceVersions(preset, preset), preset), preset),
          preset
        ),
        preset
      ),
      preset
    ),
    preset
  );

/** Keys whose values render the pattern of the recipe's grain version. */
export const GRAIN_KEYS = ['grainAmount', 'grainSize', 'grainRoughness', 'grainStructure', 'grainColor'] as const;

/** As `withSharpenVersion` for the grain: wherever grain values are copied
 * (paste, tool copy, Edit all selected, presets) its version goes along
 * explicitly, so the copy renders the same grain pattern as the source — the
 * source's version, else 1 for a source with grain from before the key and
 * the newest for one without grain. */
export const withGrainVersion = <T extends Partial<Adjustments>>(
  picked: T,
  source?: Partial<Adjustments>
): T & Pick<Partial<Adjustments>, 'grainVersion'> => {
  // A change back to a missing key (an undo to a recipe from before it)
  // would vanish in JSON too: it is version 1.
  if (Object.prototype.hasOwnProperty.call(picked, 'grainVersion') && picked.grainVersion == null) {
    return { ...picked, grainVersion: 1 };
  }
  let versioned: T & Pick<Partial<Adjustments>, 'grainVersion'> = picked;
  if (GRAIN_KEYS.some((key) => Object.prototype.hasOwnProperty.call(picked, key)) && picked.grainVersion == null) {
    const version = source?.grainVersion ?? ((source?.grainAmount ?? 0) > 0 ? 1 : GRAIN_VERSION);
    versioned = { ...picked, grainVersion: version };
  }
  // Film grain's Colour picked while it is still the missing default (0)
  // would vanish in JSON, and the copy would keep the destination's Colour.
  if (
    Object.prototype.hasOwnProperty.call(picked, 'grainColor') &&
    picked.grainColor == null &&
    (versioned.grainVersion ?? 0) >= 3
  ) {
    versioned = { ...versioned, grainColor: 0 };
  }
  return versioned;
};

/** The AI Denoise version of a saved recipe: the current one when it does
 * not use AI Denoise (the key only matters above 0, so turning AI Denoise
 * on later starts at today's strength), else its own, else the earliest
 * (missing key). */
const loadedAiDenoiseVersion = (loaded: Partial<Adjustments>, isRaw: boolean): number | undefined => {
  if (isRaw && (loaded.aiDenoise ?? 0) <= 0) {
    return AI_DENOISE_VERSION;
  }
  return loaded.aiDenoiseVersion ?? undefined;
};

/** The tone-slider response of a saved recipe: its own; else the current
 * one for a new recipe (`isNewRecipe`); else `KEYLESS_TONE_VERSION` when nothing in it renders differently
 * with it (no raised Shadows, no lowered Highlights, no raised Whites, no
 * lowered Blacks and no Clarity on the photo or a layer), the earlier one
 * otherwise (missing key). */
const loadedToneVersion = (loaded: Partial<Adjustments>): number | undefined => {
  if (loaded.toneVersion !== undefined && loaded.toneVersion !== null) {
    return loaded.toneVersion;
  }
  // Versions 2 to 7 change raised Shadows and lowered Highlights, 8 raised
  // Whites, 9 lowered Blacks, 10 lowered Whites; 6 also reads Clarity's base more precisely (a rounding-level
  // change).
  const differs = (
    values:
      { shadows?: unknown; highlights?: unknown; whites?: unknown; blacks?: unknown; clarity?: unknown } | undefined
  ) =>
    ((values?.shadows as number | undefined) ?? 0) > 0 ||
    ((values?.highlights as number | undefined) ?? 0) < 0 ||
    ((values?.whites as number | undefined) ?? 0) > 0 ||
    ((values?.blacks as number | undefined) ?? 0) < 0 ||
    ((values?.clarity as number | undefined) ?? 0) !== 0;
  const rendersDifferently = differs(loaded) || (loaded.masks ?? []).some((mask) => differs(mask?.adjustments));
  if (isNewRecipe(loaded)) return TONE_VERSION;
  return rendersDifferently ? undefined : KEYLESS_TONE_VERSION;
};

/** The Clarity response of a saved recipe: its own; else the current one
 * when it uses no Clarity (on the photo or a layer), else the first one,
 * stated (1 renders as the missing key does), so Clarity copied from it
 * keeps its response on a photo already at the current one. */
const loadedClarityVersion = (loaded: Partial<Adjustments>): number => {
  if (loaded.clarityVersion !== undefined && loaded.clarityVersion !== null) {
    return loaded.clarityVersion;
  }
  const uses = (values: { clarity?: unknown } | undefined) => ((values?.clarity as number | undefined) ?? 0) !== 0;
  const rendersDifferently = uses(loaded) || (loaded.masks ?? []).some((mask) => uses(mask?.adjustments));
  return rendersDifferently ? 1 : CLARITY_VERSION;
};

/** The Temperature (or Tint) response of a saved recipe: its own; else the
 * current one when it uses the slider on neither the photo nor a layer, else
 * the first one, stated, as `loadedClarityVersion`. */
const loadedWhiteBalanceVersion = (loaded: Partial<Adjustments>, slider: 'temperature' | 'tint'): number => {
  const key = WHITE_BALANCE_VERSION_KEYS[slider];
  const own = loaded[key];
  if (own !== undefined && own !== null) return own;
  const uses = ((loaded[slider] as number | undefined) ?? 0) !== 0 || layersUseWhiteBalance(loaded, slider);
  return uses ? 1 : slider === 'temperature' ? TEMPERATURE_VERSION : TINT_VERSION;
};

/** The Vibrance response of a saved recipe, as `loadedClarityVersion`. */
const loadedVibranceVersion = (loaded: Partial<Adjustments>): number => {
  if (loaded.vibranceVersion !== undefined && loaded.vibranceVersion !== null) {
    return loaded.vibranceVersion;
  }
  const uses = (values: { vibrance?: unknown } | undefined) => ((values?.vibrance as number | undefined) ?? 0) !== 0;
  const rendersDifferently = uses(loaded) || (loaded.masks ?? []).some((mask) => uses(mask?.adjustments));
  return rendersDifferently ? 1 : VIBRANCE_VERSION;
};

/** The Structure travel of a saved recipe, as `loadedClarityVersion`. */
const loadedStructureVersion = (loaded: Partial<Adjustments>): number => {
  if (loaded.structureVersion !== undefined && loaded.structureVersion !== null) {
    return loaded.structureVersion;
  }
  const uses = (values: { structure?: unknown } | undefined) => ((values?.structure as number | undefined) ?? 0) !== 0;
  const rendersDifferently = uses(loaded) || (loaded.masks ?? []).some((mask) => uses(mask?.adjustments));
  return rendersDifferently ? 1 : STRUCTURE_VERSION;
};

/** The Dehaze response of a saved recipe, as `loadedClarityVersion`; beside
 * Clarity 2–4 the newest is 3, the response Dehaze 4 renders with there
 * (the backend's `DehazeVersion::uniform_beside`), so the recipe states it. */
const loadedDehazeVersion = (loaded: Partial<Adjustments>): number => {
  if (loaded.dehazeVersion !== undefined && loaded.dehazeVersion !== null) {
    return loaded.dehazeVersion;
  }
  const uses = (values: { dehaze?: unknown } | undefined) => ((values?.dehaze as number | undefined) ?? 0) !== 0;
  const rendersDifferently = uses(loaded) || (loaded.masks ?? []).some((mask) => uses(mask?.adjustments));
  if (rendersDifferently) return 1;
  const clarity = loadedClarityVersion(loaded);
  return clarity >= 2 && clarity <= 4 ? Math.min(DEHAZE_VERSION, 3) : DEHAZE_VERSION;
};

/** The colour noise filter of a saved recipe: its own, else the earlier
 * filter when it sets the colour amount; when it leaves it to the RAW
 * default the current one for a new recipe and version 11 for a saved edit
 * (as the backend decides, `recipe_versions::ColorNoiseVersion`). */
const loadedColorNoiseVersion = (loaded: Partial<Adjustments>, isRaw: boolean): number | undefined =>
  loaded.colorNoiseVersion ??
  (isNewRecipe(loaded)
    ? COLOR_NOISE_VERSION
    : isRaw && loaded.colorNoiseReduction === undefined
      ? KEYLESS_EDIT_COLOR_NOISE_VERSION
      : undefined);

/** Whether a recipe develops colour noise with the multi-scale filter, as
 * the backend decides (`color_noise::multiscale`); the base image of such a
 * recipe is developed without the decode-time chroma clean-up. */
export const colorNoiseMultiscale = (
  adjustments: Pick<Partial<Adjustments>, 'colorNoiseVersion' | 'colorNoiseReduction'>,
  isRaw: boolean
): boolean =>
  adjustments.colorNoiseVersion !== undefined && adjustments.colorNoiseVersion !== null
    ? adjustments.colorNoiseVersion >= MULTISCALE_COLOR_NOISE_VERSION
    : isRaw && adjustments.colorNoiseReduction === undefined;

/** Deep equality of adjustment values regardless of object key order (stored
 * recipes come back with sorted keys, so JSON strings of equal values differ). */
const CURVE_CHANNELS = ['luma', 'red', 'green', 'blue'];
const isCurves = (value: Record<string, unknown>) => Array.isArray(value.luma) && 'red' in value;
const changesTone = (points: unknown) =>
  Array.isArray(points) &&
  points.length >= 2 &&
  !(
    (points as Coord[]).every((p) => Math.abs(p.x - p.y) <= 0.5) &&
    Math.abs(points[0].x) < 0.1 &&
    Math.abs(points[0].y) < 0.1 &&
    Math.abs(points[points.length - 1].x - 255) < 0.1 &&
    Math.abs(points[points.length - 1].y - 255) < 0.1
  );
/** How the curves' version renders them: whole beyond 16 points (2), in the
 * wide working space (3, point_curve.rs `curve_space`), or neither. */
const renderedVersion = (curves: Record<string, unknown>) => {
  const version = typeof curves.version === 'number' ? curves.version : 1;
  const long = CURVE_CHANNELS.some((channel) => {
    const points = curves[channel];
    return Array.isArray(points) && points.length > MAX_CURVE_POINTS;
  });
  const wide = CURVE_CHANNELS.some((channel) => changesTone(curves[channel]));
  return `${long && version >= LONG_CURVE_VERSION}${wide && version >= CURVE_VERSION}`;
};

/**
 * The version an edit of `previous` writes: curves that already change the
 * tone keep the space they render in (an old curve does not shift colours
 * when a point moves), at least whole beyond 16 points; neutral or missing
 * curves start in the current one.
 */
export const editedCurvesVersion = (previous: Partial<Curves> | undefined) =>
  previous && CURVE_CHANNELS.some((channel) => changesTone(previous[channel]))
    ? Math.max(previous.version ?? 1, LONG_CURVE_VERSION)
    : CURVE_VERSION;

export function sameAdjustmentValue(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  if (Array.isArray(a) && Array.isArray(b))
    return a.length === b.length && a.every((value, i) => sameAdjustmentValue(value, b[i]));
  let left = a as Record<string, unknown>;
  let right = b as Record<string, unknown>;
  if (isCurves(left) && isCurves(right)) {
    // A neutral Luminance curve renders as none (curves without one).
    if (!changesTone(left.luminance)) left = { ...left, luminance: undefined };
    if (!changesTone(right.luminance)) right = { ...right, luminance: undefined };
    // A curves version matters only where it renders differently
    // (`Curves.version`): neutral curves saved before it equal new ones.
    if (renderedVersion(left) === renderedVersion(right)) {
      left = { ...left, version: undefined };
      right = { ...right, version: undefined };
    }
  }
  const keys = Object.keys(left).filter((key) => left[key] !== undefined);
  return (
    keys.length === Object.keys(right).filter((key) => right[key] !== undefined).length &&
    keys.every((key) => sameAdjustmentValue(left[key], right[key]))
  );
}

/** Default of one adjustment key, honouring the RAW detail defaults. */
export const defaultAdjustmentValue = <K extends keyof Adjustments>(key: K, isRaw: boolean): Adjustments[K] =>
  initialAdjustmentsFor(isRaw)[key];

export const normalizeLoadedAdjustments = (loadedAdjustments: Adjustments, isRaw = false): Adjustments => {
  if (!loadedAdjustments) {
    return initialAdjustmentsFor(isRaw);
  }

  const normalizeSubMasks = (subMasks: StoredSubMask[] | undefined): SubMask[] => {
    return (subMasks || []).map((subMask: StoredSubMask) => ({
      visible: true,
      mode: SubMaskMode.Additive,
      invert: false,
      opacity: 100,
      ...subMask
    }));
  };

  const normalizedMasks = (loadedAdjustments.masks || []).map((maskContainer: Stored<MaskContainer, 'id'>) => {
    const containerAdjustments = maskContainer.adjustments || {};
    const normalizedSubMasks = normalizeSubMasks(maskContainer.subMasks);

    return {
      ...INITIAL_MASK_CONTAINER,
      id: maskContainer.id || uuidv4(),
      ...maskContainer,
      adjustments: {
        ...INITIAL_MASK_ADJUSTMENTS,
        ...containerAdjustments,
        flareAmount: containerAdjustments.flareAmount ?? INITIAL_MASK_ADJUSTMENTS.flareAmount,
        glowAmount: containerAdjustments.glowAmount ?? INITIAL_MASK_ADJUSTMENTS.glowAmount,
        halationAmount: containerAdjustments.halationAmount ?? INITIAL_MASK_ADJUSTMENTS.halationAmount,
        hue: containerAdjustments.hue ?? INITIAL_MASK_ADJUSTMENTS.hue,
        colorGrading: { ...INITIAL_MASK_ADJUSTMENTS.colorGrading, ...(containerAdjustments.colorGrading || {}) },
        hsl: { ...INITIAL_MASK_ADJUSTMENTS.hsl, ...(containerAdjustments.hsl || {}) },
        curves: containerAdjustments.curves ? deepCloneCurves(containerAdjustments.curves) : getDefaultCurves(),
        pointCurves: containerAdjustments.pointCurves
          ? deepCloneCurves(containerAdjustments.pointCurves)
          : getDefaultCurves(),
        parametricCurve: containerAdjustments.parametricCurve
          ? deepCloneParametric(containerAdjustments.parametricCurve)
          : getDefaultParametricCurve(),
        curveMode: containerAdjustments.curveMode || INITIAL_MASK_ADJUSTMENTS.curveMode,
        sectionVisibility: {
          ...INITIAL_MASK_ADJUSTMENTS.sectionVisibility,
          ...(containerAdjustments.sectionVisibility || {})
        },
        sharpnessThreshold: containerAdjustments.sharpnessThreshold ?? INITIAL_MASK_ADJUSTMENTS.sharpnessThreshold
      },
      subMasks: normalizedSubMasks
    };
  });

  const normalizedAiPatches = (loadedAdjustments.aiPatches || []).map((patch: Stored<AiPatch, 'visible'>) => ({
    visible: true,
    ...patch,
    subMasks: normalizeSubMasks(patch.subMasks)
  }));

  return withLegacyGrainVersion(
    withGrainStructure({
      ...initialAdjustmentsFor(isRaw),
      ...loadedAdjustments,
      guidedPerspective: {
        enabled: loadedAdjustments.guidedPerspective?.enabled ?? false,
        lines: (() => {
          const clamp01 = (n: number) => Math.min(1, Math.max(0, n));
          const raw = (loadedAdjustments.guidedPerspective?.lines || []).map((l: Partial<GuideLine>) => ({
            id: l.id || uuidv4(),
            type: (l.type === 'horizontal' ? 'horizontal' : 'vertical') as 'vertical' | 'horizontal',
            p1: { x: clamp01(l.p1?.x ?? 0), y: clamp01(l.p1?.y ?? 0) },
            p2: { x: clamp01(l.p2?.x ?? 1), y: clamp01(l.p2?.y ?? 1) }
          }));
          const verts = raw.filter((l) => l.type === 'vertical').slice(0, 2);
          const hors = raw.filter((l) => l.type === 'horizontal').slice(0, 2);
          return [...verts, ...hors];
        })(),
        autoCrop: loadedAdjustments.guidedPerspective?.autoCrop ?? true,
        ...(loadedAdjustments.guidedPerspective?.upright
          ? { upright: loadedAdjustments.guidedPerspective.upright }
          : {})
      },
      lutIsSceneReferred: loadedAdjustments.lutIsSceneReferred ?? false,
      // A saved recipe's own LUT reading; without the key the earlier one
      // where it has a LUT, else the newest (a new edit's).
      lutVersion: loadedAdjustments.lutVersion ?? (loadedAdjustments.lutPath ? 1 : LUT_VERSION),
      colorNoiseVersion: loadedColorNoiseVersion(loadedAdjustments, isRaw),
      toneVersion: loadedToneVersion(loadedAdjustments),
      clarityVersion: loadedClarityVersion(loadedAdjustments),
      temperatureVersion: loadedWhiteBalanceVersion(loadedAdjustments, 'temperature'),
      tintVersion: loadedWhiteBalanceVersion(loadedAdjustments, 'tint'),
      vibranceVersion: loadedVibranceVersion(loadedAdjustments),
      structureVersion: loadedStructureVersion(loadedAdjustments),
      dehazeVersion: loadedDehazeVersion(loadedAdjustments),
      defringeVersion: loadedDefringeVersion(loadedAdjustments),
      manualCaVersion: loadedManualCaVersion(loadedAdjustments),
      bwVersion: loadedBwVersion(loadedAdjustments),
      hslVersion: loadedHslVersion(loadedAdjustments),
      colorGradingVersion: loadedColorGradingVersion(loadedAdjustments),
      sharpenVersion: loadedSharpenVersion(loadedAdjustments, isRaw),
      // A saved recipe's own grain; without the key 1 where it has grain, else
      // the newest (a new edit's, as `initialAdjustmentsFor`).
      grainVersion: loadedAdjustments.grainVersion ?? ((loadedAdjustments.grainAmount ?? 0) > 0 ? 1 : GRAIN_VERSION),
      lumaNoiseReduction: loadedLumaNoiseReduction(loadedAdjustments, isRaw),
      lumaNoiseVersion: loadedLumaNoiseVersion(loadedAdjustments, isRaw),
      aiDenoiseVersion: loadedAiDenoiseVersion(loadedAdjustments, isRaw),
      // Saved recipes keep rendering as they were made: no pass unless they
      // carry the key (never-edited RAWs get it in useImageLoader).
      fringeVersion: loadedAdjustments.fringeVersion,
      cameraCaVersion: loadedAdjustments.cameraCaVersion,
      cameraGeometryVersion: loadedAdjustments.cameraGeometryVersion,
      autoCaVersion: loadedAdjustments.autoCaVersion,
      renderVersion: loadedRenderVersion(loadedAdjustments),
      sourceFrameVersion: loadedSourceFrameVersion(loadedAdjustments),
      ...normalizeRelight(loadedAdjustments.relightLights, loadedAdjustments.relightDepth),
      relightDepthAmount: loadedAdjustments.relightDepthAmount,
      relightSkinReflections: loadedAdjustments.relightSkinReflections,
      flareAmount: loadedAdjustments.flareAmount ?? INITIAL_ADJUSTMENTS.flareAmount,
      glowAmount: loadedAdjustments.glowAmount ?? INITIAL_ADJUSTMENTS.glowAmount,
      halationAmount: loadedAdjustments.halationAmount ?? INITIAL_ADJUSTMENTS.halationAmount,
      lensBlurAmount: loadedAdjustments.lensBlurAmount ?? INITIAL_ADJUSTMENTS.lensBlurAmount,
      lensBlurDiffusion: loadedAdjustments.lensBlurDiffusion ?? INITIAL_ADJUSTMENTS.lensBlurDiffusion,
      lensBlurShape: loadedAdjustments.lensBlurShape ?? INITIAL_ADJUSTMENTS.lensBlurShape,
      lensBlurDepthMap: loadedAdjustments.lensBlurDepthMap ?? INITIAL_ADJUSTMENTS.lensBlurDepthMap,
      lensBlurEnabled: loadedAdjustments.lensBlurEnabled ?? INITIAL_ADJUSTMENTS.lensBlurEnabled,
      lensBlurMaxDepth: loadedAdjustments.lensBlurMaxDepth ?? INITIAL_ADJUSTMENTS.lensBlurMaxDepth,
      lensBlurMaxFade: loadedAdjustments.lensBlurMaxFade ?? INITIAL_ADJUSTMENTS.lensBlurMaxFade,
      lensBlurMinDepth: loadedAdjustments.lensBlurMinDepth ?? INITIAL_ADJUSTMENTS.lensBlurMinDepth,
      lensBlurMinFade: loadedAdjustments.lensBlurMinFade ?? INITIAL_ADJUSTMENTS.lensBlurMinFade,
      lensCorrectionMode: loadedAdjustments.lensCorrectionMode || 'manual',
      lensMaker: loadedAdjustments.lensMaker ?? INITIAL_ADJUSTMENTS.lensMaker,
      lensModel: loadedAdjustments.lensModel ?? INITIAL_ADJUSTMENTS.lensModel,
      lensDistortionAmount: loadedAdjustments.lensDistortionAmount ?? INITIAL_ADJUSTMENTS.lensDistortionAmount,
      lensVignetteAmount: loadedAdjustments.lensVignetteAmount ?? INITIAL_ADJUSTMENTS.lensVignetteAmount,
      lensTcaAmount: loadedAdjustments.lensTcaAmount ?? INITIAL_ADJUSTMENTS.lensTcaAmount,
      lensDistortionEnabled: loadedAdjustments.lensDistortionEnabled ?? INITIAL_ADJUSTMENTS.lensDistortionEnabled,
      lensTcaEnabled: loadedAdjustments.lensTcaEnabled ?? INITIAL_ADJUSTMENTS.lensTcaEnabled,
      lensVignetteEnabled: loadedAdjustments.lensVignetteEnabled ?? INITIAL_ADJUSTMENTS.lensVignetteEnabled,
      lensDistortionParams: loadedAdjustments.lensDistortionParams ?? INITIAL_ADJUSTMENTS.lensDistortionParams,
      transformDistortion: loadedAdjustments.transformDistortion ?? INITIAL_ADJUSTMENTS.transformDistortion,
      transformVertical: loadedAdjustments.transformVertical ?? INITIAL_ADJUSTMENTS.transformVertical,
      transformHorizontal: loadedAdjustments.transformHorizontal ?? INITIAL_ADJUSTMENTS.transformHorizontal,
      transformRotate: loadedAdjustments.transformRotate ?? INITIAL_ADJUSTMENTS.transformRotate,
      transformAspect: loadedAdjustments.transformAspect ?? INITIAL_ADJUSTMENTS.transformAspect,
      transformScale: loadedAdjustments.transformScale ?? INITIAL_ADJUSTMENTS.transformScale,
      transformXOffset: loadedAdjustments.transformXOffset ?? INITIAL_ADJUSTMENTS.transformXOffset,
      transformYOffset: loadedAdjustments.transformYOffset ?? INITIAL_ADJUSTMENTS.transformYOffset,
      colorCalibration: { ...INITIAL_ADJUSTMENTS.colorCalibration, ...(loadedAdjustments.colorCalibration || {}) },
      colorGrading: { ...INITIAL_ADJUSTMENTS.colorGrading, ...(loadedAdjustments.colorGrading || {}) },
      blackAndWhite: loadedAdjustments.blackAndWhite ?? false,
      grayMixer: { ...INITIAL_GRAY_MIXER, ...(loadedAdjustments.grayMixer || {}) },
      colorRanges: (loadedAdjustments.colorRanges || []).map((range: ColorRange) => ({ ...range })),
      regionCurve: { ...INITIAL_REGION_CURVE, ...(loadedAdjustments.regionCurve || {}) },
      levels: Object.fromEntries(
        Object.entries(INITIAL_LEVELS).map(([channel, level]) => [
          channel,
          { ...level, ...(loadedAdjustments.levels?.[channel] || {}) }
        ])
      ) as Levels,
      hsl: { ...INITIAL_ADJUSTMENTS.hsl, ...(loadedAdjustments.hsl || {}) },
      curves: loadedAdjustments.curves ? deepCloneCurves(loadedAdjustments.curves) : getDefaultCurves(),
      pointCurves: loadedAdjustments.pointCurves ? deepCloneCurves(loadedAdjustments.pointCurves) : getDefaultCurves(),
      parametricCurve: loadedAdjustments.parametricCurve
        ? deepCloneParametric(loadedAdjustments.parametricCurve)
        : getDefaultParametricCurve(),
      curveMode: loadedAdjustments.curveMode || INITIAL_ADJUSTMENTS.curveMode,
      masks: normalizedMasks,
      aiPatches: normalizedAiPatches,
      spots: Array.isArray(loadedAdjustments.spots) ? loadedAdjustments.spots.map((spot: Spot) => ({ ...spot })) : [],
      redEyes: Array.isArray(loadedAdjustments.redEyes)
        ? loadedAdjustments.redEyes.map((eye: RedEye) => ({ ...eye }))
        : [],
      sectionVisibility: {
        ...INITIAL_ADJUSTMENTS.sectionVisibility,
        ...(loadedAdjustments.sectionVisibility || {})
      },
      sharpnessThreshold: loadedAdjustments.sharpnessThreshold ?? INITIAL_ADJUSTMENTS.sharpnessThreshold,
      sharpenRadius: loadedAdjustments.sharpenRadius ?? INITIAL_ADJUSTMENTS.sharpenRadius,
      sharpenDetail: loadedAdjustments.sharpenDetail ?? INITIAL_ADJUSTMENTS.sharpenDetail,
      sharpenMasking: loadedAdjustments.sharpenMasking ?? INITIAL_ADJUSTMENTS.sharpenMasking
    })
  );
};

export interface AdjustmentGroup {
  label: string;
  /** Override the category in the Copy/Sync picker when the panel groups these controls elsewhere. */
  clipboardSection?: string;
  keys: string[];
}

export const ADJUSTMENT_GROUPS: Record<string, AdjustmentGroup[]> = {
  basic: [
    { label: 'modals.copyPaste.groups.negative', keys: ['negative'] },
    {
      label: 'studio.develop.groups.baseCharacteristics',
      keys: ['toneMapper', 'baseCurve', 'cameraProfile']
    },
    {
      label: 'studio.develop.groups.exposure',
      keys: [BasicAdjustment.Exposure, BasicAdjustment.Contrast, BasicAdjustment.Brightness]
    },
    {
      label: 'modals.copyPaste.groups.tone',
      keys: [
        BasicAdjustment.Highlights,
        BasicAdjustment.Shadows,
        BasicAdjustment.Whites,
        BasicAdjustment.Blacks,
        'toneVersion'
      ]
    },
    {
      label: 'modals.copyPaste.groups.curves',
      keys: ['curves', 'pointCurves', 'parametricCurve', 'curveMode', 'levels', 'regionCurve']
    }
  ],
  color: [
    {
      label: 'modals.copyPaste.groups.whiteBalance',
      keys: [
        ColorAdjustment.Temperature,
        ColorAdjustment.Tint,
        'whiteBalance',
        'wbTemperature',
        'wbTint',
        'temperatureVersion',
        'tintVersion'
      ]
    },
    {
      label: 'modals.copyPaste.groups.presence',
      clipboardSection: 'basic',
      keys: [ColorAdjustment.Saturation, ColorAdjustment.Vibrance, 'vibranceVersion']
    },
    {
      label: 'modals.copyPaste.groups.hueShift',
      keys: [ColorAdjustment.Hue]
    },
    { label: 'modals.copyPaste.groups.colorGrading', keys: [ColorAdjustment.ColorGrading, 'colorGradingVersion'] },
    { label: 'modals.copyPaste.groups.colorMixer', keys: [ColorAdjustment.Hsl, 'colorRanges', 'hslVersion'] },
    { label: 'modals.copyPaste.groups.colorCalibration', keys: ['colorCalibration'] },
    {
      label: 'modals.copyPaste.groups.blackAndWhite',
      keys: ['blackAndWhite', 'grayMixer', 'bwVersion', 'blackAndWhiteToning']
    }
  ],
  details: [
    {
      label: 'modals.copyPaste.groups.clarityDehaze',
      clipboardSection: 'basic',
      keys: [
        DetailsAdjustment.Clarity,
        DetailsAdjustment.Structure,
        DetailsAdjustment.Dehaze,
        DetailsAdjustment.Centré,
        'clarityVersion',
        'structureVersion',
        'dehazeVersion'
      ]
    },
    {
      label: 'modals.copyPaste.groups.sharpness',
      keys: [
        DetailsAdjustment.Sharpness,
        DetailsAdjustment.SharpnessThreshold,
        'sharpnessFalloff',
        'sharpenRadius',
        'sharpenDetail',
        'sharpenMasking',
        'sharpenVersion'
      ]
    },
    {
      label: 'modals.copyPaste.groups.noiseReduction',
      keys: [
        DetailsAdjustment.LumaNoiseReduction,
        DetailsAdjustment.ColorNoiseReduction,
        'lumaNoiseDetail',
        'lumaNoiseContrast',
        'colorNoiseDetail',
        'colorNoiseSmoothness',
        'colorNoiseVersion',
        'lumaNoiseVersion',
        'aiDenoise',
        'aiDenoiseVersion',
        'aiDenoiseQuality'
      ]
    },
    {
      label: 'modals.copyPaste.groups.grain',
      keys: [
        Effect.GrainAmount,
        Effect.GrainRoughness,
        Effect.GrainSize,
        'grainStructure',
        'grainColor',
        'grainVersion'
      ]
    },
    {
      label: 'modals.copyPaste.groups.chromaticAberration',
      keys: [
        DetailsAdjustment.ChromaticAberrationRedCyan,
        DetailsAdjustment.ChromaticAberrationBlueYellow,
        'defringePurpleAmount',
        'defringePurpleHueLo',
        'defringePurpleHueHi',
        'defringeGreenAmount',
        'defringeGreenHueLo',
        'defringeGreenHueHi',
        'moireAmount',
        'moirePattern',
        'fringeVersion',
        'defringeVersion',
        'manualCaVersion'
      ]
    }
  ],
  effects: [
    {
      label: 'studio.relight.title',
      keys: ['relightLights', 'relightDepthAmount', 'relightSkinReflections', 'relightOriginalLight']
    },
    {
      label: 'modals.copyPaste.groups.vignette',
      keys: [
        Effect.VignetteAmount,
        Effect.VignetteFeather,
        Effect.VignetteMidpoint,
        Effect.VignetteRoundness,
        'vignetteStyle',
        'vignetteHighlights'
      ]
    },
    {
      label: 'modals.copyPaste.groups.halationGlow',
      keys: [CreativeAdjustment.GlowAmount, CreativeAdjustment.HalationAmount, CreativeAdjustment.FlareAmount]
    },
    {
      label: 'modals.copyPaste.groups.lut',
      keys: [
        Effect.LutIntensity,
        Effect.LutName,
        Effect.LutPath,
        Effect.LutSize,
        Effect.LutData,
        Effect.LutIsSceneReferred,
        'lutVersion'
      ]
    }
  ],
  geometry: [
    { label: 'modals.copyPaste.groups.cropAspectRatio', keys: ['crop', 'aspectRatio'] },
    {
      label: 'modals.copyPaste.groups.transformRotation',
      keys: [
        'rotation',
        'flipHorizontal',
        'flipVertical',
        'orientationSteps',
        TransformAdjustment.TransformDistortion,
        TransformAdjustment.TransformVertical,
        TransformAdjustment.TransformHorizontal,
        TransformAdjustment.TransformRotate,
        TransformAdjustment.TransformAspect,
        TransformAdjustment.TransformScale,
        TransformAdjustment.TransformXOffset,
        TransformAdjustment.TransformYOffset
      ]
    },
    {
      label: 'modals.copyPaste.groups.lensCorrection',
      keys: [
        LensAdjustment.LensCorrectionMode,
        LensAdjustment.LensMaker,
        LensAdjustment.LensModel,
        LensAdjustment.LensDistortionAmount,
        LensAdjustment.LensVignetteAmount,
        LensAdjustment.LensTcaAmount,
        LensAdjustment.LensDistortionEnabled,
        LensAdjustment.LensTcaEnabled,
        LensAdjustment.LensVignetteEnabled,
        'lensManualVignetteAmount',
        'lensManualVignetteMidpoint',
        'diffractionCorrection',
        'diffractionVersion',
        'autoChromaticAberration',
        'cameraCaVersion',
        'cameraGeometryVersion',
        'autoCaVersion'
      ]
    },
    {
      label: 'modals.copyPaste.groups.guidedPerspective',
      keys: ['guidedPerspective']
    }
  ],
  masks: [{ label: 'modals.copyPaste.groups.masks', keys: ['masks'] }]
};

export const COPYABLE_ADJUSTMENT_KEYS: string[] = Object.values(ADJUSTMENT_GROUPS)
  .flat()
  .flatMap((group) => group.keys);

/** Adjustments that belong to one photograph or to the view and are never
 * copied: retouching, the depth-based lens blur, derived lens data, the
 * render pipeline version, the frame of the RAW developed and the photo
 * size its geometry was made on, tool
 * visibility, the clipping display and the style last applied (with this
 * photograph's settings before it, src/utils/appliedStyle.ts). Every other
 * key must be copyable. */
export const NON_COPYABLE_ADJUSTMENT_KEYS: string[] = [
  'appliedStyle',
  'relightDepth',
  'aiPatches',
  'spots',
  'redEyes',
  'faceRetouch',
  'lensBlurAmount',
  'lensBlurDiffusion',
  'lensBlurShape',
  'lensBlurDepthMap',
  'lensBlurEnabled',
  'lensBlurMaxDepth',
  'lensBlurMaxFade',
  'lensBlurMinDepth',
  'lensBlurMinFade',
  'lensDistortionParams',
  'lensProfileFor',
  'renderVersion',
  'sourceFrameVersion',
  'frameSize',
  'developDefaults',
  'developDefaultsSettings',
  'sectionVisibility',
  'showClipping'
];

export const ADJUSTMENT_SECTIONS: Sections = {
  basic: [
    BasicAdjustment.Brightness,
    BasicAdjustment.Contrast,
    BasicAdjustment.Highlights,
    BasicAdjustment.Shadows,
    BasicAdjustment.Whites,
    BasicAdjustment.Blacks,
    BasicAdjustment.Exposure,
    'toneMapper',
    'baseCurve',
    'cameraProfile'
  ],
  curves: ['curves', 'pointCurves', 'parametricCurve', 'curveMode', 'levels', 'regionCurve'],
  color: [
    ColorAdjustment.Saturation,
    ColorAdjustment.Temperature,
    ColorAdjustment.Tint,
    'whiteBalance',
    'wbTemperature',
    'wbTint',
    ColorAdjustment.Vibrance,
    ColorAdjustment.Hsl,
    ColorAdjustment.ColorGrading,
    'colorCalibration',
    ColorAdjustment.Hue,
    'blackAndWhite',
    'grayMixer',
    'blackAndWhiteToning',
    'colorRanges'
  ],
  details: [
    DetailsAdjustment.Clarity,
    DetailsAdjustment.Dehaze,
    DetailsAdjustment.Structure,
    DetailsAdjustment.Centré,
    DetailsAdjustment.Sharpness,
    DetailsAdjustment.SharpnessThreshold,
    'sharpnessFalloff',
    DetailsAdjustment.LumaNoiseReduction,
    DetailsAdjustment.ColorNoiseReduction,
    DetailsAdjustment.ChromaticAberrationRedCyan,
    DetailsAdjustment.ChromaticAberrationBlueYellow,
    'defringePurpleAmount',
    'defringePurpleHueLo',
    'defringePurpleHueHi',
    'defringeGreenAmount',
    'defringeGreenHueLo',
    'defringeGreenHueHi',
    'moireAmount',
    'moirePattern'
  ],
  effects: [
    'relightLights',
    'relightDepthAmount',
    'relightSkinReflections',
    'relightOriginalLight',
    CreativeAdjustment.GlowAmount,
    CreativeAdjustment.HalationAmount,
    CreativeAdjustment.FlareAmount,
    Effect.GrainAmount,
    Effect.GrainRoughness,
    Effect.GrainSize,
    'grainStructure',
    'grainColor',
    Effect.LutIntensity,
    Effect.LutName,
    Effect.LutPath,
    Effect.LutSize,
    Effect.LutIsSceneReferred,
    Effect.VignetteAmount,
    Effect.VignetteFeather,
    Effect.VignetteMidpoint,
    Effect.VignetteRoundness,
    'vignetteStyle',
    'vignetteHighlights',
    Effect.LensBlurEnabled,
    Effect.LensBlurAmount,
    Effect.lensBlurDiffusion,
    Effect.LensBlurShape,
    Effect.LensBlurDepthMap,
    Effect.LensBlurMinDepth,
    Effect.LensBlurMaxDepth,
    Effect.LensBlurMinFade,
    Effect.LensBlurMaxFade
  ]
};

const reconcileOrder = (defaultOrder: string[], order: string[] = []): string[] => {
  const savedOrder = order.filter((id, index) => defaultOrder.includes(id) && order.indexOf(id) === index);
  return [...savedOrder, ...defaultOrder.filter((id) => !savedOrder.includes(id))];
};

export const getAdjustmentSectionOrder = (order?: string[]): string[] =>
  reconcileOrder(Object.keys(ADJUSTMENT_SECTIONS), order);

export const getVisibleAdjustmentSections = (layout?: AdjustmentLayout): string[] =>
  getAdjustmentSectionOrder(layout?.sectionOrder).filter((section) => !layout?.hiddenSections?.includes(section));

export const DEFAULT_HIDDEN_ADJUSTMENT_TOOLS = ['chromaticAberration', 'colorCalibration'];

export const getHiddenAdjustmentTools = (layout?: AdjustmentLayout): string[] =>
  layout?.hiddenTools ?? DEFAULT_HIDDEN_ADJUSTMENT_TOOLS;

export const withAdjustmentLayout = (settings: AppSettings, changes: Partial<AdjustmentLayout>): AppSettings => ({
  ...settings,
  adjustmentLayout: { ...settings.adjustmentLayout, ...changes }
});

export interface AdjustmentSectionTool {
  id: string;
  label: string;
}

export const ADJUSTMENT_SECTION_TOOLS: Record<string, Array<AdjustmentSectionTool>> = {
  color: [
    { id: 'whiteBalance', label: 'adjustments.color.whiteBalance' },
    { id: 'colorPresence', label: 'adjustments.color.presence' },
    { id: 'hue', label: 'adjustments.color.hue' },
    { id: 'colorGrading', label: 'adjustments.color.colorGrading' },
    { id: 'colorMixer', label: 'adjustments.color.colorMixer' },
    { id: 'colorCalibration', label: 'adjustments.color.calibration.title' }
  ],
  details: [
    { id: 'sharpening', label: 'adjustments.details.sharpening' },
    { id: 'presence', label: 'adjustments.details.presence' },
    { id: 'noiseReduction', label: 'adjustments.details.noiseReduction' },
    { id: 'chromaticAberration', label: 'adjustments.details.chromaticAberration' }
  ],
  effects: [
    { id: 'creative', label: 'adjustments.effects.creative' },
    { id: 'lensBlur', label: 'adjustments.effects.lensBlur' },
    { id: 'lut', label: 'adjustments.effects.lut' },
    { id: 'vignette', label: 'adjustments.effects.vignette' },
    { id: 'grain', label: 'adjustments.effects.grain' }
  ]
};

export const getAdjustmentSectionToolIds = (section: string): string[] =>
  (ADJUSTMENT_SECTION_TOOLS[section] ?? []).map((tool) => tool.id);

export const getAdjustmentToolOrder = (section: string, toolOrder?: Record<string, string[]>): string[] =>
  reconcileOrder(getAdjustmentSectionToolIds(section), toolOrder?.[section]);
