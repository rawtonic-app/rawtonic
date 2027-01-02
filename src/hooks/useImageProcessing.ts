import React, { useCallback, useEffect, useLayoutEffect, useRef, useMemo } from 'react';
import { invoke } from '@tauri-apps/api/core';
import debounce from 'lodash.debounce';
import { notify } from '../activity/notify';
import throttle from 'lodash.throttle';
import { useEditorStore } from '../store/useEditorStore';
import { useUIStore } from '../store/useUIStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { useRelightStore } from '../store/useRelightStore';
import { useSnapshotStore } from '../store/useSnapshotStore';
import { stripSentRelightData } from '../utils/relight';
import { shapeFrame, stampSpots } from '../utils/maskGeometry';
import { Adjustments, AiPatch, MaskContainer } from '../utils/adjustments';
import { showClippingValue } from '../utils/clippingWarnings';
import { Invokes, Panel, canRenderSource } from '../components/ui/AppProperties';
import type { SubMask } from '../components/panel/right/Masks';
import { referToSentMaskBitmaps } from '../utils/bitmapIds';
import type { TransformWrapperHandle } from '../components/panel/Editor';
import { debouncedSave, registerScheduledRecipe } from './useEditorActions';
import { forgetLoadedRecipe, isUneditedTransition } from '../utils/shownNotEdited';
import { globalImageCache } from '../utils/ImageLRUCache';
import {
  epochOf,
  latestPointerDispatchTime,
  latestPointerInputTime,
  performanceDiagnosticsEnabled,
  reportPerformance,
  notePointerSessionFrame,
  registerDiagnosticQueue,
  noteBrowserPreview
} from './usePerformanceDiagnostics';
import { LatestPreviewQueue } from '../utils/latestPreviewQueue';
import { sameAiDenoiseAmount, sourceDevelopToApply } from '../utils/aiDenoise';
import { beforeAdjustments, beforeSnapshot } from '../utils/beforeSnapshot';
import { toastAiError } from '../utils/aiErrors';
import { errorCode, errorMessage } from '../shared/ipc/errors';

// The toast id of a preview the renderer could not make (code
// `render_failed`, editor_preview::PREVIEW_RENDER_FAILED): one at a time.
const PREVIEW_RENDER_FAILED = 'Preview rendering failed';
import {
  forgetLiveStroke,
  liveStrokeFrame,
  registerLiveMaskRenderer,
  type LiveStroke,
  type LiveStrokeArgs
} from '../utils/liveMaskRender';
import { draftFor, registerSliderDraftRenderer, wasRenderedAsDraft } from '../utils/sliderDraft';
import { useMultiViewStore } from '../store/useMultiViewStore';
import { interactivePreview, isRegionFrame } from '../utils/interactivePreview';
import { placementSignature } from '../utils/beforeAfter';
import { retireDraftPatches, showDraftPatch } from '../utils/browserDraftPatch';
import { previewBuffer } from '../utils/previewBuffer';
import { shownImageSize } from '../utils/viewerDisplay';
import { dragTargetResolution, needsFrameSize, previewTargetResolution } from '../utils/previews';
import { applyLayerSolo } from '../utils/layerSolo';
import { onSharpenViewReady, type SharpenView } from '../utils/sharpenView';
import type { ClippingView } from '../utils/clippingView';
import { notePreviewLost, onGpuRecovered } from '../utils/gpuRecovery';
import { onMonitorColourChanged } from '../utils/thumbnailUrl';
import { onSettledFrameReady } from '../utils/settledFrameReady';
import { acknowledgeParameters, forgetParameterReferences, withParameterReferences } from '../utils/maskParameterRefs';
import { useOsPlatform } from './useOsPlatform';
import { viewerShown } from '../utils/viewerMode';
import { previewFrameType } from '../utils/previewFrameType';

/** Edit all selected is on in the multi view on screen. */
function editsAllSelected() {
  const { active, editAll } = useMultiViewStore.getState();
  return active && editAll;
}

interface PreviewRequest {
  path: string;
  adjustments: Adjustments;
  dragging: boolean;
  targetRes?: number;
  live?: boolean;
  /** Profiling only: the pointer event that produced this live frame. */
  inputAt?: number;
  /** Profiling only: when that event reached the page's capture listener. */
  dispatchAt?: number;
  /** The uncommitted brush stroke a live frame shows. */
  liveStroke?: LiveStroke;
  /** A held before starts or ends (a tool's, the whole photograph's peek):
   * zoomed in, the native side shows the visible region before the whole frame. */
  regionFirst?: boolean;
}

// The native worker drops requests older than the newest it has taken. Job ids
// restart when the webview reloads, so they are offset by the page's load time
// in microseconds (fewer than 1,000 jobs per millisecond keeps this monotonic).
const PREVIEW_SEQUENCE_BASE = Date.now() * 1000;

/** The recipe last handed to the renderer, and the photograph it belongs to. */
/** Interval of the scopes' updates while a control is dragged or a stroke
 * drawn: ten a second. */
export const ANALYTICS_INTERVAL_MS = 100;

/** The time a drag frame at `now` asks for analytics under, or null when it
 * does not (the last request was at `last`). On a fixed 100 ms cadence, not
 * 100 ms after whichever frame asked last: frames 16.7 ms apart then ask
 * every 100 ms on average, instead of every 117 ms (8.6 a second). */
export function nextAnalyticsTime(last: number, now: number): number | null {
  const elapsed = now - last;
  if (elapsed < ANALYTICS_INTERVAL_MS) return null;
  // After a pause (or the first frame) the cadence starts at this frame.
  if (last <= 0 || elapsed >= 2 * ANALYTICS_INTERVAL_MS) return now;
  return last + ANALYTICS_INTERVAL_MS;
}

function revokeLater(url: string | undefined, ms: number) {
  if (url?.startsWith('blob:')) setTimeout(() => URL.revokeObjectURL(url), ms);
}

/** Whether region `roi` (normalised x, y, w, h) lies within `region`. */
export function regionCovers(
  region: { normX: number; normY: number; normW: number; normH: number },
  roi: readonly [number, number, number, number]
) {
  // Within about a pixel of the fit view: a region frame's edges are the
  // requested ones rounded to whole photograph pixels.
  const slack = 1e-3;
  return (
    roi[0] >= region.normX - slack &&
    roi[1] >= region.normY - slack &&
    roi[0] + roi[2] <= region.normX + region.normW + slack &&
    roi[1] + roi[3] <= region.normY + region.normH + slack
  );
}

export interface PreviousAdjustments {
  path: string;
  adjustments: Adjustments;
}

/** `generate_uncropped_preview`'s answer (editor_preview.rs, `UncroppedPreview`). */
interface UncroppedPreview {
  url: string;
  borrowedMeasures: boolean;
}
/** After the last step before the uncropped photo gets its own tone
 * measures: past the released frame, which must not wait for them. */
const UNCROPPED_AT_REST_MS = 800;

export function useImageProcessing(
  transformWrapperRef: React.RefObject<TransformWrapperHandle | null>,
  prevAdjustmentsRef: React.RefObject<PreviousAdjustments | null>,
  renderRefs: {
    previewJobIdRef: React.RefObject<number>;
    latestRenderedJobIdRef: React.RefObject<number>;
    currentResRef: React.RefObject<number>;
  }
) {
  const { previewJobIdRef, latestRenderedJobIdRef, currentResRef } = renderRefs;
  const os = useOsPlatform();

  const selectedImage = useEditorStore((state) => state.selectedImage);
  const adjustments = useEditorStore((state) => state.adjustments);
  const previewOverride = useEditorStore((state) => state.previewOverride);
  const isWaveformVisible = useEditorStore((state) => state.isWaveformVisible);
  const activeWaveformChannel = useEditorStore((state) => state.activeWaveformChannel);
  const displaySize = useEditorStore((state) => state.displaySize);
  const browserFullZoom = useEditorStore((state) => state.browserFullZoom);
  const submittedFullZoom = useRef(false);
  const nativeRegion = useRef<{ path: string; normX: number; normY: number; normW: number; normH: number } | null>(
    null
  );
  const baseRenderSize = useEditorStore((state) => state.baseRenderSize);
  const originalSize = useEditorStore((state) => state.originalSize);
  // The recipe being rendered: a hovered preset's grain too.
  const hasGrain = useEditorStore((state) => ((state.previewOverride ?? state.adjustments).grainAmount ?? 0) > 0);
  const isSliderDragging = useEditorStore((state) => state.isSliderDragging);
  const setEditor = useEditorStore((state) => state.setEditor);

  const activeView = useUIStore((state) => state.activeView);
  // Develop, or the Library's loupe or full screen (utils/viewerMode).
  const viewerOn = useUIStore(viewerShown);
  const activePanel = useUIStore((state) => state.activePanel);
  const appSettings = useSettingsStore((state) => state.appSettings);

  const uncroppedJobIdRef = useRef(0);
  const latestUncroppedJobIdRef = useRef(0);
  const uncroppedAtRestRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  const lastAnalyticsTimeRef = useRef<number>(0);
  const activeWaveformChannelRef = useRef(activeWaveformChannel);
  activeWaveformChannelRef.current = activeWaveformChannel;

  const selectedImagePathRef = useRef<string | null>(null);
  selectedImagePathRef.current = selectedImage?.path ?? null;
  // Live brush frames need the native display: the JPEG fallback would encode
  // and crossfade a whole preview for every pointer move.
  const nativeDisplayRef = useRef(false);

  const calculateROI = useCallback(() => {
    if (!transformWrapperRef.current) return null;
    // An animated zoom: the frame is shown where it ends.
    const state = transformWrapperRef.current.instance.targetTransformState;
    if (!state) return null;

    if (!baseRenderSize) return null;

    const { scale, positionX, positionY } = state;
    const { width: baseW, height: baseH, offsetX, offsetY, containerWidth, containerHeight } = baseRenderSize;

    if (!baseW || !baseH || !containerWidth || !containerHeight) return null;
    if (scale <= 1.01) return null;

    const paddingPixels = 2.0;
    const paddingX = paddingPixels / baseW;
    const paddingY = paddingPixels / baseH;

    const visibleLeft = -positionX / scale;
    const visibleTop = -positionY / scale;
    const visibleRight = visibleLeft + containerWidth / scale;
    const visibleBottom = visibleTop + containerHeight / scale;

    const imgLeft = offsetX;
    const imgTop = offsetY;
    const imgRight = offsetX + baseW;
    const imgBottom = offsetY + baseH;

    const intersectLeft = Math.max(visibleLeft, imgLeft);
    const intersectTop = Math.max(visibleTop, imgTop);
    const intersectRight = Math.min(visibleRight, imgRight);
    const intersectBottom = Math.min(visibleBottom, imgBottom);

    if (intersectLeft >= intersectRight || intersectTop >= intersectBottom) {
      return null;
    }

    const roiX = (intersectLeft - imgLeft) / baseW;
    const roiY = (intersectTop - imgTop) / baseH;
    const roiW = (intersectRight - intersectLeft) / baseW;
    const roiH = (intersectBottom - intersectTop) / baseH;

    const newRoiX = roiX - paddingX;
    const newRoiY = roiY - paddingY;
    const newRoiW = roiW + paddingX * 2;
    const newRoiH = roiH + paddingY * 2;

    const clampedX = Math.max(0, newRoiX);
    const clampedY = Math.max(0, newRoiY);
    const clampedW = Math.min(1 - clampedX, newRoiW);
    const clampedH = Math.min(1 - clampedY, newRoiH);

    if (clampedW > 0.999 && clampedH > 0.999) return null;

    return [clampedX, clampedY, clampedW, clampedH] as [number, number, number, number];
  }, [baseRenderSize, transformWrapperRef]);

  const executeApplyAdjustments = useCallback(
    async (
      currentAdjustments: Adjustments,
      dragging: boolean = false,
      targetRes?: number,
      live = false,
      inputAt = 0,
      dispatchAt = 0,
      liveStroke?: LiveStroke,
      regionFirst = false
    ) => {
      const enteredAt = performanceDiagnosticsEnabled ? performance.now() : 0;
      const currentPath = selectedImage?.path;
      if (!currentPath) return;

      let shouldRequestAnalytics = false;
      if (dragging || live) {
        const next = nextAnalyticsTime(lastAnalyticsTimeRef.current, performance.now());
        if (next !== null) {
          shouldRequestAnalytics = true;
          lastAnalyticsTimeRef.current = next;
        }
      } else {
        shouldRequestAnalytics = true;
        lastAnalyticsTimeRef.current = 0;
      }

      // While cropping, the native display shows the photo uncropped and
      // unrotated and turns it by the straighten angle itself (crop editing
      // after Capture One and Lightroom: the photo stays on screen). Crop and
      // angle changes therefore re-use the same frame.
      const cropEdit = isNativeCropEditing();
      // A live stroke sends the recipe once, then only its new points.
      let strokeArgs: LiveStrokeArgs | null = null;
      let withRecipe = true;
      if (liveStroke && !cropEdit) {
        ({ args: strokeArgs, withRecipe } = liveStrokeFrame(liveStroke));
      } else {
        forgetLiveStroke();
      }
      // Other requests refer to brush strokes the backend already holds.
      const referenced = live ? null : withParameterReferences(currentAdjustments);
      const payload = withRecipe ? withViewStates(referenced ? referenced.adjustments : currentAdjustments) : null;
      const { patchesSentToBackend } = useEditorStore.getState();
      const newlySentPatches = new Set<string>();
      if (payload) {
        if (cropEdit) {
          payload.crop = null;
          payload.rotation = 0;
          // Spots are placed in the straightened frame: the unrotated frame
          // shown here needs them where the same spots of the photo are.
          const shown = useEditorStore.getState().selectedImage;
          const spots = stampSpots(
            payload.spots,
            payload.spots,
            shapeFrame(currentAdjustments, shown?.width, shown?.height)
          );
          if (spots) payload.spots = spots;
        }

        stripSentBitmaps(payload, patchesSentToBackend).forEach((id) => newlySentPatches.add(id));
      }

      // Where this frame places the photograph: a whole frame is drawn
      // beneath a region frame only with the same (a turn, flip or crop at
      // 100 % never pairs two framings; ImageCanvas, useRegionBackdrop).
      const framing = placementSignature(
        cropEdit ? { ...currentAdjustments, crop: null, rotation: 0 } : currentAdjustments
      );
      const fullZoom = useEditorStore.getState().browserFullZoom;
      if (!dragging) submittedFullZoom.current = fullZoom;
      const jobId = ++previewJobIdRef.current;
      let roi = cropEdit ? null : calculateROI();
      let visibleRoi: typeof roi = null;
      if (!dragging && !live && os !== 'linux') {
        nativeRegion.current = null;
        if (fullZoom && roi) {
          // Keep a little room for a pan. Only the settled native frame
          // gets the extra pixels, never a drag or a Fit preview.
          const [x, y, w, h] = roi;
          const normX = Math.max(0, x - w / 8);
          const normY = Math.max(0, y - h / 8);
          const normW = Math.min(1, x + w + w / 8) - normX;
          const normH = Math.min(1, y + h + h / 8) - normY;
          visibleRoi = roi;
          roi = [normX, normY, normW, normH];
          nativeRegion.current = { path: currentPath, normX, normY, normW, normH };
        }
      }
      const performanceStart = performanceDiagnosticsEnabled ? performance.now() : 0;

      try {
        const buffer: ArrayBuffer = await previewBuffer(
          Invokes.ApplyAdjustments,
          {
            jsAdjustments: payload,
            liveStroke: strokeArgs,
            isInteractive: dragging,
            targetResolution: targetRes || null,
            roi: roi || null,
            requestAnalytics: shouldRequestAnalytics,
            computeWaveform: !!isWaveformVisible,
            activeWaveformChannel: activeWaveformChannelRef.current || null,
            sequence: PREVIEW_SEQUENCE_BASE + jobId,
            // Drawn by the native display over this frame (mask layers only).
            maskOverlay: cropEdit ? null : useEditorStore.getState().nativeMaskOverlay,
            cropEdit,
            // Large Linux patches go directly to the image loader. Small
            // frames, final previews and other platforms retain binary replies.
            browserPreviewUri: import.meta.env.VITE_RAWTONIC_PREVIEW_URI !== '0',
            ...(fullZoom ? { browserFullZoom: true } : {}),
            ...(visibleRoi ? { visibleRoi } : {}),
            ...(regionFirst && roi && !dragging && !live && !cropEdit ? { regionFirst: true } : {}),
            // A grain slider held (from its press): the drag's frames show
            // the grain exactly; other drags render it once per 2 x 2 pixels.
            ...(dragging && useEditorStore.getState().grainSliderDrag !== null ? { grainDrag: true } : {})
          },
          os === 'linux' && dragging && import.meta.env.VITE_RAWTONIC_PREVIEW_URI !== '0'
        );
        const returnedAt = performanceDiagnosticsEnabled ? performance.now() : 0;
        if (performanceDiagnosticsEnabled) {
          const performanceEnd = performance.now();
          // Wall-clock bounds let the log split IPC from native preview work.
          const stage = live
            ? 'preview_live_roundtrip'
            : dragging
              ? 'preview_interactive_roundtrip'
              : 'preview_final_roundtrip';
          reportPerformance(stage, {
            sequence: PREVIEW_SEQUENCE_BASE + jobId,
            ms: performanceEnd - performanceStart,
            start_epoch_ms: epochOf(performanceStart),
            end_epoch_ms: epochOf(performanceEnd),
            // A live stroke's frame: whether it carried the recipe, and the
            // points it carried otherwise.
            ...(strokeArgs ? { with_recipe: withRecipe ? 1 : 0, stroke_points_sent: strokeArgs.points.length } : {}),
            // Pointer event to the reply: native presentation is queued;
            // browser previews still need JPEG decode (tracked below).
            // Neither measurement includes display scanout.
            ...(inputAt > 0 ? { input_ms: performanceEnd - inputAt } : {}),
            // Event time stamp to its capture listener, listener to this
            // request (canvas handlers, overlay request, queue wait), and the
            // payload preparation before the IPC call.
            ...(inputAt > 0 && dispatchAt > 0
              ? {
                  dispatch_ms: dispatchAt - inputAt,
                  handler_ms: enteredAt - dispatchAt,
                  prep_ms: performanceStart - enteredAt
                }
              : {})
          });
          if ((live || dragging) && inputAt > 0) notePointerSessionFrame('preview', performanceEnd - inputAt);
        }

        if (newlySentPatches.size > 0) {
          newlySentPatches.forEach((id) => patchesSentToBackend.add(id));
        }
        if (referenced) acknowledgeParameters(referenced.sent);

        if (currentPath !== selectedImagePathRef.current) return;

        if (buffer && buffer.byteLength > 0 && jobId >= latestRenderedJobIdRef.current) {
          latestRenderedJobIdRef.current = jobId;

          const textDecoder = new TextDecoder();
          const prefix = textDecoder.decode(buffer.slice(0, 11));
          nativeDisplayRef.current = prefix === 'WGPU_RENDER';
          if (prefix === 'WGPU_RENDER') {
            setEditor((state) => {
              if (state.interactivePatch?.url.startsWith('blob:')) URL.revokeObjectURL(state.interactivePatch.url);
              return {
                interactivePatch: null,
                nativeCropFrame: cropEdit,
                ...(dragging ? {} : { previewFrames: state.previewFrames + 1 })
              };
            });
            // A finished frame may have a new framing, resolution or source
            // (the full decode): the split's before follows (unchanged
            // requests cost the backend nothing).
            if (!dragging && !live && !cropEdit) requestSplitBefore(targetRes || currentResRef.current);
            return;
          }

          if (dragging) {
            const patch = interactivePreview(buffer);
            noteBrowserPreview(patch.url, returnedAt, inputAt, jobId);
            if (os === 'linux' && showDraftPatch(patch, jobId)) return;

            setEditor((state) => {
              const previousUrl = state.interactivePatch?.url;
              if (previousUrl?.startsWith('blob:')) setTimeout(() => URL.revokeObjectURL(previousUrl), 100);
              return { interactivePatch: patch };
            });
          } else if (isRegionFrame(buffer)) {
            // Linux at 100 % and closer: the visible region, lossless, over
            // the last whole frame (which stays as the backdrop for pans).
            const region = interactivePreview(buffer);
            noteBrowserPreview(region.url, returnedAt, inputAt, jobId);
            retireDraftPatches();
            if (currentPath !== selectedImagePathRef.current || jobId < latestRenderedJobIdRef.current) {
              URL.revokeObjectURL(region.url);
              return;
            }
            setEditor((state) => {
              revokeLater(state.finalRegion?.url, 250);
              revokeLater(state.interactivePatch?.url, 500);
              return {
                finalRegion: { ...region, path: currentPath, framing, recipe: currentAdjustments },
                previewFrames: state.previewFrames + 1,
                interactivePatch: null
              };
            });
          } else {
            const type = previewFrameType(buffer);
            const blob = new Blob([buffer], { type });
            const url = URL.createObjectURL(blob);
            noteBrowserPreview(url, returnedAt, inputAt, jobId);
            retireDraftPatches();

            if (currentPath !== selectedImagePathRef.current || jobId < latestRenderedJobIdRef.current) {
              URL.revokeObjectURL(url);
              return;
            }

            setEditor((state) => {
              const prevUrl = state.finalPreview?.url;
              if (prevUrl && prevUrl.startsWith('blob:') && !globalImageCache.isProtected(prevUrl)) {
                setTimeout(() => {
                  if (!globalImageCache.isProtected(prevUrl)) {
                    URL.revokeObjectURL(prevUrl);
                  }
                }, 250);
              }
              revokeLater(state.finalRegion?.url, 250);
              return {
                finalPreview: { url, lossless: type === 'image/png', fullZoom, framing },
                finalRegion: null,
                previewFrames: state.previewFrames + 1
              };
            });

            setEditor((state) => {
              const oldUrl = state.interactivePatch?.url;
              if (oldUrl?.startsWith('blob:')) {
                setTimeout(() => URL.revokeObjectURL(oldUrl), 500);
              }
              return { interactivePatch: null };
            });
          }
        }
      } catch (err) {
        if (referenced && errorCode(err) === 'mask_parameters_missing') {
          // The backend lost strokes it held: send them in full again.
          forgetParameterReferences();
          // A retry gets a fresh sequence. Never let an old Fit or drag
          // request overtake a newer zoom or release.
          if (jobId === previewJobIdRef.current && currentPath === selectedImagePathRef.current) {
            await executeRef.current(
              currentAdjustments,
              dragging,
              targetRes,
              live,
              inputAt,
              dispatchAt,
              liveStroke,
              regionFirst
            );
          }
          return;
        }
        if (errorCode(err) === 'live_stroke_resync') forgetLiveStroke();
        // The frame renders again on the new device (onGpuRecovered below).
        else if (errorCode(err) === 'device_lost') notePreviewLost();
        // A newer request superseded this one.
        else if (errorCode(err) !== 'cancelled') {
          console.error('Failed to apply adjustments:', err);
        }
        // The native worker could not render at all (e.g. an invalid GPU shader,
        // or an offline RAW whose Before comparison has no matching stored proxy).
        // Say so instead of leaving a stale frame or false Before badge; one toast at a time.
        if (errorCode(err) === 'render_failed') {
          notify.error(errorMessage(err), { toastId: PREVIEW_RENDER_FAILED });
          setEditor((state) =>
            state.showOriginal || state.toolBefore
              ? { showOriginal: false, toolBefore: null, previewOverride: null }
              : state
          );
        }
        if (!dragging) {
          setEditor((state) => {
            if (state.interactivePatch?.url.startsWith('blob:')) URL.revokeObjectURL(state.interactivePatch.url);
            return { interactivePatch: null };
          });
        }
      }
    },
    [
      os,
      selectedImage?.path,
      calculateROI,
      isWaveformVisible,
      setEditor,
      previewJobIdRef,
      latestRenderedJobIdRef,
      currentResRef
    ]
  );

  const executeRef = useRef(executeApplyAdjustments);
  executeRef.current = executeApplyAdjustments;
  // Requests go to the native worker right away instead of waiting for the
  // previous response (5–7 ms with real mouse drags). The worker keeps one
  // waiting request (src-tauri/src/preview_slot.rs): a newer one replaces and
  // rejects it on arrival, so each render starts from the latest pointer state
  // even when a render outlasts several moves; sequence numbers keep it in
  // submission order. Four in flight bound the backlog if the GPU stalls.
  const previewQueue = useMemo(
    () =>
      new LatestPreviewQueue<PreviewRequest>(async (request) => {
        const image = useEditorStore.getState().selectedImage;
        if (!canRenderSource(image) || image.path !== request.path) return;
        await executeRef.current(
          request.adjustments,
          request.dragging,
          request.targetRes,
          request.live,
          request.inputAt,
          request.dispatchAt,
          request.liveStroke,
          request.regionFirst
        );
      }, 4),
    []
  );
  useLayoutEffect(() => () => previewQueue.clear(), [previewQueue, selectedImage?.path]);
  useEffect(() => registerDiagnosticQueue('preview', previewQueue), [previewQueue]);
  // Quitting saves the recipe of a slider still being dragged (its save is
  // scheduled only when the drag ends).
  useEffect(() => registerScheduledRecipe(() => prevAdjustmentsRef.current), [prevAdjustmentsRef]);
  useLayoutEffect(() => {
    nativeDisplayRef.current = false;
    // Another photograph's region frame never shows over this one.
    const region = useEditorStore.getState().finalRegion;
    if (region && region.path !== selectedImage?.path) {
      revokeLater(region.url, 250);
      setEditor({ finalRegion: null });
    }
  }, [selectedImage?.path, setEditor]);

  // Brush strokes render the developed image at the committed preview
  // resolution while the mask overlay stays on top. The display then redraws
  // only the changed pixels; saving and history wait for the committed stroke.
  useEffect(
    () =>
      registerLiveMaskRenderer((liveAdjustments, liveStroke) => {
        const editor = useEditorStore.getState();
        const image = editor.selectedImage;
        const targetRes = currentResRef.current;
        if (
          !canRenderSource(image) ||
          !nativeDisplayRef.current ||
          !targetRes ||
          editor.isSliderDragging ||
          editor.previewOverride ||
          useSettingsStore.getState().appSettings?.enableLivePreviews === false
        ) {
          return;
        }
        previewQueue.submit({
          path: image.path,
          adjustments: liveAdjustments,
          dragging: false,
          targetRes,
          live: true,
          inputAt: performanceDiagnosticsEnabled ? latestPointerInputTime() : 0,
          dispatchAt: performanceDiagnosticsEnabled ? latestPointerDispatchTime() : 0,
          liveStroke
        });
      }),
    [previewQueue, currentResRef]
  );

  // View options change the rendered pixels without changing the recipe,
  // including in the browser renderer. A native mask overlay alone only
  // needs a native redraw; the browser already displays its overlay separately.
  useEffect(
    () =>
      useEditorStore.subscribe((state, previous) => {
        const viewChanged =
          state.clipHighlights !== previous.clipHighlights ||
          state.clipShadows !== previous.clipShadows ||
          state.softProof !== previous.softProof ||
          state.softProofSpace !== previous.softProofSpace ||
          state.softProofWarning !== previous.softProofWarning ||
          state.colorRangeShow !== previous.colorRangeShow ||
          state.layerSolo !== previous.layerSolo;
        const native = nativeDisplayRef.current;
        if (!viewChanged && (!native || state.nativeMaskOverlay === previous.nativeMaskOverlay)) return;
        const image = state.selectedImage;
        const targetRes = currentResRef.current;
        if (!canRenderSource(image) || !targetRes || state.isSliderDragging) return;
        previewQueue.submit({
          path: image.path,
          adjustments: state.previewOverride ?? state.adjustments,
          dragging: false,
          targetRes,
          live: native
        });
        // Live frames leave the split's before alone: it shows the view
        // states too (clipping, soft proof, colour range), so it follows here.
        if (viewChanged && native) requestSplitBefore(targetRes);
      }),
    [previewQueue, currentResRef]
  );
  // The sharpening and clipping views follow Option during a drag
  // (utils/sharpenView, utils/clippingView):
  // its frame renders at once, with the drag's latest values, also while
  // the slider holds still.
  // Its variant compiles on first use: the frame meanwhile shows the photo,
  // so the view renders again once the variant is ready.
  useEffect(() => {
    const renderView = () => {
      const state = useEditorStore.getState();
      const image = state.selectedImage;
      const targetRes = currentResRef.current;
      if (!canRenderSource(image) || !targetRes) return;
      previewQueue.submit({
        path: image.path,
        adjustments: draftFor(image.path) ?? state.previewOverride ?? state.adjustments,
        dragging: state.isSliderDragging,
        targetRes,
        live: nativeDisplayRef.current
      });
    };
    const unsubscribe = useEditorStore.subscribe((state, previous) => {
      if (state.sharpenView !== previous.sharpenView || state.clippingView !== previous.clippingView) renderView();
    });
    const stopReady = onSharpenViewReady(() => {
      const { sharpenView, clippingView } = useEditorStore.getState();
      return sharpenView !== null || clippingView !== null;
    }, renderView);
    // A new GPU device after a lost one (utils/gpuRecovery): the frame
    // renders again on it; until then the window keeps the last frame.
    // The split's before texture was on the lost device too.
    const stopRecovered = onGpuRecovered(() => {
      renderView();
      const { splitView } = useEditorStore.getState();
      const targetRes = currentResRef.current;
      if (splitView && targetRes) requestSplitBefore(targetRes);
    });
    // Linux: a new monitor transform (src-tauri browser_colour): the
    // webview's frame and the split's before are converted again.
    const stopColour = onMonitorColourChanged(() => {
      renderView();
      const { splitView } = useEditorStore.getState();
      const targetRes = currentResRef.current;
      if (splitView && targetRes) requestSplitBefore(targetRes);
    });
    return () => {
      unsubscribe();
      stopReady();
      stopRecovered();
      stopColour();
    };
  }, [previewQueue, currentResRef]);
  // The settled frame on screen can be rendered better now (the export's
  // colour noise reduction for the fit view, or the measures its tone
  // controls need, are in): a webview preview asks for its frame again
  // (utils/settledFrameReady; the native display shows it without a
  // request). Not during a drag: its release renders the final frame anyway.
  useEffect(
    () =>
      onSettledFrameReady((path) => {
        const state = useEditorStore.getState();
        const image = state.selectedImage;
        const targetRes = currentResRef.current;
        if (!canRenderSource(image) || image.path !== path || !targetRes || state.isSliderDragging) return;
        if (nativeDisplayRef.current) return;
        previewQueue.submit({
          path,
          adjustments: state.previewOverride ?? state.adjustments,
          dragging: false,
          targetRes
        });
      }),
    [previewQueue, currentResRef]
  );
  useEffect(
    () =>
      useRelightStore.subscribe((relight, previous) => {
        if (relight.solo === previous.solo) return;
        const state = useEditorStore.getState();
        const image = state.selectedImage;
        const targetRes = currentResRef.current;
        if (!canRenderSource(image) || !targetRes || state.isSliderDragging) return;
        previewQueue.submit({
          path: image.path,
          adjustments: state.previewOverride ?? state.adjustments,
          dragging: false,
          targetRes,
          live: nativeDisplayRef.current
        });
      }),
    [previewQueue, currentResRef]
  );

  // Develop the source again when decode preferences or the recipe's RAW
  // development change (src/utils/aiDenoise.ts), then render.
  const sourceDevelop = sourceDevelopToApply(selectedImage, adjustments, isSliderDragging);
  const developAiDenoise = sourceDevelop?.aiDenoise ?? null;
  const developAiDenoiseVersion = sourceDevelop?.aiDenoiseVersion;
  const developAiDenoiseQuality = sourceDevelop?.aiDenoiseQuality;
  const developMultiscale = sourceDevelop?.multiscale;
  const developDeadPixel = sourceDevelop?.deadPixelAdjacent;
  const developDefectsIsolated = sourceDevelop?.defectsIsolated;
  const developDefectsTexture = sourceDevelop?.defectsTexture;
  const developDefectsBlack = sourceDevelop?.defectsBlack;
  const developDefectsCross = sourceDevelop?.defectsCross;
  const developDefectsMedian = sourceDevelop?.defectsMedian;
  const developUnbiasedBlack = sourceDevelop?.unbiasedBlack;
  const developBorderBlack = sourceDevelop?.borderBlack;
  const developWideBlack = sourceDevelop?.wideBlack;
  const developHighlightRatios = sourceDevelop?.highlightRatios;
  const developCameraPlaneWarp = sourceDevelop?.cameraPlaneWarp;
  const developRawTransmission = sourceDevelop?.rawTransmission;
  // The preferences' revision a develop is for: a change while it runs asks
  // for another one (`decode-preferences-changed`).
  const staleRevision = selectedImage?.decoderStale ?? 0;
  const developPath = selectedImage?.path;
  // The newest develop request: it alone clears the busy note, on every way
  // it ends (done, failed, cancelled, photograph switched).
  const sourceDevelopRequestRef = useRef(0);
  useEffect(() => {
    const path = developPath;
    const current = useEditorStore.getState().selectedImage;
    if (developAiDenoise === null || !path || current?.path !== path) return;
    const amount = developAiDenoise;
    const version = developAiDenoiseVersion;
    const quality = developAiDenoiseQuality ?? 'full';
    const multiscale = developMultiscale;
    const deadPixelAdjacent = developDeadPixel;
    const defectsIsolated = developDefectsIsolated;
    const defectsTexture = developDefectsTexture;
    const defectsBlack = developDefectsBlack;
    const defectsCross = developDefectsCross;
    const defectsMedian = developDefectsMedian;
    const unbiasedBlack = developUnbiasedBlack;
    const borderBlack = developBorderBlack;
    const wideBlack = developWideBlack;
    const highlightRatios = developHighlightRatios;
    const cameraPlaneWarp = developCameraPlaneWarp;
    const rawTransmission = developRawTransmission;
    const revision = current.decoderStale ?? 0;
    const changesAiDenoise =
      !sameAiDenoiseAmount(amount, current.aiDenoise ?? 0) ||
      (amount === 0 && current.aiDenoiseStandIn === true) ||
      (amount > 0 &&
        ((version ?? 1) !== (current.aiDenoiseVersion ?? 1) || quality !== (current.aiDenoiseQuality ?? 'full')));
    const changesFilter = multiscale !== current.colorNoiseMultiscale;
    const changesDeadTest = deadPixelAdjacent !== current.deadPixelAdjacent;
    const changesDefectTest = defectsIsolated !== current.defectsIsolated;
    const changesTextureRule = defectsTexture !== current.defectsTexture;
    const changesBlackRule = defectsBlack !== current.defectsBlack;
    const changesCrossRule = defectsCross !== current.defectsCross;
    const changesMedianRule = defectsMedian !== current.defectsMedian;
    const changesBlack = unbiasedBlack !== current.unbiasedBlack;
    const changesBorderBlack = borderBlack !== current.borderBlack;
    const changesWideBlack = wideBlack !== current.wideBlack;
    const changesHighlights = highlightRatios !== current.highlightRatios;
    const changesWarp = cameraPlaneWarp !== current.cameraPlaneWarp;
    const changesTransmission = rawTransmission !== current.rawTransmission;
    const request = ++sourceDevelopRequestRef.current;
    const settleBusy = () => {
      if (request === sourceDevelopRequestRef.current && useEditorStore.getState().aiDenoiseBusy)
        setEditor({ aiDenoiseBusy: false });
    };
    if (changesAiDenoise) setEditor({ aiDenoiseBusy: true });
    invoke<number>(Invokes.ApplyAiDenoise, {
      path,
      amount,
      version,
      quality,
      multiscale,
      deadPixelAdjacent,
      defectsIsolated,
      defectsTexture,
      defectsBlack,
      defectsCross,
      defectsMedian,
      unbiasedBlack,
      borderBlack,
      wideBlack,
      highlightRatios,
      cameraPlaneWarp,
      rawTransmission
    })
      .then((applied) => {
        const editor = useEditorStore.getState();
        if (editor.selectedImage?.path !== path) return settleBusy();
        settleBusy();
        // The native side keeps the bitmaps sent for this photograph (its
        // patch cache does not depend on the source's development).
        editor.setEditor({
          selectedImage: {
            ...editor.selectedImage,
            aiDenoise: applied,
            aiDenoiseVersion: applied > 0 ? (version ?? 1) : 1,
            aiDenoiseQuality: applied > 0 ? quality : 'full',
            aiDenoiseStandIn: false,
            // This source settles the stale preferences and the amount that
            // failed before (undo to it develops again).
            decoderStale: (editor.selectedImage.decoderStale ?? 0) === revision ? 0 : editor.selectedImage.decoderStale,
            ...(changesAiDenoise
              ? { aiDenoiseFailed: undefined, aiDenoiseFailedVersion: undefined, aiDenoiseFailedQuality: undefined }
              : {}),
            ...(multiscale === undefined ? {} : { colorNoiseMultiscale: multiscale }),
            ...(deadPixelAdjacent === undefined ? {} : { deadPixelAdjacent }),
            ...(defectsIsolated === undefined ? {} : { defectsIsolated }),
            ...(defectsTexture === undefined ? {} : { defectsTexture }),
            ...(defectsBlack === undefined ? {} : { defectsBlack }),
            ...(defectsCross === undefined ? {} : { defectsCross }),
            ...(defectsMedian === undefined ? {} : { defectsMedian }),
            ...(unbiasedBlack === undefined ? {} : { unbiasedBlack }),
            ...(borderBlack === undefined ? {} : { borderBlack }),
            ...(wideBlack === undefined ? {} : { wideBlack }),
            ...(highlightRatios === undefined ? {} : { highlightRatios }),
            ...(cameraPlaneWarp === undefined ? {} : { cameraPlaneWarp }),
            ...(rawTransmission === undefined ? {} : { rawTransmission })
          }
        });
        const targetRes = currentResRef.current;
        if (targetRes) {
          previewQueue.submit({
            path,
            adjustments: editor.previewOverride ?? editor.adjustments,
            dragging: false,
            targetRes
          });
        }
      })
      .catch((err) => {
        const editor = useEditorStore.getState();
        settleBusy();
        // A newer request or another photograph replaced this one.
        if (errorCode(err) === 'cancelled') return;
        const published = errorCode(err) === 'unsupported';
        editor.setEditor({
          ...(editor.selectedImage?.path === path
            ? {
                // Not retried: the source stays as it is.
                selectedImage: {
                  ...editor.selectedImage,
                  // Not retried either way (a stale decode stays as it is).
                  decoderStale:
                    (editor.selectedImage.decoderStale ?? 0) === revision ? 0 : editor.selectedImage.decoderStale,
                  // The backend published a sensor AI Denoise skips as its
                  // rawler decode, standing in for the amount.
                  ...(published && useSettingsStore.getState().appSettings?.useAppleRaw9
                    ? { aiDenoiseStandIn: true }
                    : {}),
                  ...(changesAiDenoise
                    ? { aiDenoiseFailed: amount, aiDenoiseFailedVersion: version ?? 1, aiDenoiseFailedQuality: quality }
                    : {}),
                  ...(!changesAiDenoise && changesFilter ? { colorNoiseMultiscaleFailed: multiscale } : {}),
                  ...(!changesAiDenoise && changesDeadTest ? { deadPixelAdjacentFailed: deadPixelAdjacent } : {}),
                  ...(!changesAiDenoise && changesDefectTest ? { defectsIsolatedFailed: defectsIsolated } : {}),
                  ...(!changesAiDenoise && changesTextureRule ? { defectsTextureFailed: defectsTexture } : {}),
                  ...(!changesAiDenoise && changesBlackRule ? { defectsBlackFailed: defectsBlack } : {}),
                  ...(!changesAiDenoise && changesCrossRule ? { defectsCrossFailed: defectsCross } : {}),
                  ...(!changesAiDenoise && changesMedianRule ? { defectsMedianFailed: defectsMedian } : {}),
                  ...(!changesAiDenoise && changesBlack ? { unbiasedBlackFailed: unbiasedBlack } : {}),
                  ...(!changesAiDenoise && changesBorderBlack ? { borderBlackFailed: borderBlack } : {}),
                  ...(!changesAiDenoise && changesWideBlack ? { wideBlackFailed: wideBlack } : {}),
                  ...(!changesAiDenoise && changesHighlights ? { highlightRatiosFailed: highlightRatios } : {}),
                  ...(!changesAiDenoise && changesWarp ? { cameraPlaneWarpFailed: cameraPlaneWarp } : {}),
                  ...(!changesAiDenoise && changesTransmission ? { rawTransmissionFailed: rawTransmission } : {})
                }
              }
            : {})
        });
        // The skipped sensor's decode is the source now: shown.
        const targetRes = currentResRef.current;
        if (published && targetRes && editor.selectedImage?.path === path) {
          previewQueue.submit({
            path,
            adjustments: editor.previewOverride ?? editor.adjustments,
            dragging: false,
            targetRes
          });
        }
        if (changesAiDenoise) toastAiError(err, `AI Denoise failed: ${errorMessage(err)}`);
        else console.error('Developing the source again failed:', err);
      });
  }, [
    developPath,
    developAiDenoise,
    developAiDenoiseVersion,
    developAiDenoiseQuality,
    developMultiscale,
    developDeadPixel,
    developDefectsIsolated,
    developDefectsTexture,
    developDefectsBlack,
    developDefectsCross,
    developDefectsMedian,
    developUnbiasedBlack,
    developBorderBlack,
    developWideBlack,
    developHighlightRatios,
    developCameraPlaneWarp,
    developRawTransmission,
    staleRevision,
    setEditor,
    previewQueue,
    currentResRef
  ]);

  const applyAdjustments = useCallback(
    (currentAdjustments: Adjustments, dragging: boolean = false, targetRes?: number, regionFirst = false) => {
      if (!canRenderSource(selectedImage)) return;
      previewQueue.submit({
        path: selectedImage!.path,
        adjustments: currentAdjustments,
        dragging,
        targetRes,
        inputAt: dragging && performanceDiagnosticsEnabled ? latestPointerInputTime() : 0,
        dispatchAt: dragging && performanceDiagnosticsEnabled ? latestPointerDispatchTime() : 0,
        ...(regionFirst ? { regionFirst } : {})
      });
    },
    [selectedImage, previewQueue]
  );

  const throttledUncroppedPreview = useMemo(
    () =>
      throttle(
        (adj: Adjustments) => {
          const { selectedImage: image } = useEditorStore.getState();
          if (!image?.isReady) return;
          clearTimeout(uncroppedAtRestRef.current);
          // A step to another photo clears the picture: never this one's again.
          const isOpen = () => useEditorStore.getState().selectedImage?.path === image.path;
          const request = (ownMeasures: boolean) => {
            const jobId = ++uncroppedJobIdRef.current;
            invoke<UncroppedPreview>(Invokes.GenerateUncroppedPreview, { jsAdjustments: adj, ownMeasures })
              .then(({ url, borrowedMeasures }) => {
                if (jobId < latestUncroppedJobIdRef.current || !isOpen()) return;
                latestUncroppedJobIdRef.current = jobId;
                useEditorStore.getState().setEditor({ uncroppedAdjustedPreviewUrl: url });
                if (borrowedMeasures && jobId === uncroppedJobIdRef.current) atRest(jobId);
              })
              .catch(console.error);
          };
          // It showed the tones measured on the photo's own frame, so a drag
          // never waits for a measurement; once the photo is at rest it gets
          // its own, unless a later step or another panel replaced it.
          const atRest = (jobId: number) => {
            uncroppedAtRestRef.current = setTimeout(() => {
              if (jobId !== uncroppedJobIdRef.current || useUIStore.getState().activePanel !== Panel.Crop) return;
              const editor = useEditorStore.getState();
              if (editor.isSliderDragging) atRest(jobId);
              else if (isOpen() && editor.adjustments === adj && editor.selectedImage?.isReady) request(true);
            }, UNCROPPED_AT_REST_MS);
          };
          request(false);
        },
        30,
        { leading: true, trailing: true }
      ),
    []
  );

  const generateUncroppedPreview = useCallback(
    (currentAdjustments: Adjustments) => {
      throttledUncroppedPreview(currentAdjustments);
    },
    [throttledUncroppedPreview]
  );

  useEffect(() => {
    if (activeView === 'editor' && activePanel === Panel.Crop && selectedImage?.isReady && !isNativeCropEditing()) {
      generateUncroppedPreview(adjustments);
    }
  }, [activeView, adjustments, activePanel, selectedImage?.isReady, generateUncroppedPreview]);

  const previewCrop = activePanel === Panel.Crop ? null : adjustments.crop;
  const calculateTargetRes = useCallback(
    (drag?: { grain: boolean; keepGrainSize: boolean }) => {
      const baseTargetRes = appSettings?.editorPreviewResolution || 1920;
      if (displaySize.width === 0) return baseTargetRes;

      const params = {
        display: displaySize,
        dpr: typeof window !== 'undefined' ? window.devicePixelRatio || 1 : 1,
        fullDpi: !!appSettings?.useFullDpiRendering,
        zoomMultiplier: appSettings?.highResZoomMultiplier || 1.0,
        original: shownImageSize(originalSize, { crop: previewCrop }),
        fixedResolution: appSettings?.enableZoomHifi === false ? baseTargetRes : undefined,
        grain: drag?.grain ?? hasGrain
      };
      return drag
        ? dragTargetResolution(params, drag.keepGrainSize || appSettings?.livePreviewQuality === 'full')
        : previewTargetResolution(params);
    },
    [
      appSettings?.enableZoomHifi,
      appSettings?.editorPreviewResolution,
      appSettings?.highResZoomMultiplier,
      appSettings?.livePreviewQuality,
      appSettings?.useFullDpiRendering,
      displaySize.width,
      displaySize.height,
      originalSize,
      previewCrop,
      hasGrain
    ]
  );

  // Both draft moves and store commits use the size chosen at the press.
  // Amount can introduce grain at any move, including when it starts at 0.
  const calculateTargetResRef = useRef(calculateTargetRes);
  calculateTargetResRef.current = calculateTargetRes;
  const dragTargetResRef = useRef<number | null>(null);
  useLayoutEffect(
    () =>
      useEditorStore.subscribe((state, previous) => {
        if (state.isSliderDragging === previous.isSliderDragging) return;
        const { grainSliderDrag, previewOverride, adjustments } = state;
        dragTargetResRef.current = state.isSliderDragging
          ? calculateTargetResRef.current({
              grain: grainSliderDrag === 'amount' || ((previewOverride ?? adjustments).grainAmount ?? 0) > 0,
              keepGrainSize: grainSliderDrag !== null
            })
          : null;
      }),
    []
  );

  // A slider drag's moves between store commits (utils/sliderDraft.ts), as
  // the drag branch of the effect below would render them, in the multi view
  // too: committing every move re-rendered Develop, the viewer and the image
  // hooks per move with several photographs selected. Edit all selected
  // (useEditAllSelected follows every committed move and writes once they
  // pause) and other views keep committing every move.
  const activeViewRef = useRef(activeView);
  activeViewRef.current = activeView;
  useEffect(
    () =>
      registerSliderDraftRenderer((path, draftAdjustments) => {
        const image = useEditorStore.getState().selectedImage;
        if (
          image?.path !== path ||
          !canRenderSource(image) ||
          activeViewRef.current !== 'editor' ||
          editsAllSelected() ||
          useSettingsStore.getState().appSettings?.enableLivePreviews === false
        ) {
          return false;
        }
        previewQueue.submit({
          path,
          adjustments: draftAdjustments,
          dragging: true,
          targetRes: dragTargetResRef.current ?? calculateTargetResRef.current(),
          inputAt: performanceDiagnosticsEnabled ? latestPointerInputTime() : 0,
          dispatchAt: performanceDiagnosticsEnabled ? latestPointerDispatchTime() : 0
        });
        return true;
      }),
    [previewQueue]
  );

  const requestHiFiZoom = useMemo(
    () =>
      debounce((targetRes: number) => {
        const { adjustments, previewOverride } = useEditorStore.getState();
        if (
          browserFullZoom !== submittedFullZoom.current ||
          needsFrameSize(targetRes, currentResRef.current, ((previewOverride ?? adjustments).grainAmount ?? 0) > 0)
        ) {
          currentResRef.current = targetRes;
          const renderAdjustments = previewOverride ?? adjustments;
          applyAdjustments(renderAdjustments, false, targetRes, true);
        }
      }, 50),
    [applyAdjustments, browserFullZoom, currentResRef]
  );

  useEffect(() => {
    // A zoom in any viewer asks for more detail, not only in Develop.
    if (viewerOn && canRenderSource(selectedImage) && displaySize.width > 0 && !isSliderDragging) {
      let baseRes = calculateTargetRes();
      if (originalSize.width > 0 && originalSize.height > 0) {
        const maxRes = Math.max(originalSize.width, originalSize.height);
        if (baseRes > maxRes) baseRes = maxRes;
      }
      const finalRes = Math.round(baseRes);

      if (browserFullZoom !== submittedFullZoom.current || needsFrameSize(finalRes, currentResRef.current, hasGrain)) {
        requestHiFiZoom(finalRes);
        // A native region cannot fill the Fit view. Submit the whole frame
        // now so it can supersede a pan while the zoom animates.
        if (!browserFullZoom && nativeRegion.current && !calculateROI()) requestHiFiZoom.flush();
      }
    }
    return () => {
      requestHiFiZoom.cancel();
    };
  }, [
    viewerOn,
    displaySize.width,
    displaySize.height,
    browserFullZoom,
    calculateTargetRes,
    selectedImage?.isReady,
    selectedImage?.isPreviewReady,
    selectedImage?.isDecoded,
    isSliderDragging,
    requestHiFiZoom,
    calculateROI,
    originalSize,
    currentResRef,
    hasGrain
  ]);

  // At 100 % and closer a zoom, pan or viewer resize that leaves the
  // region frame shown asks for the new visible region (the last whole frame
  // shows around it meanwhile).
  const viewSettled = useEditorStore((state) => state.viewSettled);
  // A region arriving after a pan that settled while it rendered.
  const finalRegionUrl = useEditorStore((state) => state.finalRegion?.url);
  useEffect(() => {
    const state = useEditorStore.getState();
    const region = os === 'linux' ? state.finalRegion : nativeRegion.current;
    const image = state.selectedImage;
    if (
      !state.browserFullZoom ||
      !region ||
      !canRenderSource(image) ||
      region.path !== image.path ||
      state.isSliderDragging ||
      isNativeCropEditing()
    ) {
      return;
    }
    const roi = calculateROI();
    if (!roi || regionCovers(region, roi)) return;
    applyAdjustments(state.previewOverride ?? state.adjustments, false, currentResRef.current);
  }, [os, viewSettled, finalRegionUrl, calculateROI, applyAdjustments, currentResRef]);

  useLayoutEffect(() => {
    // A preview proxy renders before the full decode; its arrival
    // (isReady) renders again from the full source.
    if (!canRenderSource(selectedImage)) return;

    const targetRes = calculateTargetRes();
    const renderAdjustments = previewOverride ?? adjustments;

    if (activeView !== 'editor') {
      if (isSliderDragging) return;
    }

    if (isSliderDragging) {
      if (appSettings?.enableLivePreviews !== false && !wasRenderedAsDraft(renderAdjustments)) {
        applyAdjustments(renderAdjustments, true, dragTargetResRef.current ?? targetRes);
      }
    } else {
      currentResRef.current = targetRes;

      // Zoomed in, a settled frame (an edit, a held before, a hovered style)
      // shows its visible region first. Below 100 % a whole frame follows:
      // at 100 % on a Radeon 680M the whole 3840 px frame took 277 ms on
      // the GPU, its visible region 27 ms; settle 384 -> 113 ms (notes:
      // benchmark-results/mwd1-2026-11-25). Native display only (backend).
      applyAdjustments(renderAdjustments, false, targetRes, true);

      if (previewOverride) return;

      const prev = prevAdjustmentsRef.current;

      if (!prev || prev.path !== selectedImage.path) {
        forgetLoadedRecipe(adjustments);
        prevAdjustmentsRef.current = { path: selectedImage.path, adjustments };
        return;
      }

      const hasAdjustmentsChanged = prev.adjustments !== adjustments;

      if (hasAdjustmentsChanged) {
        // New develop defaults shown on a never-edited photo, or the saved
        // recipe loaded again, are no edit.
        if (!isUneditedTransition(prev.adjustments, adjustments)) debouncedSave(selectedImage.path, adjustments);
        forgetLoadedRecipe(adjustments);

        prevAdjustmentsRef.current = { path: selectedImage.path, adjustments };
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- runs when the recipe or view changes; applyAdjustments and the resolution refs are read at that moment, so a new applyAdjustments alone must not re-render
  }, [
    activeView,
    adjustments,
    previewOverride,
    selectedImage?.path,
    selectedImage?.isReady,
    selectedImage?.isPreviewReady,
    selectedImage?.isDecoded,
    isSliderDragging,
    appSettings?.enableLivePreviews,
    isWaveformVisible
  ]);

  // Turning the split on or comparing with another snapshot (or one
  // updated) renders its before beside the frame on screen.
  const splitView = useEditorStore((state) => state.splitView);
  const comparedWith = useEditorStore((state) => state.beforeSnapshot?.id);
  const snapshots = useSnapshotStore((state) => state.snapshots);
  useEffect(() => {
    if (!splitView || !nativeDisplayRef.current) return;
    requestSplitBefore(currentResRef.current || calculateTargetRes());
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only these trigger; the resolution is read now
  }, [splitView, comparedWith, comparedWith ? snapshots : null]);

  // Entering or leaving crop changes which frame the display needs.
  const isCropping = activeView === 'editor' && activePanel === Panel.Crop;
  const wasCroppingRef = useRef(isCropping);
  useEffect(() => {
    if (wasCroppingRef.current === isCropping) return;
    wasCroppingRef.current = isCropping;
    const state = useEditorStore.getState();
    if (!canRenderSource(state.selectedImage)) return;
    applyAdjustments(state.previewOverride ?? state.adjustments, false, currentResRef.current || calculateTargetRes());
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only the crop state change triggers; the rest is read now
  }, [isCropping]);

  return {
    applyAdjustments,
    executeApplyAdjustments
  };
}

/** The recipe as rendered: view states the renderer shows but the recipe never stores. */
export function withViewStates(adjustments: Adjustments): Adjustments {
  // The recipe's nested data is shared until a payload field is rewritten.
  const payload = { ...adjustments };
  const view = useEditorStore.getState();
  // Which clipping warnings the renderer marks (0 = none).
  payload.showClipping = showClippingValue(view.clipHighlights, view.clipShadows);
  if (view.softProof) {
    payload.softProof = view.softProofSpace;
    payload.softProofWarning = view.softProofWarning;
  }
  payload.colorRangeShow = view.colorRangeShow;
  // The sharpening view while Option drags a Sharpening slider (utils/sharpenView).
  if (view.sharpenView) (payload as Adjustments & { sharpenView?: SharpenView }).sharpenView = view.sharpenView;
  // The clipping view while Option drags a tone slider (utils/clippingView);
  // the renderer shows it instead of the warnings, which stay as they were.
  if (view.clippingView) (payload as Adjustments & { clippingView?: ClippingView }).clippingView = view.clippingView;
  // Layer solo shows one layer (or component) without changing the recipe.
  if (view.layerSolo && Array.isArray(payload.masks)) payload.masks = applyLayerSolo(payload.masks, view.layerSolo);
  // Relight's solo view shows one light without changing the recipe.
  const solo = useRelightStore.getState().solo;
  if (solo && payload.relightLights?.some((l) => l.id === solo)) {
    payload.relightLights = payload.relightLights.map((l) => (l.id === solo ? l : { ...l, enabled: false }));
  }
  return payload;
}

/**
 * Leaves out of `payload` (sent to the native side, which hydrates them from
 * its patch cache) the AI bitmaps and relight data already `sent` under
 * their ids; returns the ids it carries for the first time, to be added to
 * `sent` once the request went through.
 */
function stripSentBitmaps(payload: Adjustments, sent: Set<string>): Set<string> {
  const newlySent = new Set<string>();
  const processSubMasks = (subMasks: SubMask[]) => {
    if (!Array.isArray(subMasks)) return subMasks;
    const copy = subMasks.slice();
    referToSentMaskBitmaps(copy, sent).forEach((id) => newlySent.add(id));
    return copy;
  };

  if (Array.isArray(payload.aiPatches)) {
    payload.aiPatches = payload.aiPatches.map((p: AiPatch) => {
      let patch = p;
      if (p.id && p.patchData && !p.isLoading) {
        if (sent.has(p.id)) {
          patch = { ...p, patchData: null };
        } else {
          newlySent.add(p.id);
        }
      }
      return p.subMasks ? { ...patch, subMasks: processSubMasks(p.subMasks) } : patch;
    });
  }

  if (Array.isArray(payload.masks)) {
    payload.masks = payload.masks.map((container: MaskContainer) =>
      container.subMasks ? { ...container, subMasks: processSubMasks(container.subMasks) } : container
    );
  }
  stripSentRelightData(payload, sent).forEach((name) => newlySent.add(name));
  return newlySent;
}

let splitBeforeInFlight = false;
let splitBeforeQueued: number | null = null;

/**
 * Asks the native display for the split view's before side (the unedited
 * recipe with the edit's framing, or the snapshot compared with) at
 * `targetRes`; once it is in place, `splitBeforeShows` names the snapshot
 * it shows. One request at a time; while one runs, only the newest further
 * request is kept.
 */
export function requestSplitBefore(targetRes: number) {
  if (splitBeforeInFlight) {
    splitBeforeQueued = targetRes;
    return;
  }
  const editor = useEditorStore.getState();
  const image = editor.selectedImage;
  if (
    !editor.splitView ||
    !canRenderSource(image) ||
    useSettingsStore.getState().appSettings?.useWgpuRenderer === false ||
    isNativeCropEditing()
  ) {
    return;
  }
  const compared = beforeSnapshot()?.id ?? null;
  // A snapshot's bitmaps go once; the native side keeps them by their ids.
  const payload = withViewStates(beforeAdjustments(editor.adjustments));
  const sent = editor.patchesSentToBackend;
  const sending = stripSentBitmaps(payload, sent);
  splitBeforeInFlight = true;
  invoke<boolean>(Invokes.RenderSplitBefore, {
    path: image.path,
    jsAdjustments: payload,
    targetResolution: targetRes || null
  })
    .then((placed) => {
      if (!placed) return;
      sending.forEach((id) => sent.add(id));
      // The before of an earlier request can arrive after another snapshot
      // was chosen: the label names the one on screen.
      if (useEditorStore.getState().splitBeforeShows !== compared) {
        useEditorStore.getState().setEditor({ splitBeforeShows: compared });
      }
    })
    .catch((err) => {
      if (errorCode(err) === 'render_failed') {
        notify.error(errorMessage(err), { toastId: PREVIEW_RENDER_FAILED });
      } else if (errorCode(err) === 'device_lost') {
        notePreviewLost();
      } else {
        console.warn('Split view before failed:', err);
      }
    })
    .finally(() => {
      splitBeforeInFlight = false;
      const queued = splitBeforeQueued;
      splitBeforeQueued = null;
      if (queued !== null) requestSplitBefore(queued);
    });
}

/** Whether preview frames are the native display's crop-editing frames. */
export function isNativeCropEditing() {
  const ui = useUIStore.getState();
  const editor = useEditorStore.getState();
  return (
    ui.activeView === 'editor' &&
    ui.activePanel === Panel.Crop &&
    useSettingsStore.getState().appSettings?.useWgpuRenderer !== false &&
    editor.hasRenderedFirstFrame
  );
}
