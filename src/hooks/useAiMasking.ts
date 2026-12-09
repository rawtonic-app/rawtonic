import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  isAiTaskCancelled,
  isModelsMissing,
  isPhotoChanged,
  noteBackgroundAiError,
  toastAiError
} from '../utils/aiErrors';
import { historyOrders, setHistoryOrders } from '../utils/undoOrder';
import { errorMessage } from '../shared/ipc/errors';
import { DETECT_PENDING, detectionPending } from '../utils/settingsClipboard';
import {
  selectionsToDetectAgain,
  settleMigrated,
  withDetectedAgain,
  type MigratedKind,
  type MigratedSelection
} from '../utils/migratedSelections';
import i18n from 'i18next';
import { notify } from '../activity/notify';
import { debouncedSetHistory, useEditorStore } from '../store/useEditorStore';
import { aiMaskModeKey, type AiMaskModeKind, useProcessStore } from '../store/useProcessStore';
import { useUIStore } from '../store/useUIStore';
import { useEditorActions } from './useEditorActions';
import { updateDraft } from '../utils/sliderDraft';
import { Adjustments, INITIAL_MASK_ADJUSTMENTS, MaskContainer, Coord } from '../utils/adjustments';
import { Mask, SubMask } from '../components/panel/right/Masks';
import { Invokes, Panel } from '../components/ui/AppProperties';
import { GEOMETRY_KEYS, ORIENTATION_KEYS } from '../utils/geometryKeys';
import type { ObjectPrompt } from '../utils/objectPrompts';

/** The adjustments that warp the photo before its orientation (the engine's
 * `GEOMETRY_KEYS`): AI masks are computed in, and record, this frame. Upright
 * and guided perspective belong to it as much as the lens: without them the
 * masks were computed on the unrectified photo and sat off it. */
export const getTransformAdjustments = (adj: Adjustments) =>
  Object.fromEntries(GEOMETRY_KEYS.map((key) => [key, adj[key]])) as Pick<Adjustments, (typeof GEOMETRY_KEYS)[number]>;

/** An imported Lightroom spot or red eye correction not yet placed (`lrNormalized`). */
const isUnplacedRetouch = (item: unknown) => !!(item as { lrNormalized?: unknown } | undefined)?.lrNormalized;

/** What placing a photo's pending Lightroom spots and red eyes depends on:
 * its geometry and those items; empty without any. */
const retouchBasis = (a: Adjustments) => {
  const spots = (a.spots ?? []).filter(isUnplacedRetouch);
  const redEyes = (a.redEyes ?? []).filter(isUnplacedRetouch);
  if (spots.length === 0 && redEyes.length === 0) return '';
  return JSON.stringify([getTransformAdjustments(a), ORIENTATION_KEYS.map((key) => a[key]), spots, redEyes]);
};

/** The Subject and Sky masks computed ahead (`precompute_ai_foreground_mask`,
 * then `precompute_ai_sky_mask`): the photo and geometry asked for, the task
 * that runs now, whether the run is still going, and whether the
 * photographer asked for it by opening the masking tools (`asked`: the
 * backend starts it at once instead of after the decodes and with memory to
 * spare, `ai_ahead`). */
let maskPrecompute: { key: string; taskId: string; running: boolean; cancelled: boolean; asked: boolean } | null = null;

/** What a mask made ahead came to (`precompute_ai_foreground_mask`,
 * `precompute_ai_sky_mask`). */
type AheadMask = 'ready' | 'unavailable' | 'dropped';

/** What an Object selection request checks it still stands on: whether
 * the component is there, its mask, its prompts and a recipe's one box. */
interface ObjectSelection {
  exists: boolean;
  mask: unknown;
  prompts: string;
  bounds: string;
}

function objectSelection(subMaskId: string): ObjectSelection {
  const params = useEditorStore
    .getState()
    .adjustments.masks?.flatMap((c: MaskContainer) => c.subMasks)
    .find((sm: SubMask) => sm.id === subMaskId)?.parameters as Record<string, unknown> | undefined;
  return {
    exists: Boolean(params),
    mask: params?.maskDataBase64 ?? null,
    prompts: JSON.stringify(params?.prompts ?? null),
    bounds: JSON.stringify([params?.startX, params?.startY, params?.endX, params?.endY])
  };
}

const sameSelection = (a: ObjectSelection, b: ObjectSelection) =>
  a.exists === b.exists && a.mask === b.mask && a.prompts === b.prompts && a.bounds === b.bounds;

/** Object selections being computed, by photo and component: a press on
 * one of them waits for its mask (`objectSelectionBusy`), so prompts never
 * build on a result not in yet. */
const objectSelectionsComputing = new Set<string>();
const computingKey = (path: string, subMaskId: string) => JSON.stringify([path, subMaskId]);

/** Whether this photo's Object selection is still computing its mask. */
export const objectSelectionBusy = (path: string, subMaskId: string) =>
  objectSelectionsComputing.has(computingKey(path, subMaskId));

/** Set once the masking tools were used; read by later launches. */
const MASKS_USED_KEY = 'rawtonic.masks.used';
/** After recent masking use, a photo that stays open this long in Develop gets
 * Subject and Sky computed ahead (quick stepping skips it). The first photo of
 * a Develop visit does not wait. */
export const AI_MASKS_AHEAD_DELAY_MS = 500;
/** For someone who has not masked yet, the Subject and Sky models' GPU
 * kernels are built in the background once a decoded photo has stayed open
 * this long in Develop (`warmUpAiMaskModels`). */
export const AI_WARM_UP_DELAY_MS = 1000;
/** Once per launch, this long after the workspace shows (Library or
 * Develop), the same warm-up is asked for whoever uses the app: on a fresh
 * install or after a macOS update the first Subject click otherwise waits
 * 20-30 s for the kernels (AIMF1). The backend starts it after the start's
 * own shader compile, at the lowest priority, and skips models already
 * built. */
export const AI_WARM_UP_AT_LAUNCH_MS = 3000;
/** The backend drops the masking models after this long without masking use
 * while the masking tools are closed (`ai_lifecycle::IDLE_UNLOAD_TOOLS_CLOSED`;
 * five minutes while they are open, WINMEM1). */
export const AI_MODELS_IDLE_UNLOAD_MS = 60_000;
/** A photo opened in Develop this soon after the last masking use or the
 * masking tools' closing, whichever is later, gets its masks computed ahead
 * (with the tools open every photo does). Half the backend's idle time, so
 * stepping through photos after masking does not keep loading the models
 * that time would drop (WINMEM1 review r1). */
export const AI_MASKING_RECENT_MS = AI_MODELS_IDLE_UNLOAD_MS / 2;
/** Masking use is reported to the backend at most this often. */
const USE_REPORT_INTERVAL_MS = 30_000;
/** Event of `ai_lifecycle::UNLOADED_EVENT`. */
export const AI_MODELS_UNLOADED_EVENT = 'ai-models-unloaded';

/** `ai_commands::MEMORY_WAIT_EVENT`: a Subject or Sky mask, or an Object click
 * or box (OBJW1), asked for does not start for want of memory; it starts by
 * itself when memory is free (G74/BRK2).
 * `MEMORY_WAIT_END_EVENT` follows when that wait ends, however it ends. */
export const AI_MASK_MEMORY_WAIT_EVENT = 'ai-mask-memory-wait';
export const AI_MASK_MEMORY_WAIT_END_EVENT = 'ai-mask-memory-wait-end';
export interface AiMaskMemoryWait {
  path: string;
  kind: AiMaskModeKind;
}
const MEMORY_WAIT_TEXT = {
  subject: 'editor.ai.memoryWaitSubject',
  sky: 'editor.ai.memoryWaitSky',
  object: 'editor.ai.memoryWaitObject'
} as const satisfies Record<AiMaskModeKind, string>;
const memoryWaitNotice = (kind: AiMaskMemoryWait['kind']) => `ai-mask-memory-wait-${kind}`;
/** Waits for memory under way, by kind and photo. */
const memoryWaits = new Map<string, number>();
const waitKey = ({ path, kind }: AiMaskMemoryWait) => JSON.stringify([kind, path]);
/** The photo each kind's notice was shown for. */
const noticeFor = new Map<AiMaskMemoryWait['kind'], string>();

/** A mask waits for memory: the photographer is told when it is the open
 * photo's (one notice per kind while such a wait lasts). */
export function noteAiMaskMemoryWait(wait: AiMaskMemoryWait) {
  memoryWaits.set(waitKey(wait), (memoryWaits.get(waitKey(wait)) ?? 0) + 1);
  // The layer computing says it waits for memory (G74/BRK3).
  useProcessStore.getState().setAiMaskMode(aiMaskModeKey(wait.kind, wait.path), 'waitingMemory');
  if (useEditorStore.getState().selectedImage?.path !== wait.path) return;
  noticeFor.set(wait.kind, wait.path);
  notify.warn(i18n.t(MEMORY_WAIT_TEXT[wait.kind]), {
    toastId: memoryWaitNotice(wait.kind),
    source: 'ai'
  });
}

/** A wait for memory ended (the run started, was cancelled or its photo
 * changed): the notice goes when no wait of its kind for that photo is left. */
export function noteAiMaskMemoryWaitEnd(wait: AiMaskMemoryWait) {
  const left = Math.max(0, (memoryWaits.get(waitKey(wait)) ?? 0) - 1);
  if (left > 0) {
    memoryWaits.set(waitKey(wait), left);
    return;
  }
  memoryWaits.delete(waitKey(wait));
  const key = aiMaskModeKey(wait.kind, wait.path);
  if (useProcessStore.getState().aiMaskModes[key] === 'waitingMemory') {
    useProcessStore.getState().setAiMaskMode(key, null);
  }
  // Only the photo's own notice: another photo's may show under that id now.
  if (noticeFor.get(wait.kind) !== wait.path) return;
  noticeFor.delete(wait.kind);
  notify.dismiss(memoryWaitNotice(wait.kind));
}

/** `ai_commands::SLOW_MODE_EVENT`: a Subject or Sky mask asked for runs the
 * reduced plan, which fits in less memory and takes longer (36–42 s for
 * 51 MP on a 14 GB laptop); the layer computing says so until
 * `SLOW_MODE_END_EVENT` (G74/BRK3). */
export const AI_MASK_SLOW_MODE_EVENT = 'ai-mask-slow-mode';
export const AI_MASK_SLOW_MODE_END_EVENT = 'ai-mask-slow-mode-end';

export function noteAiMaskSlowMode(run: AiMaskMemoryWait) {
  useProcessStore.getState().setAiMaskMode(aiMaskModeKey(run.kind, run.path), 'slow');
}

export function noteAiMaskSlowModeEnd(run: AiMaskMemoryWait) {
  const key = aiMaskModeKey(run.kind, run.path);
  if (useProcessStore.getState().aiMaskModes[key] === 'slow') useProcessStore.getState().setAiMaskMode(key, null);
}

/** `ai_commands::FIRST_USE_EVENT`: a Subject or Sky mask asked for is its
 * model's first run on this computer, which waits for Core ML to build the
 * model's GPU kernels (20-30 s on a fresh install when the warm-up has not
 * built them yet, AIMF1); the layer computing says so until
 * `FIRST_USE_END_EVENT`. */
export const AI_MASK_FIRST_USE_EVENT = 'ai-mask-first-use';
export const AI_MASK_FIRST_USE_END_EVENT = 'ai-mask-first-use-end';

export function noteAiMaskFirstUse(run: AiMaskMemoryWait) {
  useProcessStore.getState().setAiMaskMode(aiMaskModeKey(run.kind, run.path), 'firstUse');
}

export function noteAiMaskFirstUseEnd(run: AiMaskMemoryWait) {
  const key = aiMaskModeKey(run.kind, run.path);
  if (useProcessStore.getState().aiMaskModes[key] === 'firstUse') useProcessStore.getState().setAiMaskMode(key, null);
}

/** Why the backend dropped the models (`ai_lifecycle::UnloadReason`). */
export type AiModelsUnloadReason = 'idle' | 'library' | 'memoryPressure';

/** Last masking use in this session (`Date.now()`), or null. */
let lastMaskingUse: number | null = null;
/** When the masking tools last closed in Develop (`Date.now()`), or null. */
let maskingToolsClosedAt: number | null = null;
let lastUseReported = 0;
/** The first photo of a Develop visit loads the models and gets its masks
 * ahead as soon as it is ready, for someone who used the masking tools before.
 * Cleared once such a run has finished (not cancelled by stepping on), by
 * masking use (then recent use decides) and by an idle or memory-pressure
 * unload; set again when the Library is shown. */
let firstPhotoOfVisit = true;
/** This launch asked for the warm-up (`warmUpAiMaskModelsAtLaunch`). */
let launchWarmUpAsked = false;
/** This Develop visit asked for the warm-up (`warmUpAiMaskModels`). */
let warmUpAsked = false;
/** The visit's first photo started its run at once; if the photo was left
 * before the run ended, later photos wait `AI_MASKS_AHEAD_DELAY_MS` as after
 * recent use (quick stepping skips them). */
let firstPhotoStarted = false;

/** Notes that the masking tools were used: for the next minutes every photo
 * opened in Develop gets Subject and Sky ahead and the backend keeps the
 * models; later launches load them on the first photo. */
export function noteMaskingToolsUsed() {
  const now = Date.now();
  lastMaskingUse = now;
  firstPhotoOfVisit = false;
  try {
    localStorage.setItem(MASKS_USED_KEY, '1');
  } catch {
    // Storage unavailable: only this session knows.
  }
  if (now - lastUseReported >= USE_REPORT_INTERVAL_MS) {
    lastUseReported = now;
    invoke(Invokes.NoteAiMaskUse).catch((err) => console.error('Failed to report masking use:', err));
  }
}

function maskingToolsUsedBefore() {
  try {
    return localStorage.getItem(MASKS_USED_KEY) === '1';
  } catch {
    return false;
  }
}

function maskingUsedRecently() {
  if (lastMaskingUse === null) return false;
  return Date.now() - Math.max(lastMaskingUse, maskingToolsClosedAt ?? 0) < AI_MASKING_RECENT_MS;
}

/** Whether the photo that just opened in Develop gets its masks computed
 * ahead (loading the models if needed): after recent masking use, or as the
 * first photo of a Develop visit when the masking tools were used before. */
function computeAheadOnOpen() {
  return maskingUsedRecently() || (firstPhotoOfVisit && maskingToolsUsedBefore());
}

/** The backend dropped the models (`ai-models-unloaded`). After an idle or
 * memory-pressure unload, opening photos no longer loads them again until
 * the masking tools are used (or the next Develop visit after the Library),
 * and recent use no longer counts either. */
export function handleAiModelsUnloaded(reason: AiModelsUnloadReason) {
  maskPrecompute = null;
  if (reason === 'idle' || reason === 'memoryPressure') {
    firstPhotoOfVisit = false;
    // The backend's idle time ended masking for now; outside the masking
    // tools it is a minute (WINMEM1): the next photos would otherwise load
    // the models again while the use still counts as recent.
    lastMaskingUse = null;
  }
}

/** The Library is shown: background runs stop, the backend drops the masking
 * models, and the next photo opened in Develop loads them again. */
export function leaveDevelop() {
  cancelAiMaskPrecompute();
  firstPhotoOfVisit = true;
  firstPhotoStarted = false;
  warmUpAsked = false;
  const reason: AiModelsUnloadReason = 'library';
  invoke(Invokes.UnloadAiModels, { reason }).catch((err) => console.error('Failed to unload the AI models:', err));
}

/** Loads the Subject and Sky models without computing anything (installed
 * models only); the first photo's masks, computed at once, are their first run. */
export function preloadAiMaskModels() {
  invoke(Invokes.PreloadAiMaskModels).catch((err) => console.error('Failed to load the mask models:', err));
}

/** Builds the Subject and Sky models' GPU kernels in the background, once
 * per Develop visit, for someone who has not masked yet: on a fresh install
 * Core ML compiles them on a model's first run (Subject 11-14 s), which the
 * first click would wait for. Installed models only; the backend skips
 * models that have run in this app before, and keeps none loaded. It goes
 * on when the Library shows (AIMF1). */
export function warmUpAiMaskModels() {
  if (warmUpAsked) return;
  warmUpAsked = true;
  const taskId = `mask-warm-up-${crypto.randomUUID()}`;
  invoke(Invokes.WarmUpAiMaskModels, { taskId }).catch((err) =>
    console.error('Failed to build the mask models ahead:', err)
  );
}

/** The launch's warm-up (`AI_WARM_UP_AT_LAUNCH_MS`): once per launch, for
 * everyone; it goes on in the Library (only memory pressure, an export's
 * turn or a compile a frame waits for stops it). */
export function warmUpAiMaskModelsAtLaunch() {
  if (launchWarmUpAsked) return;
  launchWarmUpAsked = true;
  const taskId = `mask-warm-up-${crypto.randomUUID()}`;
  invoke(Invokes.WarmUpAiMaskModels, { taskId }).catch((err) =>
    console.error('Failed to build the mask models ahead:', err)
  );
}

/** Landscape selections the editor asked for while the Landscape model was
 * not installed (its automatic detection downloads nothing), by request
 * key; asked again once a Landscape mask's settings installed the model
 * (`noteLandscapeModelReady`). */
const landscapeWaitingForModel = new Set<string>();
const landscapeModelListeners = new Set<() => void>();

/** The Landscape model is installed now (a Landscape mask's settings
 * downloaded it): selections waiting for it are asked for again. */
export function noteLandscapeModelReady() {
  if (landscapeWaitingForModel.size === 0) return;
  landscapeWaitingForModel.clear();
  landscapeModelListeners.forEach((listener) => listener());
}

/** Forgets the session state (tests). */
export function resetAiMaskSession() {
  memoryWaits.clear();
  useProcessStore.setState({ aiMaskModes: {} });
  noticeFor.clear();
  landscapeWaitingForModel.clear();
  cancelAiMaskPrecompute();
  lastMaskingUse = null;
  maskingToolsClosedAt = null;
  lastUseReported = 0;
  firstPhotoOfVisit = true;
  firstPhotoStarted = false;
  warmUpAsked = false;
  launchWarmUpAsked = false;
}

/**
 * Computes the open photo's Subject mask (BiRefNet), then its Sky mask
 * (UperNet), then SAM's encoding for object masks in the background, so
 * Subject, Background, Sky and object clicks answer at once (each run costs
 * about a second of GPU and CPU, and on Core ML a few GB of memory for a
 * moment). Loads the models if they are not loaded; only
 * with the models already installed. The backend caches the masks per photo
 * and geometry, and a click during a run waits for it. Not masking use by
 * itself (see `openMaskingTools`). `asked`: the photographer opened the
 * masking tools, so nothing waits for the decodes or for memory (made ahead,
 * the backend starts it only after the photo's full-resolution decodes and
 * with memory for its peak; G74/MEM18).
 */
export function precomputeAiMasks(asked = false) {
  const { selectedImage, adjustments } = useEditorStore.getState();
  if (!selectedImage?.path || !selectedImage.isReady) {
    console.info('AI masks: not requested ahead, the photo is not ready');
    return;
  }
  const jsAdjustments = getTransformAdjustments(adjustments);
  const path = selectedImage.path;
  const key = `${path}\n${JSON.stringify(jsAdjustments)}`;
  if (maskPrecompute?.key === key) {
    // Asked for now while it waits as work made ahead: it starts at once.
    if (asked && !maskPrecompute.asked && maskPrecompute.running) {
      maskPrecompute.asked = true;
      invoke(Invokes.AdmitAiAheadWork, { taskId: maskPrecompute.taskId }).catch((err) =>
        console.error('Failed to start the masks made ahead:', err)
      );
    }
    console.info('AI masks: not requested ahead again, already requested for this photo and geometry');
    return;
  }
  cancelAiMaskPrecompute();
  const run = {
    key,
    taskId: `subject-precompute-${crypto.randomUUID()}`,
    running: true,
    cancelled: false,
    asked
  };
  maskPrecompute = run;
  let failed = false;
  // The backend answers 'dropped' when it did not compute the mask for now
  // (made ahead, it was held too long for the photo's decodes or memory):
  // the later stages are left too, and the run may be asked for again
  // (opening the masking tools then asks for all of it). 'unavailable' (its
  // model is not installed, the photo changed) goes on with the next stage.
  let dropped = false;
  invoke<AheadMask>(Invokes.PrecomputeAiForegroundMask, { jsAdjustments, path, taskId: run.taskId, asked: run.asked })
    .then((done) => {
      if (done === 'dropped') dropped = true;
    })
    .catch((err) => {
      console.error('Failed to precompute the subject mask:', err);
      failed = true;
    })
    .then(() => {
      if (run.cancelled || dropped) return;
      // Subject ran for a photo that stayed open: the models are warm.
      firstPhotoOfVisit = false;
      run.taskId = `sky-precompute-${crypto.randomUUID()}`;
      return invoke<AheadMask>(Invokes.PrecomputeAiSkyMask, {
        jsAdjustments,
        path,
        taskId: run.taskId,
        asked: run.asked
      }).then((done) => {
        if (done === 'dropped') dropped = true;
      });
    })
    .catch((err) => {
      console.error('Failed to precompute the sky mask:', err);
      failed = true;
    })
    // SAM's encoding for object masks last: run beside Subject, the three
    // models' working memory added up (an app peak of about 10 GB on Core ML).
    // Asked for by opening the tools, it starts only with room for its peak
    // ('dropped' otherwise, asked for again on the next opening; MEMOE1).
    .then(() => {
      if (run.cancelled || dropped) return;
      run.taskId = `sam-precompute-${crypto.randomUUID()}`;
      return invoke<AheadMask>(Invokes.PrecomputeAiSubjectMask, {
        jsAdjustments,
        path,
        background: true,
        taskId: run.taskId,
        asked: run.asked
      }).then((done) => {
        if (done === 'dropped') dropped = true;
      });
    })
    .catch((err) => console.error('Failed to precompute the object mask encoding:', err))
    .finally(() => {
      run.running = false;
      // A failed or dropped run may be asked for again.
      if ((failed || dropped) && maskPrecompute === run) maskPrecompute = null;
    });
}

/** The masking tools are opened (the Layers tab, the layer panel's
 * selection buttons, a component menu): masking use, and the masks
 * computed at once (asked for: nothing waits for the decodes or memory). */
export function openMaskingTools() {
  // An explicit opening can fetch the Subject upgrade, even if the photo
  // is still loading or its masks were already computed ahead.
  invoke(Invokes.PrefetchLowPeakSubject).catch((err) => console.warn('Subject model prefetch failed:', err));
  noteMaskingToolsUsed();
  precomputeAiMasks(true);
}

/** The masking tools are pointed at (hover, focus) or open as a photo
 * opens: masking use, and the masks computed ahead (after the photo's
 * decodes, with memory to spare). */
export function pointAtMaskingTools() {
  noteMaskingToolsUsed();
  precomputeAiMasks(false);
}

/** Stops the background Subject/Sky run (the photo changed). */
export function cancelAiMaskPrecompute() {
  const run = maskPrecompute;
  maskPrecompute = null;
  if (run?.running) {
    run.cancelled = true;
    invoke(Invokes.CancelAiTask, { taskId: run.taskId }).catch((err) =>
      console.error('Failed to cancel the mask precompute:', err)
    );
  }
}

/** The models' lifecycle in the workspace: showing the Library unloads them,
 * the backend's own unloads (idle, memory pressure) stop loading them ahead,
 * their GPU kernels are built once in the background after launch
 * (`warmUpAiMaskModelsAtLaunch`), and asked again in Develop for someone who
 * has not masked (`warmUpAiMaskModels`; the backend skips what is built). */
export function useAiModelLifecycle(develop: boolean) {
  const wasDevelop = useRef(develop);
  const photoDecoded = useEditorStore((s) => !!s.selectedImage?.isDecoded);
  const photoPath = useEditorStore((s) => s.selectedImage?.path);
  const masksPanelOpen = useUIStore((s) => s.activePanel === Panel.Masks);
  // Someone who has not masked yet: nothing is loaded ahead, but the models'
  // GPU kernels are built once in the background, in Develop only (not in
  // the Library's loupe), after the photo's full decode (its frames first)
  // and only on a photo that stays open.
  // Once per launch, wherever the workspace starts.
  useEffect(() => {
    const timer = window.setTimeout(warmUpAiMaskModelsAtLaunch, AI_WARM_UP_AT_LAUNCH_MS);
    return () => window.clearTimeout(timer);
  }, []);
  useEffect(() => {
    if (!develop || !photoDecoded || !photoPath) return;
    if (masksPanelOpen || maskingUsedRecently() || maskingToolsUsedBefore()) return;
    const timer = window.setTimeout(warmUpAiMaskModels, AI_WARM_UP_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [develop, masksPanelOpen, photoDecoded, photoPath]);
  // The backend keeps the models longer while the masking tools are open
  // (`ai_lifecycle::IDLE_UNLOAD_TOOLS_CLOSED` otherwise, WINMEM1).
  // The Masks panel stays open on Detail, Color and Retouch for layer sliders.
  // Those tabs normally count as closed (MASKUN1), but ImageCanvas still
  // accepts prompts for the active Object component there.
  const outsideMaskTab = useEditorStore((s) => s.maskOverlayOutsideMaskTab);
  const objectPromptActive = useEditorStore(
    (s) =>
      s.adjustments.masks
        ?.find((layer) => layer.id === s.activeMaskContainerId)
        ?.subMasks.find((component) => component.id === s.activeMaskId)?.type === Mask.AiSubject
  );
  const maskingToolsOpen = develop && masksPanelOpen && (!outsideMaskTab || objectPromptActive);
  useEffect(() => {
    invoke(Invokes.NoteAiMaskingTools, { open: maskingToolsOpen }).catch((err) =>
      console.error('Failed to report the masking tools:', err)
    );
  }, [maskingToolsOpen]);
  useEffect(() => {
    if (wasDevelop.current && !develop) leaveDevelop();
    // Entering Develop (or starting in it): the models start loading at once,
    // beside the photo's decoding, when its first photo will compute ahead.
    if (develop) {
      if (computeAheadOnOpen()) preloadAiMaskModels();
      else console.info('AI masks: models not requested ahead, masking is inactive for this Develop visit');
    }
    wasDevelop.current = develop;
  }, [develop]);
  useEffect(() => {
    let stop: (() => void) | undefined;
    let unmounted = false;
    listen<AiModelsUnloadReason>(AI_MODELS_UNLOADED_EVENT, (event) => handleAiModelsUnloaded(event.payload))
      .then((unlisten) => {
        if (unmounted) unlisten();
        else stop = unlisten;
      })
      .catch((err) => console.error('Failed to listen for AI model unloads:', err));
    return () => {
      unmounted = true;
      stop?.();
    };
  }, []);
  useEffect(() => {
    const stops: (() => void)[] = [];
    let unmounted = false;
    for (const [name, handle] of [
      [AI_MASK_MEMORY_WAIT_EVENT, noteAiMaskMemoryWait],
      [AI_MASK_MEMORY_WAIT_END_EVENT, noteAiMaskMemoryWaitEnd],
      [AI_MASK_SLOW_MODE_EVENT, noteAiMaskSlowMode],
      [AI_MASK_SLOW_MODE_END_EVENT, noteAiMaskSlowModeEnd],
      [AI_MASK_FIRST_USE_EVENT, noteAiMaskFirstUse],
      [AI_MASK_FIRST_USE_END_EVENT, noteAiMaskFirstUseEnd]
    ] as const) {
      listen<AiMaskMemoryWait>(name, (event) => handle(event.payload))
        .then((unlisten) => {
          if (unmounted) unlisten();
          else stops.push(unlisten);
        })
        .catch((err) => console.error('Failed to listen for AI mask memory waits:', err));
    }
    return () => {
      unmounted = true;
      stops.forEach((stop) => stop());
    };
  }, []);
}

/** A depth range's limits: applied when it renders, so values changed while
 * its depth map computes are kept over the ones the request echoes back. */
const DEPTH_LIMITS = ['minDepth', 'maxDepth', 'minFade', 'maxFade', 'feather'] as const;

/** Depth range of an AI depth sub-mask (`generate_ai_depth_mask` arguments); unset values use the defaults below. */
interface AiDepthMaskSettings {
  minDepth?: number;
  maxDepth?: number;
  minFade?: number;
  maxFade?: number;
  feather?: number;
}

/** Whether the open recipe holds the mask component `subMaskId`. */
const hasComponent = (subMaskId: string) =>
  (useEditorStore.getState().adjustments.masks ?? []).some((c: MaskContainer) =>
    c.subMasks.some((sm: SubMask) => sm.id === subMaskId)
  );

/** `recipe` without component `subMaskId`; a layer left without components
 * and still at its starting settings goes with it (a layer the user already
 * adjusted stays, empty, so no work is lost). */
function withoutComponent(recipe: Adjustments, subMaskId: string): Adjustments {
  if (!recipe.masks?.some((c: MaskContainer) => c.subMasks.some((sm: SubMask) => sm.id === subMaskId))) return recipe;
  const untouched = JSON.stringify(INITIAL_MASK_ADJUSTMENTS);
  const masks = recipe.masks.flatMap((c: MaskContainer) => {
    if (!c.subMasks.some((sm: SubMask) => sm.id === subMaskId)) return [c];
    const subMasks = c.subMasks.filter((sm: SubMask) => sm.id !== subMaskId);
    if (subMasks.length === 0 && JSON.stringify(c.adjustments) === untouched) return [];
    return [{ ...c, subMasks }];
  });
  return { ...recipe, masks };
}

/** An AI mask that failed leaves nothing behind: its component (and its
 * empty layer) leaves the recipe and every undo step, and the steps that
 * only added it are dropped, so the history reads as if the attempt never
 * happened. Nothing changes when another photo is open by now. One path for
 * every AI mask kind. */
function discardFailedMask(path: string, subMaskId: string) {
  // A slider drag keeps its own step until it ends: writing it now would
  // leave two undo steps for one drag. The step it holds loses the component
  // instead, below.
  if (!useEditorStore.getState().isSliderDragging) debouncedSetHistory.flush();
  const editor = useEditorStore.getState();
  if (editor.selectedImage?.path !== path) return;
  // A component that held a finished mask in the recipe or any undo step
  // failed on a recomputation (parts or person changed): it is the
  // photographer's work, not an attempt to undo, and stays.
  const holdsMask = (recipe: Adjustments) =>
    (recipe.masks ?? []).some((c: MaskContainer) =>
      c.subMasks.some(
        (sm: SubMask) =>
          sm.id === subMaskId &&
          Boolean((sm.parameters as { maskDataBase64?: string | null } | undefined)?.maskDataBase64)
      )
    );
  if (holdsMask(editor.adjustments) || editor.history.some(holdsMask)) return;
  editor.patchesSentToBackend.delete(subMaskId);
  // A slider drag holds its own newer copy of the recipe until it commits:
  // without this the next move (or the commit) would bring the component back.
  updateDraft(path, (recipe) => withoutComponent(recipe, subMaskId));
  debouncedSetHistory.amendHeld((recipe) => withoutComponent(recipe, subMaskId));
  editor.setEditor((state) => {
    if (state.selectedImage?.path !== path) return state;
    const adjustments = withoutComponent(state.adjustments, subMaskId);
    const orders = historyOrders(state.history);
    const history: Adjustments[] = [];
    const keptOrders: number[] = [];
    let historyIndex = state.historyIndex;
    let previous: string | null = null;
    state.history.forEach((step: Adjustments, i: number) => {
      const stripped = withoutComponent(step, subMaskId);
      const text = stripped === step ? null : JSON.stringify(stripped);
      // A step that only differed by the failed component is no step now.
      if (text !== null && text === previous && history.length > 0) {
        if (i <= state.historyIndex) historyIndex--;
        return;
      }
      history.push(stripped);
      keptOrders.push(orders[i] ?? 0);
      previous = JSON.stringify(stripped);
    });
    setHistoryOrders(history, keptOrders);
    const clearActive = state.activeMaskId === subMaskId;
    return {
      adjustments,
      history,
      historyIndex: Math.max(0, Math.min(historyIndex, history.length - 1)),
      ...(clearActive ? { activeMaskId: null } : {})
    };
  });
}

/** Cancels the backend task `subMaskId` once its component leaves the recipe
 * of photo `path` while that photo stays open (another photo stops it in the
 * backend). Returns the function that stops watching. */
function cancelWhenComponentGoes(path: string, subMaskId: string): () => void {
  if (!hasComponent(subMaskId)) return () => {};
  const unsubscribe = useEditorStore.subscribe((state) => {
    if (state.selectedImage?.path !== path || hasComponent(subMaskId)) return;
    unsubscribe();
    invoke(Invokes.CancelAiTask, { taskId: subMaskId }).catch((err) =>
      console.error('Failed to cancel the object selection:', err)
    );
  });
  return unsubscribe;
}

/** The command and task of each migrated selection (`useAiMasking` above
 * the same requests: handleGenerateAiSkyMask and the others). */
const AGAIN_COMMANDS: Record<MigratedKind, Invokes> = {
  'ai-sky': Invokes.GenerateAiSkyMask,
  'ai-foreground': Invokes.GenerateAiForegroundMask,
  'ai-people': Invokes.GenerateAiPeopleMask
};
const AGAIN_TASKS: Record<MigratedKind, 'sky' | 'foreground' | 'people'> = {
  'ai-sky': 'sky',
  'ai-foreground': 'foreground',
  'ai-people': 'people'
};

/** A migrated selection's own arguments, as its handler asks them. */
function againArguments(kind: MigratedKind, p: Record<string, unknown>): Record<string, unknown> {
  switch (kind) {
    case 'ai-foreground':
      return { subjectVersion: (p.subjectVersion as number | undefined) ?? 1 };
    case 'ai-sky':
      return { skyVersion: (p.skyVersion as number | undefined) ?? 1 };
    case 'ai-people':
      return {
        parts: (p.parts as string[] | undefined) ?? [],
        person: (p.person as number | null | undefined) ?? null
      };
    default:
      return {};
  }
}

export function useAiMasking() {
  const { setAdjustments } = useEditorActions();
  const registerAiTask = useProcessStore((state) => state.registerAiTask);
  const unregisterAiTask = useProcessStore((state) => state.unregisterAiTask);

  const updateSubMask = useCallback(
    (subMaskId: string, updatedData: Partial<SubMask>) => {
      setAdjustments((prev: Adjustments) => ({
        ...prev,
        masks: prev.masks.map((c: MaskContainer) => ({
          ...c,
          subMasks: c.subMasks.map((sm: SubMask) => (sm.id === subMaskId ? { ...sm, ...updatedData } : sm))
        }))
      }));
    },
    [setAdjustments]
  );

  /** Puts a finished AI mask into its component, over the settings it holds
   * now: Grow, Feather or depth limits changed while it ran stay (`keep`:
   * result fields the component's own values win over). Nothing changes when
   * another photo is open by then (components keep their ids when settings
   * are copied) or the component is gone. False when the result was dropped
   * because another photo is open or its photo is still loading. */
  const applyAiResult = (
    path: string,
    subMaskId: string,
    result: Record<string, unknown>,
    keep: readonly string[] = []
  ): boolean => {
    const { selectedImage, patchesSentToBackend } = useEditorStore.getState();
    // A photo opened again but still loading takes no edits yet.
    if (selectedImage?.path !== path || !selectedImage.isReady) return false;
    patchesSentToBackend.delete(subMaskId);
    // Merged inside the update: during a slider drag `prev` is the drag's
    // newest draft, not the committed recipe.
    setAdjustments((prev: Adjustments) => {
      if (!prev.masks?.some((c: MaskContainer) => c.subMasks.some((sm: SubMask) => sm.id === subMaskId))) return prev;
      return {
        ...prev,
        masks: prev.masks.map((c: MaskContainer) => ({
          ...c,
          subMasks: c.subMasks.map((sm: SubMask) => {
            if (sm.id !== subMaskId) return sm;
            const parameters = sm.parameters || {};
            const own = Object.fromEntries(
              keep.filter((key) => parameters[key] !== undefined).map((key) => [key, parameters[key]])
            );
            // Detected on this photograph: no longer waiting (pasted ones;
            // an Object selection when the object is pointed at again).
            const { [DETECT_PENDING]: _pending, ...rest } = { ...parameters, ...result, ...own } as Record<
              string,
              unknown
            >;
            return { ...sm, parameters: rest };
          })
        }))
      };
    });
    return true;
  };

  /** An Object selection by its prompts (or, without them, one box or
   * click): the prompts are written with their mask as one history step
   * when the mask arrives, unless the selection changed meanwhile (an undo,
   * another change of the component). Resolves to whether the result was
   * dropped because the photo changed (here, or in the backend). */
  const handleGenerateAiMask = async (
    subMaskId: string,
    startPoint: Coord,
    endPoint: Coord,
    prompts?: ObjectPrompt[]
  ): Promise<boolean> => {
    const { selectedImage, adjustments } = useEditorStore.getState();
    if (!selectedImage?.path) return false;
    const path = selectedImage.path;
    const computing = computingKey(path, subMaskId);
    const pressedOn = objectSelection(subMaskId);
    objectSelectionsComputing.add(computing);
    registerAiTask(subMaskId, 'subject');
    // The backend may wait for memory (G74 OBJW1): a component deleted
    // meanwhile (or undone away) on this photo stops its request, so nothing
    // runs for it and its notice goes.
    const stopWhenGone = cancelWhenComponentGoes(path, subMaskId);

    try {
      const transformAdjustments = getTransformAdjustments(adjustments);
      const newParameters = await invoke<Record<string, unknown>>(Invokes.GenerateAiSubjectMask, {
        jsAdjustments: transformAdjustments,
        endPoint: [endPoint.x, endPoint.y],
        flipHorizontal: adjustments.flipHorizontal,
        flipVertical: adjustments.flipVertical,
        orientationSteps: adjustments.orientationSteps,
        path,
        prompts: prompts ?? null,
        rotation: adjustments.rotation,
        startPoint: [startPoint.x, startPoint.y],
        taskId: subMaskId
      });
      if (useEditorStore.getState().selectedImage?.path !== path) return true;
      // A slider owns its draft until release. Applying here would put the
      // answer in that draft and its undo step; wait, then validate again.
      if (useEditorStore.getState().isSliderDragging) {
        await new Promise<void>((resolve) => {
          const unsubscribe = useEditorStore.subscribe((state) => {
            if (state.isSliderDragging && state.selectedImage?.path === path) return;
            unsubscribe();
            resolve();
          });
        });
      }
      if (useEditorStore.getState().selectedImage?.path !== path) return true;
      if (prompts && !sameSelection(pressedOn, objectSelection(subMaskId))) return false;

      // One step per prompt: an edit pending before stays its own, and the
      // next prompt does not merge into this one.
      debouncedSetHistory.flush();
      const applied = applyAiResult(path, subMaskId, prompts ? { ...newParameters, prompts } : newParameters);
      debouncedSetHistory.flush();
      return !applied;
    } catch (error) {
      if (isPhotoChanged(error)) return true;
      toastAiError(error, i18n.t('editor.ai.subjectMaskFailed'));
      return false;
    } finally {
      stopWhenGone();
      objectSelectionsComputing.delete(computing);
      unregisterAiTask(subMaskId);
    }
  };

  // Depth, Foreground and Sky resolve to whether their result was dropped
  // because the photo changed meanwhile (it may then be asked for again):
  // here, or in the backend, which had another photo loaded by then
  // (`PHOTO_CHANGED`: an A→B→A switch must not give A the mask of B).
  const handleGenerateAiDepthMask = async (subMaskId: string, parameters: AiDepthMaskSettings): Promise<boolean> => {
    const { selectedImage, adjustments } = useEditorStore.getState();
    if (!selectedImage?.path) return false;
    registerAiTask(subMaskId, 'depth');

    try {
      const transformAdjustments = getTransformAdjustments(adjustments);
      const newParameters = await invoke<Record<string, unknown>>(Invokes.GenerateAiDepthMask, {
        jsAdjustments: transformAdjustments,
        path: selectedImage.path,
        minDepth: parameters.minDepth ?? 20,
        maxDepth: parameters.maxDepth ?? 100,
        minFade: parameters.minFade ?? 15,
        maxFade: parameters.maxFade ?? 15,
        feather: parameters.feather ?? 10,
        flipHorizontal: adjustments.flipHorizontal,
        flipVertical: adjustments.flipVertical,
        orientationSteps: adjustments.orientationSteps,
        rotation: adjustments.rotation,
        taskId: subMaskId
      });

      return !applyAiResult(selectedImage.path, subMaskId, newParameters, DEPTH_LIMITS);
    } catch (error) {
      if (isPhotoChanged(error)) return true;
      toastAiError(error, i18n.t('editor.ai.depthMaskFailed'));
      if (!isAiTaskCancelled(error)) discardFailedMask(selectedImage.path, subMaskId);
      return false;
    } finally {
      unregisterAiTask(subMaskId);
    }
  };

  /** `pending`: a layer the photo opened with (not a click), for the
   * backend's memory budget (G74/BRK1). */
  const handleGenerateAiForegroundMask = async (subMaskId: string, pending = false): Promise<boolean> => {
    const { selectedImage, adjustments } = useEditorStore.getState();
    if (!selectedImage?.path) return false;
    registerAiTask(subMaskId, 'foreground');
    noteMaskingToolsUsed();
    // The component's Select Subject version: one saved before version 2
    // (none set) computes as it did.
    const component = adjustments.masks
      ?.flatMap((c: MaskContainer) => c.subMasks)
      .find((sm: SubMask) => sm.id === subMaskId);
    const subjectVersion = (component?.parameters as { subjectVersion?: number } | undefined)?.subjectVersion ?? 1;

    try {
      const transformAdjustments = getTransformAdjustments(adjustments);
      const newParameters = await invoke<Record<string, unknown>>(Invokes.GenerateAiForegroundMask, {
        jsAdjustments: transformAdjustments,
        path: selectedImage.path,
        flipHorizontal: adjustments.flipHorizontal,
        flipVertical: adjustments.flipVertical,
        orientationSteps: adjustments.orientationSteps,
        rotation: adjustments.rotation,
        subjectVersion,
        taskId: subMaskId,
        pending
      });

      return !applyAiResult(selectedImage.path, subMaskId, newParameters);
    } catch (error) {
      if (isPhotoChanged(error)) return true;
      toastAiError(error, i18n.t('editor.ai.subjectMaskFailed'));
      if (!isAiTaskCancelled(error)) discardFailedMask(selectedImage.path, subMaskId);
      return false;
    } finally {
      unregisterAiTask(subMaskId);
    }
  };

  const handleGenerateAiSkyMask = async (subMaskId: string, pending = false): Promise<boolean> => {
    const { selectedImage, adjustments } = useEditorStore.getState();
    if (!selectedImage?.path) return false;
    registerAiTask(subMaskId, 'sky');
    noteMaskingToolsUsed();
    // The component's Select Sky version: one saved before version 2 (none
    // set) computes as it did.
    const component = adjustments.masks
      ?.flatMap((c: MaskContainer) => c.subMasks)
      .find((sm: SubMask) => sm.id === subMaskId);
    const skyVersion = (component?.parameters as { skyVersion?: number } | undefined)?.skyVersion ?? 1;

    try {
      const transformAdjustments = getTransformAdjustments(adjustments);
      const newParameters = await invoke<Record<string, unknown>>(Invokes.GenerateAiSkyMask, {
        jsAdjustments: transformAdjustments,
        path: selectedImage.path,
        flipHorizontal: adjustments.flipHorizontal,
        flipVertical: adjustments.flipVertical,
        orientationSteps: adjustments.orientationSteps,
        rotation: adjustments.rotation,
        skyVersion,
        taskId: subMaskId,
        pending
      });

      return !applyAiResult(selectedImage.path, subMaskId, newParameters);
    } catch (error) {
      if (isPhotoChanged(error)) return true;
      toastAiError(error, i18n.t('editor.ai.skyMaskFailed'));
      if (!isAiTaskCancelled(error)) discardFailedMask(selectedImage.path, subMaskId);
      return false;
    } finally {
      unregisterAiTask(subMaskId);
    }
  };

  /** A People mask of its stored parts and person (`generate_ai_people_mask`). */
  const handleGenerateAiPeopleMask = async (
    subMaskId: string,
    parts: string[],
    person: number | null
  ): Promise<boolean> => {
    const { selectedImage, adjustments } = useEditorStore.getState();
    if (!selectedImage?.path) return false;
    registerAiTask(subMaskId, 'people');

    try {
      const newParameters = await invoke<Record<string, unknown>>(Invokes.GenerateAiPeopleMask, {
        jsAdjustments: getTransformAdjustments(adjustments),
        path: selectedImage.path,
        parts,
        person,
        flipHorizontal: adjustments.flipHorizontal,
        flipVertical: adjustments.flipVertical,
        orientationSteps: adjustments.orientationSteps,
        rotation: adjustments.rotation,
        taskId: subMaskId
      });
      // The parts or the person may have changed meanwhile: keep the newer
      // request's choice, which computes again.
      const current = useEditorStore
        .getState()
        .adjustments.masks?.flatMap((m: MaskContainer) => m.subMasks)
        .find((sm: SubMask) => sm.id === subMaskId);
      const now = current?.parameters as { parts?: string[]; person?: number | null } | undefined;
      if (now && (JSON.stringify(now.parts ?? []) !== JSON.stringify(parts) || (now.person ?? null) !== person)) {
        return true;
      }
      applyAiResult(selectedImage.path, subMaskId, newParameters);
      return true;
    } catch (error) {
      if (isPhotoChanged(error)) return true;
      toastAiError(error, i18n.t('editor.ai.peopleMaskFailed'));
      if (!isAiTaskCancelled(error)) discardFailedMask(selectedImage.path, subMaskId);
      return false;
    } finally {
      unregisterAiTask(subMaskId);
    }
  };

  /** A Landscape mask of its stored parts (`generate_ai_landscape_mask`,
   * which does not download the model): `done` (filled, or its parts
   * changed meanwhile), `dropped` (the photo changed), `missing` (the model
   * is not installed), `failed`. `version`: the component's
   * `landscapeVersion` (absent = 1). */
  const handleGenerateAiLandscapeMask = async (
    subMaskId: string,
    parts: string[],
    version: number
  ): Promise<'done' | 'dropped' | 'missing' | 'failed'> => {
    const { selectedImage, adjustments } = useEditorStore.getState();
    if (!selectedImage?.path) return 'dropped';
    registerAiTask(subMaskId, 'landscape');
    noteMaskingToolsUsed();

    try {
      const newParameters = await invoke<Record<string, unknown>>(Invokes.GenerateAiLandscapeMask, {
        jsAdjustments: getTransformAdjustments(adjustments),
        path: selectedImage.path,
        parts,
        version,
        download: false,
        flipHorizontal: adjustments.flipHorizontal,
        flipVertical: adjustments.flipVertical,
        orientationSteps: adjustments.orientationSteps,
        rotation: adjustments.rotation,
        taskId: subMaskId
      });
      const path = selectedImage.path;
      // A slider owns its draft until release: wait for it, as an Object
      // selection does.
      if (useEditorStore.getState().isSliderDragging) {
        await new Promise<void>((resolve) => {
          const unsubscribe = useEditorStore.subscribe((state) => {
            if (state.isSliderDragging && state.selectedImage?.path === path) return;
            unsubscribe();
            resolve();
          });
        });
      }
      const editor = useEditorStore.getState();
      if (editor.selectedImage?.path !== path || !editor.selectedImage.isReady) return 'dropped';
      // The mask belongs to the edit that chose these parts: it fills that
      // edit's step, and every step holding the component with these parts
      // and no mask, instead of making a step of its own. Undo after it
      // arrives then goes back to before the parts changed, and redo stays.
      // Parts changed meanwhile (or an undo) keep their own request.
      const asked = JSON.stringify(parts);
      const waiting = (sub: SubMask) => {
        const own = (sub.parameters ?? {}) as { parts?: string[]; maskDataBase64?: string | null };
        return sub.id === subMaskId && !own.maskDataBase64 && JSON.stringify(own.parts ?? []) === asked;
      };
      const fill = (recipe: Adjustments): Adjustments => {
        if (!recipe.masks?.some((c: MaskContainer) => c.subMasks.some(waiting))) return recipe;
        return {
          ...recipe,
          masks: recipe.masks.map((c: MaskContainer) =>
            c.subMasks.some(waiting)
              ? {
                  ...c,
                  subMasks: c.subMasks.map((sub: SubMask) => {
                    if (!waiting(sub)) return sub;
                    const { [DETECT_PENDING]: _pending, ...rest } = {
                      ...(sub.parameters ?? {}),
                      ...newParameters
                    } as Record<string, unknown>;
                    return { ...sub, parameters: rest };
                  })
                }
              : c
          )
        };
      };
      debouncedSetHistory.flush();
      editor.patchesSentToBackend.delete(subMaskId);
      editor.setEditor((state) =>
        state.selectedImage?.path !== path
          ? state
          : { adjustments: fill(state.adjustments), history: state.history.map(fill) }
      );
      return 'done';
    } catch (error) {
      if (isPhotoChanged(error)) return 'dropped';
      if (isModelsMissing(error)) return 'missing';
      toastAiError(error, i18n.t('editor.ai.landscapeMaskFailed'));
      if (!isAiTaskCancelled(error)) discardFailedMask(selectedImage.path, subMaskId);
      return 'failed';
    } finally {
      unregisterAiTask(subMaskId);
    }
  };

  // Imported Lightroom masks: automatic AI masks without data (Select Sky,
  // Select Subject) are computed for the open photo, once each; geometry
  // kept in normalised raw coordinates (gradients, brushes, colour ranges)
  // is placed in its pixels by the backend, which knows the photo's EXIF
  // orientation. Renders that know the full decode's size place it the same
  // way before (`rawtonic_engine::lightroom_masks`), so placement waits for
  // the full decode and uses its size: opening the photo changes no pixel.
  const selectedImageReady = useEditorStore((s) => !!s.selectedImage?.isReady);
  const selectedImageDecoded = useEditorStore((s) => !!s.selectedImage?.isDecoded);
  const masksKey = useEditorStore((s) => s.adjustments.masks);
  /** Whether the open photograph's component `id` holds its bitmap now. */
  const componentHasData = (id: string) => {
    const sub = (useEditorStore.getState().adjustments.masks ?? [])
      .flatMap((m: MaskContainer) => m.subMasks)
      .find((sm: SubMask) => sm.id === id);
    return Boolean((sub?.parameters as { maskDataBase64?: string | null } | undefined)?.maskDataBase64);
  };
  const requestedAutoMasks = useRef(new Set<string>());
  // The Subject/Sky components still without mask data when the open photo
  // became ready (`photo:id`): computed as pending layers, not clicks.
  const readyPhoto = useRef<string | null>(null);
  const pendingAtOpen = useRef(new Set<string>());
  const [askAgain, setAskAgain] = useState(0);
  /** The Landscape request that failed last, by component. */
  const failedLandscape = useRef(new Map<string, string>());
  useEffect(() => {
    const listener = () => setAskAgain((n) => n + 1);
    landscapeModelListeners.add(listener);
    return () => {
      landscapeModelListeners.delete(listener);
    };
  }, []);
  const requestedPlacements = useRef(new Set<string>());
  const [placeMasksAgain, setPlaceMasksAgain] = useState(0);
  const sliderDragging = useEditorStore((s) => s.isSliderDragging);
  useEffect(() => {
    if (!selectedImageDecoded || sliderDragging) return;
    const { selectedImage } = useEditorStore.getState();
    const masks = useEditorStore.getState().adjustments.masks ?? [];
    if (!selectedImage) return;
    const path = selectedImage.path;
    const unplaced = masks
      .flatMap((m: MaskContainer) => m.subMasks)
      .filter(
        (sub: SubMask) =>
          (sub.parameters as { lrNormalized?: unknown } | undefined)?.lrNormalized &&
          !requestedPlacements.current.has(`${path}:${sub.id}`)
      );
    if (unplaced.length === 0) return;
    // Per photo: copied settings keep component ids.
    const keys = unplaced.map((sub: SubMask) => `${path}:${sub.id}`);
    const asked = new Map(unplaced.map((sub: SubMask) => [sub.id, JSON.stringify(sub.parameters)]));
    keys.forEach((key) => requestedPlacements.current.add(key));
    /** Asked again: at once when the photo is open and decoded, else when it is. */
    const askAgainLater = () => {
      keys.forEach((key) => requestedPlacements.current.delete(key));
      const now = useEditorStore.getState().selectedImage;
      if (now?.path === path && now.isDecoded) setPlaceMasksAgain((n) => n + 1);
    };
    void invoke<{ masks?: MaskContainer[] }>(Invokes.PlaceLightroomMasks, {
      path,
      adjustments: { masks: [{ subMasks: unplaced }] },
      width: selectedImage.width,
      height: selectedImage.height
    })
      .then((placed) => {
        const now = useEditorStore.getState();
        // A drag holds its own draft of the recipe: placed when it ends.
        if (now.selectedImage?.path !== path || now.isSliderDragging) {
          askAgainLater();
          return;
        }
        const placedParameters = new Map(
          (placed.masks?.[0]?.subMasks ?? [])
            .filter((sub) => !(sub.parameters as { lrNormalized?: unknown } | undefined)?.lrNormalized)
            .map((sub) => [sub.id, sub.parameters])
        );
        if (placedParameters.size === 0) return;
        /** `adjustments` with the asked components, where still as asked, placed. */
        const placeIn = (adjustments: Adjustments): Adjustments => {
          let changed = false;
          const masks = (adjustments.masks ?? []).map((container: MaskContainer) => {
            let own = false;
            const subMasks = container.subMasks.map((sub: SubMask) => {
              const parameters = placedParameters.get(sub.id);
              if (!parameters || JSON.stringify(sub.parameters) !== asked.get(sub.id)) return sub;
              own = true;
              return { ...sub, parameters };
            });
            if (!own) return container;
            changed = true;
            return { ...container, subMasks };
          });
          return changed ? { ...adjustments, masks } : adjustments;
        };
        // No history step of its own: the placed form replaces the imported
        // one in the recipe and in every step that holds it, so an undo never
        // brings back the imported form (which the editing tools cannot use)
        // and redo stays. An edit still waiting to become a step is settled
        // first, so it is replaced too.
        debouncedSetHistory.flush();
        now.setEditor((state) =>
          state.selectedImage?.path !== path
            ? state
            : { adjustments: placeIn(state.adjustments), history: state.history.map(placeIn) }
        );
      })
      .catch((error) => console.error('Placing Lightroom masks failed:', error));
  }, [selectedImageDecoded, sliderDragging, masksKey, placeMasksAgain]);
  useEffect(() => {
    if (!selectedImageReady) {
      readyPhoto.current = null;
      return;
    }
    const { selectedImage } = useEditorStore.getState();
    const masks = useEditorStore.getState().adjustments.masks ?? [];
    if (readyPhoto.current !== (selectedImage?.path ?? null)) {
      readyPhoto.current = selectedImage?.path ?? null;
      pendingAtOpen.current = new Set(
        masks
          .flatMap((m: MaskContainer) => m.subMasks)
          .filter(
            (sub: SubMask) =>
              (sub.type === 'ai-sky' || sub.type === 'ai-foreground') &&
              !(sub.parameters as { maskDataBase64?: string | null } | undefined)?.maskDataBase64
          )
          .map((sub: SubMask) => `${selectedImage?.path}:${sub.id}`)
      );
    }
    const hidden = new Set(
      masks.flatMap((m: MaskContainer) =>
        m.subMasks.filter((sub: SubMask) => m.visible === false || sub.visible === false).map((sub: SubMask) => sub.id)
      )
    );
    for (const sub of masks.flatMap((m: MaskContainer) => m.subMasks)) {
      if ((sub.parameters as { lrNormalized?: unknown } | undefined)?.lrNormalized) continue;
      // A People mask computes again whenever its parts or person change
      // (the panel clears its data then).
      if (sub.type === 'ai-people') {
        const p = (sub.parameters ?? {}) as {
          parts?: string[];
          person?: number | null;
          maskDataBase64?: string | null;
        };
        const parts = p.parts ?? [];
        const key = `${selectedImage?.path}:${sub.id}:${JSON.stringify(parts)}:${p.person ?? ''}`;
        if (p.maskDataBase64 || parts.length === 0 || requestedAutoMasks.current.has(key)) continue;
        requestedAutoMasks.current.add(key);
        // Done or superseded: the same choice may be asked for again later
        // (a failure is not retried until the photo opens again).
        void handleGenerateAiPeopleMask(sub.id, parts, p.person ?? null).then((ok) => {
          if (ok) requestedAutoMasks.current.delete(key);
        });
        continue;
      }
      // A Landscape mask computes again whenever its parts change; a hidden
      // one (layer or component) waits until it is shown, so a photo opened
      // with one does not download the model for it.
      if (sub.type === 'ai-landscape') {
        const p = (sub.parameters ?? {}) as {
          parts?: string[];
          maskDataBase64?: string | null;
          landscapeVersion?: number;
        };
        const parts = p.parts ?? [];
        const key = `${selectedImage?.path}:${sub.id}:${JSON.stringify(parts)}`;
        // A failed selection is not asked again by itself (no retry loop),
        // but any edit of its parts (untick and tick again too) asks again.
        if (failedLandscape.current.get(sub.id) !== key) failedLandscape.current.delete(sub.id);
        if (
          p.maskDataBase64 ||
          parts.length === 0 ||
          hidden.has(sub.id) ||
          requestedAutoMasks.current.has(key) ||
          failedLandscape.current.has(sub.id) ||
          landscapeWaitingForModel.has(key)
        )
          continue;
        requestedAutoMasks.current.add(key);
        const asked = selectedImage?.path;
        void handleGenerateAiLandscapeMask(sub.id, parts, p.landscapeVersion ?? 1).then((outcome) => {
          // Settled either way: the same parts may be asked for again (an
          // undo, a tick after an untick); a component that holds its mask
          // is skipped above.
          requestedAutoMasks.current.delete(key);
          if (outcome === 'missing') landscapeWaitingForModel.add(key);
          if (outcome === 'failed') failedLandscape.current.set(sub.id, key);
          const now = useEditorStore.getState().selectedImage;
          if (outcome === 'dropped' && now?.path === asked && now?.isReady) setAskAgain((n) => n + 1);
        });
        continue;
      }
      // Automatic selections (and a new depth range) compute their data
      // once; a depth range's limits apply at render time.
      const pending =
        (sub.type === 'ai-sky' || sub.type === 'ai-foreground' || sub.type === 'ai-depth') &&
        !(sub.parameters as { maskDataBase64?: string | null } | undefined)?.maskDataBase64;
      // Per photo: copied settings keep component ids.
      const key = `${selectedImage?.path}:${sub.id}`;
      if (!pending || requestedAutoMasks.current.has(key)) continue;
      requestedAutoMasks.current.add(key);
      if (sub.type !== 'ai-depth' && (!sub.parameters || Object.keys(sub.parameters).length === 0)) {
        updateSubMask(sub.id, { parameters: { maskDataBase64: null, grow: 0, feather: 0 } });
      }
      const atOpen = pendingAtOpen.current.has(key);
      // Presets and pasted/synced settings already mark fresh detections.
      // In the backend only a direct Sky selection may prefetch Subject.
      const run =
        sub.type === 'ai-depth'
          ? handleGenerateAiDepthMask(sub.id, sub.parameters as AiDepthMaskSettings)
          : sub.type === 'ai-sky'
            ? handleGenerateAiSkyMask(sub.id, atOpen || detectionPending(sub))
            : handleGenerateAiForegroundMask(sub.id, atOpen);
      // A result dropped because the photo changed is asked for again when
      // the photo opens again, or now when it is open again already.
      const asked = selectedImage?.path;
      void run.then((dropped) => {
        if (!dropped) {
          // Computed: asked again only when its data is cleared again (a
          // paste of the same layer). A failure stays asked until the photo
          // opens again.
          if (componentHasData(sub.id)) requestedAutoMasks.current.delete(key);
          return;
        }
        requestedAutoMasks.current.delete(key);
        const now = useEditorStore.getState().selectedImage;
        if (now?.path === asked && now?.isReady) setAskAgain((n) => n + 1);
      });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedImageReady, masksKey, askAgain]);

  // Lightroom Heal/Clone spots and Red Eye corrections imported from a
  // catalog keep Lightroom's geometry (renders place them on the photo
  // themselves) until their photo is open: the backend then places them on
  // its decode for editing, each where it stands in its list. Each request
  // is for the photo, its geometry and its pending items (`retouchBasis`): a
  // placement that comes back for another one is asked for again against the
  // current recipe; items the geometry cannot show are asked for again when
  // it changes, and items brought back (an undo) as well. Placement waits for
  // the full decode (it places on it), not the preview proxy.
  const retouchBasisKey = useEditorStore((s) => retouchBasis(s.adjustments));
  const requestedRetouchPlacements = useRef(new Set<string>());
  const [placeRetouchAgain, setPlaceRetouchAgain] = useState(0);
  useEffect(() => {
    const { selectedImage, adjustments } = useEditorStore.getState();
    if (!selectedImageDecoded || !selectedImage || !retouchBasisKey) return;
    const sent = { spots: adjustments.spots ?? [], redEyes: adjustments.redEyes ?? [] };
    const sentBasis = retouchBasis(adjustments);
    const path = selectedImage.path;
    const key = `${path}\n${sentBasis}`;
    if (requestedRetouchPlacements.current.has(key)) return;
    requestedRetouchPlacements.current.add(key);
    const done = () => requestedRetouchPlacements.current.delete(key);
    /** Asked again: at once when the photo is open and decoded, else when it is. */
    const askAgain = () => {
      done();
      const now = useEditorStore.getState().selectedImage;
      if (now?.path === path && now.isDecoded) setPlaceRetouchAgain((n) => n + 1);
    };
    /** `current` with its pending items replaced by the placed ones `got` holds for `asked`. */
    const merged = <T>(current: T[], asked: T[], got: T[] | undefined): T[] => {
      const placed = (got ?? []).filter((_, i) => isUnplacedRetouch(asked[i]));
      let next = 0;
      return current.map((item) => (isUnplacedRetouch(item) ? placed[next++] : item));
    };
    void invoke<{ spots?: Adjustments['spots']; redEyes?: Adjustments['redEyes'] } | null>(
      Invokes.PlaceLightroomRetouch,
      { path, jsAdjustments: adjustments }
    )
      .then((placed) => {
        const now = useEditorStore.getState();
        if (
          !placed ||
          now.selectedImage?.path !== path ||
          retouchBasis(now.adjustments) !== sentBasis ||
          placed.spots?.length !== sent.spots.length ||
          placed.redEyes?.length !== sent.redEyes.length
        ) {
          askAgain();
          return;
        }
        const pending = (items: unknown[] | undefined) => (items ?? []).filter(isUnplacedRetouch).length;
        // Nothing the geometry could show: no edit to record, and not asked
        // again until the geometry or the items change.
        if (pending(placed.spots) + pending(placed.redEyes) === pending(sent.spots) + pending(sent.redEyes)) return;
        done();
        setAdjustments((prev: Adjustments) =>
          retouchBasis(prev) !== sentBasis
            ? prev
            : {
                ...prev,
                spots: merged(prev.spots ?? [], sent.spots, placed.spots),
                redEyes: merged(prev.redEyes ?? [], sent.redEyes, placed.redEyes)
              }
        );
      })
      .catch((error) => {
        done();
        console.error('Placing Lightroom spots and red eye corrections failed:', error);
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedImageDecoded, retouchBasisKey, placeRetouchAgain]);

  // SAM encodes the open photo in the background, so a click or box only
  // runs the decoder: after Subject and Sky where those are computed ahead
  // (`precomputeAiMasks`; only with the model already installed), and at
  // once when an object mask or Remove's Detect objects becomes active
  // (which may download the model).
  const activeObjectMaskKey = useEditorStore((s) => {
    const sub = s.adjustments?.masks
      ?.flatMap((m: MaskContainer) => m.subMasks)
      .find((sm: SubMask) => sm.id === s.activeMaskId);
    return sub?.type === 'ai-subject' ? sub.id : null;
  });
  // The spot removal tool's Remove with Detect objects selects with SAM too.
  const removeObjectsActive = useEditorStore(
    (s) => s.isSpotToolActive && s.spotSettings.mode === 'remove' && Boolean(s.spotSettings.detectObjects)
  );
  const selectedImagePathKey = useEditorStore((s) => s.selectedImage?.path);

  useEffect(() => {
    if (!selectedImageReady || !selectedImagePathKey) return;
    const precompute = (background: boolean) => {
      const { adjustments, selectedImage } = useEditorStore.getState();
      if (!selectedImage?.path) return;
      invoke(Invokes.PrecomputeAiSubjectMask, {
        jsAdjustments: getTransformAdjustments(adjustments),
        path: selectedImage.path,
        background
      }).catch((err) => {
        if (isAiTaskCancelled(err)) {
          console.info('AI subject mask precompute cancelled:', errorMessage(err));
          return;
        }
        console.error('Failed to precompute AI subject mask:', err);
        noteBackgroundAiError(err);
      });
    };
    if (activeObjectMaskKey || removeObjectsActive) {
      noteMaskingToolsUsed();
      precompute(false);
    }
  }, [activeObjectMaskKey, removeObjectsActive, selectedImagePathKey, selectedImageReady]);

  // Subject/Background and Sky run in the background once the masking
  // tools are open (the Layers tab or a selected layer; the layer panel's
  // selection buttons and component menus ask too), on a photo that stays
  // open briefly after recent masking use, and on the first photo of a
  // Develop visit for someone who used the masking tools before (this loads
  // the models; the backend drops them after minutes without use, in the
  // Library and under memory pressure). They stop when the photo changes.
  const masksPanelOpen = useUIStore((s) => s.activePanel === Panel.Masks);
  // The photo the masking tools were opened on: its masks are asked for;
  // a photo opened while they stay open gets them made ahead.
  const masksPanelOpenedFor = useRef<string | null>(null);
  const masksPanelWasOpen = useRef(masksPanelOpen);
  useEffect(() => {
    masksPanelOpenedFor.current = masksPanelOpen ? (useEditorStore.getState().selectedImage?.path ?? null) : null;
    // Recent use counts from the tools' closing at most (`maskingUsedRecently`).
    if (masksPanelWasOpen.current && !masksPanelOpen) maskingToolsClosedAt = Date.now();
    masksPanelWasOpen.current = masksPanelOpen;
  }, [masksPanelOpen]);
  useEffect(() => {
    if (!selectedImageReady || !selectedImagePathKey) {
      if (masksPanelOpen || computeAheadOnOpen()) {
        console.info('AI masks: not requested ahead, the photo is not ready');
      }
      return;
    }
    if (masksPanelOpen) {
      noteMaskingToolsUsed();
      precomputeAiMasks(masksPanelOpenedFor.current === selectedImagePathKey);
      return;
    }
    if (maskingUsedRecently()) {
      const timer = window.setTimeout(() => precomputeAiMasks(), AI_MASKS_AHEAD_DELAY_MS);
      return () => window.clearTimeout(timer);
    }
    // The first photo of a Develop visit at once: its run is the models' first
    // after loading, which Core ML makes slower (0.5-0.9 s instead of
    // 0.2-0.3 s), so it starts as soon as the photo is ready and a click soon
    // after opening finds it done or nearly (a run on a constant input right
    // after loading did not speed up the photo's first run; notes:
    // reference/birefnet-fp16.md).
    if (firstPhotoOfVisit && maskingToolsUsedBefore()) {
      if (!firstPhotoStarted) {
        firstPhotoStarted = true;
        precomputeAiMasks();
        return;
      }
      // Left before its run ended: as after recent use.
      const timer = window.setTimeout(() => precomputeAiMasks(), AI_MASKS_AHEAD_DELAY_MS);
      return () => window.clearTimeout(timer);
    }
    console.info('AI masks: not requested ahead, masking is inactive for this photo');
  }, [masksPanelOpen, selectedImagePathKey, selectedImageReady]);
  useEffect(() => () => cancelAiMaskPrecompute(), [selectedImagePathKey]);

  // Sky, Subject, People and depth range selections migrated from a camera
  // TIFF's thumbnail (src/utils/migratedSelections.ts) are computed again on
  // the full frame when the photo is ready: all of them, then one History
  // step, so one undo brings back the stretched thumbnail bitmaps.
  const requestedAgain = useRef(new Set<string>());
  // A failure is asked again when a photo opens again.
  useEffect(() => requestedAgain.current.clear(), [selectedImagePathKey]);
  useEffect(() => {
    if (!selectedImageReady) return;
    const { selectedImage, adjustments } = useEditorStore.getState();
    if (!selectedImage) return;
    const path = selectedImage.path;
    const waiting = selectionsToDetectAgain(adjustments);
    const key = `${path}:${waiting.map(({ sub }) => sub.id).join(',')}`;
    if (!waiting.length || requestedAgain.current.has(key)) return;
    requestedAgain.current.add(key);
    const geometry = {
      jsAdjustments: getTransformAdjustments(adjustments),
      path,
      flipHorizontal: adjustments.flipHorizontal,
      flipVertical: adjustments.flipVertical,
      orientationSteps: adjustments.orientationSteps,
      rotation: adjustments.rotation
    };
    const ask = async ({ sub }: MigratedSelection) => {
      const asked = { ...((sub.parameters ?? {}) as Record<string, unknown>) };
      const kind = sub.type as MigratedKind;
      registerAiTask(sub.id, AGAIN_TASKS[kind]);
      try {
        const result = await invoke<Record<string, unknown>>(AGAIN_COMMANDS[kind], {
          ...geometry,
          ...againArguments(kind, asked),
          taskId: sub.id,
          download: false
        });
        return [sub.id, { asked, result }] as const;
      } catch (error) {
        if (isPhotoChanged(error)) throw error;
        // Not computed here (its model does not load): the stretched bitmap
        // stays, asked again when the photo opens again.
        console.warn(`Migrated ${sub.type} selection not computed again:`, errorMessage(error));
        return null;
      } finally {
        unregisterAiTask(sub.id);
      }
    };
    // Only with installed models: opening a photo downloads nothing
    // (PRIVACY.md); the others keep their stretched bitmap and are asked
    // again when the photo opens again.
    void invoke<string[] | null>(Invokes.InstalledSelectionModels)
      .then((installed) => {
        const runnable = waiting.filter(({ sub }) => installed?.includes(sub.type));
        return runnable.length ? Promise.all(runnable.map(ask)) : null;
      })
      .then(async (answers) => {
        const found = (answers ?? []).filter((answer) => answer !== null);
        if (!found.length) return;
        const results = new Map(found);
        if (useEditorStore.getState().isSliderDragging) {
          await new Promise<void>((resolve) => {
            const unsubscribe = useEditorStore.subscribe((state) => {
              if (state.isSliderDragging && state.selectedImage?.path === path) return;
              unsubscribe();
              resolve();
            });
          });
        }
        const now = useEditorStore.getState();
        if (now.selectedImage?.path !== path || !now.selectedImage.isReady) {
          requestedAgain.current.delete(key);
          return;
        }
        const ids = new Set(results.keys());
        let layers = 0;
        // The steps so far keep the thumbnail bitmaps without the mark (an
        // undo leaves them), and the new step holds the full-frame ones.
        debouncedSetHistory.flush();
        now.setEditor((state) =>
          state.selectedImage?.path !== path
            ? state
            : {
                history: state.history.map((step: Adjustments) => settleMigrated(step, ids))
              }
        );
        setAdjustments((prev: Adjustments) => {
          const next = withDetectedAgain(prev, results);
          layers = next.layers;
          return settleMigrated(next.adjustments, ids);
        });
        debouncedSetHistory.flush();
        if (layers > 0) notify.info(i18n.t('editor.masks.recomputedFullFrame', { count: layers }));
      })
      .catch((error) => {
        // The stretched bitmaps stay; asked again when the photo opens again.
        if (isPhotoChanged(error)) requestedAgain.current.delete(key);
        else console.warn('Migrated selections not computed again:', errorMessage(error));
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedImageReady, masksKey]);

  return { handleGenerateAiMask };
}
