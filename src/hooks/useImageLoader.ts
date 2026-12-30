import { useEffect } from 'react';
import { loadErrorText } from '../utils/loadError';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { notify } from '../activity/notify';
import { useProcessStore } from '../store/useProcessStore';
import { useEditorStore } from '../store/useEditorStore';
import { isRawPhoto, useLibraryStore } from '../store/useLibraryStore';
import { isDecoderError, offerCameraHelp, warnPreviewFallback } from '../components/contribute/CameraHelpDialog';
import { useUIStore } from '../store/useUIStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { Invokes, type ImageMetadata, type LoadImageResult } from '../components/ui/AppProperties';
import { isNewRecipe, SOURCE_FRAME_VERSION, type Adjustments } from '../utils/adjustments';
import { withNewEditFrame } from '../utils/sourceFrame';
import { withCameraCrop, type CameraCrops } from '../utils/cameraCrop';
import { hasDevelopDefaults, type PhotoDefaults } from '../utils/developDefaults';
import { refineOpenedAspect, rememberOpenedRecipe, waitForPendingMetadataSave } from './useEditorActions';
import { lastPhotoWrite, photoWritePending } from '../utils/photoWrites';
import {
  cameraLensRequest,
  editorRecipe,
  neverEdited,
  newSaved,
  savedSourceFrame,
  type CameraLens
} from '../utils/neverEdited';
import { historyFor, keptSince } from '../utils/photoHistory';
import { keptSelectionMatchesSettled } from '../utils/queuedSelections';
import { recipeStepsSince } from '../utils/appUndo';
import { globalImageCache, type ImageCacheEntry } from '../utils/ImageLRUCache';
import { markLoadedRecipe } from '../utils/shownNotEdited';
import { editsShown, readSavedEdits, rememberRevision, unreadableEdits } from '../utils/unreadableEdits';
import { aiDenoiseQualityOf } from '../utils/aiDenoise';
import { performanceDiagnosticsEnabled, reportPerformance } from './usePerformanceDiagnostics';

function canShowCameraPreview(recipe: Partial<Adjustments> | null | undefined) {
  if (!recipe) return true;
  // A camera JPEG cannot represent a user's crop or geometry. Keep waiting for
  // that photograph's rendered thumbnail/final preview instead of showing an
  // incorrectly rotated/cropped intermediate frame.
  if (
    recipe.crop ||
    recipe.flipHorizontal ||
    recipe.flipVertical ||
    recipe.guidedPerspective?.enabled ||
    recipe.lensModel ||
    recipe.lensDistortionParams
  )
    return false;
  const geometry = [
    'orientationSteps',
    'rotation',
    'transformDistortion',
    'perspectiveFocalLength',
    'transformVertical',
    'transformHorizontal',
    'transformRotate',
    'transformAspect',
    'transformXOffset',
    'transformYOffset'
  ] as const;
  return geometry.every((key) => !recipe[key]) && (recipe.transformScale ?? 100) === 100;
}

/** Event of the full decode's draft (image_loader.rs `DRAFT_EVENT`). */
export const DEVELOP_DRAFT_EVENT = 'develop-draft-ready';

type ProxyInfo = {
  width: number;
  height: number;
  isRaw: boolean;
  /** image_loader.rs `ProxyInfo::new_edit_frame`. */
  newEditFrame?: number | null;
};

/**
 * Listens for the draft the full decode of `path` hands over before it
 * demosaics (a never-opened photograph has no stored proxy). Resolves once
 * listening, so the decode can start; `draft` resolves with the draft's
 * full size, or never when there is none.
 */
async function listenForDraft(path: string): Promise<{ draft: Promise<ProxyInfo>; stop: () => void }> {
  let found: (info: ProxyInfo) => void = () => {};
  const draft = new Promise<ProxyInfo>((resolve) => {
    found = resolve;
  });
  try {
    const stop = await listen<ProxyInfo & { path: string }>(DEVELOP_DRAFT_EVENT, ({ payload }) => {
      if (payload.path === path) found({ width: payload.width, height: payload.height, isRaw: payload.isRaw });
    });
    return { draft, stop };
  } catch {
    // Without the native side (tests) there is no draft.
    return { draft, stop: () => {} };
  }
}

/** What a photograph whose saved edits cannot be read is shown with. */
const WITHOUT_EDITS: ImageMetadata = { version: 1, rating: 0, adjustments: null, tags: null };

/** Longest wait of the full decode for a stored proxy's first frame. */
export const PROXY_FRAME_FIRST_MS = 400;

/** Resolves once the open photograph's first frame is shown, or after `ms`. */
export function waitForFirstFrame(ms: number): Promise<void> {
  return new Promise((resolve) => {
    if (useEditorStore.getState().hasRenderedFirstFrame) {
      resolve();
      return;
    }
    let unsubscribe = () => {};
    const timer = setTimeout(() => done(), ms);
    function done() {
      clearTimeout(timer);
      unsubscribe();
      resolve();
    }
    unsubscribe = useEditorStore.subscribe((state) => {
      if (state.hasRenderedFirstFrame) done();
    });
  });
}

export function useImageLoader(cachedEditStateRef: React.RefObject<ImageCacheEntry | null>) {
  const selectedImage = useEditorStore((s) => s.selectedImage);
  const adjustments = useEditorStore((s) => s.adjustments);
  const histogram = useEditorStore((s) => s.histogram);
  const waveform = useEditorStore((s) => s.waveform);
  const finalPreview = useEditorStore((s) => s.finalPreview);
  const uncroppedAdjustedPreviewUrl = useEditorStore((s) => s.uncroppedAdjustedPreviewUrl);
  const originalSize = useEditorStore((s) => s.originalSize);
  const previewSize = useEditorStore((s) => s.previewSize);
  const hasRenderedFirstFrame = useEditorStore((s) => s.hasRenderedFirstFrame);

  const setEditor = useEditorStore((s) => s.setEditor);
  const setLibrary = useLibraryStore((s) => s.setLibrary);
  const appSettings = useSettingsStore((s) => s.appSettings);

  const isWgpuActive = appSettings?.useWgpuRenderer !== false && selectedImage?.isReady && hasRenderedFirstFrame;

  useEffect(() => {
    const url = selectedImage?.thumbnailSource === 'embedded' ? selectedImage.thumbnailUrl : undefined;
    return () => {
      if (
        url?.startsWith('blob:') &&
        useEditorStore.getState().selectedImage?.thumbnailUrl !== url &&
        !globalImageCache.isProtected(url)
      )
        URL.revokeObjectURL(url);
    };
  }, [selectedImage?.thumbnailUrl, selectedImage?.thumbnailSource]);

  useEffect(() => {
    if (selectedImage && !selectedImage.isDecoded && selectedImage.path) {
      let isEffectActive = true;
      const stillCurrent = () => isEffectActive && useEditorStore.getState().selectedImage?.path === selectedImage.path;

      const loadAll = async () => {
        useProcessStore.getState().setProcess((state) => ({
          imageErrors: Object.fromEntries(
            Object.entries(state.imageErrors).filter(([path]) => path !== selectedImage.path)
          )
        }));
        try {
          useEditorStore.getState().patchesSentToBackend.clear();
          // Native load_image already clears source-dependent caches. Metadata
          // loading does not depend on decoding, so do both in the same round.
          // (null: a failed restore of its never-edited recipe.)
          let unsavedAdjustments: Adjustments | null | undefined;
          const readMetadata = (again = false) => {
            // Whether this read (the one whose recipe is shown, not an earlier
            // one) gave the saved edits (src/utils/unreadableEdits.ts).
            const edits: { read: boolean; revision?: string } = { read: false };
            let knownUnreadable = false;
            const read = async () => {
              knownUnreadable = unreadableEdits(selectedImage.path) !== undefined;
              const metadata = await readSavedEdits(selectedImage.path);
              edits.read = true;
              edits.revision = metadata?.recipeRevision;
              return metadata;
            };
            // The writes it includes: those submitted before it.
            const lastWrite = lastPhotoWrite(selectedImage.path);
            const pendingSave = waitForPendingMetadataSave(selectedImage.path);
            unsavedAdjustments = undefined;
            const request = (
              pendingSave
                ? pendingSave.then((unsaved) => {
                    unsavedAdjustments = unsaved;
                    return read();
                  })
                : read()
            ).catch((err) => {
              console.error('Failed to load metadata:', err);
              // What was read or decoded before a write it waited for is
              // outdated: shown, the next edit would save it over that write.
              // (An edit no save could write is newer than both: shown.)
              // One that counted as unreadable before is shown without its
              // edits, also not those the decode read: nothing made on it is
              // saved.
              if ((again || pendingSave) && unsavedAdjustments === undefined) {
                if (!knownUnreadable) throw err;
                return WITHOUT_EDITS;
              }
              return null;
            });
            return { request, lastWrite, edits };
          };
          let reading = readMetadata();
          const metadataRequest = reading.request;
          // A stored preview proxy answers within milliseconds; only without
          // one the camera JPEG (a large transfer that would delay the other
          // answers) is asked for, and the full decode hands over a draft
          // before it demosaics.
          const storedProxy = invoke<ProxyInfo | null>(Invokes.LoadImageProxy, {
            path: selectedImage.path
          }).catch(() => null);
          const draftListener = storedProxy.then((proxy) => (proxy ? null : listenForDraft(selectedImage.path)));
          const showCameraPreview = () => {
            // Selected-source previews bypass the background thumbnail
            // queue. Binary JPEG pixels keep their original camera encoding and
            // EXIF orientation; readiness still belongs to the full RAW decode.
            void Promise.all([
              invoke<ArrayBuffer>(Invokes.LoadEmbeddedPreview, { path: selectedImage.path }),
              metadataRequest
            ])
              .then(([bytes, metadata]: [ArrayBuffer, ImageMetadata | null]) => {
                if (
                  !isEffectActive ||
                  !metadata ||
                  !bytes.byteLength ||
                  !canShowCameraPreview(unsavedAdjustments !== undefined ? unsavedAdjustments : metadata?.adjustments)
                )
                  return;
                const current = useEditorStore.getState();
                if (
                  current.selectedImage?.path !== selectedImage.path ||
                  current.selectedImage.isReady ||
                  current.selectedImage.thumbnailUrl ||
                  current.hasRenderedFirstFrame ||
                  current.finalPreview
                )
                  return;
                const url = URL.createObjectURL(new Blob([bytes], { type: 'image/jpeg' }));
                setEditor({
                  selectedImage: { ...current.selectedImage, thumbnailUrl: url, thumbnailSource: 'embedded' }
                });
              })
              .catch(() => {
                // Optional preview extraction must never fail the full image load.
              });
          };
          if (!selectedImage.thumbnailUrl && !useEditorStore.getState().finalPreview) {
            void storedProxy.then((proxy) => {
              if (!proxy && isEffectActive) showCameraPreview();
            });
          }
          // The camera's lens data, needed when the recipe has no lens mode;
          // read beside the decode instead of after it, for the frame a
          // never-edited photo develops (another frame's only when its saved
          // recipe keeps one: a Reset of an older edit).
          // Read at the camera versions the recipe reads (`savedCameraVersions`).
          const cameraRequests = new Map<string, Promise<CameraLens>>();
          const cameraRequestFor = (frame: number, saved: unknown) => {
            const args = cameraLensRequest(selectedImage.path, saved, frame);
            const key = `${args.frame}/${args.caVersion}/${args.geometryVersion}`;
            let request = cameraRequests.get(key);
            if (!request) {
              request = invoke<CameraLens>(Invokes.GetCameraLensProfile, args).catch(() => null);
              cameraRequests.set(key, request);
            }
            return request;
          };
          void cameraRequestFor(SOURCE_FRAME_VERSION, null);
          // The aspect ratio set in the camera, the crop new recipes start
          // with (src/utils/cameraCrop.ts); kept for a Reset.
          const cropsRequest = isRawPhoto(selectedImage.path)
            ? invoke<CameraCrops>(Invokes.GetCameraCrops, { path: selectedImage.path }).catch(() => null)
            : Promise.resolve(null);
          // The user's develop defaults for its camera, which a recipe that
          // follows them starts with (src/utils/developDefaults.ts); asked
          // only when one is set (the camera alone is asked later, for the
          // menus: `useOpenPhotoCamera`).
          const defaultsRequest = hasDevelopDefaults(useSettingsStore.getState().appSettings?.developDefaults)
            ? invoke<PhotoDefaults>(Invokes.DevelopDefaultsFor, { path: selectedImage.path }).catch(() => null)
            : Promise.resolve(null);
          let photoDefaults: PhotoDefaults | null = null;
          let cameraCrops: CameraCrops = null;
          let batches: { order: number; recipe: Adjustments }[] = [];
          // The recipe to render: saved, or the defaults for a never-edited photo.
          const recipeFor = async (
            metadata: ImageMetadata | null,
            isRaw: boolean,
            width: number,
            height: number,
            newEditFrame: number | null | undefined
          ) => {
            const savedAdjustments = unsavedAdjustments !== undefined ? unsavedAdjustments : metadata?.adjustments;
            // Profile corrections are on by default: a never-edited RAW (its
            // recipe has no lens mode at all) starts with the camera's own lens
            // data, the edge-fringe pass and the automatic lateral CA, as its
            // export does.
            const cameraFrame =
              newSaved(savedAdjustments) && savedAdjustments?.sourceFrameVersion == null && newEditFrame != null
                ? newEditFrame
                : savedSourceFrame(savedAdjustments);
            const camera =
              isRaw && neverEdited(savedAdjustments) ? await cameraRequestFor(cameraFrame, savedAdjustments) : null;
            cameraCrops = isRaw ? await cropsRequest : null;
            photoDefaults = await defaultsRequest;
            const defaults = photoDefaults?.resolved ?? null;
            // Kept for a paste onto it while it is not edited (it pastes onto
            // this saved recipe, as onto a closed photograph). A new recipe
            // shown on previews of an older frame (offline: no decode follows)
            // is edited in the frame it shows (src/utils/sourceFrame.ts).
            const editor = editorRecipe(savedAdjustments, isRaw, width, height, camera, cameraCrops, defaults);
            const saved = savedAdjustments as Partial<Adjustments> | null | undefined;
            const isNew = !saved || Boolean((saved as { is_null?: boolean }).is_null) || isNewRecipe(saved);
            // In the frame it shows, with that frame's camera crop.
            const shown =
              isNew && saved?.sourceFrameVersion == null && newEditFrame != null
                ? withCameraCrop(withNewEditFrame(editor, newEditFrame), isRaw ? cameraCrops : null, width, height)
                : editor;
            rememberOpenedRecipe(selectedImage.path, {
              saved: savedAdjustments ?? null,
              camera,
              cameraFrame,
              crops: cameraCrops,
              defaults,
              width,
              height,
              shown
            });
            // The batch edits written onto it while it was not open, each a
            // History entry of its own (photoHistory.ts).
            batches = await Promise.all(
              recipeStepsSince(selectedImage.path, keptSince(selectedImage.path)).map(async ({ order, after }) => ({
                order,
                recipe: editorRecipe(
                  after,
                  isRaw,
                  width,
                  height,
                  isRaw && neverEdited(after) ? await cameraRequestFor(savedSourceFrame(after), after) : null,
                  cameraCrops,
                  defaults
                )
              }))
            );
            return shown;
          };
          /** Hands `publish` the recipe to render, in the same turn in which
           * it is known to be the saved one: a paste, style or undo written
           * since it was read (the photograph was selected, not ready yet) is
           * waited for and read first. Not once `over`. */
          const withCurrentRecipe = async (
            source: { isRaw: boolean; width: number; height: number; newEditFrame?: number | null },
            /** Used when the recipe cannot be read. */
            fallback: ImageMetadata | null,
            over: () => boolean,
            publish: (recipe: Adjustments, metadata: ImageMetadata | null) => void
          ) => {
            for (;;) {
              const used = reading;
              const metadata = (await used.request) ?? fallback;
              const recipe = await recipeFor(
                metadata,
                source.isRaw,
                source.width,
                source.height,
                source.newEditFrame ?? undefined
              );
              const keptMatch = keptSelectionMatchesSettled(selectedImage.path);
              if (keptMatch) await keptMatch;
              if (over()) return;
              const outdated = () =>
                reading.lastWrite !== lastPhotoWrite(selectedImage.path) || photoWritePending(selectedImage.path);
              if (used === reading && !outdated()) {
                publish(recipe, metadata);
                return;
              }
              if (used === reading) reading = readMetadata(true);
            }
          };
          const publishSource = (
            initialAdjusts: Adjustments,
            width: number,
            height: number,
            image: Partial<NonNullable<typeof selectedImage>>
          ) => {
            const maxSize = appSettings?.editorPreviewResolution;
            const previewScale = maxSize ? Math.min(1, maxSize / Math.max(width, height)) : 0;
            // Readiness is published together with the native source's
            // dimensions and current recipe. Cached UI pixels may be shown during
            // loading, but they must never make a new recipe render against the
            // old source.
            // Not an edit unless it carries edits whose save failed.
            if (unsavedAdjustments === undefined) markLoadedRecipe(initialAdjusts);
            if (reading.edits.read && unsavedAdjustments === undefined) {
              rememberRevision(selectedImage.path, reading.edits.revision);
              editsShown(selectedImage.path);
            }
            setEditor((state) => {
              if (state.selectedImage?.path !== selectedImage.path) return state;
              return {
                adjustments: initialAdjusts,
                // Its History from when it was last open (C02).
                ...historyFor(selectedImage.path, initialAdjusts, batches),
                panelsHeld: false,
                originalSize: { width, height },
                previewSize: {
                  width: Math.round(width * previewScale),
                  height: Math.round(height * previewScale)
                },
                selectedImage: {
                  ...state.selectedImage,
                  ...image,
                  cameraCrops,
                  // None set: asked again for the menus (`useOpenPhotoCamera`),
                  // never an earlier opening's defaults.
                  photoDefaults: photoDefaults ?? undefined,
                  height,
                  width
                }
              };
            });
          };
          // A preview proxy from the session cache renders the developed photo
          // at once (Capture One's preview files); the full decode follows.
          // Set by the proxy render (a callback, so not narrowed by TypeScript).
          const published: { proxy: { width: number; height: number } | null } = { proxy: null };
          const loadStarted = performance.now();
          const mark = (stage: string) =>
            performanceDiagnosticsEnabled &&
            reportPerformance(stage, { ms: Math.round(performance.now() - loadStarted) });
          mark('loader_start');
          // Settles when the decode is in (or failed): a draft still awaited
          // then no longer matters.
          let decodeSettled: () => void = () => {};
          const decodeDone = new Promise<null>((resolve) => {
            decodeSettled = () => resolve(null);
          });
          const proxyRender = Promise.all([
            storedProxy
              .then(async (proxy) => {
                if (proxy) return proxy;
                const listener = await draftListener;
                return listener ? Promise.race([listener.draft, decodeDone]) : null;
              })
              .catch(() => null)
              .finally(() => mark('loader_proxy_answer')),
            metadataRequest.finally(() => mark('loader_metadata_answer'))
          ])
            .then(async ([proxy]) => {
              if (!proxy || !stillCurrent() || useEditorStore.getState().selectedImage?.isDecoded) return;
              await withCurrentRecipe(
                proxy,
                null,
                () => !stillCurrent() || Boolean(useEditorStore.getState().selectedImage?.isDecoded),
                (recipe, metadata) => {
                  mark('loader_proxy_recipe');
                  published.proxy = { width: proxy.width, height: proxy.height };
                  // Editable at once; the decode then only sharpens the frame.
                  publishSource(recipe, proxy.width, proxy.height, {
                    isRaw: proxy.isRaw,
                    isPreviewReady: true,
                    isReady: true,
                    metadata
                  });
                }
              );
            })
            .catch((err) => {
              // Its recipe could not be read again: the decode's part, which waits
              // for the same read, fails the load.
              console.error('Showing the preview proxy failed:', err);
            });
          // With a stored proxy its developed frame comes first: the full
          // decode, started at the same time, takes the cores the proxy frame
          // needs (on a busy M5 Pro a 46 MP NEF's first frame came at 183 ms
          // instead of 65 ms, a 40 MP RAF's at 475 instead of 105 ms; on an
          // idle one the two orders were within ~50 ms). Without a stored
          // proxy the decode starts at once.
          // Without one it starts as soon as the draft can be received.
          const decodeStart = storedProxy.then((proxy) =>
            proxy ? waitForFirstFrame(PROXY_FRAME_FIRST_MS) : draftListener.then(() => undefined)
          );
          const decode = decodeStart
            .then(() => {
              // A photograph left while its decode waited is not decoded: the
              // backend would cancel the next photograph's decode for it.
              if (!stillCurrent()) throw new Error('Photograph left before its decode started');
              return invoke<LoadImageResult>(Invokes.LoadImage, { path: selectedImage.path });
            })
            .finally(() => {
              decodeSettled();
              void draftListener.then((listener) => listener?.stop());
            });
          const [metadata, loadImageResult]: [ImageMetadata | null, LoadImageResult] = await Promise.all([
            metadataRequest,
            decode
          ]);
          if (!stillCurrent()) return;
          // The decode never waits for the proxy: a proxy still on its way
          // gives up once the source is ready.
          void proxyRender;

          const { width, height } = loadImageResult;
          const storedMetadata = metadata ?? loadImageResult.metadata;
          const fullSource = {
            exif: loadImageResult.exif,
            isRaw: loadImageResult.is_raw,
            isReady: true,
            isDecoded: true,
            aiDenoise: loadImageResult.ai_denoise,
            aiDenoiseVersion: loadImageResult.ai_denoise_version,
            aiDenoiseQuality: loadImageResult.ai_denoise_quality ?? 'full',
            colorNoiseMultiscale: loadImageResult.color_noise_multiscale ?? undefined,
            deadPixelAdjacent: loadImageResult.dead_pixel_adjacent ?? undefined,
            defectsIsolated: loadImageResult.defects_isolated ?? undefined,
            defectsTexture: loadImageResult.defects_texture ?? undefined,
            defectsBlack: loadImageResult.defects_black ?? undefined,
            defectsCross: loadImageResult.defects_cross ?? undefined,
            defectsMedian: loadImageResult.defects_median ?? undefined,
            unbiasedBlack: loadImageResult.unbiased_black ?? undefined,
            borderBlack: loadImageResult.border_black ?? undefined,
            wideBlack: loadImageResult.wide_black ?? undefined,
            highlightRatios: loadImageResult.highlight_ratios ?? undefined,
            cameraPlaneWarp: loadImageResult.camera_plane_warp ?? undefined,
            rawTransmission: loadImageResult.raw_transmission ?? undefined,
            // Offline: the preview proxy is all there is (no decode follows).
            offline: loadImageResult.offline ?? null,
            unsupportedNikonHighEfficiency: loadImageResult.unsupported_nikon_high_efficiency,
            ...(loadImageResult.ai_denoise_error
              ? {
                  aiDenoiseFailed: Number(storedMetadata?.adjustments?.aiDenoise ?? 0),
                  aiDenoiseFailedVersion: Number(storedMetadata?.adjustments?.aiDenoiseVersion ?? 1),
                  aiDenoiseFailedQuality: aiDenoiseQualityOf(storedMetadata?.adjustments ?? {}),
                  ...(loadImageResult.ai_denoise_stand_in ? { aiDenoiseStandIn: true } : {})
                }
              : {}),
            metadata: storedMetadata
          };
          if (loadImageResult.ai_denoise_error) {
            notify.error(`AI Denoise is not available: ${loadImageResult.ai_denoise_error}`);
          }
          if (loadImageResult.developed_from_preview && !loadImageResult.unsupported_nikon_high_efficiency) {
            warnPreviewFallback(selectedImage.path, loadImageResult.camera_help ?? false);
          }
          if (!published.proxy)
            await withCurrentRecipe(
              { isRaw: loadImageResult.is_raw, width, height, newEditFrame: loadImageResult.new_edit_frame },
              loadImageResult.metadata,
              () => !stillCurrent() || Boolean(published.proxy),
              (recipe, metadata) => publishSource(recipe, width, height, { ...fullSource, metadata })
            );
          if (!stillCurrent()) return;
          if (published.proxy) {
            // The recipe and history stay, with any edits made on the proxy;
            // only the source becomes the decode. A fast draft decode may
            // round the size differently: the default aspect then follows.
            const draft = published.proxy;
            setEditor((state) => {
              if (state.selectedImage?.path !== selectedImage.path) return state;
              const adjustments = state.adjustments;
              const sizeChanged = draft.width !== width || draft.height !== height;
              const followAspect =
                sizeChanged &&
                !adjustments.crop &&
                adjustments.aspectRatio !== width / height &&
                Math.abs((adjustments.aspectRatio ?? 0) - draft.width / draft.height) < 1e-9;
              const refined = followAspect ? { ...adjustments, aspectRatio: width / height } : adjustments;
              if (followAspect) refineOpenedAspect(selectedImage.path, adjustments, refined, width, height);
              return {
                adjustments: refined,
                ...(followAspect && state.history[state.historyIndex] === adjustments
                  ? { history: state.history.map((entry) => (entry === adjustments ? refined : entry)) }
                  : {}),
                originalSize: { width, height },
                selectedImage: { ...state.selectedImage, ...fullSource, height, width }
              };
            });
          }
        } catch (err) {
          if (stillCurrent()) {
            console.error('Failed to load image:', err);
            // Selecting an offline photograph in the Library prepares Develop
            // in the background; without a preview that cannot work, which
            // its Offline badge already says. Develop itself reports it.
            const offline = useLibraryStore
              .getState()
              .imageList.some((image) => image.path === selectedImage.path && image.is_offline);
            // readSavedEdits already reported a failed re-read after a
            // paste. Keep the loader's error state, with only that notice.
            if (
              unreadableEdits(selectedImage.path) !== String(err) &&
              (!offline || useUIStore.getState().activeView === 'editor')
            ) {
              if (isRawPhoto(selectedImage.path) && isDecoderError(err)) {
                offerCameraHelp(loadErrorText(err, selectedImage.path), {
                  path: selectedImage.path,
                  reason: 'unreadable'
                });
              } else {
                notify.error(loadErrorText(err, selectedImage.path));
              }
            }
            useProcessStore.getState().setProcess((state) => ({
              imageErrors: { ...state.imageErrors, [selectedImage.path]: loadErrorText(err, selectedImage.path) }
            }));
            setEditor({ panelsHeld: false });
          }
        } finally {
          if (stillCurrent()) {
            setLibrary({ isViewLoading: false });
          }
        }
      };

      loadAll();

      return () => {
        isEffectActive = false;
      };
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- keyed on path and isReady; this load itself rewrites selectedImage (embedded preview, readiness) and checks the current image via getState(), so other changes must not restart it
  }, [selectedImage?.path, selectedImage?.isDecoded, appSettings?.editorPreviewResolution, setEditor, setLibrary]);

  useEffect(() => {
    // Not one shown without its saved edits: coming back reads them again.
    if (
      selectedImage?.path &&
      selectedImage.isReady &&
      (finalPreview || isWgpuActive) &&
      !unreadableEdits(selectedImage.path)
    ) {
      cachedEditStateRef.current = {
        adjustments,
        histogram,
        waveform,
        finalPreview,
        uncroppedPreviewUrl: uncroppedAdjustedPreviewUrl,
        selectedImage,
        originalSize,
        previewSize
      };
    } else {
      cachedEditStateRef.current = null;
    }
  }, [
    selectedImage,
    adjustments,
    histogram,
    waveform,
    finalPreview,
    uncroppedAdjustedPreviewUrl,
    originalSize,
    previewSize,
    isWgpuActive,
    cachedEditStateRef
  ]);
}
