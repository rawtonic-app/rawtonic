import i18n from 'i18next';
import { sourceOf } from '../entities/photo/photoRef';
import { nikonHighEfficiencyMessage } from './loadError';

/** The backend's error when a photo exceeds the GPU's texture limit
 * (`rawtonic_gpu::gpu_processing::texture_limit_error`). */
const TEXTURE_LIMIT =
  /^The image \((\d+) × (\d+) px\) is larger than this graphics card can render \((\d+) px per side\)\.$/;

/** Export errors of src-tauri/src/export_processing.rs and export_queue.rs. */
const BATCH_FAILED = /^(\d+) of (\d+) exports failed$/;
const OFFLINE = /^(.+) is offline: exporting needs the RAW file$/;
const WRITE_FAILED = /^Failed to write file to '(.+)': (.+)$/s;
const DESTINATION =
  /^(The drive with the export folder is not connected|Failed to create export subdirectory): ([^\n]+)\n([\s\S]+)$/;

export function exportDestinationNotice(error: string) {
  const destination = DESTINATION.exec(error);
  if (!destination) return undefined;
  const [, reason, path, detail] = destination;
  const title =
    reason === 'The drive with the export folder is not connected'
      ? i18n.t('studio.export.errors.driveMissing', { path })
      : i18n.t('studio.export.errors.folderPermission', { path });
  return { title, detail };
}

const KNOWN: Record<string, () => string> = {
  'Export task terminated unexpectedly': () => i18n.t('studio.export.errors.terminated'),
  // rawtonic_runtime::gpu_memory::GPU_MEMORY_EXHAUSTED: still out of memory after the export's retries.
  'Not enough graphics memory for this photo. Close other programs that use the graphics card and export this photo again.':
    () => i18n.t('studio.export.errors.gpuMemory'),
  // rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST: the graphics chip's device was lost (G76/WCC6).
  'This photo could not be rendered on this graphics chip: it stopped responding (out of memory). Quit and reopen Rawtonic, then export this photo again.':
    () => i18n.t('studio.export.errors.gpuDeviceLost'),
  // rawtonic_runtime::gpu_memory::GPU_EXPORT_TOO_COMPLEX: an export variant over a compile-limited driver's ceiling (G76/WCC6).
  "This photo's edits are too complex for this graphics chip's driver to export. Remove some edits (effects, local adjustments) and export it again, or export it on another computer.":
    () => i18n.t('studio.export.errors.gpuTooComplex'),
  "This NEF uses Nikon's High Efficiency compression. Its codec (TicoRAW) is patent-protected, so Rawtonic cannot decode it. Convert the file to DNG with Adobe DNG Converter, or set the camera to Lossless compressed RAW.":
    () => nikonHighEfficiencyMessage(),
  'This export was queued by an older version of Rawtonic: export it again.': () =>
    i18n.t('studio.export.errors.queuedByOlderVersion'),
  'Unreadable export request': () => i18n.t('studio.export.errors.unreadableRequest')
};

function fileName(path: string): string {
  const file = sourceOf(path);
  return file.slice(Math.max(file.lastIndexOf('/'), file.lastIndexOf('\\')) + 1);
}

/** A render or export error in the interface language; other errors keep their text. */
export function renderErrorMessage(error: unknown): string {
  const message = String(error).replace(/^Error: /, '');
  if (message.startsWith('Unreadable export request:') || message.startsWith('Cannot load queued export:'))
    return i18n.t('studio.export.errors.unreadableRequest');
  if (message.startsWith('Cannot start queued export:') || message.startsWith('Cannot read queued photos:'))
    return i18n.t('studio.export.errors.couldNotStart');
  const limit = TEXTURE_LIMIT.exec(message);
  if (limit) {
    const [, width, height, max] = limit;
    return i18n.t('studio.export.errors.textureLimit', { width, height, limit: max });
  }
  const batch = BATCH_FAILED.exec(message);
  if (batch) {
    const [, failed, total] = batch;
    return i18n.t('studio.export.errors.batchFailed', { failed, total });
  }
  const offline = OFFLINE.exec(message);
  if (offline) return i18n.t('studio.export.errors.offline', { file: fileName(offline[1]) });
  const destination = exportDestinationNotice(message);
  if (destination) return `${destination.title}\n${destination.detail}`;
  const write = WRITE_FAILED.exec(message);
  if (write) {
    const [, path, reason] = write;
    return i18n.t('studio.export.errors.writeFailed', { file: fileName(path), error: reason });
  }
  return Object.hasOwn(KNOWN, message) ? KNOWN[message]() : message;
}
