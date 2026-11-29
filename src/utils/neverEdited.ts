import {
  AUTO_CA_VERSION,
  CAMERA_CA_VERSION,
  CAMERA_GEOMETRY_VERSION,
  FRINGE_VERSION,
  KEYLESS_EDIT_FRINGE_VERSION,
  initialAdjustmentsFor,
  isNewRecipe,
  normalizeLoadedAdjustments,
  SOURCE_FRAME_VERSION,
  type Adjustments
} from './adjustments';
import { withCameraCrop, type CameraCrops } from './cameraCrop';
import { followsDefaults, withDevelopDefaults, type ResolvedDefaults } from './developDefaults';

/** The camera's own lens data for a photograph (`get_camera_lens_profile`). */
export type CameraLens = { params: Adjustments['lensDistortionParams'] } | null;

/** Whether a saved recipe is one of a photograph never edited (none, or one
 * without a lens mode at all: a batch paste or Auto filled it). */
export const neverEdited = (saved: unknown): boolean =>
  !saved ||
  Boolean((saved as { is_null?: boolean }).is_null) ||
  (saved as Partial<Adjustments>).lensCorrectionMode === undefined;

/** `recipe` (the editor's recipe of `saved`) with what a never-edited RAW
 * starts with, as its export renders it (edge_fringe.rs, lateral_ca.rs,
 * embedded_lens.rs): the edge-fringe pass and the automatic lateral CA
 * unless the recipe states them, and the camera's lens data (`camera`). */
export function applyNeverEditedDefaults(
  recipe: Adjustments,
  saved: unknown,
  isRaw: boolean,
  camera: CameraLens
): Adjustments {
  if (!isRaw || !neverEdited(saved)) return recipe;
  // A new recipe the current pass; a batch edit's without the key the one
  // before version 7 (edge_fringe::KEYLESS_EDIT_VERSION).
  recipe.fringeVersion ??= newSaved(saved) ? FRINGE_VERSION : KEYLESS_EDIT_FRINGE_VERSION;
  recipe.autoCaVersion ??= AUTO_CA_VERSION;
  if (camera?.params) {
    recipe.lensCorrectionMode = 'camera';
    recipe.lensDistortionParams = camera.params;
    // With the camera's data its current CA and geometry versions, as
    // embedded_lens.rs.
    recipe.cameraCaVersion = CAMERA_CA_VERSION;
    recipe.cameraGeometryVersion = CAMERA_GEOMETRY_VERSION;
  }
  return recipe;
}

/** `applyNeverEditedDefaults` asking for the camera's lens data only when it
 * is needed. */
export async function withNeverEditedDefaults(
  recipe: Adjustments,
  saved: unknown,
  isRaw: boolean,
  camera: () => Promise<CameraLens>
): Promise<Adjustments> {
  if (!isRaw || !neverEdited(saved)) return recipe;
  return applyNeverEditedDefaults(recipe, saved, isRaw, await camera());
}

/** Whether a saved recipe `saved` is new (none, or a Reset's: `isNewRecipe`). */
export const newSaved = (saved: unknown): boolean =>
  !saved || Boolean((saved as { is_null?: boolean }).is_null) || isNewRecipe(saved as Partial<Adjustments>);

/** The frame version a saved recipe `saved` develops, whose camera lens data
 * it reads (`get_camera_lens_profile`'s `frame`): its own key, else the
 * newest for a new recipe and the first for an older edit, as the backend
 * (`source_frame::requested`). */
export const savedSourceFrame = (saved: unknown): number => {
  const own = saved ? (saved as Partial<Adjustments>).sourceFrameVersion : undefined;
  if (typeof own === 'number') return own;
  return newSaved(saved) ? SOURCE_FRAME_VERSION : 0;
};

/** The recipe the editor opens a saved recipe `saved` (none: never edited)
 * of a photograph `width` × `height` with: normalized, a new recipe with
 * the camera's crop (`crops`, src/utils/cameraCrop.ts), the photo's aspect
 * ratio when it has no crop, a never-edited RAW's defaults (`camera`: its
 * lens data, asked for by the caller when `neverEdited`) and, while it
 * follows them, the user's develop defaults for it (`defaults`,
 * `develop_defaults_for`), as its renders get them. */
export function editorRecipe(
  saved: unknown,
  isRaw: boolean,
  width: number,
  height: number,
  camera: CameraLens,
  crops?: CameraCrops,
  defaults?: ResolvedDefaults | null
): Adjustments {
  let recipe =
    saved && !(saved as { is_null?: boolean }).is_null
      ? normalizeLoadedAdjustments(saved as Adjustments, isRaw)
      : initialAdjustmentsFor(isRaw);
  if (followsDefaults(saved)) recipe = withDevelopDefaults(recipe, defaults);
  if (isRaw && newSaved(saved)) recipe = withCameraCrop(recipe, crops, width, height);
  if (!recipe.aspectRatio && !recipe.crop) recipe.aspectRatio = width / height;
  return applyNeverEditedDefaults(recipe, saved, isRaw, camera);
}
