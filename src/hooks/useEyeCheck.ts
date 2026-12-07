// SPDX-License-Identifier: AGPL-3.0-or-later
import { useEffect, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import i18n from 'i18next';
import { notify } from '../activity/notify';
import { Invokes } from '../components/ui/AppProperties';
import { useEyesStore } from '../store/useEyesStore';
import { useLibraryStore } from '../store/useLibraryStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { EYES_CHANGED } from './useCatalogSearch';
import { errorCode, errorMessage } from '../shared/ipc/errors';
import { notifyDownloadFailed } from '../utils/aiErrors';

/** How long list changes settle before the summaries are read again. */
const SUMMARY_DELAY_MS = 300;
/** How long list changes settle before the pass is asked to start again. */
const RESTART_DELAY_MS = 2000;
/** How often the open library is asked for photographs not read yet. */
export const BACKLOG_CHECK_MS = 30_000;

/** The notice that the eye check needs the face models: one entry, settled
 * once the check runs. */
export const EYE_MODELS_NOTICE = 'library:eyes:models-missing';

/** The eye check runs (the face models are there): the Library's offer to
 * check and the notice asking for the models go. */
function modelsReady() {
  useEyesStore.getState().setModelsMissing(false);
  notify.dismiss(EYE_MODELS_NOTICE);
}

/** Asks the open library's pass to take photographs not read yet (never
 * downloading): a pass that starts shows the face models are there now
 * (installed meanwhile, e.g. by Face retouch), and one that cannot shows
 * they are still missing. */
function lookAgain(directory: string) {
  invoke(Invokes.StartEyeCheck, { directory, download: false, resume: false })
    .then(() => {
      if (useEyesStore.getState().modelsMissing) modelsReady();
    })
    .catch((error) => {
      if (errorCode(error) === 'models_missing') useEyesStore.getState().setModelsMissing(true);
    });
}

/** The photographer asked to check eyes: turns the background check on for
 * every library and starts it here, downloading the face models if they
 * are missing (an explicit request, PRIVACY.md). A failed or cancelled
 * download leaves the Library's button to ask again. */
export async function checkEyes(directory: string) {
  const { appSettings, handleSettingsChange } = useSettingsStore.getState();
  if (appSettings && !appSettings.eyeCheck) await handleSettingsChange({ ...appSettings, eyeCheck: true });
  try {
    await invoke(Invokes.StartEyeCheck, { directory, download: true, resume: true });
    modelsReady();
  } catch (error) {
    const code = errorCode(error);
    if (code === 'download_failed' || code === 'cancelled' || code === 'models_missing')
      useEyesStore.getState().setModelsMissing(true);
    if (code === 'download_failed') notifyDownloadFailed(error);
    else if (code !== 'cancelled') notify.error(i18n.t('studio.eyes.startFailed', { error: errorMessage(error) }));
  }
}

/**
 * Runs the eye check of the open library while it is turned on: starts the
 * background pass (never downloading by itself; without the face models it
 * offers the download) and again for photographs added later, stops it when
 * the library closes or the check is turned off, and keeps the Library's
 * per-photograph summaries to the listed photographs and to every reading
 * or call.
 */
export function useEyeCheck() {
  const directory = useLibraryStore((s) => s.sessionDirectory);
  const imageList = useLibraryStore((s) => s.imageList);
  const enabled = useSettingsStore((s) => !!s.appSettings?.eyeCheck);
  const generation = useEyesStore((s) => s.generation);

  // Starts the pass for this library; it stops when the library closes or
  // the check is turned off.
  useEffect(() => {
    if (!directory || !enabled) return;
    invoke(Invokes.StartEyeCheck, { directory, download: false, resume: true })
      .then(modelsReady)
      .catch((error) => {
        // The face models are not installed (`ai_faces::FACE_MODELS_MISSING`).
        if (errorCode(error) === 'models_missing') {
          useEyesStore.getState().setModelsMissing(true);
          notify.warn(i18n.t('studio.eyes.modelsMissing'), {
            toastId: EYE_MODELS_NOTICE,
            actions: [{ label: i18n.t('studio.eyes.download'), run: () => checkEyes(directory), settles: true }]
          });
        } else notify.warn(i18n.t('studio.eyes.startFailed', { error: errorMessage(error) }));
      });
    return () => {
      // This library's pass only: the next library's may have started.
      invoke(Invokes.StopEyeCheck, { directory }).catch(() => {});
    };
  }, [directory, enabled]);

  // Photographs that came in later are read too, however they came (an
  // import into another folder, tethering, a hot folder, a sync): the
  // catalog is asked for unread ones every BACKLOG_CHECK_MS (one count; a
  // running pass takes them anyway), and at once when the list changes.
  // Neither undoes a Cancel: that library waits until it is opened again.
  useEffect(() => {
    if (!directory || !enabled) return;
    const timer = setInterval(() => {
      lookAgain(directory);
    }, BACKLOG_CHECK_MS);
    return () => clearInterval(timer);
  }, [directory, enabled]);
  const firstList = useRef(true);
  useEffect(() => {
    if (firstList.current) {
      firstList.current = false;
      return;
    }
    if (!directory || !enabled) return;
    const timer = setTimeout(() => {
      lookAgain(directory);
    }, RESTART_DELAY_MS);
    return () => clearTimeout(timer);
    // `directory` and `enabled` start it above; only a new list asks here.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [imageList]);

  // With the check off, its filter would hide photographs it no longer
  // shows: it goes back to all eyes.
  const settingsRead = useSettingsStore((s) => s.appSettings !== null);
  useEffect(() => {
    if (!settingsRead || enabled) return;
    const { filterCriteria, setFilterCriteria } = useLibraryStore.getState();
    if ((filterCriteria.eyes ?? 'all') !== 'all') setFilterCriteria({ eyes: 'all' });
  }, [settingsRead, enabled]);

  useEffect(() => {
    if (!directory) return;
    let gone = false;
    let stop: (() => void) | undefined;
    listen(EYES_CHANGED, () => useEyesStore.getState().changed())
      .then((unlisten) => (gone ? unlisten() : (stop = unlisten)))
      .catch(() => {});
    return () => {
      gone = true;
      stop?.();
    };
  }, [directory]);

  useEffect(() => {
    const store = useEyesStore.getState();
    if (!directory || !enabled) {
      store.reset();
      return;
    }
    const timer = setTimeout(() => {
      store
        .load(
          directory,
          imageList.map((image) => image.path)
        )
        .catch(() => {});
    }, SUMMARY_DELAY_MS);
    return () => clearTimeout(timer);
  }, [directory, enabled, imageList, generation]);
}
