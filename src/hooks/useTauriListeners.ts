import { loadErrorText } from '../utils/loadError';
import { useEffect, useRef } from 'react';
import { UnlistenFn, listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import { notify } from '../activity/notify';
import i18n from 'i18next';
import { ImageFile, Invokes, Progress } from '../components/ui/AppProperties';
import { Status } from '../components/ui/ExportImportProperties';
import {
  ExportItemProgress,
  ExportQueueSnapshot,
  ExternalEditSession,
  useProcessStore
} from '../store/useProcessStore';
import { followsExportItems, loadExportItems } from '../components/studio/StudioExportQueue';
import { offerInterruptedEditWith } from '../components/studio/OpenWithMenus';
import { debouncedSetHistory, useEditorStore } from '../store/useEditorStore';
import { useScopeReferenceStore, type ScopeReferenceStatus } from '../utils/scopeReference';
import { useUIStore } from '../store/useUIStore';
import { unreadableEdits } from '../utils/unreadableEdits';
import { useActivityStore } from '../store/useActivityStore';
import { useLibraryStore } from '../store/useLibraryStore';
import { useMultiViewStore } from '../store/useMultiViewStore';
import { GPU_DEVICE_LOST, GPU_DEVICE_RECOVERED } from '../utils/gpuRecovery';
import {
  forMonitorTransform,
  MONITOR_COLOUR_CHANGED,
  setMonitorTransform,
  thumbnailFileUrl
} from '../utils/thumbnailUrl';
import { followPathMoves } from '../utils/pathKeyedState';
import { libraryImageIndex, libraryImagePath } from '../utils/libraryIndex';
import { setMergeStateFor } from './useProductivityActions';
import { cancelQuitRequest, confirmQuitWithUnsaved, handleQuitRequest } from '../utils/quit';
import { recountAfterFileOperation } from '../utils/offline';
import { throttleAsync } from '../utils/throttle';
import { IMPORTS_CHANGED } from '../utils/folderSync';
import { notifyExportOutputs } from '../utils/exportFeedback';
import { metadataWritten } from '../utils/catalogWrites';
import { notDeliveredToast } from '../components/session/tether';
import { PhotoBatch, batchPhotoSettled, photoBatches, unsettledPhotos } from '../utils/photoWrites';
import { globalImageCache } from '../utils/ImageLRUCache';
import { debouncedSave } from './useEditorActions';
import { AI_SELECTIONS_DETECTED, adoptQueuedSelections } from '../utils/queuedSelections';
import { sourceOf } from '../entities/photo/photoRef';
import {
  gpuBackendStatus,
  resetGraphicsAndRetry,
  showGpuBackendNotice,
  watchGraphicsPreparation,
  followCompiles
} from '../components/panel/gpuBackend';

type EditorState = ReturnType<typeof useEditorStore.getState>;

// No graphics backend could start the GPU (src-tauri gpu_processing.rs
// `gpu_start_error`): no photo can be developed or exported, so it stays a
// failure in the activity centre, names what failed and offers the way out.
// The activity centre opens on it, so the way out is in view, not behind
// the header's truncated line.
const showGpuStartError = (details: string) => {
  notify.error(i18n.t('errors.gpuStartFailed', { details }), {
    toastId: 'gpu-start-failed',
    actions: [{ label: i18n.t('gpuBackend.resetAndRetry'), run: () => resetGraphicsAndRetry() }]
  });
  useActivityStore.getState().setOpen(true);
};

// Event payloads, as emitted by the backend in src-tauri/src.
interface AnalyticsUpdatePayload {
  path: string;
  // image_processing::HistogramData / WaveformData, typed as the editor store fields they are written to.
  histogram: EditorState['histogram'];
  waveform: EditorState['waveform'];
  /** The counted frame's analytics generation (scope_images.rs). */
  generation?: number;
  /** The layer whose mask the histogram and scopes counted; null: the whole photo. */
  layer?: string | null;
  /** The layer the scopes were asked to count (null: the whole photo). */
  askedLayer?: string | null;
}

interface ThumbnailGeneratedPayload {
  path: string;
  thumbnailPath: string;
  previewPath: string;
  /** Null when no sidecar was read (the listing knows them). */
  rating: number | null;
  is_edited: boolean | null;
  // Inline thumbnail data URL; the current backend sends file paths instead.
  data?: string;
}

interface ImageMetadataLoadedPayload {
  path: string;
  rating: number;
  is_edited: boolean;
  tags: string[] | null;
}

/** Ratings a batch of the facts pass took from the camera (`library_search`):
 * (path, rating) pairs, paths as the catalog holds them. */
type CameraRatingsPayload = [string, number][];

interface PathProgressPayload {
  current: number;
  total: number;
  path: string;
}

interface MergeCompletePayload {
  job: number;
  base64: string;
  overlay: string | null;
  report: Record<string, unknown>;
  width: number;
  height: number;
}

interface TauriListenerProps {
  refreshAllFolderTrees: () => void;
  handleSelectSubfolder: (
    path: string,
    isNewRoot?: boolean,
    preloadedImages?: ImageFile[],
    expandParents?: boolean,
    preserveEditor?: boolean
  ) => void | Promise<void>;
  refreshImageList: () => void;
  markGenerated: (path: string) => void;
  /** A tile that could not be made: asked for again with the next viewport. */
  markOutdated?: (path: string) => void;
  /** Whether a tile in view asked for this photograph's thumbnail: those are
   * revealed first. */
  isInView?: (path: string) => boolean;
  /** Opens a photograph (in Develop with `openInEditor`). */
  handleImageSelect?: (path: string, openInEditor?: boolean) => void;
}

interface BatchWriteSettledPayload {
  /** The tag the webview gave the command (its write queue entry's batch). */
  batch?: unknown;
  /** The photograph it finished. */
  path?: unknown;
  /** Why it was not written (`null`: it was). */
  ok?: unknown;
  /** Photographs the command writes besides `path` (also settled by it). */
  also?: unknown;
}

/** A photograph of a batch command that finished, as the backend reports it
 * (`BatchWriteSettled` in src-tauri/src/file_management/edits.rs, emitted by
 * edits.rs and ai_faces.rs) in the webview's form of it
 * (`rawtonic:batch-write-settled`, `photoWrites.onBatchWriteSettled`):
 * `ok` is set only for a photograph not written. Null for no report or an
 * unreadable one (a shape the backend never sends is no progress): no tag
 * or photo, an empty one, or an `ok` that is neither a reason nor null. */
function normalizedBatchWriteSettled(payload: BatchWriteSettledPayload | null | undefined): {
  tag: string;
  path: string;
  ok?: string;
  also: string[];
} | null {
  const { batch, path, ok, also } = payload ?? {};
  if (typeof batch !== 'string' || !batch || typeof path !== 'string' || !path) return null;
  // Rust serializes successful writes as an explicit null. A missing
  // result is malformed, so it cannot count as a successful write.
  if (ok !== null && typeof ok !== 'string') return null;
  return {
    tag: batch,
    path,
    ...(typeof ok === 'string' ? { ok } : {}),
    also: Array.isArray(also) ? also.filter((each): each is string => typeof each === 'string') : []
  };
}

/** The batch a report of `tag` is about: a queued batch command
 * (`photoBatches`), never another queued write. */
function batchNamed(tag: string): PhotoBatch | null {
  for (const batch of photoBatches().values()) if (batch.tag === tag) return batch;
  return null;
}

/**
 * The photographs one report settles for `batch`, in its order: `path` and
 * those in `also`, each once, each in the batch, and only those the batch
 * still waits for (`unsettledPhotos`). The report's own photograph must be
 * one of them: a repeated, late or foreign photograph is dropped whole (also
 * as a duplicate or late primary: what it names is the primary's to say).
 * `path` comes first so a failure first reaches the batch as itself; `also`
 * never carries the same failure twice. Null when the report settles no
 * photograph.
 */
function reportSettles(batch: PhotoBatch, path: string, also: string[]): string[] | null {
  const waiting = new Set(unsettledPhotos(batch));
  if (!waiting.delete(path)) return null;
  const settled = [path];
  for (const extra of also) if (waiting.delete(extra)) settled.push(extra);
  return settled;
}

/**
 * The backend's photographs of a batch command as the webview hears them: it
 * passes each report on, normalized, as the webview's own
 * `rawtonic:batch-write-settled` - once per photograph it settled, so
 * quitting (`utils/quit`, via `onBatchWriteSettled`) answers the backend
 * (`quit_saving`) photo by photo and keeps each photograph a command failed
 * for its prompt. A report of no queued batch, of a photograph it no longer
 * waits for (repeated, late, of another batch) or unreadable is dropped
 * before that: it is no progress and no new failure. Returns its unlisten.
 */
function batchWriteSettledListener(): Promise<UnlistenFn> {
  return listen<BatchWriteSettledPayload>('batch-write-settled', (event) => {
    const settled = normalizedBatchWriteSettled(event.payload);
    const batch = settled && batchNamed(settled.tag);
    const photos = settled && batch && reportSettles(batch, settled.path, settled.also);
    if (!settled || !batch || !photos) return;
    for (const photo of photos) {
      batchPhotoSettled(batch.id, photo, settled.ok);
      // (The photograph settled, not the batch: quitting forgets the batch
      // once its write settles, while these reports still come.)
      window.dispatchEvent(
        new CustomEvent('rawtonic:batch-write-settled', {
          detail: { tag: settled.tag, path: photo, ...(settled.ok !== undefined ? { ok: settled.ok } : {}), also: [] }
        })
      );
    }
  });
}

/** How often the grid lists its folder again while an ingest copies
 * photographs into it (at most four times a second), and how often the
 * folder counts follow. */
export const INGEST_LIST_REFRESH_MS = 250;
export const INGEST_TREE_REFRESH_MS = 1000;

const parentFolder = (path: string) => path.slice(0, Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\')));

/** New grid thumbnails taken into the store per animation frame. */
export const THUMBNAILS_PER_FRAME = 12;

/** Buffered thumbnails in the order they are revealed: those of tiles in
 * view first, each group in arrival order. */
export function revealOrder(paths: string[], isInView?: (path: string) => boolean): string[] {
  if (!isInView) return paths;
  const inView: string[] = [];
  const rest: string[] = [];
  for (const path of paths) (isInView(path) ? inView : rest).push(path);
  return inView.length ? inView.concat(rest) : paths;
}

export function useTauriListeners({
  refreshAllFolderTrees,
  handleSelectSubfolder,
  refreshImageList,
  markGenerated,
  markOutdated,
  isInView,
  handleImageSelect
}: TauriListenerProps) {
  const refs = useRef({
    refreshAllFolderTrees,
    handleSelectSubfolder,
    refreshImageList,
    markGenerated,
    markOutdated,
    isInView,
    handleImageSelect
  });
  const latestCapture = useRef(0);

  useEffect(() => {
    refs.current = {
      refreshAllFolderTrees,
      handleSelectSubfolder,
      refreshImageList,
      markGenerated,
      markOutdated,
      isInView,
      handleImageSelect
    };
  });

  const thumbnailBuffer = useRef<Record<string, string>>({});
  const mediumThumbnailBuffer = useRef<Record<string, string>>({});
  /** Quick tiles to show, or with null to take away. */
  const quickBuffer = useRef<Record<string, string | null>>({});
  const ratingBuffer = useRef<Record<string, number>>({});
  const editStatusBuffer = useRef<Record<string, boolean>>({});
  const flushHandle = useRef<number | null>(null);

  /** A capture the hot folder or the tether brought in: it joined their
   * import batch (Previous Import) and is selected in the Library, as in
   * Capture One — with `inDevelop` (tether), also opened when Develop is
   * showing, and its folder shown when another one is. */
  const showCapture = (
    {
      destination,
      skipped,
      error,
      session
    }: { destination: string | null; skipped: boolean; error: string | null; session?: string },
    inDevelop: boolean
  ) => {
    if (!destination || skipped || error) return;
    // A capture of another library (still arriving after a switch) does not
    // move this one's view.
    const sameLibrary = () => {
      const open = useLibraryStore.getState().sessionDirectory;
      return !session || !open || session.replace(/[\\/]$/, '') === open.replace(/[\\/]$/, '');
    };
    if (!sameLibrary()) return;
    // Only the newest capture is shown once the views have caught up (an
    // earlier one's slower refresh must not bring it back).
    const capture = ++latestCapture.current;
    window.dispatchEvent(new Event(IMPORTS_CHANGED));
    const { currentFolderPath, setLibrary } = useLibraryStore.getState();
    const folder = destination.slice(0, Math.max(destination.lastIndexOf('/'), destination.lastIndexOf('\\')));
    void refs.current.refreshAllFolderTrees();
    // A tethered capture brings its folder into view (Capture One's viewer
    // follows the captures); a hot folder capture does not move the view.
    const shown =
      currentFolderPath === folder
        ? Promise.resolve(refs.current.refreshImageList())
        : inDevelop
          ? // Develop stays open while its folder changes (Capture One's
            // viewer keeps showing the newest capture).
            Promise.resolve(
              refs.current.handleSelectSubfolder(
                folder,
                false,
                undefined,
                true,
                useUIStore.getState().activeView === 'editor'
              )
            )
          : null;
    if (!shown) return;
    void shown.then(() => {
      if (capture !== latestCapture.current || !sameLibrary()) return;
      // The folder change did happen (a later navigation may have cut it).
      if (useLibraryStore.getState().currentFolderPath !== folder) return;
      if (useUIStore.getState().activeView !== 'editor')
        setLibrary({ multiSelectedPaths: [destination], libraryActivePath: destination });
      else if (inDevelop) refs.current.handleImageSelect?.(destination, true);
    });
  };

  useEffect(() => {
    // Exports a quit or crash interrupted are kept for resuming.
    invoke<ExportQueueSnapshot>(Invokes.ExportQueueJobs)
      .then((snapshot) => {
        if (!Array.isArray(snapshot?.jobs)) return;
        // An interrupted one waits under Needs attention with Resume
        // (activity/bridges.ts).
        useProcessStore.getState().setExportQueue(snapshot);
      })
      .catch(() => {});
    // An Edit With the quit cut short is not resumed but offered again.
    void offerInterruptedEditWith(i18n.t);
  }, []);

  useEffect(() => {
    let isEffectActive = true;
    const compiles = followCompiles();

    const flushThumbnailBatch = () => {
      flushHandle.current = null;
      if (!isEffectActive) return;

      // Reveal at most a few new thumbnails per frame: a whole burst of new
      // images loading and painting together made the first grid seconds of
      // large sessions drop frames (53–69 ms with 5,000 RAWs).
      // Tiles in view first: after a fast scroll the buffer still holds the
      // thumbnails of every row it passed, and the photographs shown now
      // waited behind them (G53 DKT1).
      const thumbPaths = Object.keys(thumbnailBuffer.current);
      const now = revealOrder(thumbPaths, refs.current.isInView).slice(0, THUMBNAILS_PER_FRAME);
      const pendingThumbs: Record<string, string> = {};
      const pendingMediumThumbs: Record<string, string> = {};
      for (const path of now) {
        pendingThumbs[path] = thumbnailBuffer.current[path];
        if (mediumThumbnailBuffer.current[path]) pendingMediumThumbs[path] = mediumThumbnailBuffer.current[path];
        delete thumbnailBuffer.current[path];
        delete mediumThumbnailBuffer.current[path];
      }
      const pendingQuick = quickBuffer.current;
      quickBuffer.current = {};
      const pendingRatings = ratingBuffer.current;
      const pendingEdits = editStatusBuffer.current;

      ratingBuffer.current = {};
      editStatusBuffer.current = {};
      if (thumbPaths.length > now.length) scheduleFlush();

      if (Object.keys(pendingThumbs).length > 0) {
        useProcessStore.getState().setProcess((state) => ({
          thumbnails: { ...state.thumbnails, ...pendingThumbs },
          mediumThumbnails: { ...state.mediumThumbnails, ...pendingMediumThumbs }
        }));
        useEditorStore.getState().setEditor((state) => {
          const image = state.selectedImage;
          const thumbnailUrl = image && pendingMediumThumbs[image.path];
          if (
            !image ||
            image.isReady ||
            image.thumbnailSource === 'embedded' ||
            state.hasRenderedFirstFrame ||
            !thumbnailUrl ||
            image.thumbnailUrl === thumbnailUrl
          )
            return state;
          return { selectedImage: { ...image, thumbnailUrl } };
        });
      }

      // After the exact tiles that take a quick one's place.
      if (Object.keys(pendingQuick).length > 0) {
        useProcessStore.getState().setProcess((state) => {
          const quickThumbnails = { ...state.quickThumbnails };
          for (const [path, url] of Object.entries(pendingQuick)) {
            // An exact tile still waiting for its frame keeps the quick one
            // until it is taken in.
            if (url) quickThumbnails[path] = url;
            else if (thumbnailBuffer.current[path]) quickBuffer.current[path] = null;
            else delete quickThumbnails[path];
          }
          return { quickThumbnails };
        });
      }
      if (Object.keys(pendingRatings).length > 0 || Object.keys(pendingEdits).length > 0) {
        useLibraryStore.getState().setLibrary((state) => {
          const indices = libraryImageIndex(state.imageList);
          // Most thumbnail events repeat the existing 0/false metadata. Keep
          // references stable so a 20k-image library is not sorted again per tile.
          // A thumbnail's rating was read from the sidecar when its generation
          // began, so it only fills a rating the listing did not bring: a
          // later listing or rating (a photograph followed by Synchronize
          // Folder, rated meanwhile) is newer and stays.
          const changedRatings = Object.entries(pendingRatings).filter(
            ([path, rating]) =>
              state.imageRatings[path] === undefined &&
              state.imageList[indices.get(path) ?? -1]?.rating === undefined &&
              rating !== 0
          );
          const changedEdits = Object.entries(pendingEdits).filter(([path, edited]) => {
            const image = state.imageList[indices.get(path) ?? -1];
            return image && Boolean(image.is_edited) !== edited;
          });
          const hasChangedEdits = changedEdits.length > 0;
          if (!changedRatings.length && !hasChangedEdits) return state;
          const imageList = hasChangedEdits ? state.imageList.slice() : state.imageList;
          for (const [path, is_edited] of changedEdits) {
            const index = indices.get(path)!;
            imageList[index] = { ...imageList[index], is_edited };
          }
          return {
            imageRatings: changedRatings.length
              ? { ...state.imageRatings, ...Object.fromEntries(changedRatings) }
              : state.imageRatings,
            imageList
          };
        });
      }
    };

    const scheduleFlush = () => {
      if (flushHandle.current !== null) return;
      flushHandle.current = requestAnimationFrame(flushThumbnailBatch);
    };

    /** A quick tile, or with null its end: the exact one takes its place. The
     * last word counts, they come in order (`tile_tickets.rs`). */
    const acceptQuick = (path: string, url: string | null) => {
      if (!url && !quickBuffer.current[path] && !useProcessStore.getState().quickThumbnails[path]) return;
      quickBuffer.current[path] = url;
      scheduleFlush();
    };

    const acceptThumbnail = (payload: ThumbnailGeneratedPayload) => {
      const { path: emittedPath, thumbnailPath, previewPath, rating, is_edited, data } = payload;
      useProcessStore.getState().setProcess((state) => ({
        imageErrors: Object.fromEntries(Object.entries(state.imageErrors).filter(([path]) => path !== emittedPath))
      }));
      // Batch operations can publish the canonical Windows path while the
      // grid was listed through its plain spelling. Update that visible tile.
      const images = useLibraryStore.getState().imageList;
      const path = libraryImagePath(images, emittedPath);

      if (thumbnailPath && previewPath) {
        thumbnailBuffer.current[path] = thumbnailFileUrl(thumbnailPath);
        mediumThumbnailBuffer.current[path] = thumbnailFileUrl(previewPath);
        refs.current.markGenerated(path);
      } else if (data) {
        thumbnailBuffer.current[path] = data;
        mediumThumbnailBuffer.current[path] = data;
        refs.current.markGenerated(path);
      }
      if (thumbnailPath || data) acceptQuick(path, null);
      if (rating != null) {
        ratingBuffer.current[path] = rating;
      }
      if (is_edited != null) {
        editStatusBuffer.current[path] = is_edited;
      }
      if (thumbnailPath || data || rating != null || is_edited != null) {
        scheduleFlush();
      }
    };

    // An ingest's photographs appear in the grid as each is copied
    // (`session-ingest-imported`), the list read again at most every
    // INGEST_LIST_REFRESH_MS, so the user browses and opens them meanwhile.
    const ingestFolders = new Set<string>();
    const refreshIngestList = throttleAsync(async () => {
      const folders = new Set(ingestFolders);
      ingestFolders.clear();
      const { currentFolderPath } = useLibraryStore.getState();
      const shown = currentFolderPath?.replaceAll('\\', '/').replace(/\/$/, '');
      if (
        isEffectActive &&
        shown &&
        [...folders].some((folder) => {
          const destination = folder.replaceAll('\\', '/');
          return destination === shown || destination.startsWith(shown + '/');
        })
      )
        await refs.current.refreshImageList();
    }, INGEST_LIST_REFRESH_MS);
    const refreshIngestTree = throttleAsync(
      () => isEffectActive && refs.current.refreshAllFolderTrees(),
      INGEST_TREE_REFRESH_MS
    );

    const listeners = [
      // A long batch command (Auto adjustments, face retouch) reports each
      // photograph as it finishes (`batch-write-settled` in src-tauri); the
      // webview's own form follows its photographs, never on a timer.
      batchWriteSettledListener(),
      listen<{ source: string; destination: string | null; skipped: boolean; error: string | null }>(
        'session-ingest-imported',
        (event) => {
          if (!isEffectActive) return;
          const { destination, skipped, error } = event.payload;
          if (!destination || error) return;
          const source = event.payload.source;
          const shown = useEditorStore.getState().selectedImage;
          if (source && shown?.path === source && destination !== source) {
            void Promise.resolve(
              refs.current.handleSelectSubfolder(parentFolder(destination), false, undefined, true, true)
            ).then(() => {
              if (useEditorStore.getState().selectedImage?.path !== source) return;
              useLibraryStore
                .getState()
                .setLibrary({ multiSelectedPaths: [destination], libraryActivePath: destination });
              refs.current.handleImageSelect?.(destination, true);
            });
          }
          if (skipped) return;
          ingestFolders.add(parentFolder(destination));
          refreshIngestList();
          refreshIngestTree();
        }
      ),
      listen<AnalyticsUpdatePayload>('analytics-update', (event) => {
        if (isEffectActive && event.payload.path === useEditorStore.getState().selectedImage?.path) {
          const update: Pick<
            Partial<EditorState>,
            'histogram' | 'waveform' | 'scopesGeneration' | 'scopesLayer' | 'scopesAskedLayer'
          > = {};
          const { histogram, waveform, generation } = event.payload;
          if (histogram != null) update.histogram = { ...histogram, generation };
          if (waveform != null) update.waveform = { ...waveform, generation };
          if (typeof generation === 'number') update.scopesGeneration = generation;
          if (event.payload.layer !== undefined) update.scopesLayer = event.payload.layer;
          if (event.payload.askedLayer !== undefined) update.scopesAskedLayer = event.payload.askedLayer;
          useEditorStore.getState().setEditor(update);
        }
      }),
      listen<ScopeReferenceStatus>('scope-reference-updated', (event) => {
        if (isEffectActive) useScopeReferenceStore.getState().handleReferenceUpdated(event.payload);
      }),
      // The background queue computed a photo's AI selections: the open
      // photograph's editor takes them into the recipe it holds.
      listen<string>(AI_SELECTIONS_DETECTED, (event) => {
        if (!isEffectActive) return;
        adoptQueuedSelections(event.payload).catch((error) =>
          console.error('Taking the computed AI selections failed:', error)
        );
      }),
      listen<string>('open-with-file', (event) => {
        if (isEffectActive) useProcessStore.getState().setProcess({ initialFileToOpen: event.payload });
      }),
      listen<ExternalEditSession>('external-edit-session', (event) => {
        if (isEffectActive) useProcessStore.getState().setProcess({ externalEditSession: event.payload });
      }),
      // Another program saved an Edit With render (open_with.rs): its kept
      // previews are stale (the new thumbnail follows as thumbnail-generated),
      // and the viewer decodes it again when it shows it.
      listen<{ path: string }>('edit-with-saved', (event) => {
        if (!isEffectActive) return;
        const { path } = event.payload;
        globalImageCache.deleteByPrefix(path);
        // Selecting it again does nothing; decoding it again shows the new
        // pixels. The recipe in the editor is saved first (after a slider
        // drag under way ends), so the decode reads it back unchanged.
        // Its undo history stays: the load starts a new one, which is
        // replaced by the kept one once the photograph is ready again.
        const reload = () => {
          const shown = useEditorStore.getState().selectedImage;
          if (!shown?.isDecoded || sourceOf(shown.path) !== path) return;
          // An undo step still waiting for its debounce goes into the
          // history kept, not into the loader's new one.
          debouncedSetHistory.flush();
          const { selectedImage, adjustments, history, historyIndex, setEditor } = useEditorStore.getState();
          if (!selectedImage) return;
          // No thumbnail from this save: the decode still loaded is the
          // render before the save (the watcher made the new thumbnail).
          debouncedSave(selectedImage.path, adjustments, false);
          debouncedSave.flush();
          setEditor({ selectedImage: { ...selectedImage, isDecoded: false, isReady: false } });
          const shownPath = selectedImage.path;
          // (Not one made without its saved edits: photoHistory.ts, `keep`.)
          if (unreadableEdits(shownPath)) return;
          const stop = useEditorStore.subscribe((state) => {
            if (state.selectedImage?.path !== shownPath) return stop();
            if (!state.selectedImage.isReady) return;
            stop();
            if (isEffectActive) state.setEditor({ history, historyIndex });
          });
        };
        if (!useEditorStore.getState().isSliderDragging) reload();
        else {
          const stop = useEditorStore.subscribe((state) => {
            if (state.isSliderDragging) return;
            stop();
            if (isEffectActive) reload();
          });
        }
      }),
      listen<Progress>('thumbnail-progress', (event) => {
        if (isEffectActive)
          useProcessStore
            .getState()
            .setProcess({ thumbnailProgress: { current: event.payload.current, total: event.payload.total } });
      }),
      listen<{ path: string; reason: string }>('thumbnail-generation-error', ({ payload }) => {
        if (!isEffectActive) return;
        useProcessStore.getState().setProcess((state) => ({
          imageErrors: { ...state.imageErrors, [payload.path]: loadErrorText(payload.reason, payload.path) }
        }));
        // No exact tile follows: the quick one does not stand for it.
        const path = libraryImagePath(useLibraryStore.getState().imageList, payload.path);
        acceptQuick(path, null);
        refs.current.markOutdated?.(path);
      }),
      listen('thumbnail-generation-complete', () => {
        if (isEffectActive) useProcessStore.getState().setProcess({ thumbnailProgress: { current: 0, total: 0 } });
      }),
      listen<ThumbnailGeneratedPayload>('thumbnail-generated', (event) => {
        if (isEffectActive) acceptThumbnail(event.payload);
      }),
      listen<{ path: string; data: string }>('thumbnail-quick', ({ payload }) => {
        if (!isEffectActive) return;
        acceptQuick(libraryImagePath(useLibraryStore.getState().imageList, payload.path), payload.data);
      }),
      // A viewport's cached thumbnails come as one event.
      listen<ThumbnailGeneratedPayload[]>('thumbnails-generated', (event) => {
        if (isEffectActive) event.payload.forEach(acceptThumbnail);
      }),
      listen<CameraRatingsPayload>('library-camera-ratings', async (event) => {
        if (!isEffectActive) return;
        let ratings = event.payload;
        const { imageList, currentFolderPath } = useLibraryStore.getState();
        const listed = libraryImageIndex(imageList);
        if (currentFolderPath && ratings.some(([path]) => !listed.has(path))) {
          // A folder browsed through a symlink lists its photographs in its
          // own form.
          const paths = await invoke<string[]>(Invokes.SessionPathsAsListed, {
            paths: ratings.map(([path]) => path),
            listed: currentFolderPath
          }).catch(() => null);
          if (!isEffectActive) return;
          if (paths?.length === ratings.length) ratings = ratings.map(([, rating], i) => [paths[i], rating]);
        }
        // A camera's rating applies only to a photograph listed and still
        // unrated here that this window has not written; one update a batch.
        useLibraryStore.getState().setLibrary((state) => {
          const index = libraryImageIndex(state.imageList);
          let imageRatings: Record<string, number> | null = null;
          for (const [path, rating] of ratings) {
            const image = state.imageList[index.get(path) ?? -1];
            if (!image || metadataWritten(path)) continue;
            if (((imageRatings ?? state.imageRatings)[path] ?? image.rating ?? 0) !== 0) continue;
            imageRatings ??= { ...state.imageRatings };
            imageRatings[path] = rating;
          }
          return imageRatings ? { imageRatings } : state;
        });
      }),
      listen<ImageMetadataLoadedPayload>('image-metadata-loaded', (event) => {
        if (!isEffectActive) return;
        const { path, rating, is_edited, tags } = event.payload;

        useLibraryStore.getState().setLibrary((state) => {
          const index = libraryImageIndex(state.imageList).get(path) ?? -1;
          const image = state.imageList[index];
          const ratingChanged = rating !== undefined && (state.imageRatings[path] ?? image?.rating ?? 0) !== rating;
          const tagsChanged =
            image &&
            tags != null &&
            (tags.length !== (image.tags?.length ?? 0) ||
              tags.some((tag: string, i: number) => tag !== image.tags?.[i]));
          const imageChanged = image && (Boolean(image.is_edited) !== Boolean(is_edited) || tagsChanged);
          // Opening an already indexed photo emits the same metadata again.
          // Preserve list/ratings identity so that this cannot re-query 20k files
          // on the critical path to the first developed frame.
          if (!ratingChanged && !imageChanged) return state;
          const imageList = imageChanged ? state.imageList.slice() : state.imageList;
          if (imageChanged) imageList[index] = { ...image, is_edited, tags: tags ?? image.tags };
          return {
            imageRatings: ratingChanged ? { ...state.imageRatings, [path]: rating } : state.imageRatings,
            imageList
          };
        });
      }),
      listen<string>('ai-model-download-start', (event) => {
        if (isEffectActive) useProcessStore.getState().setProcess({ aiModelDownloadStatus: event.payload });
      }),
      listen('ai-model-download-finish', () => {
        if (isEffectActive) useProcessStore.getState().setProcess({ aiModelDownloadStatus: null });
      }),
      listen('indexing-started', () => {
        if (isEffectActive)
          useProcessStore.getState().setProcess({ isIndexing: true, indexingProgress: { current: 0, total: 0 } });
      }),
      listen<Progress>('indexing-progress', (event) => {
        if (isEffectActive) useProcessStore.getState().setProcess({ indexingProgress: event.payload });
      }),
      listen('indexing-finished', () => {
        if (isEffectActive) {
          useProcessStore.getState().setProcess({ isIndexing: false, indexingProgress: { current: 0, total: 0 } });
          const currentPath = useLibraryStore.getState().currentFolderPath;
          if (currentPath) {
            refs.current.refreshImageList();
          }
        }
      }),
      listen<PathProgressPayload>('batch-export-progress', (event) => {
        if (isEffectActive)
          useProcessStore.getState().setExportState((state) => ({
            denoising: state.denoising?.filter((path) => path !== event.payload.path),
            selecting: state.selecting?.filter((path) => path !== event.payload.path),
            progress: event.payload
          }));
      }),
      listen<string>('export-selecting', (event) => {
        if (isEffectActive)
          useProcessStore.getState().setExportState((state) => ({
            selecting: [...(state.selecting ?? []), event.payload]
          }));
      }),
      // A decode uses a snapshot of Preferences. A change during the initial
      // load can leave its result stale too, before the format is known.
      listen<{ nonRaw: boolean }>('decode-preferences-changed', ({ payload }) => {
        if (!isEffectActive) return;
        useEditorStore
          .getState()
          .setEditor((state) =>
            state.selectedImage && (state.selectedImage.isRaw || !state.selectedImage.isDecoded || payload.nonRaw)
              ? { selectedImage: { ...state.selectedImage, decoderStale: (state.selectedImage.decoderStale ?? 0) + 1 } }
              : {}
          );
      }),
      listen<string>('export-denoising', (event) => {
        if (isEffectActive)
          useProcessStore.getState().setExportState((state) => ({
            denoising: [...(state.denoising ?? []), event.payload]
          }));
      }),
      // `ids`: every job of the run (recipes sharing each photo's develop).
      listen<{ id: string; ids?: string[]; current: number; total: number }>('export-job-started', (event) => {
        if (!isEffectActive) return;
        useProcessStore.getState().setExportState({
          denoising: [],
          selecting: [],
          status: Status.Exporting,
          errorMessage: '',
          progress: { current: event.payload.current, total: event.payload.total }
        });
        // The running jobs' photos, for their progress and time left.
        for (const id of event.payload.ids ?? (event.payload.id ? [event.payload.id] : [])) void loadExportItems(id);
      }),
      listen<ExportQueueSnapshot>('export-queue-changed', (event) => {
        if (!isEffectActive) return;
        const followed = event.payload.jobs.filter((job) => job.state !== 'running' && followsExportItems(job.id));
        useProcessStore.getState().setExportQueue(event.payload);
        // A run that ended put its unfinished photos back to waiting (no
        // photo event says so); also when the first read is still on its way.
        for (const job of followed) void loadExportItems(job.id);
      }),
      listen<ExportItemProgress>('export-item-progress', (event) => {
        if (isEffectActive) useProcessStore.getState().applyExportItemProgress(event.payload);
      }),
      // Only while the job still runs: a finished job never shows Pausing.
      listen<string>('export-job-pausing', (event) => {
        if (isEffectActive)
          useProcessStore
            .getState()
            .setProcess((state) =>
              state.exportQueue.some((job) => job.id === event.payload && job.state === 'running')
                ? { exportPausing: [...state.exportPausing, event.payload] }
                : {}
            );
      }),
      listen('export-paused', () => {
        if (isEffectActive)
          useProcessStore
            .getState()
            .setExportState({ status: Status.Idle, denoising: [], selecting: [], progress: { current: 0, total: 0 } });
      }),
      listen<{ destination: string | null; skipped: boolean; error: string | null }>('hot-folder-imported', (event) => {
        if (isEffectActive) showCapture(event.payload, false);
      }),
      // A tethered capture is shown at once, in Develop too (Capture One
      // follows the newest capture in its viewer).
      listen<{
        destination: string | null;
        skipped: boolean;
        error: string | null;
        session: string;
        cameraName: string;
      }>('tether-captured', (event) => {
        if (!isEffectActive) return;
        const { error, cameraName } = event.payload;
        // Said here, not in the tether panel: also with no panel shown
        // (fullscreen).
        if (error)
          // Downloads run on their own, shot after shot: the activity centre, no toast per file.
          notify.error(i18n.t('session.tether.importFailed', { file: cameraName, error }), {
            source: 'tether',
            background: true
          });
        showCapture(event.payload, true);
      }),
      listen<{ kind?: string; message: string; request?: number | null; exposure?: number | null }>(
        'tether-capture-failed',
        (event) => {
          if (!isEffectActive) return;
          const { text, sticky } = notDeliveredToast(event.payload);
          if (sticky) notify.warning(text, { source: 'tether' });
          else notify.error(text, { source: 'tether' });
        }
      ),
      listen<string>('tether-incomplete', (event) => {
        if (isEffectActive)
          notify.warning(i18n.t('session.tether.incomplete', { path: event.payload }), { source: 'tether' });
      }),
      // The files moved but the session/catalog database could not follow
      // (e.g. locked); it is retried with the next file operation or start.
      listen<{ label: string; error: string }>('file-operation-sync-failed', (event) => {
        if (isEffectActive)
          notify.warning(
            `${event.payload.label}: the files were changed, but the catalog could not be updated ` +
              `(${event.payload.error}). Rawtonic will retry with the next file operation or start.`,
            { autoClose: false }
          );
      }),
      // The catalog caught up on such an operation (file_operations.rs
      // `FILE_OPERATIONS_CAUGHT_UP`): the list, its picks and the offline
      // and missing counts are read again.
      listen<string[]>('file-operations-caught-up', () => {
        if (!isEffectActive) return;
        refs.current.refreshImageList();
        void recountAfterFileOperation();
      }),
      // A session moved whose photos another open library (a catalog)
      // holds: the catalog's records followed it (file_operations.rs
      // `sync_catalog`); the shown folders, picks and thumbnails follow,
      // and the list is read again; a photograph of it open in Develop or
      // the Library opens again at its new place. The open session itself
      // is opened again at its new place by SessionWorkspace (which closes
      // the photograph open in it).
      listen<{ from: string; to: string }>('session-moved', async ({ payload }) => {
        if (!isEffectActive || useLibraryStore.getState().sessionDirectory === payload.from) return;
        const { openPhoto } = followPathMoves([payload]);
        void refs.current.refreshAllFolderTrees();
        await refs.current.refreshImageList();
        if (openPhoto && useEditorStore.getState().selectedImage)
          refs.current.handleImageSelect?.(openPhoto, useUIStore.getState().activeView === 'editor');
        void recountAfterFileOperation();
      }),
      listen<{ outputs: string[]; total: number }>('export-outputs-written', (event) => {
        if (isEffectActive) notifyExportOutputs(event.payload.outputs, event.payload.total);
      }),
      listen('export-complete', () => {
        if (isEffectActive) useProcessStore.getState().setExportState({ status: Status.Success });
      }),
      listen<string>('export-error', (event) => {
        if (isEffectActive)
          useProcessStore.getState().setExportState({
            status: Status.Error,
            errorMessage: typeof event.payload === 'string' ? event.payload : 'Unknown error'
          });
      }),
      listen('export-cancelling', () => {
        if (isEffectActive) useProcessStore.getState().setExportState({ status: Status.Cancelling });
      }),
      listen('export-cancelled', () => {
        if (isEffectActive) useProcessStore.getState().setExportState({ status: Status.Cancelled });
      }),
      listen<{ path: string }>('wgpu-frame-ready', (event) => {
        if (isEffectActive && event.payload?.path === useEditorStore.getState().selectedImage?.path) {
          useEditorStore
            .getState()
            .setEditor({ hasRenderedFirstFrame: true, holdingNativeFrame: false, stillPreview: null });
        }
      }),
      // Closing the window or Quit: save what is pending first.
      listen<{ requestId: number }>('app-quit-requested', (event) => {
        if (isEffectActive) {
          handleQuitRequest(confirmQuitWithUnsaved, event.payload?.requestId).catch((err) =>
            console.error('Quitting failed:', err)
          );
        }
      }),
      listen<{ requestId: number; reason: string }>('app-quit-cancelled', (event) => {
        if (isEffectActive && cancelQuitRequest(event.payload?.requestId)) {
          notify.error(i18n.t('notifications.quitCancelled'));
        }
      }),
      // Merge events of a run the dialog no longer waits for are ignored.
      listen<{ job: number; message: string }>('merge-progress', (event) => {
        if (isEffectActive) {
          setMergeStateFor(event.payload.job, () => ({ progressMessage: event.payload.message }));
        }
      }),
      listen<MergeCompletePayload>('merge-complete', (event) => {
        if (isEffectActive) {
          setMergeStateFor(event.payload.job, () => ({
            error: null,
            isProcessing: false,
            overlayBase64: event.payload.overlay ?? null,
            previewBase64: event.payload.base64,
            progressMessage: null,
            report: { ...event.payload.report, width: event.payload.width, height: event.payload.height }
          }));
        }
      }),
      listen<{ job: number; error: unknown }>('merge-error', (event) => {
        if (isEffectActive) {
          setMergeStateFor(event.payload.job, () => ({
            error: String(event.payload.error),
            isProcessing: false,
            previewBase64: null,
            progressMessage: null
          }));
        }
      }),
      listen<string>('gpu-start-failed', (event) => {
        if (isEffectActive) showGpuStartError(event.payload);
      }),
      // DVL1: the GPU device was lost and replaced (src-tauri gpu_recovery):
      // one quiet notice; the cells develop again on the new device (the
      // editor's frame renders again in useImageProcessing).
      listen(GPU_DEVICE_RECOVERED, () => {
        if (!isEffectActive) return;
        notify.info(i18n.t('errors.gpuDeviceRecovered'), { toastId: GPU_DEVICE_RECOVERED, autoClose: 8000 });
        useMultiViewStore.getState().displayChanged();
      }),
      // A new monitor transform (src-tauri browser_colour; Linux, Windows):
      // the thumbnails load again through it; the cells develop again (the
      // editor's frame renders again in useImageProcessing).
      listen<number>(MONITOR_COLOUR_CHANGED, (event) => {
        if (!isEffectActive) return;
        const next = event.payload;
        setMonitorTransform(next);
        const moved = (urls: Record<string, string>) =>
          Object.fromEntries(Object.entries(urls).map(([path, url]) => [path, forMonitorTransform(url, next)]));
        useProcessStore.getState().setProcess((state) => ({
          thumbnails: moved(state.thumbnails),
          mediumThumbnails: moved(state.mediumThumbnails)
        }));
        useMultiViewStore.getState().displayChanged();
      }),
      // Repeated losses: no new device; the photo stays as last shown.
      listen<string>(GPU_DEVICE_LOST, (event) => {
        if (!isEffectActive) return;
        notify.error(i18n.t('errors.gpuDeviceLost', { details: event.payload }), { toastId: GPU_DEVICE_LOST });
      }),
      listen<boolean>('gpu-compiling', (event) => {
        if (isEffectActive) compiles.event(event.payload);
      })
    ];
    // The GPU may have failed before this window listened: asked once the
    // listeners are registered, so the event or the answer carries it.
    Promise.all(listeners)
      .then(() => invoke<string | null>(Invokes.GetGpuStartError))
      .then((error) => {
        if (isEffectActive && typeof error === 'string' && error) showGpuStartError(error);
      })
      .catch(() => {});
    // The first start's shader compile is shown while it lasts.
    void watchGraphicsPreparation();
    // So is any later compile; one running before the window listened is
    // asked once the listeners are registered.
    Promise.all(listeners)
      .then(() => compiles.ask())
      .catch(() => {});
    // A backend left out after a crash at an earlier start is said, with
    // the one used instead (it answers once the GPU started or failed).
    gpuBackendStatus()
      .then((status) => {
        if (isEffectActive) showGpuBackendNotice(status);
      })
      .catch(() => {});

    return () => {
      isEffectActive = false;
      compiles.event(false);
      refreshIngestList.cancel();
      refreshIngestTree.cancel();
      if (flushHandle.current !== null) {
        cancelAnimationFrame(flushHandle.current);
        flushHandle.current = null;
      }
      thumbnailBuffer.current = {};
      ratingBuffer.current = {};
      listeners.forEach((p) => p.then((unlisten) => unlisten()));
    };
  }, []);
}
