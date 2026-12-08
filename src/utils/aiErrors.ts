import i18n from 'i18next';
import { notify } from '../activity/notify';
import { errorCode, errorMessage } from '../shared/ipc/errors';

/** One toast for the runtime, however many AI tools fail at once. */
const RUNTIME_TOAST_ID = 'ai-runtime-unavailable';

/** Background work (keywords, masks computed ahead) reports the runtime once
 * per session. */
let backgroundRuntimeNoticeShown = false;

/** ONNX Runtime is missing or cannot be loaded (`rawtonic_onnx::RuntimeError`). */
export function isAiRuntimeError(error: unknown): boolean {
  return errorCode(error) === 'ai_runtime_unavailable';
}

/** The backend had another photo loaded than the mask was asked for
 * (`ai_commands::PHOTO_CHANGED`): the request is dropped, not failed. */
export function isPhotoChanged(error: unknown): boolean {
  return errorCode(error) === 'stale';
}

/** The tool's model is not installed and the request did not download it. */
export function isModelsMissing(error: unknown): boolean {
  return errorCode(error) === 'models_missing';
}

/** A model could not be downloaded (offline, server unreachable). */
export function isDownloadFailed(error: unknown): boolean {
  return errorCode(error) === 'download_failed';
}

/** The task was cancelled (Cancel, or a newer request replaced it). */
export function isAiTaskCancelled(error: unknown): boolean {
  return errorCode(error) === 'cancelled';
}

/** Text for an AI tool's failure: our own translated sentence when the AI
 * runtime is missing or broken or a model could not be downloaded (the
 * technical error, URL and OS error, stays in the log), else `fallback`
 * (the error by default). */
export function aiErrorMessage(error: unknown, fallback?: string): string {
  if (isAiRuntimeError(error)) return i18n.t('editor.ai.runtimeUnavailable');
  if (isDownloadFailed(error)) return i18n.t('editor.ai.downloadFailed');
  return fallback ?? errorMessage(error);
}

/** Shows an AI tool's failure as a toast; nothing for a cancelled task
 * (also a cancelled model download). `fallback` is the tool's own message
 * for other errors; its technical text becomes the entry's detail, as the
 * other AI failures (MODELDL1). */
export function toastAiError(error: unknown, fallback: string) {
  if (isAiTaskCancelled(error)) return;
  if (isAiRuntimeError(error)) {
    notify.error(aiErrorMessage(error), { toastId: RUNTIME_TOAST_ID, source: 'ai' });
    return;
  }
  if (isDownloadFailed(error)) {
    notifyDownloadFailed(error);
    return;
  }
  notify.error(fallback, { source: 'ai', detail: errorMessage(error) });
}

/** A model download failed: our translated sentence, the technical error
 * (URL, OS error) as the entry's detail for "Copy details". */
export function notifyDownloadFailed(error: unknown) {
  notify.error(i18n.t('editor.ai.downloadFailed'), { source: 'ai', detail: errorMessage(error) });
}

/** Background AI work failed: only a missing or broken runtime is worth a
 * toast, once per session (the user did not ask for this run). */
export function noteBackgroundAiError(error: unknown) {
  if (!isAiRuntimeError(error) || backgroundRuntimeNoticeShown) return;
  backgroundRuntimeNoticeShown = true;
  notify.error(aiErrorMessage(error), { toastId: RUNTIME_TOAST_ID, source: 'ai' });
}

/** Forgets the session's notices (tests). */
export function resetAiErrorNotices() {
  backgroundRuntimeNoticeShown = false;
}
