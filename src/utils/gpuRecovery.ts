/**
 * DVL1: the graphics driver took the GPU device away (Windows' watchdog on
 * integrated GPUs) and the app started a new one (src-tauri gpu_recovery):
 * the open photo and the multi-view cells render again on it. Edits are
 * never affected: they live in the recipe, only the pictures are redrawn.
 */
import { listen } from '@tauri-apps/api/event';
import i18n from 'i18next';
import { notify } from '../activity/notify';

export const GPU_DEVICE_RECOVERED = 'gpu-device-recovered';
export const GPU_DEVICE_LOST = 'gpu-device-lost';

/** What the app reports with `gpu-device-recovered`. */
export interface GpuRecovered {
  lost: number;
  reason: string;
  tookMs: number;
}

/** What the app reports with `gpu-device-lost`: no new device works. */
export interface GpuGaveUp {
  /** The driver stopped several times within minutes. */
  repeated: boolean;
  details: string;
}

/** The last loss the app did not recover from. */
let gaveUp: GpuGaveUp | null = null;

/** The app recovered: one quiet notice. */
export function noteGpuRecovered(): void {
  gaveUp = null;
  notify.info(i18n.t('errors.gpuDeviceRecovered'), { toastId: GPU_DEVICE_RECOVERED, autoClose: 8000 });
}

/** The app could not recover: what the user can do. */
export function noteGpuGaveUp(lost: GpuGaveUp): void {
  gaveUp = lost;
  const key = lost.repeated ? 'errors.gpuDeviceLostRepeatedly' : 'errors.gpuDeviceLost';
  notify.error(i18n.t(key, { details: lost.details }), { toastId: GPU_DEVICE_LOST });
}

/** A preview failed with `device_lost`. The recovery tells the user how it
 * ends and renders again; after it gave up, every further change says so. */
export function notePreviewLost(): void {
  if (gaveUp) noteGpuGaveUp(gaveUp);
}

/** Calls `handler` after every recovery. Returns the stop. */
export function onGpuRecovered(handler: (recovered: GpuRecovered) => void): () => void {
  // Without the native app (tests, `npm run dev`) there is no event.
  const unlisten = listen<GpuRecovered>(GPU_DEVICE_RECOVERED, (event) => handler(event.payload)).catch(() => undefined);
  return () => void unlisten.then((stop) => stop?.());
}
