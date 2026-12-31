// SPDX-License-Identifier: AGPL-3.0-or-later
// The processing backend in use and what the GPU start guard left out after
// a crash (src-tauri gpu_start_guard.rs, task WSF): its notice at start and
// its line in Preferences → Processing; the first start's shader compile as
// a running task, and the way out when no graphics backend starts (G76).
import { invoke } from '@tauri-apps/api/core';
import { relaunch } from '@tauri-apps/plugin-process';
import i18n from 'i18next';
import type { TFunction } from 'i18next';
import { Invokes } from '../ui/AppProperties';
import { notify } from '../../activity/notify';
import { useActivityStore } from '../../store/useActivityStore';
import { relaunchAfterSettingsSaves, useSettingsStore } from '../../store/useSettingsStore';
import { confirmRestartIfRunning } from '../../utils/quit';
import { useUIStore } from '../../store/useUIStore';

/** What a start tells about the guard (`gpu_start_guard::Notice`). */
export type GpuStartNotice =
  | { kind: 'fellBack'; crashed: string; stage: string; avoid: string; kept: boolean; keptAtOnce: boolean }
  | { kind: 'openGlPreference' }
  | { kind: 'openGlUnavailable' };

/** `gpu_processing::GpuBackendStatus`. */
export interface GpuBackendStatus {
  inUse: string | null;
  adapter: string | null;
  step: 'clean' | 'fellBack' | 'retrying' | 'kept';
  avoided: string;
  crashed: string;
  crashedOn: string | null;
  /** Kept at the first crash (one compiling the first processor), without a retry. */
  keptAtOnce: boolean;
  /** Backends were left out and none of the others started: the next start tries them again. */
  fallbackFailed: boolean;
  notice: GpuStartNotice | null;
}

export const gpuBackendStatus = () => invoke<GpuBackendStatus>(Invokes.GpuBackendStatus);
export const gpuBackendUseAutomatic = () => invoke<void>(Invokes.GpuBackendUseAutomatic);

const KNOWN = ['vulkan', 'dx12', 'metal', 'gl'] as const;

/** "vulkan,dx12" → "Vulkan / DirectX 12" (wgpu's names as the backend list shows them). */
export function backendNames(list: string | null | undefined, t: TFunction): string {
  return (list ?? '')
    .split(',')
    .map((name) => name.trim())
    .filter(Boolean)
    .map((name) =>
      (KNOWN as readonly string[]).includes(name)
        ? t(`settings.processing.backends.${name as (typeof KNOWN)[number]}`)
        : name
    )
    .join(' / ');
}

/** The notice's text, or null when this start has nothing to tell. */
export function gpuNoticeText(status: GpuBackendStatus, t: TFunction): string | null {
  const notice = status.notice;
  if (!notice) return null;
  if (notice.kind === 'openGlPreference') return t('gpuBackend.openGl');
  if (notice.kind === 'openGlUnavailable') return t('gpuBackend.openGlUnavailable');
  const used = status.inUse ? backendNames(status.inUse, t) : t('gpuBackend.none');
  const crashed = backendNames(notice.crashed, t);
  if (!crashed) return t('gpuBackend.fellBackUnknown', { used });
  // The backend used instead did not start: the next start tries the
  // left-out one again (`fallbackFailed`), whatever the step says.
  if (status.fallbackFailed) return t('gpuBackend.fallbackFailed', { crashed });
  if (!notice.kept) return t('gpuBackend.fellBack', { crashed, used });
  return notice.keptAtOnce ? t('gpuBackend.keptAtOnce', { crashed, used }) : t('gpuBackend.kept', { crashed, used });
}

/** Preferences → Processing: what the guard leaves out, or null when nothing. */
export function leftOutText(status: GpuBackendStatus, t: TFunction): string | null {
  if (status.step !== 'fellBack' && status.step !== 'kept') return null;
  const values = {
    crashed: backendNames(status.crashed, t) || t('gpuBackend.unknownBackend'),
    avoided: backendNames(status.avoided, t) || t('gpuBackend.unknownBackend'),
    date: status.crashedOn ?? '?'
  };
  if (status.fallbackFailed) return t('gpuBackend.leftOutFailed', values);
  if (status.step === 'fellBack') return t('gpuBackend.leftOut', values);
  return status.keptAtOnce ? t('gpuBackend.leftOutKeptAtOnce', values) : t('gpuBackend.leftOutKept', values);
}

let noticeShown = false;

/** At start: the guard's notice, once per run, with a way to Preferences. */
export function showGpuBackendNotice(status: GpuBackendStatus): void {
  const text = gpuNoticeText(status, i18n.t);
  if (!text || noticeShown) return;
  noticeShown = true;
  notify.warning(text, {
    toastId: 'gpu-backend-fallback',
    actions: [
      {
        label: i18n.t('gpuBackend.openPreferences'),
        run: () => useUIStore.getState().setUI({ isSettingsOpen: true, settingsCategory: 'processing' })
      }
    ]
  });
}

/** How long the first start's compile may take before it is shown. */
export const PREPARING_SHOWN_AFTER_MS = 1500;
export const PREPARING_ID = 'gpu-preparing';

/**
 * The start's first shader compile as a running task in the activity centre
 * ("Preparing graphics for this computer"), shown once it takes longer than
 * `PREPARING_SHOWN_AFTER_MS`, then a short notice with its time (also under
 * Done). A warm
 * start finishes before it is shown. `ready` resolves when the compile is
 * done (`gpu_first_display_ready`): true when it compiled, false when the
 * GPU did not start (that failure is told on its own, `gpu-start-failed`).
 */
export async function watchGraphicsPreparation(
  ready: () => Promise<boolean> = () => invoke<boolean>(Invokes.GpuFirstDisplayReady),
  shownAfterMs = PREPARING_SHOWN_AFTER_MS
): Promise<void> {
  const started = Date.now();
  let shown = false;
  const timer = setTimeout(() => {
    shown = true;
    useActivityStore.getState().start({
      id: PREPARING_ID,
      source: 'app',
      title: i18n.t('gpuBackend.preparing'),
      detail: i18n.t('gpuBackend.preparingDetail')
    });
  }, shownAfterMs);
  const compiled = await ready().catch(() => false);
  clearTimeout(timer);
  if (!shown) return;
  if (!compiled) {
    useActivityStore.getState().finish(PREPARING_ID);
    return;
  }
  const seconds = Math.max(1, Math.round((Date.now() - started) / 1000));
  // The end is said, not only logged under Done: the header's running task
  // just goes away otherwise.
  useActivityStore.getState().resolve(PREPARING_ID);
  notify.info(i18n.t('gpuBackend.prepared', { seconds }), { toastId: PREPARING_ID, autoClose: 6000 });
}

export const COMPILING_ID = 'gpu-compiling';

/**
 * How soon after a wait another one counts as the same: during a drag each
 * newer frame replaces the one that waits, and the wait goes on.
 */
export const SAME_WAIT_MS = 250;

/**
 * A later wait for a shader compile (the frame of a new edit or photo, Auto,
 * an export) as the same running task "Preparing graphics for this
 * computer", shown once it lasts longer than `PREPARING_SHOWN_AFTER_MS`:
 * on some drivers one compile takes 65–90 s (WFQ, Radeon 680M). Fed by
 * `gpu-compiling` (true when something the photographer asked for starts to
 * wait, false when nothing does any more); a compile nobody waits for sends
 * nothing. Not shown while the first start's own task
 * (`watchGraphicsPreparation`) runs.
 */
export function createCompileActivity(shownAfterMs = PREPARING_SHOWN_AFTER_MS) {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let ending: ReturnType<typeof setTimeout> | null = null;
  let shown = false;
  /** The time came during a pause between two waits: shown once the next goes on. */
  let due = false;
  const end = () => {
    ending = null;
    due = false;
    if (timer) clearTimeout(timer);
    timer = null;
    if (!shown) return;
    shown = false;
    useActivityStore.getState().resolve(COMPILING_ID);
  };
  return (running: boolean) => {
    if (running) {
      if (ending) clearTimeout(ending);
      ending = null;
      if (timer || shown) return;
      const show = () => {
        if (ending) {
          timer = null;
          due = true;
          return;
        }
        const activity = useActivityStore.getState();
        // The first start's task says it already; looked at again later.
        if (activity.entries.some((e) => e.id === PREPARING_ID && e.status === 'running')) {
          timer = setTimeout(show, shownAfterMs);
          return;
        }
        timer = null;
        shown = true;
        activity.start({
          id: COMPILING_ID,
          source: 'app',
          title: i18n.t('gpuBackend.preparing'),
          detail: i18n.t('gpuBackend.preparingDetail')
        });
      };
      if (due) {
        due = false;
        show();
      } else {
        timer = setTimeout(show, shownAfterMs);
      }
      return;
    }
    if (!ending && (timer || shown)) ending = setTimeout(end, SAME_WAIT_MS);
  };
}

/**
 * `createCompileActivity` fed by the `gpu-compiling` events (`event`) and,
 * once the window listens, by whether something waits already (`ask`,
 * `gpu_compiling`). An event that arrives after the question was asked is
 * newer than its answer, which is then dropped: a wait that ended meanwhile
 * would otherwise stay shown.
 */
export function followCompiles(
  running: () => Promise<boolean> = () => invoke<boolean>(Invokes.GpuCompiling),
  shownAfterMs = PREPARING_SHOWN_AFTER_MS
) {
  const activity = createCompileActivity(shownAfterMs);
  let events = 0;
  return {
    event(compiling: boolean) {
      events++;
      activity(compiling);
    },
    async ask() {
      const asked = events;
      const compiling = await running();
      if (compiling && events === asked) activity(true);
    }
  };
}

/**
 * "Reset graphics settings and retry": nothing left out after a crash, the
 * processing backend back to Auto, then a relaunch once every setting is
 * written. A failure stays in the activity centre.
 */
export async function resetGraphicsAndRetry(restart: () => Promise<void> = relaunch): Promise<void> {
  try {
    // Asked first, so that "Keep Working" changes nothing.
    if (!(await confirmRestartIfRunning())) return;
    await gpuBackendUseAutomatic();
    const { appSettings, handleSettingsChange } = useSettingsStore.getState();
    if (appSettings && (appSettings.processingBackend ?? 'auto') !== 'auto') {
      await handleSettingsChange({ ...appSettings, processingBackend: 'auto' });
    }
    const unsaved = await relaunchAfterSettingsSaves(restart);
    if (unsaved.length > 0) throw new Error(unsaved.join(', '));
  } catch (error) {
    notify.error(
      i18n.t('gpuBackend.resetFailed', { details: error instanceof Error ? error.message : String(error) }),
      {
        toastId: 'gpu-reset-failed'
      }
    );
  }
}
