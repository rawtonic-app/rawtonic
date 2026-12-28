import { useCallback, type SyntheticEvent } from 'react';
import { sourceDevelopToApply } from '../utils/aiDenoise';
import { invoke } from '@tauri-apps/api/core';
import debounce from 'lodash.debounce';
import i18next from 'i18next';
import { notify } from '../activity/notify';
import { noteCropMissing, notePartialPaste, noteWriteError } from '../activity/bridges';
import { useEditorStore, debouncedSetHistory } from '../store/useEditorStore';
export { debouncedSetHistory } from '../store/useEditorStore';
import { isRawInLibrary, isRawPhoto, useLibraryStore } from '../store/useLibraryStore';
import { useUIStore } from '../store/useUIStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { useProcessStore } from '../store/useProcessStore';
import { useMultiViewStore } from '../store/useMultiViewStore';
import {
  Adjustments,
  AdjustmentsUpdate,
  Coord,
  INITIAL_ADJUSTMENTS,
  initialAdjustmentsFor,
  COPYABLE_ADJUSTMENT_KEYS,
  normalizeLoadedAdjustments,
  translatedEdit,
  sameAdjustmentValue,
  withAiDenoiseVersion,
  withBwVersion,
  withColourVersions,
  withDetailVersions,
  withWhiteBalanceVersions,
  withVibranceVersion,
  withDiffractionVersion,
  withLutVersion,
  promoteLookReading,
  LUT_VERSION,
  withLumaNoiseVersion,
  withSharpenVersion,
  withGrainStructure,
  withLegacyGrainVersion,
  withLoadedCurves,
  withCarriedBlacksFor,
  withCarriedWhitesFor,
  isNewRecipe
} from '../utils/adjustments';
import { expressPastedSettings, withKeptVersions } from '../utils/pastedVersions';
import { calculateCenteredCrop, reframingInputs } from '../utils/cropUtils';
import { cropGestures } from '../utils/cropGesture';
import { autoWhiteBalance } from '../utils/whiteBalance';
import { analyzeNegativeAtPath, sameAnalysisInputs, sameFilm } from '../utils/negative';
import { nextCompareMode, splitViewAvailable, type CompareMode, type SplitOrientation } from '../utils/beforeAfter';
import { beforeAdjustments } from '../utils/beforeSnapshot';
import { frameDrawnMasks, keepDrawnMasksOnPhoto } from '../utils/maskGeometry';
import {
  DETECTED_TYPES,
  RESPONSES_CHOSEN,
  RESPONSE_KEYS,
  chosenSettings,
  hasImportedPolynomial,
  joinedLayers,
  newEditResponses,
  pasteInto,
  samePhotograph
} from '../utils/settingsClipboard';
import { MAX_RENDERED_LAYERS } from '../utils/layerLimit';
import {
  useCopySettingsDialog,
  type SettingsChoice,
  type SettingsSource
} from '../components/studio/CopySettingsDialog';
import {
  cameraLensRequest,
  editorRecipe,
  neverEdited,
  newSaved,
  withNeverEditedDefaults,
  type CameraLens
} from '../utils/neverEdited';
import { cameraCropFor, withCameraCrop, type CameraCrops } from '../utils/cameraCrop';
import {
  markLoadedRecipe,
  isUneditedTransition,
  markOpenedAspectRefinement,
  shownNotEdited
} from '../utils/shownNotEdited';
import {
  DEVELOP_DEFAULTS_KEY,
  DEVELOP_DEFAULTS_SETTINGS_KEY,
  followsDefaults,
  withDevelopDefaults,
  withoutDevelopDefaults,
  type PhotoDefaults,
  type ResolvedDefaults
} from '../utils/developDefaults';
import { withOwnBitmapIds } from '../utils/bitmapIds';
import { appliedStyleOf, recordStyle, revertStyle, withStyleValues } from '../utils/appliedStyle';
import { ImageMetadata, Invokes, Panel } from '../components/ui/AppProperties';
import { globalImageCache } from '../utils/ImageLRUCache';
import { registerLibrarySwitchReset, registerQuitCheck, registerQuitFlush } from '../utils/quit';
import { draftFor, flushSliderDraft, renderDraft, updateDraft } from '../utils/sliderDraft';
import { saveFailure } from './useLibraryActions';
import { clampViewerZoom, zoomFrame, zoomTransformScale } from '../utils/viewerDisplay';
import { noteTool } from '../components/contribute/usageStats';
import {
  recipeBatchAction,
  retryRecipeBatch,
  registerRecipeWriter,
  type BatchLabel,
  type RecipeShown,
  type RecipeSnapshot,
  type RecipeValues
} from '../utils/appUndo';
import { editUndoOrder, historyOrders, nextUndoOrder, setHistoryOrders } from '../utils/undoOrder';
import { withSourceFrameOf } from '../utils/sourceFrame';
import { withFrameSize } from '../utils/frameSize';
import { quickTilesFor } from '../utils/gridInView';
import {
  clearSavedEdits,
  editsShown,
  expectedRecipe,
  readSavedEdits,
  refusedRecipe,
  rememberRevision,
  unreadableEdits
} from '../utils/unreadableEdits';
import { errorCode } from '../shared/ipc/errors';
import {
  allPhotoWritesSettled,
  batchPhotosReported,
  photoBatches,
  photoWriteKey,
  photoWritesAndStepsSettled,
  photoWritesSettled,
  submitPhotoWrite
} from '../utils/photoWrites';

/** Recipes whose editor save (or batch undo's restore) failed, kept until a
 * later write supersedes them; null: its never-edited recipe (a restore). */
const unsavedRecipes = new Map<string, Adjustments | null>();

/** What an editor save answers (`EditorSave` in edits.rs). */
type EditorSave = {
  recipeRevision?: string;
  /** Its first edit was written without the camera's crop (original in the cloud, nothing cached). */
  cropMissing?: boolean;
  /** Saved in the library, but the sidecar file beside the photo could not
   * be written (a write-protected folder): the note for the user. Not a
   * failure: the library holds the edit, and the file follows on the next
   * save (G53). */
  sidecarUnwritten?: string;
};

/** Photographs whose sidecar the last editor save could not write: told
 * once, not on every autosave of a slider drag. */
const sidecarWarned = new Set<string>();

/** Tells the user of an editor save that the library has but the sidecar
 * file beside the photo has not (once per photograph until it is written). */
function noteEditorSave(path: string, saved: EditorSave | null | undefined) {
  rememberRevision(path, saved?.recipeRevision);
  if (!saved?.sidecarUnwritten) {
    sidecarWarned.delete(path);
    return;
  }
  console.warn('Editor save:', saved.sidecarUnwritten);
  if (sidecarWarned.has(path)) return;
  sidecarWarned.add(path);
  notify.warning(saved.sidecarUnwritten);
}

/** Writes a recipe kept in `unsavedRecipes` (not through the queue: the
 * caller is a queued write or waits for it). */
async function writeUnsaved(path: string, recipe: Adjustments | null): Promise<void> {
  try {
    if (recipe !== null) {
      const saved = await invoke<EditorSave | null>(Invokes.SaveMetadataAndUpdateThumbnail, {
        path,
        adjustments: recipe,
        ...expectedRecipe(path)
      });
      noteEditorSave(path, saved);
    } else {
      const batch = await invoke<RecipeBatch>(Invokes.ReplaceRecipes, {
        changes: [{ path, adjustments: null, ...expectedRecipe(path) }]
      });
      if (batch?.failure) throw new Error(batch.failure.message);
      rememberRevision(path, batch?.revisions?.[path]);
    }
  } catch (error) {
    if (refusedRecipe(path, error)) {
      if (unsavedRecipes.get(path) === recipe) unsavedRecipes.delete(path);
      noteWriteError(String(error));
    }
    throw error;
  }
}

/** Told when a photograph's recipe was written: `keys` the settings
 * written, null its whole recipe. */
export type RecipeWritten = (path: string, keys: string[] | null) => void;
const recipeWrittenListeners = new Set<RecipeWritten>();

/** Calls `listener` after each recipe write that succeeded (a newer value
 * supersedes edits still waiting to be written); returns its removal. */
export function onRecipeWritten(listener: RecipeWritten): () => void {
  recipeWrittenListeners.add(listener);
  return () => {
    recipeWrittenListeners.delete(listener);
  };
}

function recipeWritten(paths: string[], keys: string[] | null) {
  for (const listener of recipeWrittenListeners) for (const path of paths) listener(path, keys);
}

/** Settles after every write submitted for `path` (utils/photoWrites) with
 * its recipe no save could write, if any; undefined when there is nothing
 * to wait for or keep (its recipe may be read at once). */
export function waitForPendingMetadataSave(path: string): Promise<Adjustments | null | undefined> | undefined {
  const writes = photoWritesSettled(path);
  if (writes) return writes.then(() => unsavedRecipes.get(path));
  return unsavedRecipes.has(path) ? Promise.resolve(unsavedRecipes.get(path)) : undefined;
}

const isIdentityCurve = (points?: Array<Coord>) =>
  !points ||
  (points.length === 2 && points[0].x === 0 && points[0].y === 0 && points[1].x === 255 && points[1].y === 255);

/** Counts library switches (`switchLibraryAfterSaves`): a save is written
 * only to the library it was made in. */
let libraryEpoch = 0;
let switchingLibrary = false;

/** Writes the editor's recipe of `path` in its photograph's write queue
 * (after every write given before it) and makes its thumbnail again,
 * unless `updateThumbnail` is false (the decode loaded for it is stale);
 * resolves with the recipe when it could not be written (kept in
 * `unsavedRecipes`). */
function saveEditorRecipe(
  path: string,
  edited: Adjustments,
  epoch: number,
  updateThumbnail: boolean,
  cameraCropKnown: boolean | undefined,
  unreadable: string | undefined
): Promise<Adjustments | undefined> {
  scheduledSave = null;
  // With the size of the photo it was edited on (utils/frameSize.ts).
  const selected = useEditorStore.getState().selectedImage;
  const adjustmentsToSave = selected?.path === path ? withFrameSize(edited, selected.width, selected.height) : edited;
  if (epoch !== libraryEpoch || switchingLibrary) {
    // Made before or during a library switch: written now it would go to
    // the library opened since. (The app is inert during a switch,
    // LibrarySwitchShield, so no edit of the user's should get here.)
    console.warn(`Dropped a save of ${path} made before the library was switched.`);
    return Promise.resolve(undefined);
  }
  return submitPhotoWrite(
    [path],
    () => {
      // Shown without its saved edits: this recipe must not replace them. Not
      // kept either: written later, it would.
      if (unreadable) {
        noteWriteError(`Failed to save changes: ${unreadable}`);
        return Promise.resolve(adjustmentsToSave);
      }
      return invoke<EditorSave | null>(Invokes.SaveMetadataAndUpdateThumbnail, {
        path,
        adjustments: adjustmentsToSave,
        ...expectedRecipe(path),
        ...(cameraCropKnown === undefined ? {} : { cameraCropKnown }),
        ...(updateThumbnail ? {} : { updateThumbnail: false })
      }).then(
        (saved) => {
          // A first edit of a photo in the cloud the camera's crop was not
          // known for: told as a batch apply tells it.
          if (saved?.cropMissing) noteCropMissing([path]);
          noteEditorSave(path, saved);
          if (epoch === libraryEpoch) unsavedRecipes.delete(path);
          editsShown(path);
          recipeWritten([path], null);
          return undefined;
        },
        (err) => {
          // A persistence error must not turn reopening into a silent undo. Keep
          // the unsaved recipe until a later successful write supersedes it
          // (not past a library switch: it is retried in the library it was
          // made in, or discarded).
          if (epoch === libraryEpoch) {
            if (refusedRecipe(path, err)) unsavedRecipes.delete(path);
            else unsavedRecipes.set(path, adjustmentsToSave);
          }
          console.error('Auto-save failed:', err);
          // The write queue's failure (activity centre) says which photo; this says why.
          noteWriteError(`Failed to save changes: ${err}`);
          return adjustmentsToSave;
        }
      );
    },
    { kind: 'recipe', failedOf: (unsaved) => (unsaved ? [path] : []) }
  );
}

const debouncedEditorSave = debounce(saveEditorRecipe, 300);
/** The photograph whose editor save `debouncedSave` holds back, if any. */
let scheduledSave: string | null = null;

/** The open photograph's editor save into the library open now, written
 * 300 ms after its last change (`flush` writes it now, `cancel` drops it). */
export const debouncedSave = Object.assign(
  (path: string, adjustmentsToSave: Adjustments, updateThumbnail = true) => {
    scheduledSave = path;
    // Use the facts the edited frame opened with, even if a cached preview
    // is rebuilt before this save runs.
    const image = useEditorStore.getState().selectedImage;
    const cameraCropKnown =
      image?.path === path && image.isRaw && image.cameraCrops !== undefined
        ? Boolean(image.cameraCrops?.length)
        : undefined;
    // Decided now: by the time this save runs, the photo may be open again
    // with its edits. (An edit kept from before was made on them.)
    const unreadable = unsavedRecipes.has(path) ? undefined : unreadableEdits(path);
    return debouncedEditorSave(path, adjustmentsToSave, libraryEpoch, updateThumbnail, cameraCropKnown, unreadable);
  },
  {
    flush: () => debouncedEditorSave.flush(),
    cancel: () => {
      scheduledSave = null;
      debouncedEditorSave.cancel();
    }
  }
);

type ScheduledRecipe = { path: string; adjustments: Adjustments };
let readScheduledRecipe: (() => ScheduledRecipe | null) | null = null;

/** Tells the quit flush which recipe of the open photograph was last handed
 * to `debouncedSave` (useImageProcessing's `prevAdjustmentsRef`); returns
 * its unregistration. */
export function registerScheduledRecipe(read: () => ScheduledRecipe | null): () => void {
  readScheduledRecipe = read;
  return () => {
    if (readScheduledRecipe === read) readScheduledRecipe = null;
  };
}

/** Schedules the open photograph's recipe when it changed after the last
 * one scheduled: a slider still being dragged is saved only when the drag
 * ends. Only a fully loaded photograph whose recipe was taken before. */
function scheduleUnsavedEditorRecipe() {
  const scheduled = readScheduledRecipe?.();
  const { selectedImage, adjustments } = useEditorStore.getState();
  if (!scheduled || !selectedImage?.isReady || scheduled.path !== selectedImage.path) return;
  if (scheduled.adjustments !== adjustments && !isUneditedTransition(scheduled.adjustments, adjustments))
    debouncedSave(selectedImage.path, adjustments);
}

/** Another writer of recipes with edits of its own still gathering or
 * failed (Edit all selected): writes them now; resolves with the
 * photographs still not saved. */
export type RecipeFlush = () => Promise<string[]>;
const recipeFlushes = new Set<RecipeFlush>();

/** Has `flushRecipeSaves` write `flush`'s edits too; returns its
 * unregistration. */
export function registerRecipeFlush(flush: RecipeFlush): () => void {
  recipeFlushes.add(flush);
  return () => {
    recipeFlushes.delete(flush);
  };
}

/**
 * Writes the debounced recipe save now (with the open photograph's edit in
 * progress) and the edits other writers gather (`registerRecipeFlush`), and
 * waits for every save in flight; recipes whose save failed earlier are
 * tried once more. Resolves with the photographs whose recipe is still not
 * saved (exporting, file operations, quitting and switching library).
 */
export async function flushRecipeSaves(): Promise<string[]> {
  // A drag's moves since the last store commit are only a draft.
  flushSliderDraft();
  scheduleUnsavedEditorRecipe();
  debouncedSave.flush();
  const others = Promise.all([...recipeFlushes].map((flush) => flush()));
  await allPhotoWritesSettled();
  const failed: string[] = (await others).flat();
  for (const [path, adjustments] of [...unsavedRecipes]) {
    // Gone meanwhile: saved, superseded or left with a switched library.
    if (unsavedRecipes.get(path) !== adjustments) continue;
    try {
      await submitPhotoWrite([path], () => writeUnsaved(path, adjustments), {
        kind: 'recipe'
      });
      if (unsavedRecipes.get(path) === adjustments) unsavedRecipes.delete(path);
      recipeWritten([path], null);
    } catch (err) {
      console.error('Saving before quitting failed:', err);
      failed.push(path);
    }
  }
  return [...new Set(failed)];
}

registerQuitFlush(async () =>
  (await flushRecipeSaves()).map((path) => `Edits of ${path.split(/[\\/]/).pop() ?? path}`)
);
// What a quit's last look finds unsaved: a recipe whose save failed after
// the flush above answered.
registerQuitCheck(() => [...unsavedRecipes.keys()].map((path) => `Edits of ${path.split(/[\\/]/).pop() ?? path}`));
// Quitting and switching library also wait for catalog steps that write
// later (a rating queued behind a file undo); a file operation's own drain
// (`flushRecipeSaves`) must not, it would wait for itself.
registerQuitFlush(async () => {
  await photoWritesAndStepsSettled();
  return [];
});

// Past a library switch's barrier the old library's saves are written or
// discarded: forget them, and drop every save made until the switch ends
// (the photograph open before it still belongs to the old library).
registerLibrarySwitchReset(() => {
  libraryEpoch++;
  switchingLibrary = true;
  unsavedRecipes.clear();
  clearSavedEdits();
  sidecarWarned.clear();
  return () => {
    libraryEpoch++;
    switchingLibrary = false;
  };
});

/** A batch recipe command (a `SaveFailure` on error): tells the user what
 * was not saved and resolves with those paths, so the saved ones still
 * update. */
function savedBatch(command: Promise<unknown>, paths: string[], what: string, quiet = false): Promise<string[]> {
  return command.then(
    () => [],
    (err) => {
      console.error(`Failed to ${what}:`, err);
      const { message, failed } = saveFailure(err, paths);
      if (!quiet) noteWriteError(`Failed to ${what}: ${message}`);
      return failed;
    }
  );
}

/** Queues the AI selections the saved recipe of `path` waits for, after
 * the editor's own write (`selection_queue`); the editor takes them when
 * they are computed (src/utils/queuedSelections.ts). */
function queueOpenSelections(path: string) {
  setTimeout(() => {
    debouncedSave.flush();
    void (photoWritesSettled(path) ?? Promise.resolve())
      .then(() => invoke(Invokes.QueueSelections, { paths: [path] }))
      .catch((error) => console.error('Queuing the AI selections failed:', error));
  }, 100);
}

/** `unwritten`: the photographs saved in their library whose sidecar beside
 * the photo could not be written (among `changes`: their undo step holds). */
type RecipeBatch = {
  changes: RecipeSnapshot[];
  revisions?: Record<string, string>;
  failure?: { message: string; failed: string[] };
  unwritten?: string;
  /** First edits written without the camera's crop (original in the cloud, nothing cached). */
  cropMissing?: string[];
};

/** A batch recipe command that returns what it wrote (`RecipeBatch` in
 * edits.rs): tells the user what was not saved (and which saved photos'
 * sidecars could not be written) and resolves with those not saved and
 * the recipe changes of the others (their undo step). */
function recordedBatch(
  command: Promise<RecipeBatch>,
  paths: string[],
  what: string,
  quiet = false
): Promise<{ failed: string[]; changes: RecipeSnapshot[]; revisions?: RecipeBatch['revisions'] }> {
  return command.then(
    ({ changes, failure, unwritten, cropMissing, revisions }) => {
      if (cropMissing?.length && !quiet) noteCropMissing(cropMissing);
      if (failure) {
        console.error(`Failed to ${what}:`, failure);
        if (what === 'restore adjustments') {
          for (const path of failure.failed) {
            if (refusedRecipe(path, failure.message)) unsavedRecipes.delete(path);
          }
        }
        if (!quiet) noteWriteError(`Failed to ${what}: ${failure.message}`);
      }
      if (unwritten) {
        console.warn(`${what}:`, unwritten);
        if (!quiet) notify.warning(unwritten);
      }
      return { failed: failure?.failed ?? [], changes, revisions };
    },
    (err) => savedBatch(Promise.reject(err), paths, what, quiet).then((failed) => ({ failed, changes: [] }))
  );
}

/** A `recordedBatch` result's photographs not saved (`recipeWrite`). */
const recordedFailed = ({ failed }: { failed: string[] }) => failed;

/** The undo order of the open photograph's current History entry. */
const currentEditOrder = () => {
  const { history, historyIndex } = useEditorStore.getState();
  return editUndoOrder(history, historyIndex);
};

/** The saved recipe the open photograph was opened from (with the camera
 * lens data and size its editor recipe was made with, and that recipe,
 * `shown`): a paste onto it while it still shows that recipe pastes onto
 * this, as onto a closed photograph. */
type OpenedRecipe = {
  saved: unknown;
  camera: CameraLens;
  /** The frame `camera` was read for, when not the saved recipe's own
   * (`savedSourceFrame`: a new recipe shown in another frame). */
  cameraFrame?: number;
  /** Its camera crops (src/utils/cameraCrop.ts). */
  crops?: CameraCrops;
  /** Its develop defaults (src/utils/developDefaults.ts). */
  defaults?: ResolvedDefaults | null;
  width: number;
  height: number;
  shown: Adjustments;
};
let openedRecipe: ({ path: string } & OpenedRecipe) | null = null;
export function rememberOpenedRecipe(path: string, opened: OpenedRecipe) {
  openedRecipe = { path, ...opened };
}

export interface EditAllStep {
  order: number;
  retry?: boolean;
  primary?: RecipeSnapshot;
}

/** Keep the actual saved shape, including absence, when a batch starts
 * from the recipe shown on opening the photo. */
export function beforeBatch(path: string, shown: Adjustments) {
  if (openedRecipe?.path !== path || openedRecipe.shown !== shown) {
    const image = useEditorStore.getState().selectedImage;
    return image?.path === path ? withFrameSize(shown, image.width, image.height) : shown;
  }
  const saved = openedRecipe.saved as Adjustments & { is_null?: boolean };
  return saved && !saved.is_null ? saved : null;
}

/** A proxy's default aspect can differ slightly from the full source's. */
export function refineOpenedAspect(path: string, from: Adjustments, to: Adjustments, width: number, height: number) {
  if (openedRecipe?.path !== path || openedRecipe.shown !== from) return;
  markOpenedAspectRefinement(from, to);
  rememberOpenedRecipe(path, { ...openedRecipe, shown: to, width, height });
}

/** The open photograph's develop defaults are now `photoDefaults` (they
 * changed in Preferences or from a "Set as default" menu): Reset and the
 * sliders go back to them, and while it still shows the never-edited
 * recipe it was opened with it shows them instead of the old ones, as its
 * renders do now (one History entry, nothing saved: it still follows them). */
export function showNewDevelopDefaults(path: string, photoDefaults: PhotoDefaults | null) {
  const state = useEditorStore.getState();
  if (state.selectedImage?.path !== path) return;
  const isRaw = !!state.selectedImage.isRaw;
  const opened = openedRecipe;
  const unchanged =
    opened?.path === path &&
    state.history.length === 1 &&
    !state.historyPending &&
    state.history[0] === opened.shown &&
    state.adjustments === opened.shown &&
    followsDefaults(opened.saved);
  if (!unchanged || !opened) {
    state.setEditor({ selectedImage: { ...state.selectedImage, photoDefaults } });
    return;
  }
  // The shown recipe without the old defaults (they touch none of its
  // frame, crop or lens keys), then with the new ones.
  const plain = editorRecipe(opened.saved, isRaw, opened.width, opened.height, opened.camera, opened.crops, null);
  const next = { ...opened.shown } as Record<string, unknown>;
  for (const key of [
    ...Object.keys(opened.defaults?.settings ?? {}),
    DEVELOP_DEFAULTS_KEY,
    DEVELOP_DEFAULTS_SETTINGS_KEY
  ]) {
    const value = (plain as unknown as Record<string, unknown>)[key];
    if (value === undefined) delete next[key];
    else next[key] = value;
  }
  const resolved = photoDefaults?.resolved ?? null;
  const shown = withDevelopDefaults(next as unknown as Adjustments, resolved);
  shownNotEdited.add(shown);
  rememberOpenedRecipe(path, { ...opened, defaults: resolved, shown });
  state.setEditor({
    selectedImage: { ...state.selectedImage, photoDefaults },
    adjustments: shown,
    history: [shown],
    historyIndex: 0
  });
}

/** The recipe pasted versions are decided on for the open photograph
 * `path` (`pasted_versions`), and whether it has no edit yet: while it
 * still shows what it was opened from, its saved recipe, as the backend
 * decides for the closed photographs of the same batch (the editor's recipe
 * states versions a saved one leaves to its default); else `editorRecipe`.
 * `revert`: a style is applied, decided on the photo without its last one. */
export function openPasteTarget(
  path: string,
  editorRecipe: Partial<Adjustments>,
  revert = false
): { recipe: Partial<Adjustments>; isNew: boolean } {
  const { history, historyPending } = useEditorStore.getState();
  const unchanged =
    history.length === 1 && !historyPending && openedRecipe?.path === path && history[0] === openedRecipe.shown;
  if (!unchanged) return { recipe: editorRecipe, isNew: isNewRecipe(editorRecipe) };
  const saved = openedRecipe!.saved;
  if (newSaved(saved)) return { recipe: editorRecipe, isNew: true };
  const recipe = saved as Adjustments;
  return { recipe: revert ? revertStyle(recipe).recipe : recipe, isNew: false };
}

/** The open photograph `open` with `pasted` (from `paste`, null: a preset),
 * as the backend pastes onto a closed photograph (`pasteInto`, `masks::paste_layers`): onto
 * its saved recipe while it is not edited since it was opened (then made
 * into the editor's recipe as loading does), else onto its edit. Its AI
 * bitmaps a paste changed get ids of their own (the renderer keeps bitmaps
 * by id). Null with a message when it would exceed the layers applied. */
export function pastedOpen(
  open: { path: string; isRaw: boolean },
  current: Adjustments,
  pasted: Partial<Adjustments>,
  paste: {
    source: string;
    replaceLayers: boolean;
    asChosen?: boolean;
    newEdit?: ReturnType<typeof newEditResponses>;
  } | null,
  style: StyleOp | null = null
): Adjustments | null {
  const { history, historyPending } = useEditorStore.getState();
  // Not edited since loading: its only step is the recipe loading made (a
  // Reset or Auto starts a history of their own).
  // A style goes onto the editor's recipe (a new edit's processing versions
  // included), as presets always did.
  const opened =
    !style &&
    history.length === 1 &&
    !historyPending &&
    openedRecipe?.path === open.path &&
    history[0] === openedRecipe.shown
      ? openedRecipe
      : null;
  const saved = opened ? (opened.saved as Adjustments | null) : current;
  let base = saved && !(saved as { is_null?: boolean }).is_null ? saved : null;
  if (opened && base && !isNewRecipe(base)) base = translatedEdit(base, open.isRaw);

  // A style replaces the last applied one (`appliedStyle`): onto the photo
  // with that one taken back, as the backend applies it to the others.
  const reverted = style && base ? revertStyle(base) : null;
  if (reverted) base = reverted.recipe;
  // Then an old built-in look that renders alike in the current reading
  // moves to it, as the backend does with the others (`pasted_into_with`)
  // and the hover preview shows (`presetPreview`); a pasted LUT choice
  // brings its own.
  if (base) base = promoteLookReading(base);
  // In the responses of the recipe they go onto, after the style before is
  // taken back (as the backend writes the others): carried Whites, and the
  // version keys something the paste leaves renders with (pastedVersions.ts).
  // Versions chosen in the picker go along as chosen. Carried Whites and
  // Blacks take the photo's response: a never-edited (or Reset) photo's is
  // its new edit's, the editor's recipe, as `pasteInto` installs it and the
  // backend expresses them after `start_new_edit`.
  const target = openPasteTarget(open.path, base ?? current, Boolean(style));
  const responses = target.isNew ? current : target.recipe;
  const here = paste?.asChosen
    ? withCarriedBlacksFor(withCarriedWhitesFor(pasted, responses), responses, open.isRaw)
    : expressPastedSettings(pasted, {
        ...target,
        recipe: target.isNew ? current : target.recipe,
        isRaw: open.isRaw,
        replaceLayers: paste?.replaceLayers ?? false,
        mergeGroups: Boolean(style)
      });
  let merged = style?.remove
    ? base
    : pasteInto(base, styleGroupsJoined(base, here, style), {
        samePhoto: Boolean(paste && samePhotograph(paste.source, open.path)),
        replaceLayers: paste?.replaceLayers ?? false,
        keepNulls: !paste,
        // A never-edited (or Reset) photo takes a new edit's versions first,
        // whatever brings the settings (a preset too), as the backend's
        // `start_new_edit` does; carried Whites and Blacks are expressed in them.
        // Its luminance noise reduction is the one shown: the user's develop
        // default for the camera where one is set, else a new edit's.
        newEdit: ((newEdit) =>
          newEdit
            ? open.isRaw
              ? {
                  ...newEdit.raw,
                  // These belong to the target's lens data, outside the
                  // clipboard's processing versions. A lens paste wins below.
                  cameraCaVersion: current.cameraCaVersion,
                  cameraGeometryVersion: current.cameraGeometryVersion,
                  lumaNoiseReduction: current.lumaNoiseReduction
                }
              : newEdit.other
            : undefined)(paste?.newEdit ?? (target.isNew ? newEditResponses() : undefined)),
        // A new recipe starts with the camera's crop of the frame it shows.
        cameraCrop:
          opened && open.isRaw && newSaved(opened.saved)
            ? cameraCropFor(opened.crops, current.sourceFrameVersion)
            : null
      });
  if (!merged) {
    notify.error(i18next.t('studio.develop.layers.limitReached', { limit: MAX_RENDERED_LAYERS }));
    return null;
  }
  // The photo keeps the frame it is shown in (src/utils/sourceFrame.ts):
  // the editor's, which is also a never-edited photo's first-edit frame.
  merged = withSourceFrameOf(merged, current);
  // A setting the style added goes back to not being there: the editor's
  // recipe fills it in again as loading does (the version a recipe without
  // it renders with).
  const shown = opened
    ? editorRecipe(merged, open.isRaw, opened.width, opened.height, opened.camera, opened.crops, opened.defaults)
    : reverted?.removed
      ? normalizeLoadedAdjustments(merged, open.isRaw)
      : merged;
  return withOwnBitmapIds(shown, current);
}

/** `pasted` with a style's groups of settings joined to the photo's own
 * (`withStyleValues`), as the backend applies a style. */
function styleGroupsJoined(base: Adjustments | null, pasted: Partial<Adjustments>, style: StyleOp | null) {
  if (!style || !base) return pasted;
  const joined = withStyleValues(base, pasted) as Record<string, unknown>;
  return Object.fromEntries(Object.keys(pasted).map((key) => [key, joined[key]])) as Partial<Adjustments>;
}

/** A style clicked in the styles list (`StudioPresets`): it replaces the
 * photos' last applied style, or with `remove` takes `id` back from the
 * photos it is the last applied style of (src/utils/appliedStyle.ts). */
export type StyleOp = { id: string; remove?: boolean };

/** The settings that choose a lens correction; its data
 * (`lensDistortionParams`) is each photograph's own (its camera, lens,
 * focal length). */
const LENS_CHOICE_KEYS = [
  'lensCorrectionMode',
  'lensMaker',
  'lensModel',
  'cameraCaVersion',
  'cameraGeometryVersion',
  'lensDistortionParams'
];

/** `lensProfileFor` of a recipe whose lens data is not resolved for its lens
 * choice yet (`lens_recipe::LENS_UNRESOLVED`): every save and render
 * resolves it (`prepare_recipe_lens`). */
const LENS_UNRESOLVED = 'unresolved';

/** A recipe's lens choice with its data, as `lens_recipe::lens_profile_stamp`
 * tells them apart. */
function lensChoice(recipe: Adjustments): unknown[] {
  const field = (key: string) => (recipe as unknown as Record<string, unknown>)[key] ?? null;
  const mode = field('lensCorrectionMode') ?? 'manual';
  if (mode !== 'camera') return [mode, field('lensMaker'), field('lensModel'), field('lensDistortionParams')];
  // Recipes from before the geometry version keep their stamps.
  const geometry = field('cameraGeometryVersion');
  const stamp = [mode, field('cameraCaVersion'), field('lensDistortionParams')];
  return geometry === null ? stamp : [...stamp, geometry];
}

/** `next` (`current` with `pasted`, for the open photograph): a pasted lens
 * choice that changes its lens without its data, marked unresolved, so an
 * export or save before `resolvePastedLens` brought its data resolves it
 * for this photograph rather than render the source's or the previous
 * lens's data. */
function withPastedLensUnresolved(next: Adjustments, current: Adjustments, pasted: Partial<Adjustments>): Adjustments {
  if (!LENS_CHOICE_KEYS.some((key) => key in pasted)) return next;
  if (sameAdjustmentValue(lensChoice(next), lensChoice(current))) return next;
  // An imported polynomial distortion is the correction itself: nothing to resolve for this photograph.
  if (hasImportedPolynomial(next)) return next;
  return { ...next, lensDistortionParams: null, lensProfileFor: LENS_UNRESOLVED };
}

/** Resolves the lens data of a lens choice pasted onto the open photograph
 * `path` (`pastedStep`, its paste's history step) as its save does, and
 * puts it into that step and the steps after it (undone ones included) that
 * still have that choice unresolved; a later lens edit is left alone.
 * Nothing while that step is gone from the history (a new edit after
 * undoing it; its save resolves it anyway) or the data cannot be resolved
 * yet (export and save try again). */
async function resolvePastedLens(path: string, pastedStep: Adjustments) {
  const lens = await invoke<Partial<Adjustments>>(Invokes.ResolvePastedLens, { path, adjustments: pastedStep }).catch(
    () => null
  );
  if (!lens || lens.lensProfileFor === LENS_UNRESOLVED || !isCurrentEditorImage(path)) return;
  const { history, historyIndex, adjustments, historyPending } = useEditorStore.getState();
  const at = history.indexOf(pastedStep);
  if (at < 0) return;
  const unresolved = lensChoice(pastedStep);
  const waiting = (recipe: Adjustments) =>
    recipe.lensProfileFor === LENS_UNRESOLVED && sameAdjustmentValue(lensChoice(recipe), unresolved);
  const withLens = (recipe: Adjustments) => (waiting(recipe) ? { ...recipe, ...lens } : recipe);
  const patched = history.map((step, index) => (index >= at ? withLens(step) : step));
  // The recipe shown: its step's, or (an edit not yet a step) with the
  // same data; a drag's moves not yet committed get it too, and the drag
  // stays one step.
  const shown =
    historyIndex < at || !waiting(adjustments)
      ? adjustments
      : history[historyIndex] === adjustments
        ? patched[historyIndex]
        : { ...adjustments, ...lens };
  if (historyIndex >= at) updateDraft(path, withLens);
  useEditorStore.setState({ history: patched, ...(shown !== adjustments ? { adjustments: shown } : {}) });
  // Its step still to come is the shown recipe, with the data.
  if (historyPending && shown !== adjustments) debouncedSetHistory(shown);
}

/** The open RAW `path` just reset to `reset` (its History step): the lens
 * default a never-edited RAW opens and exports with (the camera's data or
 * its lensfun profile), read for the recipe the reset saved, as opening it
 * does (useImageLoader), put into that step. Only while that step is still
 * the recipe shown: an Undo or edit made meanwhile is left alone. */
async function withResetLensDefault(path: string, reset: Adjustments) {
  const saved = await invoke<ImageMetadata>(Invokes.LoadMetadata, { path })
    .then((meta) => meta?.adjustments ?? null)
    .catch(() => undefined);
  if (saved === undefined) return;
  const withLens = await withNeverEditedDefaults({ ...reset }, saved, true, () =>
    invoke<CameraLens>(Invokes.GetCameraLensProfile, cameraLensRequest(path, saved)).catch(() => null)
  );
  const { adjustments, history } = useEditorStore.getState();
  if (!isCurrentEditorImage(path) || adjustments !== reset || sameAdjustmentValue(withLens, reset)) return;
  useEditorStore.setState({
    history: history.map((step) => (step === reset ? withLens : step)),
    adjustments: withLens
  });
}

/** The settings a copy, sync or Previous takes from: the open photograph's
 * (its size known) or `path`'s saved recipe. */
async function settingsSource(from: string): Promise<(SettingsSource & { width?: number; height?: number }) | null> {
  const { selectedImage, adjustments } = useEditorStore.getState();
  if (selectedImage?.isReady && from === selectedImage.path) {
    return {
      path: from,
      adjustments,
      isRaw: selectedImage.isRaw,
      width: selectedImage.width,
      height: selectedImage.height
    };
  }
  const isRaw = isRawPhoto(from);
  // The photograph open before: its size as it was shown.
  const { previousPhoto, previousPhotoSize } = useEditorStore.getState();
  const size = from === previousPhoto && previousPhotoSize ? previousPhotoSize : {};
  try {
    // Its recipe as last edited: after its save still under way, or the
    // edit a failed save kept.
    debouncedSave.flush();
    const unsaved = await waitForPendingMetadataSave(from);
    if (unsaved === null) return { path: from, adjustments: initialAdjustmentsFor(isRaw), isRaw, ...size };
    if (unsaved) return { path: from, adjustments: unsaved, isRaw, ...size };
    const meta = await invoke<ImageMetadata>(Invokes.LoadMetadata, { path: from });
    // As the editor shows it: a never-edited RAW with its camera's lens data.
    const adjustments = await withNeverEditedDefaults(
      meta?.adjustments && !meta.adjustments.is_null
        ? normalizeLoadedAdjustments(meta.adjustments, isRaw)
        : initialAdjustmentsFor(isRaw),
      meta?.adjustments,
      isRaw,
      () =>
        invoke<CameraLens>(Invokes.GetCameraLensProfile, cameraLensRequest(from, meta?.adjustments)).catch(() => null)
    );
    return { path: from, adjustments, isRaw, ...size };
  } catch (err) {
    notify.error(`Failed to load metadata for copying: ${err}`);
    return null;
  }
}

/** Drawn masks leave their photo with its frame (its size when it is the
 * open one), so the photos they are pasted on place them on the same part
 * of themselves. */
function withSourceFrames(
  chosen: Partial<Adjustments>,
  source: SettingsSource & { width?: number; height?: number }
): Partial<Adjustments> {
  if (!chosen.masks) return chosen;
  return {
    ...chosen,
    masks: frameDrawnMasks(chosen.masks, source.adjustments, source.width, source.height) ?? chosen.masks
  };
}

/** The picker's remembered choice (the preferences' copied keys). */
function rememberedKeys(): string[] {
  return useSettingsStore.getState().appSettings?.copyPasteSettings?.includedAdjustments ?? COPYABLE_ADJUSTMENT_KEYS;
}

/** The layers chosen last time and on which photograph (layer ids belong
 * to their photograph). */
let lastLayers: { path: string; ids: string[] } | null = null;

/** The layers remembered for `source`: those chosen on it last time, else
 * all of them when layers were chosen. */
function rememberedLayers(source: { path: string; adjustments: Adjustments }, keys: string[]): string[] {
  const ids = (source.adjustments.masks ?? []).map((layer) => layer.id);
  if (!keys.includes('masks')) return [];
  if (lastLayers?.path === source.path) return ids.filter((id) => lastLayers!.ids.includes(id));
  return ids;
}

/** The remembered choice for `source`: its keys (processing versions only
 * when they were chosen, `RESPONSES_CHOSEN`: preferences from before the
 * picker list them without it) and its layers (`rememberedLayers`). */
function rememberedChoice(source: { path: string; adjustments: Adjustments }): SettingsChoice {
  const remembered = rememberedKeys();
  const keys = remembered.includes(RESPONSES_CHOSEN)
    ? remembered
    : remembered.filter((key) => !RESPONSE_KEYS.includes(key));
  return { keys, layerIds: rememberedLayers(source, keys) };
}

function rememberChoice(choice: SettingsChoice, source: string) {
  lastLayers = { path: source, ids: choice.layerIds };
  const { appSettings, handleSettingsChange } = useSettingsStore.getState();
  if (!appSettings?.copyPasteSettings) return;
  void handleSettingsChange({
    ...appSettings,
    copyPasteSettings: { ...appSettings.copyPasteSettings, includedAdjustments: choice.keys }
  });
}

/** Whether `path` is still the open, fully loaded photograph (an async
 * result may only reach the editor then). */
export function isCurrentEditorImage(path: string): boolean {
  const image = useEditorStore.getState().selectedImage;
  return image?.path === path && image.isReady;
}

/** Remember only what the command actually wrote. A successful writer
 * without receipts invalidates the old revision, even for a closed photo.
 * A failure must leave the previous expectation in force for retries. */
function writtenRevisions(paths: string[], failed: string[], result?: unknown) {
  const revisions = (result as Pick<RecipeBatch, 'revisions'> | undefined)?.revisions;
  const missed = new Set(failed);
  for (const path of paths) if (!missed.has(path)) rememberRevision(path, revisions?.[path]);
}

/** How a batch recipe write (`recipeWrite`) is submitted. */
type RecipeWrite<T> = {
  kind: string;
  failedOf: (result: T) => string[];
  preserveUnsaved?: boolean;
  step?: unknown;
  /** A long batch command (Auto, face retouch) that reports each photograph
   * it writes, given its tag (`countedForQuit`). */
  batch?: boolean;
  /** One more write to wait for, submitted before (`PhotoWrite.after`). */
  after?: Promise<unknown>;
};

/**
 * Submits a batch recipe write of `paths` (`mutation`) to their write
 * queues (utils/photoWrites): it runs after every write given before it for
 * any of them, the open photograph's scheduled editor save included, and is
 * announced once when settled (with `step`). Resolves as `mutation`;
 * `failedOf` names the photographs it could not write. With
 * `preserveUnsaved`, a recipe whose editor save failed is written first.
 * With `batch`, it is a long command given its tag (`mutation` takes it)
 * that reports each photograph it writes.
 */
export function recipeWrite<T>(
  paths: string[],
  mutation: (tag: string) => Promise<T>,
  { kind, failedOf, preserveUnsaved = true, step, batch = false, after }: RecipeWrite<T>
): Promise<T> {
  // An edit of one of them made before this write is saved before it.
  if (scheduledSave !== null && paths.some((path) => photoWriteKey(path) === photoWriteKey(scheduledSave!)))
    debouncedSave.flush();
  return submitPhotoWrite(
    paths,
    (id) => {
      // Its tag, from its batch entry (the one quitting finds it by).
      const tag = batch ? (photoBatches().get(id)?.tag ?? '') : '';
      const run = () => {
        const command = batch ? countedForQuit(id, mutation(tag)) : mutation(tag);
        // A rejected SaveFailure can still name a partially written selection.
        return command.catch((error) => {
          if (Array.isArray(error?.failed)) writtenRevisions(paths, error.failed);
          throw error;
        });
      };
      const unsaved = preserveUnsaved ? paths.filter((path) => unsavedRecipes.has(path)) : [];
      if (unsaved.length === 0) return run();
      // Every retry settles before this write does (or fails): a write after
      // it must not start beside a retry still running.
      return Promise.allSettled(
        unsaved.map(async (path) => {
          const recipe = unsavedRecipes.get(path)!;
          // A partial batch edit must not overwrite unrelated edits from a failed
          // save. Retry that complete recipe first, or leave it intact on failure.
          await writeUnsaved(path, recipe);
          if (unsavedRecipes.get(path) === recipe) unsavedRecipes.delete(path);
          recipeWritten([path], null);
        })
      ).then((retries) => {
        const failed = retries.find((retry) => retry.status === 'rejected');
        if (failed) throw failed.reason;
        return run();
      });
    },
    {
      kind,
      step,
      batch,
      after,
      failedOf(result) {
        const failed = failedOf(result);
        writtenRevisions(paths, failed, result);
        return failed;
      }
    }
  );
}

/** A batch command whose photographs it did not write counts for quitting
 * once it answers (it names some itself; its count holds back its last
 * ones). A failing one knows only why: then all of them fail, written or
 * not - quitting must not hide a change that may be lost. */
async function countedForQuit<T>(entry: number, command: Promise<T>): Promise<T> {
  try {
    const result = await command;
    batchPhotosReported(entry, 'reported no detail by the batch');
    return result;
  } catch (error) {
    batchPhotosReported(entry, `not written (${error instanceof Error ? error.message : String(error)})`);
    throw error;
  }
}

/** A photograph "Sync dust" left alone, and why (`sync_dust_spots`). */
export type DustSkipped = { path: string; reason: 'otherCamera' | 'unknownCamera' | 'otherFrame' };

/** "Sync dust to selected photos": the open photograph's Find Dust spots
 * (`adjustments`, as they stand, of `source`, which must still be open)
 * added to `paths` at the same sensor place, for photographs of the same
 * camera and frame only (src-tauri/src/spot_removal.rs
 * `sync_dust_spots`); one undo step. Resolves with the photographs not
 * written and those skipped. */
export async function syncDustToPaths(
  source: string,
  paths: string[],
  adjustments: Adjustments
): Promise<{ failed: string[]; skipped: DustSkipped[] }> {
  let skipped: DustSkipped[] = [];
  const failed = await recipeBatchAction(
    'sync',
    (step) =>
      recipeWrite(
        paths,
        () =>
          recordedBatch(
            invoke<RecipeBatch & { skipped: DustSkipped[] }>(Invokes.SyncDustSpots, {
              source,
              paths,
              jsAdjustments: adjustments
            }).then((batch) => {
              skipped = batch.skipped ?? [];
              return batch;
            }),
            paths,
            'sync dust'
          ),
        { kind: 'sync', failedOf: recordedFailed, step }
      ),
    paths
  );
  const written = paths.filter((path) => !failed.includes(path) && !skipped.some((s) => s.path === path));
  written.forEach((path) => unsavedRecipes.delete(path));
  recipeWritten(written, ['spots']);
  return { failed, skipped };
}

/** Level each selected frame in its own crop. Decode one frame at a time
 * and journal the successful analyses together, like a settings sync. */
export async function autoNegativePerFrame(
  paths: string[]
): Promise<{ updated: number; total: number; skipped: number }> {
  const targets = [...new Set(paths)];
  const total = targets.length;
  const epoch = libraryEpoch;
  const analyzed = new Map<string, { recipe: Adjustments; highlight: [number, number, number] }>();
  const active = () => epoch === libraryEpoch && !switchingLibrary;
  flushSliderDraft();
  debouncedSave.flush();
  // A Film Sync may still be queued even before its first photo write starts.
  await photoWritesAndStepsSettled();
  for (const path of targets) {
    if (!active()) break;
    try {
      const pending = await waitForPendingMetadataSave(path);
      const editor = useEditorStore.getState();
      const recipe = isCurrentEditorImage(path)
        ? editor.adjustments
        : pending === undefined
          ? (await invoke<ImageMetadata>(Invokes.LoadMetadata, { path })).adjustments
          : pending;
      if (!recipe?.negative || !active()) continue;
      const analysis = await analyzeNegativeAtPath(path, recipe);
      if (analysis) analyzed.set(path, { recipe, highlight: analysis.highlight });
    } catch {
      // An offline, missing or unreadable frame is left untouched.
    }
  }
  if (!active()) return { updated: 0, total, skipped: total };
  flushSliderDraft();
  const { selectedImage, adjustments } = useEditorStore.getState();
  if (selectedImage && analyzed.has(selectedImage.path)) {
    const { recipe } = analyzed.get(selectedImage.path)!;
    if (
      !selectedImage.isReady ||
      !sameAnalysisInputs(recipe, adjustments) ||
      !sameFilm(recipe.negative, adjustments.negative) ||
      recipe.negative?.type !== adjustments.negative?.type
    )
      analyzed.delete(selectedImage.path);
  }
  const ready = [...analyzed.keys()];
  if (!ready.length) return { updated: 0, total, skipped: total };
  const negativeHighlights = Object.fromEntries([...analyzed].map(([path, { highlight }]) => [path, highlight]));
  let updated = 0;
  await recipeBatchAction(
    'negativeLevels',
    async (order) => {
      if (!active()) return { failed: ready, changes: [] };
      ready.forEach((path) => globalImageCache.delete(path));
      const batch = await recipeWrite(
        ready,
        () =>
          recordedBatch(
            invoke<RecipeBatch>(Invokes.ApplyAdjustmentsToPaths, { paths: ready, adjustments: {}, negativeHighlights }),
            ready,
            'level negative frames',
            true
          ),
        { kind: 'negativeLevels', failedOf: recordedFailed, step: order }
      );
      const written = batch.changes.map(({ path }) => path);
      updated = written.length;
      written.forEach((path) => unsavedRecipes.delete(path));
      recipeWritten(written, ['negative']);
      await showWrittenRecipes(written, { order, skipOpen: false, direction: 'redo' }).catch((error) => {
        console.error('Could not refresh levelled negative frames:', error);
      });
      return batch;
    },
    ready
  ).catch((error) => console.error('Could not level negative frames:', error));
  return { updated, total, skipped: total - updated };
}

/** Auto measures every target on the backend and records its actual write,
 * including those whose Develop preview is still loading. */
export function autoAdjustPaths(paths: string[]) {
  if (paths.length === 0) return;
  const open = useEditorStore.getState().selectedImage;
  paths.forEach((path) => globalImageCache.delete(path));
  flushSliderDraft();
  return recipeBatchAction(
    'auto',
    async (step) => {
      const result = await recipeWrite(
        paths,
        (batch) =>
          recordedBatch(
            invoke<RecipeBatch>(Invokes.ApplyAutoAdjustmentsToPaths, { paths, batch }),
            paths,
            'apply auto adjustments'
          ),
        { kind: 'auto', failedOf: recordedFailed, step, batch: true }
      );
      const written = result.changes.map(({ path }) => path);
      recipeWritten(written, null);
      await showWrittenRecipes(written, {
        order: step,
        skipOpen: !open?.isReady || !isCurrentEditorImage(open.path),
        direction: 'redo'
      }).catch((error) => noteWriteError(String(error)));
      return result;
    },
    paths
  ).catch((error) => noteWriteError(String(error)));
}

/** Shows the recipes `written` on the open photograph (unless `shown`
 * says its editor travelled them itself; a changed one becomes an entry of
 * its History with the step's undo order) and on the Library's active one. */
async function showWrittenRecipes(written: string[], shown?: RecipeShown) {
  const { selectedImage } = useEditorStore.getState();
  if (
    selectedImage &&
    !shown?.skipOpen &&
    written.includes(selectedImage.path) &&
    isCurrentEditorImage(selectedImage.path)
  ) {
    const { path, isRaw, width, height } = selectedImage;
    const meta = await readSavedEdits(path);
    // As loading makes it (a never-edited one: its defaults, useImageLoader).
    const saved = meta.adjustments ?? null;
    // The open photo's camera data serve only when they were read (its saved
    // recipe was never edited: useImageLoader) for the same frame at the same
    // camera versions (`cameraLensRequest`).
    const sameCameraVersions = (other: unknown) => {
      const [a, b] = [cameraLensRequest(path, other, openedRecipe?.cameraFrame), cameraLensRequest(path, saved)];
      return a.frame === b.frame && a.caVersion === b.caVersion && a.geometryVersion === b.geometryVersion;
    };
    const camera =
      isRaw && neverEdited(saved)
        ? openedRecipe?.path === path && neverEdited(openedRecipe.saved) && sameCameraVersions(openedRecipe.saved)
          ? openedRecipe.camera
          : await invoke<CameraLens>(Invokes.GetCameraLensProfile, cameraLensRequest(path, saved)).catch(() => null)
        : null;
    if (isCurrentEditorImage(path)) {
      const crops = useEditorStore.getState().selectedImage?.cameraCrops;
      const defaults = useEditorStore.getState().selectedImage?.photoDefaults?.resolved ?? null;
      const normalized = editorRecipe(saved, !!isRaw, width, height, camera, crops, defaults);
      rememberOpenedRecipe(path, { saved, camera, crops, defaults, width, height, shown: normalized });
      const { adjustments, pushHistory } = useEditorStore.getState();
      markLoadedRecipe(normalized);
      rememberRevision(path, meta.recipeRevision);
      if (editsShown(path)) {
        debouncedSetHistory.cancel();
        useEditorStore.getState().setEditor({ adjustments: normalized });
        useEditorStore.getState().resetHistory(normalized);
      } else if (!sameAdjustmentValue(normalized, adjustments)) {
        debouncedSetHistory.flush();
        if (shown?.direction === 'undo') {
          // The recipe before the step goes under the current entry, which
          // becomes the step: Undo goes on to older steps, Redo re-applies it.
          useEditorStore.getState().setEditor((state) => {
            const orders = historyOrders(state.history);
            const at = state.historyIndex;
            const history = [...state.history.slice(0, at), normalized, ...state.history.slice(at)].slice(-50);
            const kept = [...orders.slice(0, at), orders[at] ?? 0, shown.order, ...orders.slice(at + 1)].slice(-50);
            setHistoryOrders(history, kept);
            return { history, historyIndex: history.indexOf(normalized), adjustments: normalized };
          });
        } else {
          useEditorStore.getState().setEditor({ adjustments: normalized });
          pushHistory(normalized, shown?.order);
        }
      }
    }
  }
  const { libraryActivePath, setLibrary } = useLibraryStore.getState();
  if (libraryActivePath && written.includes(libraryActivePath)) {
    const meta = await invoke<ImageMetadata>(Invokes.LoadMetadata, { path: libraryActivePath });
    if (useLibraryStore.getState().libraryActivePath === libraryActivePath)
      setLibrary({
        libraryActiveAdjustments:
          meta.adjustments && !meta.adjustments.is_null
            ? normalizeLoadedAdjustments(meta.adjustments, isRawInLibrary(libraryActivePath))
            : { ...INITIAL_ADJUSTMENTS }
      });
  }
}

/** Writes per-photo recipe values (series match and its undo/redo) after
 * each photo's pending save; the open photograph and the Library's active
 * one show the result. Resolves with each written photo's values before. */
async function writeRecipeValues(values: RecipeValues[], shown?: RecipeShown): Promise<RecipeValues[]> {
  const paths = values.map((value) => value.path);
  paths.forEach((path) => globalImageCache.delete(path));
  const result = await recipeWrite(
    paths,
    () =>
      invoke<{ before: RecipeValues[]; failure?: { message: string; failed: string[] }; unwritten?: string }>(
        Invokes.SetRecipeValues,
        { changes: values }
      ),
    { kind: 'recipeValues', failedOf: (written) => written.failure?.failed ?? [], step: shown?.order }
  );
  if (result.failure) notify.error(i18next.t('studio.seriesMatch.notSaved', { error: result.failure.message }));
  if (result.unwritten) notify.warning(result.unwritten);
  const written = result.before.map((before) => before.path);
  written.forEach((path) => unsavedRecipes.delete(path));
  for (const value of values) if (written.includes(value.path)) recipeWritten([value.path], Object.keys(value.values));
  await showWrittenRecipes(written, shown);
  return result.before;
}

/** Writes whole recipes back (the undo and redo of a batch edit), each
 * joining its photograph's write queue. Resolves with the photos written;
 * one not written keeps the recipe it should have as unsaved (quitting
 * names it; the next write of it retries it). */
async function replaceRecipes(
  recipes: { path: string; adjustments: unknown }[],
  shown: RecipeShown
): Promise<string[]> {
  const paths = recipes.map((recipe) => recipe.path);
  paths.forEach((path) => globalImageCache.delete(path));
  const linked = shown.skipOpen ? useEditorStore.getState() : null;
  const { changes, failed } = await recipeWrite(
    paths,
    () =>
      recordedBatch(
        invoke<RecipeBatch>(Invokes.ReplaceRecipes, {
          changes: recipes.map((recipe) => ({ ...recipe, ...expectedRecipe(recipe.path) })),
          ...quickTilesFor(paths)
        }),
        paths,
        'restore adjustments'
      ),
    { kind: 'restore', failedOf: recordedFailed, preserveUnsaved: false, step: shown.order }
  );
  const written = changes.map((change) => change.path);
  written.forEach((path) => unsavedRecipes.delete(path));
  recipeWritten(written, null);
  for (const { path, adjustments } of recipes) {
    if (!failed.includes(path)) continue;
    // The batch stays on the same stack for another Undo/Redo. If its
    // linked editor entry moved first, put it back too. Never roll back
    // an intervening edit or queue the rejected move for a later flush.
    const now = useEditorStore.getState();
    const undoing = shown.direction === 'undo';
    if (
      linked?.selectedImage?.path === path &&
      now.selectedImage?.path === path &&
      now.history === linked.history &&
      now.adjustments === linked.adjustments &&
      !now.historyPending &&
      editUndoOrder(now.history, now.historyIndex + (undoing ? 1 : 0)) === shown.order
    ) {
      markLoadedRecipe(now.history[now.historyIndex + (undoing ? 1 : -1)]);
      if (undoing) now.redo();
      else now.undo();
    } else if (!unreadableEdits(path)) unsavedRecipes.set(path, (adjustments ?? null) as Adjustments | null);
  }
  await showWrittenRecipes(written, shown);
  return written;
}
/** A recipe batch run outside the editor (the repair of a batch a crash cut
 * short, utils/interruptedBatches), on the photos' write queues after their
 * pending saves. A photograph of it open in Develop is closed first (its
 * edits written), as a file operation closes one it moves: no editor holds
 * an old recipe of it while the repair is written, and one opened meanwhile
 * reads its recipe after the repair. `whole`: the command writes whole
 * recipes (Undo the applied part), so an earlier failed save is not
 * written first; otherwise it is, and the command applies onto it. The
 * Library's active photograph then shows what was written. Resolves with
 * the photos not written. */
export async function writeRecipeRepair(
  paths: string[],
  command: string,
  args: Record<string, unknown>,
  { whole }: { whole: boolean }
): Promise<string[]> {
  const { selectedImage } = useEditorStore.getState();
  const keys = new Set(paths.map(photoWriteKey));
  if (selectedImage && keys.has(photoWriteKey(selectedImage.path))) closeOpenPhoto(selectedImage.path);
  paths.forEach((path) => globalImageCache.delete(path));
  const { changes, failed } = await recipeWrite(
    paths,
    () => recordedBatch(invoke<RecipeBatch>(command, args), paths, 'repair an interrupted batch', true),
    { kind: 'repair', failedOf: recordedFailed, preserveUnsaved: !whole }
  );
  const written = changes.map((change) => change.path);
  written.forEach((path) => unsavedRecipes.delete(path));
  recipeWritten(written, null);
  await showWrittenRecipes(written);
  return failed;
}

/** Closes the photograph open in Develop with its edits written (to the
 * Library, its tile active), so no editor holds an older recipe of it. */
function closeOpenPhoto(path: string) {
  flushSliderDraft();
  scheduleUnsavedEditorRecipe();
  debouncedSave.flush();
  debouncedSetHistory.flush();
  if (useUIStore.getState().activeView === 'editor') {
    useLibraryStore.getState().setLibrary({ libraryActivePath: path });
    useUIStore.getState().setUI({ activeView: 'library', slideDirection: 1 });
  }
  useEditorStore
    .getState()
    .setEditor({ selectedImage: null, zoom: 1, showOriginal: false, toolBefore: null, previewOverride: null });
}

/** Before a library write that may change any photograph's recipe (a
 * Lightroom or Capture One import): the photograph open in Develop is
 * closed, and every edit still to be written — its own, other writers'
 * (Edit All Selected) and saves that failed before, retried once — is
 * written first (`flushRecipeSaves`), so the write sees them as the
 * photographer's and no editor keeps an older recipe. Resolves with how
 * many photos still hold an edit no save could write: the write must not
 * run then (it would compare, and may replace, the older saved recipe). */
export async function closeOpenPhotoForLibraryWrite(): Promise<number> {
  const { selectedImage } = useEditorStore.getState();
  if (selectedImage) closeOpenPhoto(selectedImage.path);
  const notSaved = await flushRecipeSaves();
  return new Set([...notSaved, ...unsavedRecipes.keys()]).size;
}

/** Recipes a library write outside the editor changed (`paths`): cached
 * images of them are dropped, listeners hear of them and the Library's
 * active photograph shows them (their thumbnails are regenerated by the
 * write's command). */
export async function recipesChangedOutside(paths: string[]): Promise<void> {
  if (!paths.length) return;
  paths.forEach((path) => globalImageCache.delete(path));
  writtenRevisions(paths, []);
  recipeWritten(paths, null);
  await showWrittenRecipes(paths);
}

registerRecipeWriter(writeRecipeValues, replaceRecipes);

// A drag's last moves commit as it ends, before the final render.
useEditorStore.subscribe((state, previous) => {
  if (previous.isSliderDragging && !state.isSliderDragging) {
    flushSliderDraft();
    dragStart = null;
  }
});

/** The recipe a slider drag started from. The backend carries heal and clone
 * spots from it to each move's geometry, so a drag ends where one jump to the
 * final value would, not on the sum of its inexact drafts (G50SP2). */
let dragStart: { path: string; recipe: Adjustments } | null = null;

/** Commits a slider drag's draft (sliderDraft.ts) for `path`. */
function commitDraft(path: string, adjustments: Adjustments) {
  useEditorStore.getState().setEditor((state) => {
    if (state.selectedImage?.path !== path || state.adjustments === adjustments) return state;
    debouncedSetHistory(adjustments);
    return { adjustments };
  });
}

// A batch updates its open participant synchronously. Edit All must not
// spread that update a second time onto a different set of photographs.
let applyingBatch = false;
export const applyingRecipeBatch = () => applyingBatch;
function showBatchEdit(run: () => void) {
  const previous = applyingBatch;
  applyingBatch = true;
  try {
    run();
  } finally {
    applyingBatch = previous;
  }
}

/** The editor's own carry of heal and clone spots (`keepDrawnMasksOnPhoto`)
 * cannot compute the lens and perspective warp, which decides where a spot
 * stands and how wide it is in the photo. When an edit that turns, flips or
 * straightens the photo carried spots, the backend carries them again with
 * the engine's numbers (`keep_spots_on_photo`, as for a paste) and they
 * replace the editor's, in the recipe and in its history step, unless the
 * recipe has moved on since. */
/** A paste onto the open photo is not refined afterwards: its lens settings
 * resolve later and the batch's undo step holds the recipe as pasted, so a
 * late replacement would disagree with both. Its spots keep the editor's
 * carry (no warp), as before. */
function refineCarriedSpots(
  path: string,
  previous: Adjustments,
  from: Adjustments,
  requested: Adjustments,
  carried: Adjustments,
  width: number | undefined,
  height: number | undefined
) {
  if (
    applyingBatch ||
    !width ||
    !height ||
    carried === previous ||
    carried.spots === requested.spots ||
    !carried.spots?.length
  )
    return;
  const approximate = JSON.stringify(carried.spots);
  invoke<unknown[] | null>(Invokes.CarrySpotsForGeometry, { previous: from, next: requested, width, height })
    .then((exact) => {
      if (!exact || JSON.stringify(exact) === approximate) return;
      // A slider drag's newest recipe is its draft, not yet the store's.
      const draft = draftFor(path);
      if (draft && JSON.stringify(draft.spots) === approximate) {
        updateDraft(path, (recipe) => ({ ...recipe, spots: exact }) as Adjustments);
      }
      useEditorStore.getState().setEditor((state) => {
        if (state.selectedImage?.path !== path || JSON.stringify(state.adjustments.spots) !== approximate) return state;
        const fixed = { ...state.adjustments, spots: exact } as Adjustments;
        const history = state.history.map((entry, index) =>
          index === state.historyIndex && JSON.stringify(entry.spots) === approximate
            ? { ...entry, spots: exact }
            : entry
        ) as Adjustments[];
        if (state.historyPending) debouncedSetHistory(fixed);
        return { adjustments: fixed, history };
      });
    })
    .catch(() => {});
}

/** The editor's adjustment update outside React (history included). During a
 * slider drag the moves render as a draft and commit every COMMIT_INTERVAL_MS. */
export function updateAdjustments(value: AdjustmentsUpdate) {
  // A built-in look of an older reading that renders alike in the current
  // one moves to it before the edit (`promoteLookReading`), so black and
  // white, grading or a vignette set now render as on a new edit. An edit
  // that changes nothing stays no step.
  const apply = (prev: Adjustments) => {
    const base = promoteLookReading(prev);
    const next = typeof value === 'function' ? value(base) : { ...base, ...value };
    return next === base ? prev : next;
  };
  if (captured) {
    captured.adjustments = apply(captured.adjustments);
    return;
  }
  const current = useEditorStore.getState();
  const image = current.selectedImage;
  if (image?.isReady && current.isSliderDragging && !current.showOriginal && !current.previewOverride) {
    const prev = draftFor(image.path) ?? current.adjustments;
    if (dragStart?.path !== image.path) dragStart = { path: image.path, recipe: prev };
    const requested = apply(prev);
    const next = keepDrawnMasksOnPhoto(prev, requested, image.width, image.height);
    refineCarriedSpots(image.path, prev, dragStart.recipe, requested, next, image.width, image.height);
    if (next === prev || renderDraft(image.path, next, commitDraft)) return;
  }
  flushSliderDraft();
  dragStart = null;
  useEditorStore.getState().setEditor((state) => {
    if (!state.selectedImage?.isReady) return state;
    const prev = state.adjustments;
    // Drawn masks stay on the photo when this edit turns, flips or straightens it.
    const requested = apply(prev);
    const newAdjustments = keepDrawnMasksOnPhoto(
      prev,
      requested,
      state.selectedImage.width,
      state.selectedImage.height
    );
    refineCarriedSpots(
      state.selectedImage.path,
      prev,
      prev,
      requested,
      newAdjustments,
      state.selectedImage.width,
      state.selectedImage.height
    );
    // An update that changes nothing (a crop released where it was) is no step.
    if (newAdjustments === prev) return state;
    debouncedSetHistory(newAdjustments);
    return {
      adjustments: newAdjustments,
      ...(state.showOriginal || state.toolBefore
        ? { showOriginal: false, toolBefore: null, previewOverride: null }
        : {})
    };
  });
}

/** Adjustment updates caught by `adjustmentsAfter` instead of applied. */
let captured: { adjustments: Adjustments } | null = null;

/** Whether adjustment updates are being caught (`adjustmentsAfter`): a
 * tool's reset run for its per-tool before leaves view states alone. */
export const capturingAdjustments = () => captured !== null;

/**
 * The recipe `run`'s adjustment updates (updateAdjustments, any tool's
 * `setAdjustments`) would make of the current one, with none applied: no
 * recipe change, no history step. Null without a ready photograph.
 */
export function adjustmentsAfter(run: () => void): Adjustments | null {
  const state = useEditorStore.getState();
  if (!state.selectedImage?.isReady || captured) return null;
  captured = { adjustments: state.adjustments };
  try {
    run();
    return captured.adjustments;
  } finally {
    captured = null;
  }
}

/**
 * Per-tool before (Capture One's held reset): the photograph as `reset`
 * (the tool's own reset, on the photo or the active layer) would leave it,
 * shown in the preview only until endToolBefore. Not while another
 * preview (the whole before, a LUT hover) is on screen.
 */
export function startToolBefore(tool: string, reset: () => void): boolean {
  const state = useEditorStore.getState();
  if (state.showOriginal || state.previewOverride || state.isSliderDragging) return false;
  const without = adjustmentsAfter(reset);
  if (!without) return false;
  // A tool that lives in the RAW's decode (AI Denoise, the colour noise
  // base, …) would need the photograph developed again, seconds, not a held
  // look: the preview would keep the edit's decode under a "without" label.
  const image = state.selectedImage!;
  const develop = (recipe: Adjustments) => JSON.stringify(sourceDevelopToApply(image, recipe, false));
  if (develop(without) !== develop(state.adjustments)) return false;
  state.setEditor({ toolBefore: tool, previewOverride: without });
  return true;
}

/**
 * A slider's held label (UI-PEEK): the photograph as `set` (the slider set to
 * its default) would leave it, shown like the per-tool before until
 * endToolBefore: no recipe change, no history step. False when `set` changes
 * nothing or another preview is on screen.
 */
export function startValuePeek(name: string, set: () => void): boolean {
  const state = useEditorStore.getState();
  if (state.showOriginal || state.previewOverride || state.isSliderDragging) return false;
  const at = adjustmentsAfter(set);
  if (!at || at === state.adjustments) return false;
  return startToolBefore(name, () => updateAdjustments(() => at));
}

/** Ends the per-tool before; nothing happens when it is not showing. */
export function endToolBefore() {
  useEditorStore
    .getState()
    .setEditor((state) => (state.toolBefore ? { toolBefore: null, previewOverride: null } : state));
}

/**
 * Starts the held before peek (Lightroom's \ held down): the whole
 * photograph unedited (or as the snapshot compared with), framed like the
 * edit, until endBeforePeek. With the split on it covers both sides; the
 * split comes back on release.
 */
export function startBeforePeek(): boolean {
  let started = false;
  useEditorStore.getState().setEditor((state) => {
    if (!state.selectedImage?.isReady || state.showOriginal) return state;
    started = true;
    return { showOriginal: true, previewOverride: beforeAdjustments(state.adjustments) };
  });
  return started;
}

/** The whole-photograph before as a toggle (Lightroom's \): on until
 * toggled again or an edit; never a history step. */
export function toggleBeforeView() {
  if (useEditorStore.getState().showOriginal) endBeforePeek();
  else startBeforePeek();
}

/** Ends the held before peek; nothing happens when it is not showing. */
export function endBeforePeek() {
  useEditorStore
    .getState()
    .setEditor((state) => (state.showOriginal ? { showOriginal: false, previewOverride: null } : state));
}

let autoStraightenRunning: Promise<'done' | 'none' | 'stale'> | null = null;

/** A crop rotation gesture in progress (its angle lives outside the recipe
 * until release). */
const rotatingNow = () => {
  const { liveRotation, isRotationActive } = useEditorStore.getState();
  return isRotationActive || (liveRotation !== null && liveRotation !== undefined);
};

/** One Auto straighten request (handleAutoStraighten): the answer belongs to
 * the photograph and the frame it was asked for and is dropped when either
 * changed meanwhile — also in a drag's draft or a rotation gesture. */
async function runAutoStraightenOnce(
  setAdjustments: (value: AdjustmentsUpdate) => unknown
): Promise<'done' | 'none' | 'stale'> {
  // A slider drag's draft is committed first: the answer is for the frame
  // as it is shown.
  flushSliderDraft();
  const { selectedImage, adjustments } = useEditorStore.getState();
  const gestures = cropGestures();
  if (!selectedImage?.isReady || rotatingNow() || gestures.active) return 'stale';
  const asked = reframingInputs(adjustments as unknown as Record<string, unknown>);
  let result: { rotation: number; crop: Adjustments['crop'] } | null;
  try {
    result = await invoke(Invokes.CalculateAutoStraighten, { path: selectedImage.path, adjustments });
  } catch (err) {
    // The decode was another photograph's (auto_straighten.rs ANOTHER_PHOTO).
    if (errorCode(err) === 'stale') return 'stale';
    throw err;
  }
  const now = (draftFor(selectedImage.path) ?? useEditorStore.getState().adjustments) as unknown as Record<
    string,
    unknown
  >;
  // A crop drag since the request (its frame commits on release) too.
  const cropDragged = cropGestures().started !== gestures.started || cropGestures().active;
  if (!isCurrentEditorImage(selectedImage.path) || rotatingNow() || cropDragged || reframingInputs(now) !== asked) {
    return 'stale';
  }
  if (!result) return 'none';
  setAdjustments((prev: Adjustments) => ({ ...prev, rotation: result.rotation, crop: result.crop }));
  // The crop tool keeps this crop with this rotation (Editor's crop effect).
  useEditorStore.getState().setEditor({ autoStraightened: { rotation: result.rotation, crop: result.crop } });
  return 'done';
}

export function useEditorActions() {
  const setEditor = useEditorStore((s) => s.setEditor);

  const setAdjustments = useCallback((value: AdjustmentsUpdate) => updateAdjustments(value), [setEditor]);

  const handleRotate = useCallback(
    (degrees: number) => {
      const { selectedImage, adjustments } = useEditorStore.getState();
      const increment = degrees > 0 ? 1 : 3;
      const newAspectRatio =
        adjustments.aspectRatio && adjustments.aspectRatio !== 0 ? 1 / adjustments.aspectRatio : null;
      const newOrientationSteps = ((adjustments.orientationSteps || 0) + increment) % 4;
      const newCrop =
        selectedImage?.width && selectedImage?.height
          ? calculateCenteredCrop(selectedImage.width, selectedImage.height, newOrientationSteps, newAspectRatio)
          : null;

      setAdjustments((prev) => ({
        ...prev,
        aspectRatio: newAspectRatio,
        orientationSteps: newOrientationSteps,
        rotation: 0,
        crop: newCrop
      }));
    },
    [setAdjustments]
  );

  const handleAutoAdjustments = useCallback(async () => {
    const selectedImage = useEditorStore.getState().selectedImage;
    if (!selectedImage?.isReady) return;
    try {
      // The backend picks the auto method for the edit's base look.
      const current = useEditorStore.getState().adjustments;
      const toneMapper = current.toneMapper ?? null;
      // The curve choice (Base characteristics) is part of the rendering Auto predicts.
      const baseCurve = current.baseCurve ?? null;
      // So is the edit's baseline, which depends on its render version.
      const renderVersion = current.renderVersion ?? 1;
      const { autoBlackPoint, ...autoAdjustments }: Adjustments & { autoBlackPoint?: number } = await invoke(
        Invokes.CalculateAutoAdjustments,
        // A film negative's (or cropped photo's) Auto reads the positive inside
        // the crop (excluding film holders outside the frame).
        { toneMapper, baseCurve, renderVersion, jsAdjustments: current.negative || current.crop ? current : null }
      );
      if (!isCurrentEditorImage(selectedImage.path)) return;
      setAdjustments((prev: Adjustments) => ({
        ...prev,
        ...autoAdjustments,
        sectionVisibility: { ...prev.sectionVisibility, ...autoAdjustments.sectionVisibility },
        // Auto's Levels black point goes into the luma curve only while that
        // curve is untouched (same rule as merge_auto_adjustments in Rust).
        curves:
          autoBlackPoint !== undefined && isIdentityCurve(prev.curves?.luma)
            ? {
                ...prev.curves,
                luma: [
                  { x: autoBlackPoint, y: 0 },
                  { x: 255, y: 255 }
                ]
              }
            : prev.curves
      }));
    } catch (err) {
      notify.error(`Failed to apply auto adjustments: ${err}`);
    }
  }, [setAdjustments]);

  /** Auto straighten (the crop tool's Auto): the backend levels the photo
   * from its horizon or verticals and fits the crop without empty corners.
   * The answer belongs to the photograph and the frame it was asked for:
   * it is dropped when either changed meanwhile. One history step. */
  const handleAutoStraighten = useCallback((): Promise<'done' | 'none' | 'stale'> => {
    // One analysis at a time, whichever way it was asked for (button,
    // shortcut, menu): a second request joins the running one.
    autoStraightenRunning ??= runAutoStraightenOnce(setAdjustments).finally(() => {
      autoStraightenRunning = null;
    });
    return autoStraightenRunning;
  }, [setAdjustments]);

  // Background only: a layer's white balance is a relative local correction.
  const handleAutoWhiteBalance = useCallback(async () => {
    const selectedImage = useEditorStore.getState().selectedImage;
    if (!selectedImage?.isReady) return;
    try {
      const balance = await autoWhiteBalance(selectedImage, useEditorStore.getState().adjustments);
      if (!isCurrentEditorImage(selectedImage.path)) return;
      if (!balance) {
        notify.warn(i18next.t('studio.whiteBalance.toasts.needsPreview'));
        return;
      }
      setAdjustments((prev: Adjustments) => ({ ...prev, ...balance }));
    } catch (error) {
      notify.error(i18next.t('studio.whiteBalance.toasts.autoFailed', { error: String(error) }));
    }
  }, [setAdjustments]);

  // Before/After (Y): the split with Capture One's movable divider. A
  // held \ shows the whole photograph before on top of it (startBeforePeek).
  // The split is single-view only: asking for it in the multi view turns the
  // multi view off (N brings it back and turns the split off, see
  // MultiViewStage). The held peek works in the multi view too: it shows
  // the primary cell (the live editor) before.
  const setCompareMode = useCallback(
    (mode: CompareMode) => {
      setEditor((state) => {
        if (mode === 'off') return { splitView: false };
        const { appSettings, osPlatform } = useSettingsStore.getState();
        if (!state.selectedImage?.isReady || !splitViewAvailable(appSettings?.useWgpuRenderer, osPlatform))
          return state;
        const multiView = useMultiViewStore.getState();
        if (multiView.active) multiView.setEnabled(false);
        return {
          splitView: true,
          splitOrientation: mode,
          ...(state.showOriginal ? { showOriginal: false, previewOverride: null } : {})
        };
      });
    },
    [setEditor]
  );
  const toggleSplitView = useCallback(() => {
    const state = useEditorStore.getState();
    setCompareMode(state.splitView ? 'off' : state.splitOrientation);
  }, [setCompareMode]);
  const cycleCompareMode = useCallback(() => {
    const state = useEditorStore.getState();
    setCompareMode(nextCompareMode(state.splitView ? state.splitOrientation : 'off'));
  }, [setCompareMode]);
  /** A mode's own key: that mode, or off when it is on already. */
  const toggleCompareMode = useCallback(
    (mode: SplitOrientation) => {
      const state = useEditorStore.getState();
      setCompareMode(state.splitView && state.splitOrientation === mode ? 'off' : mode);
    },
    [setCompareMode]
  );

  const handleLutSelect = useCallback(
    async (path: string, isBuiltIn: boolean = false, displayName?: string) => {
      const image = useEditorStore.getState().selectedImage;
      if (!image?.isReady) return;
      try {
        const result: { size: number } = await invoke(Invokes.LoadAndParseLut, { path });
        const name = displayName ?? (path.split(/[\\/]/).pop() || 'LUT');
        if (!isCurrentEditorImage(image.path)) return;
        setAdjustments((prev: Adjustments) => ({
          ...prev,
          lutPath: path,
          lutName: name,
          lutSize: result.size,
          lutIntensity: 100,
          lutIsSceneReferred: isBuiltIn,
          // A LUT chosen now is read as a new edit reads it.
          lutVersion: LUT_VERSION,
          sectionVisibility: {
            ...(prev.sectionVisibility || INITIAL_ADJUSTMENTS.sectionVisibility),
            effects: true
          }
        }));
      } catch (err) {
        notify.error(`Failed to load LUT: ${err}`);
      }
    },
    [setAdjustments]
  );

  const setLutPreviewOverride = useCallback(
    (path: string | null, isBuiltIn: boolean = false) => {
      setEditor((state) => {
        if (!path) return { previewOverride: null };
        if (!state.selectedImage?.isReady) return state;
        const name = path.split(/[\\/]/).pop() || 'LUT';
        return {
          previewOverride: {
            ...state.adjustments,
            lutPath: path,
            lutName: name,
            lutIntensity: state.adjustments.lutIntensity,
            lutIsSceneReferred: isBuiltIn,
            lutVersion: LUT_VERSION
          }
        };
      });
    },
    [setEditor]
  );

  /** Reset: back to each photo's new edit, which starts from the user's
   * develop defaults for it; `neutral` (Reset to neutral): without them, and
   * it stays neutral when the defaults change. */
  const handleResetAdjustments = useCallback(
    (paths?: string[], neutral = false) => {
      const { multiSelectedPaths, libraryActivePath, setLibrary } = useLibraryStore.getState();
      const { selectedImage, pushHistory } = useEditorStore.getState();
      const open = selectedImage?.isReady ? selectedImage : null;
      const pathsToReset = paths || multiSelectedPaths;
      if (pathsToReset.length === 0) return;

      pathsToReset.forEach((p) => globalImageCache.delete(p));
      // The last edit stays a step of its own, before the reset.
      flushSliderDraft();
      debouncedSetHistory.flush();
      // One undo step for every photo reset; the open one's History entry
      // is its part of it.
      const openOrder = open && pathsToReset.includes(open.path) ? nextUndoOrder() : undefined;

      recipeBatchAction(
        'reset',
        (step) =>
          recipeWrite(
            pathsToReset,
            () =>
              recordedBatch(
                invoke(Invokes.ResetAdjustmentsForPaths, { paths: pathsToReset, neutral }),
                pathsToReset,
                'reset adjustments'
              ),
            { kind: 'reset', failedOf: recordedFailed, step }
          ),
        pathsToReset,
        openOrder
      )
        .then((failed) => {
          const reset = pathsToReset.filter((path) => !failed.includes(path));
          reset.forEach((path) => unsavedRecipes.delete(path));
          if (
            libraryActivePath &&
            reset.includes(libraryActivePath) &&
            useLibraryStore.getState().libraryActivePath === libraryActivePath
          )
            setLibrary({ libraryActiveAdjustments: { ...INITIAL_ADJUSTMENTS } });
          if (open && reset.includes(open.path) && isCurrentEditorImage(open.path)) {
            const aspect = open.width && open.height ? open.width / open.height : null;
            const start = { ...initialAdjustmentsFor(!!open.isRaw), aspectRatio: aspect, aiPatches: [] };
            const kept = withSourceFrameOf(
              neutral ? withoutDevelopDefaults(start) : withDevelopDefaults(start, open.photoDefaults?.resolved),
              useEditorStore.getState().adjustments
            );
            // Back to the camera's crop of its frame (src/utils/cameraCrop.ts).
            const resetData = open.isRaw ? withCameraCrop(kept, open.cameraCrops, open.width, open.height) : kept;
            // One undoable step, as in Capture One and Lightroom.
            debouncedSetHistory.flush();
            pushHistory(resetData, openOrder);
            showBatchEdit(() => setEditor({ adjustments: resetData }));
            if (open.isRaw) void withResetLensDefault(open.path, resetData);
          }
        })
        .catch((err) => notify.error(`Failed to reset adjustments: ${err}`));
    },
    [setEditor]
  );

  const handleAutoLensCorrection = useCallback(
    (paths?: string[]) => {
      const { multiSelectedPaths, libraryActivePath, setLibrary } = useLibraryStore.getState();
      const { selectedImage } = useEditorStore.getState();

      const pathsToUpdate =
        paths && paths.length > 0
          ? paths
          : multiSelectedPaths.length > 0
            ? multiSelectedPaths
            : selectedImage
              ? [selectedImage.path]
              : [];

      if (pathsToUpdate.length === 0) return;
      const open = selectedImage?.isReady ? selectedImage : null;

      pathsToUpdate.forEach((p) => globalImageCache.delete(p));
      flushSliderDraft();
      debouncedSetHistory.flush();
      const openOrder = open && pathsToUpdate.includes(open.path) ? nextUndoOrder() : undefined;

      recipeBatchAction(
        'lensCorrection',
        (step) =>
          recipeWrite(
            pathsToUpdate,
            () =>
              recordedBatch(
                invoke(Invokes.ApplyAutoLensCorrectionToPaths, { paths: pathsToUpdate }),
                pathsToUpdate,
                'apply auto lens correction'
              ),
            { kind: 'lens', failedOf: recordedFailed, step }
          ),
        pathsToUpdate,
        openOrder
      )
        .then(async (failed) => {
          const updated = pathsToUpdate.filter((path) => !failed.includes(path));
          updated.forEach((path) => unsavedRecipes.delete(path));
          if (open && updated.includes(open.path) && isCurrentEditorImage(open.path)) {
            const meta = await readSavedEdits(open.path);
            if (isCurrentEditorImage(open.path) && meta.adjustments && !meta.adjustments.is_null) {
              const normalized = normalizeLoadedAdjustments(meta.adjustments, open.isRaw);
              debouncedSetHistory.flush();
              markLoadedRecipe(normalized);
              showBatchEdit(() => setEditor({ adjustments: normalized }));
              rememberRevision(open.path, meta.recipeRevision);
              if (editsShown(open.path)) useEditorStore.getState().resetHistory(normalized);
              else useEditorStore.getState().pushHistory(normalized, openOrder);
            }
          }
          if (
            libraryActivePath &&
            updated.includes(libraryActivePath) &&
            useLibraryStore.getState().libraryActivePath === libraryActivePath
          ) {
            const meta = await invoke<ImageMetadata>(Invokes.LoadMetadata, { path: libraryActivePath });
            if (
              useLibraryStore.getState().libraryActivePath === libraryActivePath &&
              meta.adjustments &&
              !meta.adjustments.is_null
            ) {
              setLibrary({
                libraryActiveAdjustments: normalizeLoadedAdjustments(
                  meta.adjustments,
                  isRawInLibrary(libraryActivePath)
                )
              });
            }
          }
        })
        .catch((err) => notify.error(`Failed to apply auto lens correction: ${err}`));
    },
    [setEditor]
  );

  /** Applies some adjustments to `paths` (default: the selection, else the open
   * photo), saving each recipe after its pending save; resolves once saved.
   * An open photograph still loading is written like the others: its loader
   * reads its recipe again after this write (useImageLoader), so it never
   * shows the one before. `pasteFrom`: copied or synced from
   * that photograph, so the layers join each photograph's own and their AI
   * detections wait for each photograph (`masks::paste_layers`);
   * `replaceLayers`: they replace them (Edit all selected). Resolves with
   * the photographs not written; `quiet`: the caller tells the user. */
  const applyAdjustmentsToPaths = useCallback(
    (
      partial: Partial<Adjustments>,
      paths?: string[],
      {
        pasteFrom,
        replaceLayers = false,
        asChosen = false,
        style = null,
        label,
        undoStep = true,
        editAll,
        quiet = false
      }: {
        quiet?: boolean;
        pasteFrom?: string | null;
        replaceLayers?: boolean;
        asChosen?: boolean;
        style?: StyleOp | null;
        /** Its undo step's name (default: by `style` and `pasteFrom`). */
        label?: BatchLabel;
        /** The primary's own entry when spreading an Edit All step. */
        editAll?: EditAllStep;
        undoStep?: boolean;
      } = {}
    ) => {
      // Grain from before the structure choice (old presets, other photos)
      // keeps rendering Even on the photos it is applied to. The processing
      // versions values mean go along, unless the settings were chosen in the
      // picker (`asChosen`): those carry them only when chosen there, else
      // each photograph keeps its own (a never-edited one: a new edit's).
      // The frame of the RAW is never applied (src/utils/sourceFrame.ts).
      const { sourceFrameVersion: _frame, ...photoFree } = partial;
      // A LUT from before its reading's key keeps the earlier reading.
      const grain = withGrainStructure(withLutVersion(photoFree));
      let adjustmentsToApply = asChosen
        ? grain
        : withColourVersions(
            withBwVersion(
              withVibranceVersion(
                withDetailVersions(
                  withDiffractionVersion(
                    withLumaNoiseVersion(
                      withSharpenVersion(withAiDenoiseVersion(withWhiteBalanceVersions(withLegacyGrainVersion(grain))))
                    )
                  )
                )
              )
            )
          );
      // A style's curves as loading makes them (src/utils/appliedStyle.ts).
      if (style && !style.remove) adjustmentsToApply = withLoadedCurves(adjustmentsToApply);
      const { selectedImage, adjustments } = useEditorStore.getState();
      const { multiSelectedPaths } = useLibraryStore.getState();
      const pathsToUpdate =
        paths || (multiSelectedPaths.length > 0 ? multiSelectedPaths : selectedImage ? [selectedImage.path] : []);
      if (pathsToUpdate.length === 0) return;

      pathsToUpdate.forEach((p) => globalImageCache.delete(p));

      // Copied or synced settings (`pasteFrom`): the open photograph gets
      // them as an edit at once, made by the rules the backend pastes onto
      // the others with (`pastedOpen`), saved as every edit.
      const open = selectedImage?.isReady && pathsToUpdate.includes(selectedImage.path) ? selectedImage : null;
      const paste = pasteFrom
        ? { source: pasteFrom, replaceLayers, ...(asChosen ? { asChosen, newEdit: newEditResponses() } : {}) }
        : null;
      const presetWithAiMasks = adjustmentsToApply.masks?.some((layer) =>
        layer.subMasks.some((sub) => DETECTED_TYPES.has(sub.type))
      );
      // A style is taken back from the open photo by its editor's recipe
      // (the saved one may be behind it).
      // A retry still belongs to the original batch even if a target is
      // now open. Use the batch receipt for it too, then show what was saved.
      const pastedOntoOpen = Boolean(!editAll?.retry && open && (paste || presetWithAiMasks || style));
      /** The open photograph's writes before the paste (the batch waits for them). */
      let openSaved: Promise<unknown> | undefined;
      /** The open photograph when it could not take the paste (told already). */
      let openNotPasted: string[] = [];
      // The open photograph's History entry for this edit (its own step,
      // made at once) is its part of the batch's undo step.
      debouncedSetHistory.flush();
      const orderBefore = open ? currentEditOrder() : 0;
      flushSliderDraft();
      const openBefore = useEditorStore.getState().adjustments;
      if (open && pastedOntoOpen) {
        // Its save still waiting (the recipe it opened with, edits before)
        // goes ahead of the batch: the batch's record of how it was before
        // must not take that save for its own paste (crate batch_journal).
        debouncedSave.flush();
        openSaved = photoWritesSettled(open.path)?.catch(() => undefined);
        // At once, as one step: a drag's moves since the last commit are
        // part of the edit it is pasted onto.
        flushSliderDraft();
        const current = useEditorStore.getState().adjustments;
        const styleHere = style?.remove && appliedStyleOf(current)?.id !== style.id ? null : style;
        // Preset layers replace the photo's layers, with the same fresh
        // detections as paste. Save the open photo through its editor only:
        // a parallel batch write could replace a newly completed detection.
        const merged = style && !styleHere ? null : pastedOpen(open, current, adjustmentsToApply, paste, styleHere);
        // (Nor one shown without its saved edits: its save is refused.)
        const refused = !unsavedRecipes.has(open.path) && unreadableEdits(open.path);
        if (merged ? refused : !(style && !styleHere)) openNotPasted = [open.path];
        if (merged && !refused) {
          // (Taking a style back leaves the lens: it is the photo's own.)
          const unresolved = withPastedLensUnresolved(merged, current, adjustmentsToApply);
          // The style's record, of the recipe as shown (its lens data waiting).
          const without = styleHere && !styleHere.remove ? revertStyle(current).recipe : null;
          // The style's values as written onto this photo (in its responses),
          // recorded from the versions the paste kept as it stated them.
          const styleValues =
            styleHere && !styleHere.remove
              ? expressPastedSettings(adjustmentsToApply, {
                  ...openPasteTarget(open.path, without!, true),
                  isRaw: open.isRaw,
                  replaceLayers: false,
                  mergeGroups: true
                })
              : null;
          const next = styleValues
            ? recordStyle(
                withKeptVersions(without!, adjustmentsToApply, styleValues),
                unresolved,
                styleValues,
                styleHere!.id
              )
            : unresolved;
          debouncedSetHistory.flush();
          showBatchEdit(() => setAdjustments(() => next));
          // Its own step also during a drag (not one of its moves).
          flushSliderDraft();
          debouncedSetHistory.flush();
          const pastedStep = useEditorStore.getState().adjustments;
          if (unresolved !== merged) void resolvePastedLens(open.path, pastedStep);
        }
      } else if (open && !editAll?.retry) {
        const values = expressPastedSettings(adjustmentsToApply, {
          ...openPasteTarget(open.path, adjustments),
          isRaw: open.isRaw,
          replaceLayers: false
        });
        // A preset's layers join the photo's own (`joinedLayers`).
        if (values.masks) values.masks = joinedLayers(adjustments.masks, values.masks);
        // Onto the recipe with its look's reading moved where that renders
        // alike, as the backend writes the others; a preset's LUT choice
        // brings its own reading.
        showBatchEdit(() => setAdjustments((prev) => ({ ...prev, ...values })));
        // Its History entry now, so it is the open photograph's part of the
        // batch's undo step (not a later step of its own).
        debouncedSetHistory.flush();
      }
      // In the Library the open photograph is only the active one: nothing
      // there computes its new AI selections, so the background queue does
      // after its save, as for the others (the batch queues those).
      if (open && pastedOntoOpen && presetWithAiMasks && useUIStore.getState().activeView !== 'editor') {
        queueOpenSelections(open.path);
      }
      const others = pastedOntoOpen ? pathsToUpdate.filter((path) => path !== open!.path) : pathsToUpdate;
      if (others.length === 0) return Promise.resolve(openNotPasted);
      const openOrder = editAll?.order ?? (open && currentEditOrder() !== orderBefore ? currentEditOrder() : undefined);
      // The open photograph's own part, so the step can also take it back
      // once another photograph is open. (Not one shown without its saved
      // edits: its save is refused, and this would replace them.)
      const openChange =
        editAll?.primary ??
        (open && openOrder !== undefined && pastedOntoOpen && !unreadableEdits(open.path)
          ? {
              path: open.path,
              before: beforeBatch(open.path, openBefore),
              after: withFrameSize(useEditorStore.getState().adjustments, open.width, open.height)
            }
          : undefined);
      // A photograph opened meanwhile reads its recipe after this write.
      const writeBatch = (step?: number) =>
        recipeWrite(
          others,
          () =>
            recordedBatch(
              invoke<RecipeBatch>(Invokes.ApplyAdjustmentsToPaths, {
                paths: others,
                adjustments: adjustmentsToApply,
                ...(paste ? { paste } : {}),
                ...(style ? { style } : {}),
                // Recorded with the batch a crash may cut short (the editor
                // writes its own part).
                ...(pastedOntoOpen ? { open: open!.path } : {}),
                ...quickTilesFor(pathsToUpdate)
              }),
              others,
              'paste adjustments',
              quiet
            ),
          { kind: style ? 'style' : paste ? 'paste' : 'preset', failedOf: recordedFailed, step, after: openSaved }
        );
      const written = editAll?.retry
        ? retryRecipeBatch(editAll.order, others, writeBatch)
        : undoStep
          ? recipeBatchAction(
              label ?? (editAll ? 'sync' : style ? 'style' : pasteFrom ? 'paste' : 'apply'),
              writeBatch,
              openChange ? [...others, openChange.path] : others,
              openOrder,
              openChange
            )
          : writeBatch().then(({ failed }) => failed);
      return written
        .then(async (failed) => {
          const updated = others.filter((path) => !failed.includes(path));
          updated.forEach((path) => unsavedRecipes.delete(path));
          recipeWritten(updated, Object.keys(adjustmentsToApply));
          // (One that was still loading reads its whole recipe itself.)
          if (editAll?.retry && open && updated.includes(open.path)) {
            await showWrittenRecipes(updated, { order: editAll.order, skipOpen: false, direction: 'redo' }).catch(
              (error) => noteWriteError(String(error))
            );
          } else if (open && !pastedOntoOpen && updated.includes(open.path) && isCurrentEditorImage(open.path)) {
            invoke<ImageMetadata>(Invokes.LoadMetadata, { path: open.path }).then((meta) => {
              if (isCurrentEditorImage(open.path) && meta.adjustments) {
                setAdjustments((prev: Adjustments) => ({
                  ...prev,
                  lensMaker: meta.adjustments!.lensMaker,
                  lensModel: meta.adjustments!.lensModel,
                  lensDistortionParams: meta.adjustments!.lensDistortionParams
                }));
              }
            });
          }
          const missed = [...openNotPasted, ...failed];
          if (paste && !quiet && !editAll) notePartialPaste(pathsToUpdate.length, missed);
          return missed;
        })
        .catch((err) => {
          if (!quiet && !others.some((path) => unreadableEdits(path)))
            notify.error(`Failed to paste adjustments: ${err}`);
          return [...openNotPasted, ...others];
        });
    },
    [setAdjustments]
  );

  /** Lightroom's Copy Settings: the picker (which tools, which layers; the
   * choice is remembered) puts the chosen settings of the Library's active
   * selection, the open Develop photo or an explicit path on the clipboard. `quick`
   * (Option-click): with the choice of last time, without the picker. */
  const handleCopyAdjustments = useCallback(
    async (pathOrEvent?: string | SyntheticEvent, { quick = false }: { quick?: boolean } = {}) => {
      let path = typeof pathOrEvent === 'string' ? pathOrEvent : undefined;
      if (!path) {
        if (useUIStore.getState().activeView === 'library') {
          const { libraryActivePath, multiSelectedPaths } = useLibraryStore.getState();
          path =
            libraryActivePath && multiSelectedPaths.includes(libraryActivePath)
              ? libraryActivePath
              : multiSelectedPaths[0];
        } else {
          path = useEditorStore.getState().selectedImage?.path;
        }
      }
      if (!path) return;
      const source = await settingsSource(path);
      if (!source) return;
      const copy = (choice: SettingsChoice) => {
        rememberChoice(choice, source.path);
        const chosen = withSourceFrames(
          chosenSettings(source.adjustments, choice.keys, choice.layerIds, isRawPhoto(source.path)),
          source
        );
        useEditorStore.getState().setEditor({ copiedAdjustments: chosen as Adjustments, copiedFrom: source.path });
        useProcessStore.getState().setProcess({ isCopied: true });
      };
      if (quick) copy(rememberedChoice(source));
      else
        useCopySettingsDialog.getState().open({
          mode: 'copy',
          source,
          targets: [],
          remembered: rememberedKeys(),
          rememberedLayers: rememberedChoice(source).layerIds,
          onChoose: copy
        });
    },
    []
  );

  /** Pastes the clipboard (exactly the settings chosen when copying) onto
   * `paths` (default: the selection, else the open photo). */
  const handlePasteAdjustments = useCallback(
    (paths?: string[]) => {
      const { copiedAdjustments, copiedFrom } = useEditorStore.getState();
      if (!copiedAdjustments || Object.keys(copiedAdjustments).length === 0) return;
      // Said to be pasted once every photograph is written (those that are
      // not are named by the write).
      void applyAdjustmentsToPaths(copiedAdjustments, paths, { pasteFrom: copiedFrom, asChosen: true })?.then(
        (failed) => {
          if (failed.length === 0) useProcessStore.getState().setProcess({ isPasted: true });
        }
      );
      noteTool('copySettings');
    },
    [applyAdjustmentsToPaths]
  );

  /** Lightroom's Sync Settings: the open photo's chosen settings onto the
   * other selected photographs now (the same picker; `quick`: the choice of
   * last time). */
  const handleSyncSettings = useCallback(
    async ({ quick = false }: { quick?: boolean } = {}) => {
      const open = useEditorStore.getState().selectedImage;
      if (!open?.isReady) return;
      const targets = useLibraryStore.getState().multiSelectedPaths.filter((path) => path !== open.path);
      if (targets.length === 0) return;
      const source = await settingsSource(open.path);
      if (!source) return;
      const sync = (choice: SettingsChoice) => {
        rememberChoice(choice, source.path);
        const chosen = withSourceFrames(
          chosenSettings(source.adjustments, choice.keys, choice.layerIds, isRawPhoto(source.path)),
          source
        );
        if (Object.keys(chosen).length > 0) {
          applyAdjustmentsToPaths(chosen, targets, { pasteFrom: source.path, asChosen: true, label: 'sync' });
          noteTool('copySettings');
        }
      };
      if (quick) sync(rememberedChoice(source));
      else
        useCopySettingsDialog.getState().open({
          mode: 'sync',
          source,
          targets,
          remembered: rememberedKeys(),
          rememberedLayers: rememberedChoice(source).layerIds,
          onChoose: sync
        });
    },
    [applyAdjustmentsToPaths]
  );

  /** Lightroom's Previous: the settings of the photograph open before this
   * one, as last chosen in the picker, onto `paths` (default: the
   * selection, else the open photo). */
  const handlePasteFromPrevious = useCallback(
    async (paths?: string[]) => {
      const { previousPhoto, selectedImage } = useEditorStore.getState();
      if (!previousPhoto || previousPhoto === selectedImage?.path) return;
      // The photographs meant now, not those selected when the source is read.
      const { multiSelectedPaths } = useLibraryStore.getState();
      const targets =
        paths ?? (multiSelectedPaths.length > 0 ? multiSelectedPaths : selectedImage ? [selectedImage.path] : []);
      const source = await settingsSource(previousPhoto);
      if (!source) return;
      const choice = rememberedChoice(source);
      const applied = withSourceFrames(
        chosenSettings(source.adjustments, choice.keys, choice.layerIds, isRawPhoto(source.path)),
        source
      );
      if (Object.keys(applied).length > 0)
        applyAdjustmentsToPaths(applied, targets, { pasteFrom: source.path, asChosen: true });
    },
    [applyAdjustmentsToPaths]
  );

  /** `belowFit`: a zoom menu level, which may show the photograph smaller
   * than fit (Lightroom's 1:4); every other zoom stops at fit. */
  const handleZoomChange = useCallback((zoomValue: number, fitToWindow: boolean = false, belowFit = false) => {
    const { originalSize, baseRenderSize, adjustments } = useEditorStore.getState();
    const dpr = typeof window !== 'undefined' ? window.devicePixelRatio || 1 : 1;

    // What the viewer fits (the crop, or in the crop tool the whole frame in
    // its box) and its size at fit; a zoom level counts its pixels.
    const frame = zoomFrame(
      originalSize,
      adjustments,
      baseRenderSize,
      useUIStore.getState().activePanel === Panel.Crop
    );

    // The transform's scale: 1 is fit. No lower bound here but fit (below): a
    // large photograph in a small view (a multi view cell) fits at well under
    // 10 %, and a floor there zoomed it in past its cell.
    const transformZoom = fitToWindow ? 1.0 : zoomTransformScale(zoomValue, dpr, frame);
    // Never below fit (zoom 1, with the proof margin when it is on) but
    // for a zoom menu level below it.
    const { zoomRequests } = useEditorStore.getState();
    // Other zooms stop at fit, or at a level below it already shown, so
    // Zoom Out there never enlarges the photograph.
    const shownZoom = useEditorStore.getState().zoom;
    const floor =
      belowFit && !fitToWindow
        ? Math.min(1, Math.max(transformZoom, 0.01))
        : !fitToWindow && shownZoom > 0 && shownZoom < 1
          ? shownZoom
          : undefined;
    useEditorStore
      .getState()
      .setEditor({ zoom: clampViewerZoom(transformZoom, floor), zoomRequests: zoomRequests + 1 });
  }, []);

  return {
    setAdjustments,
    handleRotate,
    handleAutoAdjustments,
    handleAutoWhiteBalance,
    handleAutoStraighten,
    handleLutSelect,
    setLutPreviewOverride,
    handleResetAdjustments,
    handleAutoLensCorrection,
    handleCopyAdjustments,
    handlePasteAdjustments,
    handleSyncSettings,
    handlePasteFromPrevious,
    applyAdjustmentsToPaths,
    handleZoomChange,
    toggleSplitView,
    setCompareMode,
    cycleCompareMode,
    toggleCompareMode
  };
}
