import type { Preset } from '../ui/AppProperties';
import {
  withAiDenoiseVersion,
  withDiffractionVersion,
  withGrainStructure,
  withLegacyGrainVersion,
  withLumaNoiseVersion,
  withPresetVersions,
  withSharpenVersion,
  promoteLookReading,
  type Adjustments
} from '../../utils/adjustments';
import { expressPastedSettings } from '../../utils/pastedVersions';
import { DETECTED_TYPES, joinedLayers, withPendingDetections } from '../../utils/settingsClipboard';
import { developmentSignature } from '../../utils/aiDenoise';
import { COPIED_ALONG, pick } from './StudioToolCopy';
import { withStyleValues } from '../../utils/appliedStyle';

/** Tools with Capture One's per-tool preset menu in their header, by tool
 * id (`ToolGroup`'s `title`). A tool opts in by its id; its presets are
 * those whose settings are all among its copy/apply parameters. */
export const PRESET_TOOLS: ReadonlySet<string> = new Set([
  'Grain',
  'Vignette',
  'Color grading',
  'Black & white',
  'Sharpening',
  'Noise reduction'
]);

/** Keys that say how a recipe reads a parameter's value, which go along
 * with it (tool copy's, and the grain version). */
const alongOf = (key: string) => [...(COPIED_ALONG[key] ?? []), ...(key.startsWith('grain') ? ['grainVersion'] : [])];

/** Whether a preset sets this tool's parameters and nothing else: besides
 * them only the keys that go along with them (a grain preset that also
 * names a colour noise filter is not the grain tool's). */
export function presetFitsTool(preset: Preset, toolKeys: readonly string[]) {
  const allowed = new Set(toolKeys.flatMap((key) => [key, ...alongOf(key)]));
  const keys = Object.keys(preset.adjustments ?? {});
  return keys.some((key) => toolKeys.includes(key)) && keys.every((key) => allowed.has(key));
}

/** The photo with a preset for the hover preview (`style`: a style, shown on
 * `base`, the photo without its last applied one, its groups joined to the
 * photo's as applying it does), or null when the preset
 * changes how the RAW is developed before any adjustment (AI Denoise, the
 * colour noise filter): the preview re-renders the open source only, so it
 * would show something else than applying the preset does. */
export function presetPreview(
  current: Adjustments,
  adjustments: Partial<Adjustments>,
  isRaw: boolean,
  style?: { base: Adjustments; style: true },
  /** What the preset's versions are decided on (`openPasteTarget`; default:
   * the photo shown, without its last style for a style, as edited). */
  target?: { recipe: Partial<Adjustments>; isNew: boolean }
): Adjustments | null {
  // Detection needs the target photo, can be expensive and commits a bitmap.
  // A hover override cannot run that edit safely.
  if (adjustments.masks?.some((layer) => layer.subMasks.some((sub) => DETECTED_TYPES.has(sub.type)))) return null;
  // In the photo's own responses, as applying the preset writes them (pastedVersions.ts).
  const values = expressPastedSettings(presetValues(adjustments), {
    recipe: style ? style.base : current,
    isNew: false,
    ...target,
    isRaw,
    replaceLayers: false,
    mergeGroups: Boolean(style)
  });
  // A preset's layers join the photo's own, as applying it does.
  if (values.masks) values.masks = joinedLayers((style ? style.base : current).masks, values.masks);
  // On the photo with its look's reading moved where that renders alike, as
  // applying the preset does (`promoteLookReading`).
  const previewed = (
    style ? withStyleValues(promoteLookReading(style.base), values) : { ...promoteLookReading(current), ...values }
  ) as Adjustments;
  return developmentSignature(previewed, isRaw) === developmentSignature(current, isRaw) ? previewed : null;
}

/** A tool's settings to save as its preset: as copied (`pick`), with the
 * colour noise filter of an edit from before its version key stated (it
 * would vanish in JSON and the preset would render with another filter). */
export function toolPresetToSave(current: Adjustments, keys: string[], isRaw: boolean): Partial<Adjustments> {
  const picked = pick(current, keys, isRaw);
  if ('colorNoiseVersion' in picked && picked.colorNoiseVersion == null && picked.colorNoiseReduction !== undefined)
    picked.colorNoiseVersion = 1;
  return picked;
}

/** A preset's settings as applying it writes them (the versions that say
 * how its values render, filled in for presets from before them), for the
 * hover preview and Amount control. AI layers start without source data. */
export function presetValues(adjustments: Partial<Adjustments>): Partial<Adjustments> {
  const target = structuredClone(adjustments);
  if (target.masks) target.masks = target.masks.map(withPendingDetections);
  return withPresetVersions(
    withDiffractionVersion(
      withLumaNoiseVersion(withSharpenVersion(withAiDenoiseVersion(withLegacyGrainVersion(withGrainStructure(target)))))
    )
  );
}
