import {
  AUTO_CA_VERSION,
  CAMERA_CA_VERSION,
  CAMERA_GEOMETRY_VERSION,
  FRINGE_VERSION,
  KEYLESS_EDIT_AUTO_CA_VERSION,
  KEYLESS_EDIT_CAMERA_CA_VERSION,
  KEYLESS_EDIT_CAMERA_GEOMETRY_VERSION,
  KEYLESS_EDIT_FRINGE_VERSION,
  initialAdjustmentsFor,
  isNewRecipe,
  normalizeLoadedAdjustments,
  SOURCE_FRAME_VERSION,
  type Adjustments
} from './adjustments';
import { withCameraCrop, type CameraCrops } from './cameraCrop';
import { followsDefaults, withDevelopDefaults, type ResolvedDefaults } from './developDefaults';

/** The camera's own lens data for a photograph (`get_camera_lens_profile`);
 * asked for a never-edited RAW (`cameraLensRequest`), the lens default its
 * export starts with: the recipe settings
 * `embedded_lens::apply_default_checked` writes (the camera's data with the
 * versions read, or a lensfun profile with its `lensProfileFor`;
 * `never_edited_lens`). */
export type CameraLens = {
  params: Adjustments['lensDistortionParams'];
  settings?: Partial<Adjustments>;
} | null;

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
  // A new recipe the current passes; a batch edit's without the keys the
  // pinned ones (edge_fringe::KEYLESS_EDIT_VERSION, lateral_ca's).
  const isNew = newSaved(saved);
  recipe.fringeVersion ??= isNew ? FRINGE_VERSION : KEYLESS_EDIT_FRINGE_VERSION;
  recipe.autoCaVersion ??= isNew ? AUTO_CA_VERSION : KEYLESS_EDIT_AUTO_CA_VERSION;
  if (camera?.settings) {
    // The export default's own settings as they are: the camera's data at
    // the versions it read (offline at most those its previews hold), or a
    // lensfun profile (an EOS R CR3 with an exactly named lens, a listed
    // compact) resolved for that lens, so an edit keeps it.
    Object.assign(recipe, camera.settings);
  } else if (camera?.params) {
    recipe.lensCorrectionMode = 'camera';
    recipe.lensDistortionParams = camera.params;
    // With the camera's data the CA and geometry versions it was read with
    // (`savedCameraVersions`), as embedded_lens.rs.
    const versions = savedCameraVersions(saved);
    recipe.cameraCaVersion = versions.caVersion;
    recipe.cameraGeometryVersion = versions.geometryVersion;
  }
  return recipe;
}

/** The camera CA and geometry versions a never-edited RAW's saved recipe
 * `saved` reads its camera's lens data with (`get_camera_lens_profile`'s
 * `caVersion`, `geometryVersion`; `embedded_lens::never_edited_versions`): a
 * new recipe's the current ones, a saved one's its own keys, at least the
 * versions pinned on 2026-11-29 (a batch edit of a never-opened photo). */
export const savedCameraVersions = (saved: unknown): { caVersion: number; geometryVersion: number } => {
  if (newSaved(saved)) return { caVersion: CAMERA_CA_VERSION, geometryVersion: CAMERA_GEOMETRY_VERSION };
  const own = saved as Partial<Adjustments>;
  const at = (value: unknown, pinned: number, current: number) =>
    Math.min(current, Math.max(typeof value === 'number' ? value : 0, pinned));
  return {
    caVersion: at(own.cameraCaVersion, KEYLESS_EDIT_CAMERA_CA_VERSION, CAMERA_CA_VERSION),
    geometryVersion: at(own.cameraGeometryVersion, KEYLESS_EDIT_CAMERA_GEOMETRY_VERSION, CAMERA_GEOMETRY_VERSION)
  };
};

/** The arguments of `get_camera_lens_profile` for a never-edited RAW's saved
 * recipe `saved` at `path`: the frame it develops (`frame`, by default
 * `savedSourceFrame`), the camera versions it reads (`savedCameraVersions`)
 * and the export default's settings (`neverEdited`). */
export const cameraLensRequest = (path: string, saved: unknown, frame: number = savedSourceFrame(saved)) => ({
  path,
  frame,
  ...savedCameraVersions(saved),
  neverEdited: true
});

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
