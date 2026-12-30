import { useState, useEffect, useRef, useCallback, useMemo, useLayoutEffect, useImperativeHandle } from 'react';
import { wheelAction, listenForPinch } from '../../utils/viewerWheel';
import { onGpuRecovered } from '../../utils/gpuRecovery';
import { Crop, PercentCrop } from 'react-image-crop';
import { Loader2 } from 'lucide-react';
import clsx from 'clsx';
import { invoke } from '@tauri-apps/api/core';

import { ImageDimensions, RenderSize, useImageRenderSize } from '../../hooks/useImageRenderSize';
import { Adjustments, MaskContainer, INITIAL_ADJUSTMENTS } from '../../utils/adjustments';
import { useCropGestures } from '../../utils/cropGesture';
import {
  calculateCenteredCrop,
  getOrientedDimensions,
  isCropWithinBounds,
  calculateStraightenAngle,
  calculateAutoCropForRotation,
  keepsCropOnEntry,
  pixelCropFromPercent,
  fitCropTowards,
  moveCropInsideBounds,
  zoomCrop
} from '../../utils/cropUtils';
import { noteHandDrawnCrop } from '../../utils/cropReferenceActions';
import ImageCanvas, { type LiveMaskDefinition } from './editor/ImageCanvas';
import { CameraPreview, cameraPreviewOnScreen } from '../studio/CameraPreview';
import { Mask, SubMask } from './right/Masks';
import { Panel, TransformState, Invokes, canRenderSource } from '../ui/AppProperties';
import { useEditorStore } from '../../store/useEditorStore';
import { faceRetouchGeometry } from '../studio/StudioFaceRetouch';
import { updateAdjustments } from '../../hooks/useEditorActions';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useUIStore } from '../../store/useUIStore';
import { useLibraryStore } from '../../store/useLibraryStore';
import { useMultiViewStore } from '../../store/useMultiViewStore';
import { useAiMasking } from '../../hooks/useAiMasking';
import { useUndecidedFrame } from '../../hooks/useUndecidedFrame';
import { useMaskOverlay, type OverlayMaskDefinition } from '../../hooks/useMaskOverlay';
import { requestLiveMaskRender, withLiveMaskContainer, type LiveStroke } from '../../utils/liveMaskRender';
import { applyLayerSolo } from '../../utils/layerSolo';
import {
  drawsMaskOverlayNatively,
  maskColorOf,
  maskColorRgb,
  maskDisplayOf,
  maskOpacityOf
} from '../../utils/maskDisplay';
import { splitScreenX } from '../../utils/beforeAfter';
import { clampPointerToPhoto, interpolateZoomTransform, zoomAxisBounds } from '../../utils/zoomClamp';
import { lockedAxes, panStep } from '../../utils/panBounds';
import { isLevelsPicker } from '../../utils/targetedAdjustment';
import SplitViewOverlay, { ViewerBeforeBadge } from './editor/SplitViewOverlay';
import { anchoredAt, keepMagnification } from '../../utils/beforeAfter';
import BrowserBeforePane from './editor/BrowserBeforePane';
import { compositeWhileMoving } from '../../utils/layerWhileMoving';
import { isFullPreviewZoom, isOneToOne, snapToDevicePixel } from '../../utils/pixelSnap';
import {
  MAX_ZOOM_LEVEL,
  MIN_VIEWER_ZOOM,
  drawsSharpPixels,
  SHARP_PIXELS_FROM_ZOOM,
  zoomFrame,
  zoomToggleTarget,
  zoomTransformScale,
  SURROUNDINGS_OPACITY,
  cropModeBox,
  cropSelectionOnScreen,
  isOutsidePhoto,
  photoScreenRect,
  resolveViewerBackground,
  viewerBackgroundCss,
  viewerBackgroundRgba,
  viewerPaintsBackground
} from '../../utils/viewerDisplay';
import { useContextMenu } from '../../context/ContextMenuContext';
import { viewerBackgroundMenu } from './editor/viewerBackgroundMenu';
import { createCropSelection } from './editor/cropSelection';
import { useDevicePixelRatio, watchDevicePixelRatio } from '../../hooks/useDevicePixelRatio';

/** A CSS colour token as normalised RGBA: `#rrggbb` (the shade tokens) or `rgb(r, g, b)`. */
const parseRgb = (rgbStr: string): [number, number, number, number] => {
  const hex = rgbStr.trim().match(/^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i);
  if (hex) return [parseInt(hex[1], 16) / 255, parseInt(hex[2], 16) / 255, parseInt(hex[3], 16) / 255, 1.0];
  const match = rgbStr.match(/[\d.]+/g);
  if (match && match.length >= 3) {
    return [parseFloat(match[0]) / 255, parseFloat(match[1]) / 255, parseFloat(match[2]) / 255, 1.0];
  }
  return [0, 0, 0, 1.0];
};

const checkCropValid = (pixelCrop: Partial<Crop>, imageW: number, imageH: number, rotation: number) => {
  if (pixelCrop.x === undefined || pixelCrop.y === undefined || !pixelCrop.width || !pixelCrop.height) {
    return false;
  }

  const cx = imageW / 2;
  const cy = imageH / 2;
  const rad = (-rotation * Math.PI) / 180;
  const cos = Math.cos(rad);
  const sin = Math.sin(rad);

  const pts = [
    { x: pixelCrop.x, y: pixelCrop.y },
    { x: pixelCrop.x + pixelCrop.width, y: pixelCrop.y },
    { x: pixelCrop.x, y: pixelCrop.y + pixelCrop.height },
    { x: pixelCrop.x + pixelCrop.width, y: pixelCrop.y + pixelCrop.height }
  ];

  for (let i = 0; i < 4; i++) {
    const p = pts[i];
    const nx = cos * (p.x - cx) - sin * (p.y - cy) + cx;
    const ny = sin * (p.x - cx) + cos * (p.y - cy) + cy;
    if (nx < -1 || nx > imageW + 1 || ny < -1 || ny > imageH + 1) {
      return false;
    }
  }
  return true;
};

interface WgpuRenderState {
  useWgpuRenderer: boolean | undefined;
  isReady: boolean;
  hasRenderedFirstFrame: boolean;
  /** The previous photograph's frame stays until the next one's first frame. */
  holdingFrame: boolean;
  isCropping: boolean;
  uncroppedAdjustedPreviewUrl: string | null;
  showOriginal: boolean;
  /** Oriented size of the uncropped photo and the straighten angle (degrees),
   * for the frame the native display shows while cropping. */
  cropBox: { width: number; height: number } | null;
  cropRotation: number;
  /** The crop selection the crop tool shows (%, live during a drag), else
   * the stored crop (px of `cropBox`): where the selection is on screen. */
  crop: Crop | Adjustments['crop'];
  bgPrimary: [number, number, number, number];
  bgSecondary: [number, number, number, number];
}

/** The editor's pan/zoom controls, exposed through `transformWrapperRef`. */
export interface TransformWrapperHandle {
  zoomIn(factor: number, time?: number): void;
  zoomOut(factor: number, time?: number): void;
  resetTransform(time?: number): void;
  setTransform(x: number, y: number, scale: number, time?: number): void;
  instance: {
    wrapperComponent: HTMLDivElement | null;
    contentComponent: HTMLDivElement | null;
    readonly transformState: TransformState;
    /** Where an animated zoom or pan is going (the transform it ends at), else
     * the current one: what a frame requested now will be shown at. */
    readonly targetTransformState: TransformState;
    /** How many transforms were applied so far (each zoom, pan, reset or
     * placement, also one that leaves it where it was). */
    readonly applied: number;
  };
}

interface EditorProps {
  // The viewer only renders inside the studio workspace now. `studioMode`,
  // `onBackToLibrary` and `onImageSelect` are still passed by that call site but
  // served only the removed legacy toolbar.
  studioMode?: boolean;
  onBackToLibrary?(): void;
  onContextMenu(event: React.MouseEvent<HTMLDivElement>): void;
  onImageSelect?(path: string, event?: React.MouseEvent<HTMLElement>): void;
  transformWrapperRef: React.RefObject<TransformWrapperHandle | null>;
}

/** Whether a crop (pixels of the oriented W×H frame) is the whole frame:
 * on an uncropped photo that is no edit, so opening Crop writes nothing
 * until the frame, angle or ratio changes, as in Lightroom and Capture One
 * (UXR4M-18). */
function isWholeFrame(crop: Crop, W: number, H: number): boolean {
  return (
    Math.abs(crop.x) <= 1 && Math.abs(crop.y) <= 1 && Math.abs(crop.width - W) <= 1 && Math.abs(crop.height - H) <= 1
  );
}

/** No photograph: the zoom keeps the pointer's own point (`clampPointerToPhoto`). */
const NO_PHOTO = { offsetX: 0, offsetY: 0, width: 0, height: 0 };

export default function Editor({ onContextMenu, transformWrapperRef }: EditorProps) {
  const appSettings = useSettingsStore((s) => s.appSettings);
  const osPlatform = useSettingsStore((s) => s.osPlatform);
  const viewerBackground = resolveViewerBackground(appSettings);
  const { showContextMenu } = useContextMenu();
  const isFullScreen = useUIStore((s) => s.isFullScreen);
  const surroundingsBrightness = useUIStore((s) => 1 - SURROUNDINGS_OPACITY[s.surroundings]);
  const activePanel = useUIStore((s) => s.activePanel);
  const isInstantTransition = useUIStore((s) => s.isInstantTransition);
  const isLoading = useLibraryStore((s) => s.isViewLoading);
  const selectedImage = useEditorStore((s) => s.selectedImage);
  const adjustments = useEditorStore((s) => s.adjustments);
  const layerSolo = useEditorStore((s) => s.layerSolo);
  const finalPreviewUrl = useEditorStore((s) => s.finalPreview?.url ?? null);
  const uncroppedAdjustedPreviewUrl = useEditorStore((s) => s.uncroppedAdjustedPreviewUrl);
  const interactivePatch = useEditorStore((s) => s.interactivePatch);
  const showOriginal = useEditorStore((s) => s.showOriginal);
  const splitView = useEditorStore((s) => s.splitView);
  const splitOrientation = useEditorStore((s) => s.splitOrientation);
  const isSliderDragging = useEditorStore((s) => s.isSliderDragging);
  const targetZoom = useEditorStore((s) => s.zoom);
  const zoomRequests = useEditorStore((s) => s.zoomRequests);
  const originalSize = useEditorStore((s) => s.originalSize);
  const isRotationActive = useEditorStore((s) => s.isRotationActive);
  const overlayMode = useEditorStore((s) => s.overlayMode);
  const overlayRotation = useEditorStore((s) => s.overlayRotation);
  const isStraightenActive = useEditorStore((s) => s.isStraightenActive);
  // The colour editor's and the film base picker use the white balance
  // picker's click path.
  const isWbPickerActive = useEditorStore(
    (s) => s.isWbPickerActive || s.colorPickerTarget !== null || s.filmBasePicking
  );
  const tatTarget = useEditorStore((s) => s.tatTarget);
  // Spot removal places and drags spots with the primary button.
  const isSpotToolActive = useEditorStore((s) => s.isSpotToolActive);
  const isFaceProtectPainting = useEditorStore((s) => s.faceProtect.painting);
  const liveRotation = useEditorStore((s) => s.liveRotation);
  const holdingNativeFrame = useEditorStore((s) => s.holdingNativeFrame);
  const brushSettings = useEditorStore((s) => s.brushSettings);
  const activeMaskContainerId = useEditorStore((s) => s.activeMaskContainerId);
  const activeMaskId = useEditorStore((s) => s.activeMaskId);
  const lumaPickerLayer = useEditorStore((s) => s.lumaPickerLayer);
  const shapeDrawTarget = useEditorStore((s) => s.shapeDrawTarget);
  const isMaskControlHovered = useEditorStore((s) => s.isMaskControlHovered);
  const hasRenderedFirstFrame = useEditorStore((s) => s.hasRenderedFirstFrame);

  const setEditor = useEditorStore((s) => s.setEditor);
  // Canvas edits (crop, straighten, drawn masks, guides) share the store's
  // history scheduling, so undo, redo and photo switches settle them too.
  const setAdjustments = updateAdjustments;

  const { handleGenerateAiMask } = useAiMasking();
  useUndecidedFrame();

  // The frame the crop tool shows: a store of its own, so that a drag step
  // re-renders only the frame, not the editor (editor/cropSelection.ts).
  const [cropSelection] = useState(createCropSelection);
  const setCrop = useCallback((next: Crop | null) => cropSelection.setState({ crop: next }), [cropSelection]);
  const prevCropParams = useRef<{ rotation: number; aspectRatio: number | null; orientationSteps: number } | null>(
    null
  );
  // The photograph the crop tool last worked on.
  const prevCropPath = useRef<string | null>(null);
  const lastValidCropRef = useRef<PercentCrop | null>(null);
  const cropResizeStartRef = useRef<PercentCrop | null>(null);

  const [isMaskHovered, setIsMaskHovered] = useState(false);
  const [isMaskTouchInteracting, setIsMaskTouchInteracting] = useState(false);
  const [isLoaderVisible, setIsLoaderVisible] = useState(false);
  const { maskOverlayUrl, requestMaskOverlay } = useMaskOverlay();
  const [transformState, setTransformState] = useState<TransformState>({ scale: 1, positionX: 0, positionY: 0 });

  const [isShiftPressed, setIsShiftPressed] = useState(false);
  const [straightenDragLine, setStraightenDragLine] = useState<{
    start: { x: number; y: number };
    end: { x: number; y: number };
  } | null>(null);
  const straightenDragStartRef = useRef<{ x: number; y: number } | null>(null);
  const straightenGesture = useCropGestures();
  const straightenDragCurrentRef = useRef<{ x: number; y: number } | null>(null);
  const isStraightenDraggingRef = useRef(false);

  const imageContainerRef = useRef<HTMLDivElement>(null);
  /** Side by side: the before pane left of the viewer (the after pane). */
  const beforePaneRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  // Linux: the photograph's frames, drawn beside the zoomed viewer with the
  // same transform (ImageCanvas `photoHost`).
  const photoPaneRef = useRef<HTMLDivElement | null>(null);
  const [photoPane, setPhotoPane] = useState<HTMLDivElement | null>(null);
  const registerPhotoPane = useCallback((element: HTMLDivElement | null) => {
    photoPaneRef.current = element;
    setPhotoPane(element);
  }, []);
  /** The viewer shows browser frames (Linux), not the native display. */
  const browserFramesRef = useRef(false);
  const transformStateRef = useRef<TransformState>(transformState);
  const appliedRef = useRef(0);
  const lastReportedZoomRef = useRef<number | null>(null);
  const prevZoomRequestsRef = useRef(zoomRequests);
  const [isPanningState, setIsPanningState] = useState(false);
  const isClickAnimating = useRef(false);
  const clickAnimationTime = 250;
  const zoomDebounceTimeoutRef = useRef<number | null>(null);
  const mouseDownPos = useRef<{ x: number; y: number } | null>(null);
  const focalPointRef = useRef({ x: 0.5, y: 0.5 });
  const isTransitioningRef = useRef(false);
  const animationFrameId = useRef<number | null>(null);
  /** The transform the animation under way ends at; null when none runs. */
  const animationTargetRef = useRef<TransformState | null>(null);
  const physicsFrameId = useRef<number | null>(null);
  const activePointers = useRef<Map<number, { x: number; y: number }>>(new Map());
  const lastPanPos = useRef<{ x: number; y: number } | null>(null);
  const lastPinch = useRef<{ dist: number; midX: number; midY: number } | null>(null);
  const panVelocityHistory = useRef<{ x: number; y: number; t: number }[]>([]);
  const isMiddleMousePanning = useRef(false);
  const wasPanningDisabledOnDown = useRef(false);
  const maskHitTestRef = useRef<((clientX: number, clientY: number) => boolean) | null>(null);

  const prevRenderState = useRef({
    containerLeft: 0,
    containerTop: 0,
    offsetX: 0,
    offsetY: 0,
    width: 0
  });
  const transitionAnchorRef = useRef<{
    active: boolean;
    screenImageLeft: number;
    screenImageTop: number;
    physicalImageWidth: number;
  } | null>(null);
  const wgpuSyncRef = useRef<number | null>(null);
  const syncWgpuNowRef = useRef<() => void>(() => {});
  /** The zoom animation the native display draws by itself (macOS), at the
   * screen's own refresh: the placement it ends at goes out once (`sent`) and
   * no placement in between, which would stop it. */
  const nativeZoomRef = useRef<{ target: TransformState; startTime: number; duration: number; sent: boolean } | null>(
    null
  );
  const nativeZoomSupportedRef = useRef(false);
  const lastWgpuTransformRef = useRef<string | null>(null);
  const lastCropSelectionRef = useRef<string | null>(null);

  const [isCtrlPressed, setIsCtrlPressed] = useState(false);
  const isCtrlPressedRef = useRef(false);

  const isCropPanningRef = useRef(false);
  const cropPanStartRef = useRef<{ x: number; y: number } | null>(null);
  const cropPanStartCropRef = useRef<Crop | null>(null);
  const cropPanLastRef = useRef<Crop | null>(null);
  const cropWheelTimeoutRef = useRef<number | null>(null);
  const lastCtrlClickTimeRef = useRef<number>(0);

  const getEffectiveCrop = useCallback(() => {
    if (!selectedImage) return null;
    const orientationSteps = adjustments.orientationSteps || 0;
    const { width: W, height: H } = getOrientedDimensions(selectedImage.width, selectedImage.height, orientationSteps);
    const rotation = liveRotation !== null && liveRotation !== undefined ? liveRotation : adjustments.rotation || 0;
    return (
      adjustments.crop ??
      calculateCenteredCrop(
        selectedImage.width,
        selectedImage.height,
        orientationSteps,
        adjustments.aspectRatio || W / H,
        rotation
      ) ?? { unit: 'px', x: 0, y: 0, width: W, height: H }
    );
  }, [
    selectedImage,
    adjustments.crop,
    adjustments.orientationSteps,
    adjustments.aspectRatio,
    adjustments.rotation,
    liveRotation
  ]);

  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Shift') {
        setIsShiftPressed(true);
      }
      if (e.key === 'Control' || e.key === 'Meta') {
        setIsCtrlPressed(true);
        isCtrlPressedRef.current = true;
      }
    };
    const handleKeyUp = (e: KeyboardEvent) => {
      if (e.key === 'Shift') {
        setIsShiftPressed(false);
      }
      if (e.key === 'Control' || e.key === 'Meta') {
        setIsCtrlPressed(false);
        isCtrlPressedRef.current = false;
      }
    };
    const handleBlur = () => {
      setIsShiftPressed(false);
      setIsCtrlPressed(false);
      isCtrlPressedRef.current = false;

      if (isCropPanningRef.current) {
        isCropPanningRef.current = false;
        setEditor({ isSliderDragging: false });
      }
    };

    window.addEventListener('keydown', handleKeyDown);
    window.addEventListener('keyup', handleKeyUp);
    window.addEventListener('blur', handleBlur);
    return () => {
      window.removeEventListener('keydown', handleKeyDown);
      window.removeEventListener('keyup', handleKeyUp);
      window.removeEventListener('blur', handleBlur);
    };
  }, [setEditor]);

  useEffect(() => {
    const clearCropResizeStart = () => {
      cropResizeStartRef.current = null;
    };

    window.addEventListener('pointerup', clearCropResizeStart);
    window.addEventListener('pointercancel', clearCropResizeStart);
    return () => {
      window.removeEventListener('pointerup', clearCropResizeStart);
      window.removeEventListener('pointercancel', clearCropResizeStart);
    };
  }, []);

  const handleDisplaySizeChange = useCallback(
    (size: RenderSize, fitScale: number) => {
      setEditor({
        displaySize: { width: size.width, height: size.height },
        browserFullZoom: isFullPreviewZoom(size.scale, fitScale, window.devicePixelRatio || 1)
      });
      if (size.scale) {
        const baseWidth = size.width / size.scale;
        const baseHeight = size.height / size.scale;
        const newSize = {
          width: baseWidth,
          height: baseHeight,
          offsetX: size.offsetX || 0,
          offsetY: size.offsetY || 0,
          containerWidth: size.containerWidth || 0,
          containerHeight: size.containerHeight || 0,
          margin: size.margin ?? 0
        };
        setEditor({ baseRenderSize: newSize });
      }
    },
    [setEditor]
  );

  const handleZoomed = useCallback(
    (state: TransformState) => {
      lastReportedZoomRef.current = state.scale;
      setEditor((editor) => ({ zoom: state.scale, viewSettled: editor.viewSettled + 1 }));
    },
    [setEditor]
  );

  const handleStraighten = useCallback(
    (angleCorrection: number) => {
      setAdjustments((prev: Adjustments) => {
        const newRotation = (prev.rotation || 0) + angleCorrection;
        const newCrop =
          selectedImage?.width && selectedImage?.height
            ? calculateAutoCropForRotation(
                selectedImage.width,
                selectedImage.height,
                prev.orientationSteps || 0,
                prev.aspectRatio,
                newRotation,
                prev.crop,
                angleCorrection
              )
            : prev.crop;

        return {
          ...prev,
          rotation: newRotation,
          crop: newCrop
        };
      });
      setEditor({ isStraightenActive: false });
    },
    [selectedImage, setAdjustments, setEditor]
  );

  const updateSubMaskLocal = useCallback(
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

  // One white balance pick ends the picker (Lightroom's default); Shift-click
  // keeps it on for another try, Esc ends it any time. Colour range samples
  // keep their picker (`keep` true).
  const handleWbPicked = useCallback((keep = true) => {
    if (!keep) useEditorStore.getState().setEditor({ isWbPickerActive: false });
  }, []);

  const isCropping = activePanel === Panel.Crop;
  const isMasking = activePanel === Panel.Masks;

  const croppedDimensions = useMemo<ImageDimensions | null>(() => {
    if (!selectedImage?.width || !selectedImage?.height) {
      return null;
    }
    if (adjustments.crop) {
      return { width: adjustments.crop.width, height: adjustments.crop.height } as ImageDimensions;
    }
    if (selectedImage) {
      const orientationSteps = adjustments.orientationSteps || 0;
      const isSwapped = orientationSteps === 1 || orientationSteps === 3;
      const width = isSwapped ? selectedImage.height : selectedImage.width;
      const height = isSwapped ? selectedImage.width : selectedImage.height;
      return { width, height } as ImageDimensions;
    }
    return null;
  }, [selectedImage, adjustments.crop, adjustments.orientationSteps]);

  // In the multi view the proof margin goes around the whole grid
  // (MultiViewStage), not around the primary inside its cell.
  const multiViewActive = useMultiViewStore((s) => s.active);
  const proofMarginEnabled = (appSettings?.viewerProofMargin ?? false) && !multiViewActive;
  const proofMarginPercent = appSettings?.viewerProofMarginPercent ?? undefined;
  const proofMargin = useMemo(
    () => ({ enabled: proofMarginEnabled, percent: proofMarginPercent }),
    [proofMarginEnabled, proofMarginPercent]
  );
  const imageRenderSize = useImageRenderSize(imageContainerRef, croppedDimensions, proofMargin);
  const imageRenderSizeRef = useRef(imageRenderSize);
  const zoomDpr = useDevicePixelRatio();
  const zoomFitScale = useMemo(() => {
    const { image, fitted } = zoomFrame(originalSize, adjustments, imageRenderSize, isCropping);
    return image.width > 0 ? fitted.width / image.width : 0;
  }, [originalSize, adjustments, imageRenderSize, isCropping]);
  const zoomVisible = Boolean(selectedImage && zoomFitScale > 0);
  useLayoutEffect(() => {
    setEditor({
      viewerZoom: zoomVisible ? { scale: transformState.scale, fitScale: zoomFitScale, dpr: zoomDpr } : null
    });
  }, [setEditor, zoomVisible, transformState.scale, zoomFitScale, zoomDpr]);
  useLayoutEffect(() => () => setEditor({ viewerZoom: null }), [setEditor]);

  // The rectangle the viewer shows the photograph in, in the viewer's CSS px:
  // the fitted crop, or in the crop tool the whole turned frame in its own box
  // (`zoomFrame`, centred). Empty before a photograph is laid out.
  const photoRect = useMemo(() => {
    if (!isCropping || !originalSize || !(imageRenderSize.width > 0)) return imageRenderSize;
    const { fitted } = zoomFrame(originalSize, adjustments, imageRenderSize, true);
    if (!(fitted.width > 0 && fitted.height > 0)) return NO_PHOTO;
    return {
      offsetX: (imageRenderSize.containerWidth - fitted.width) / 2,
      offsetY: (imageRenderSize.containerHeight - fitted.height) / 2,
      width: fitted.width,
      height: fitted.height
    };
  }, [isCropping, originalSize, adjustments, imageRenderSize]);
  const photoRectRef = useRef(photoRect);
  photoRectRef.current = photoRect;
  // The fit before the before pane opened or closed (side by side), until
  // the viewer's new size arrives.
  const paneChangeRef = useRef<RenderSize | null>(null);
  const sideBySideLayout =
    useEditorStore((s) => s.splitView && s.splitOrientation === 'side-by-side') &&
    !isCropping &&
    canRenderSource(selectedImage);
  useLayoutEffect(() => {
    paneChangeRef.current = imageRenderSizeRef.current;
  }, [sideBySideLayout]);
  // Opening or closing the before pane halves or doubles the viewer: keep the
  // magnification and the point of the photograph at the viewer's centre, so
  // 100 % stays 100 % on the same detail (zoom is relative to the fit).
  useLayoutEffect(() => {
    const old = paneChangeRef.current;
    // The viewer's size is what changes (a portrait fitted by height keeps
    // its width and moves sideways).
    if (
      !old ||
      (imageRenderSize.containerWidth === old.containerWidth && imageRenderSize.containerHeight === old.containerHeight)
    )
      return;
    paneChangeRef.current = null;
    const { scale, positionX, positionY } = transformStateRef.current;
    if (!(old.width > 0) || !(old.height > 0) || !(imageRenderSize.width > 0) || scale <= 1.01) return;
    const a = ((old.containerWidth / 2 - positionX) / scale - old.offsetX) / old.width;
    const b = ((old.containerHeight / 2 - positionY) / scale - old.offsetY) / old.height;
    // The zoom limits of the new fit (the passive effect sets them later).
    maxScaleRef.current = transformConfig.maxScale;
    minScaleRef.current = transformConfig.minScale;
    const wanted = keepMagnification(old, imageRenderSize, scale, a, b).scale;
    const nextScale = Math.max(minScaleRef.current, Math.min(maxScaleRef.current, wanted));
    const next = anchoredAt(imageRenderSize, nextScale, a, b);
    const bounded = clampToBounds(next.x, next.y, next.scale);
    applyTransform(bounded.x, bounded.y, bounded.scale);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only a new fit after a pane change acts
  }, [imageRenderSize]);
  // A new rectangle (the window resized, a crop or a turn changed it, the
  // crop tool opened or closed) moves the photograph's bounds: the view in place is held to
  // them again, so no canvas stays beside a photograph that can still cover
  // the viewer (ZOOM1). Not while an animation is under way (it ends inside).
  useLayoutEffect(() => {
    const container = imageContainerRef.current;
    if (!container || !container.clientWidth || !container.clientHeight || animationTargetRef.current) return;
    const { scale, positionX, positionY } = transformStateRef.current;
    const bounded = clampToBounds(positionX, positionY, scale);
    if (Math.abs(bounded.x - positionX) > 0.5 || Math.abs(bounded.y - positionY) > 0.5) {
      applyTransform(bounded.x, bounded.y, bounded.scale);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only an actual rectangle change acts
  }, [photoRect.offsetX, photoRect.offsetY, photoRect.width, photoRect.height]);
  imageRenderSizeRef.current = imageRenderSize;
  /** Tells the preview the size the photograph is shown at with `scale`. */
  const reportDisplaySize = useCallback(
    (scale: number) => {
      const size = imageRenderSizeRef.current;
      if (size.width <= 0) return;
      handleDisplaySizeChange(
        {
          width: size.width * scale,
          height: size.height * scale,
          scale,
          offsetX: size.offsetX,
          offsetY: size.offsetY,
          containerWidth: imageContainerRef.current?.clientWidth || 0,
          containerHeight: imageContainerRef.current?.clientHeight || 0,
          margin: size.margin ?? 0
        },
        size.scale
      );
    },
    [handleDisplaySizeChange]
  );

  const transformConfig = useMemo(() => {
    // Never smaller than fit (with the proof margin when it is on), but for
    // a zoom menu level below it (handleZoomChange): gestures from there
    // zoom in, never further out.
    const minScale = targetZoom > 0 && targetZoom < MIN_VIEWER_ZOOM ? targetZoom : MIN_VIEWER_ZOOM;
    if (!selectedImage || !imageRenderSize.scale || !originalSize) {
      return { minScale, maxScale: 20, pixelatedScale: 20 };
    }

    // The transform's scale at 100 %, for what the viewer fits: the crop, or
    // in the crop tool the whole frame in its box (as handleZoomChange).
    const scaleFor100Percent = 1 / (zoomFitScale || imageRenderSize.scale);

    // Up to the zoom menu's 1600 %; from 200 % (two device px per
    // photograph px) the pixels are drawn sharp (nearest), but never at fit
    // (`drawsSharpPixels`).
    return {
      minScale,
      maxScale: Math.max(20, (MAX_ZOOM_LEVEL / zoomDpr) * scaleFor100Percent),
      pixelatedScale: (SHARP_PIXELS_FROM_ZOOM / zoomDpr) * scaleFor100Percent
    };
  }, [selectedImage, imageRenderSize.scale, originalSize, targetZoom, zoomDpr, zoomFitScale]);

  const minScaleRef = useRef(transformConfig.minScale);
  const maxScaleRef = useRef(transformConfig.maxScale);
  const pixelatedScaleRef = useRef(transformConfig.pixelatedScale);
  pixelatedScaleRef.current = transformConfig.pixelatedScale;

  useEffect(() => {
    minScaleRef.current = transformConfig.minScale;
    maxScaleRef.current = transformConfig.maxScale;
  }, [transformConfig.minScale, transformConfig.maxScale]);

  const getTransformBounds = useCallback((scale: number) => {
    const container = imageContainerRef.current;
    if (!container) return { minX: 0, maxX: 0, minY: 0, maxY: 0 };

    const cw = container.clientWidth;
    const ch = container.clientHeight;
    // The view is bounded by the photograph's displayed rectangle after the
    // crop, not by the viewer around it (ZOOM1): the photograph's edge never
    // moves past the viewer's edge more than the viewer requires, so no empty
    // canvas shows beside a zoomed photograph. On an axis where the zoomed
    // photograph is smaller than the viewer it stays centred. (The fit centres
    // the photograph, so this equals the viewer's centring there.) Before a
    // photograph is laid out the viewer's own box bounds the view.
    const photo = photoRectRef.current;
    const hasPhoto = photo.width > 0 && photo.height > 0;
    const [photoX, photoW, photoY, photoH] = hasPhoto
      ? [photo.offsetX, photo.width, photo.offsetY, photo.height]
      : [0, cw, 0, ch];
    const axis = (viewer: number, offset: number, size: number) => {
      const scaled = size * scale;
      // Photograph left edge on screen: position + scale * offset.
      if (scaled <= viewer) {
        const centred = (viewer - scaled) / 2 - scale * offset;
        return { min: centred, max: centred };
      }
      return { min: viewer - scale * (offset + size), max: 0 - scale * offset };
    };
    const x = axis(cw, photoX, photoW);
    const y = axis(ch, photoY, photoH);

    return { minX: x.min, maxX: x.max, minY: y.min, maxY: y.max };
  }, []);

  const clampToBounds = useCallback(
    (x: number, y: number, scale: number) => {
      const safeScale = Math.min(
        Math.max(Number.isFinite(scale) ? scale : 1, minScaleRef.current),
        maxScaleRef.current
      );

      const bounds = getTransformBounds(safeScale);

      const safeX = Number.isFinite(x) ? x : 0;
      const safeY = Number.isFinite(y) ? y : 0;

      const newX = Math.min(Math.max(safeX, bounds.minX), bounds.maxX);
      const newY = Math.min(Math.max(safeY, bounds.minY), bounds.maxY);

      return { x: newX, y: newY, scale: safeScale };
    },
    [getTransformBounds]
  );

  const clampZoomToBounds = useCallback(
    (x: number, y: number, scale: number, insideX: boolean, insideY: boolean) => {
      const safeScale = Math.min(
        Math.max(Number.isFinite(scale) ? scale : 1, minScaleRef.current),
        maxScaleRef.current
      );
      const container = imageContainerRef.current;
      const panBounds = getTransformBounds(safeScale);
      const photo = photoRectRef.current;
      const hasPhoto = !!container && photo.width > 0 && photo.height > 0;
      const boundsX =
        insideX && hasPhoto
          ? zoomAxisBounds(container.clientWidth, photo.offsetX, photo.width, safeScale)
          : { min: panBounds.minX, max: panBounds.maxX };
      const boundsY =
        insideY && hasPhoto
          ? zoomAxisBounds(container.clientHeight, photo.offsetY, photo.height, safeScale)
          : { min: panBounds.minY, max: panBounds.maxY };

      const safeX = Number.isFinite(x) ? x : 0;
      const safeY = Number.isFinite(y) ? y : 0;
      return {
        x: Math.min(Math.max(safeX, boundsX.min), boundsX.max),
        y: Math.min(Math.max(safeY, boundsY.min), boundsY.max),
        scale: safeScale
      };
    },
    [getTransformBounds]
  );

  /** The transform as drawn: with browser frames at 100 % the pan moved by
   * at most half a device pixel so the frame's pixels land on whole device
   * pixels (utils/pixelSnap.ts). The pan itself stays unrounded, so small
   * trackpad moves still add up. */
  const shownTransform = useCallback(
    (t: TransformState): TransformState => {
      const fit = imageRenderSizeRef.current;
      const dpr = window.devicePixelRatio || 1;
      if (!browserFramesRef.current || !isOneToOne(t.scale, fit.scale, dpr)) return t;
      const bounds = getTransformBounds(t.scale);
      return {
        scale: t.scale,
        positionX: snapToDevicePixel(t.positionX, t.scale, fit.offsetX, dpr, bounds.minX, bounds.maxX),
        positionY: snapToDevicePixel(t.positionY, t.scale, fit.offsetY, dpr, bounds.minY, bounds.maxY)
      };
    },
    [getTransformBounds]
  );

  const applyTransform = useCallback(
    (x: number, y: number, scale: number, animating = false) => {
      // Any other transform (a wheel, a pan, a reset) ends the animation.
      if (!animating) {
        animationTargetRef.current = null;
        nativeZoomRef.current = null;
      }
      appliedRef.current += 1;
      transformStateRef.current = { positionX: x, positionY: y, scale };
      setTransformState({ scale, positionX: x, positionY: y });

      if (contentRef.current) {
        const shown = shownTransform({ positionX: x, positionY: y, scale });
        const transform = `translate(${shown.positionX}px, ${shown.positionY}px) scale(${scale})`;
        contentRef.current.style.transform = transform;
        // Browser frames (Linux): composited only while moving, so at rest
        // WebKit paints the frame at the zoom, not a magnified raster.
        if (browserFramesRef.current) compositeWhileMoving(contentRef.current);
        const photo = photoPaneRef.current;
        if (photo) {
          photo.style.transform = transform;
          if (browserFramesRef.current) compositeWhileMoving(photo);
        }
      }
      // Dispatch the native display placement in the same frame as the DOM
      // transform instead of waiting for a React commit and a second rAF.
      syncWgpuNowRef.current();

      if (!isTransitioningRef.current) {
        if (scale > 1.01) {
          const container = imageContainerRef.current;
          if (container) {
            const cw = container.offsetWidth;
            const ch = container.offsetHeight;
            focalPointRef.current = {
              x: (cw / 2 - x) / (cw * scale),
              y: (ch / 2 - y) / (ch * scale)
            };
          }
        } else {
          focalPointRef.current = { x: 0.5, y: 0.5 };
        }
      }

      if (zoomDebounceTimeoutRef.current) clearTimeout(zoomDebounceTimeoutRef.current);
      zoomDebounceTimeoutRef.current = window.setTimeout(() => {
        handleZoomed({ scale, positionX: x, positionY: y });
      }, 100);
    },
    [handleZoomed, shownTransform]
  );

  /** Stops the animation under way, if any, and forgets where it went. */
  const cancelAnimation = useCallback(() => {
    if (animationFrameId.current) cancelAnimationFrame(animationFrameId.current);
    animationFrameId.current = null;
    animationTargetRef.current = null;
    // Stopped on the way (a press on the photograph): the display stops
    // where the viewer did. A new animation or transform replaces it at once.
    if (nativeZoomRef.current) {
      nativeZoomRef.current = null;
      syncWgpuRef.current();
    }
  }, []);

  const animateTransform = useCallback(
    (
      targetX: number,
      targetY: number,
      targetScale: number,
      duration: number,
      anchoredBounds?: { x: boolean; y: boolean }
    ) => {
      if (physicsFrameId.current) cancelAnimationFrame(physicsFrameId.current);
      cancelAnimation();

      const start: TransformState = { ...transformStateRef.current };
      const boundedTarget = anchoredBounds
        ? clampZoomToBounds(targetX, targetY, targetScale, anchoredBounds.x, anchoredBounds.y)
        : clampToBounds(targetX, targetY, targetScale);
      const target = { positionX: boundedTarget.x, positionY: boundedTarget.y, scale: boundedTarget.scale };
      animationTargetRef.current = target;
      // The frame for the zoom it ends at is developed during the animation
      // instead of after it has settled (about 0.35 s later: the animation,
      // the display size's settle and the request's debounce).
      reportDisplaySize(boundedTarget.scale);

      const startTime = performance.now();
      if (nativeZoomSupportedRef.current) {
        nativeZoomRef.current = { target, startTime, duration, sent: false };
        syncWgpuNowRef.current();
      }

      const step = (currentTime: number) => {
        const elapsed = currentTime - startTime;
        const progress = Math.min(elapsed / duration, 1);
        const easeProgress = 1 - Math.pow(1 - progress, 3);

        // An animation another transform replaced draws nothing more.
        if (animationTargetRef.current !== target) return;
        const frame = interpolateZoomTransform(start, target, easeProgress);
        applyTransform(frame.positionX, frame.positionY, frame.scale, progress < 1);

        if (progress < 1) {
          animationFrameId.current = requestAnimationFrame(step);
        }
      };

      animationFrameId.current = requestAnimationFrame(step);
    },
    [applyTransform, cancelAnimation, clampToBounds, clampZoomToBounds, reportDisplaySize]
  );

  const startPhysicsLoop = useCallback(
    (initialVx: number, initialVy: number) => {
      if (physicsFrameId.current) cancelAnimationFrame(physicsFrameId.current);
      cancelAnimation();

      let vx = initialVx;
      let vy = initialVy;
      let lastTime = performance.now();

      const step = (time: number) => {
        const dt = Math.min(time - lastTime, 32);
        lastTime = time;

        let { positionX: x, positionY: y } = transformStateRef.current;
        const { scale } = transformStateRef.current;
        const bounds = getTransformBounds(scale);
        const locked = lockedAxes(bounds);

        if (locked.x) {
          vx = 0;
          x = Math.min(bounds.maxX, Math.max(bounds.minX, x));
        } else {
          x += vx * dt;
          if (x >= bounds.maxX) {
            x = bounds.maxX;
            vx = 0;
          } else if (x <= bounds.minX) {
            x = bounds.minX;
            vx = 0;
          }
        }

        if (locked.y) {
          vy = 0;
          y = Math.min(bounds.maxY, Math.max(bounds.minY, y));
        } else {
          y += vy * dt;
          if (y >= bounds.maxY) {
            y = bounds.maxY;
            vy = 0;
          } else if (y <= bounds.minY) {
            y = bounds.minY;
            vy = 0;
          }
        }

        const decay = Math.pow(0.994, dt);
        vx *= decay;
        vy *= decay;

        applyTransform(x, y, scale);

        if (Math.hypot(vx, vy) < 0.02) return;

        physicsFrameId.current = requestAnimationFrame(step);
      };
      physicsFrameId.current = requestAnimationFrame(step);
    },
    [applyTransform, cancelAnimation, getTransformBounds]
  );

  const zoomToCenter = useCallback(
    (newScale: number, duration: number) => {
      const container = imageContainerRef.current;
      if (!container) return;
      const cw = container.clientWidth;
      const ch = container.clientHeight;
      const centerX = cw / 2;
      const centerY = ch / 2;

      const ratio = newScale / transformStateRef.current.scale;
      const newX = centerX - (centerX - transformStateRef.current.positionX) * ratio;
      const newY = centerY - (centerY - transformStateRef.current.positionY) * ratio;

      if (duration > 0) {
        animateTransform(newX, newY, newScale, duration, { x: true, y: true });
      } else {
        const bounded = clampZoomToBounds(newX, newY, newScale, true, true);
        applyTransform(bounded.x, bounded.y, bounded.scale);
      }
    },
    [animateTransform, applyTransform, clampZoomToBounds]
  );

  useImperativeHandle(
    transformWrapperRef,
    () => ({
      zoomIn: (factor: number, time?: number) => {
        zoomToCenter(transformStateRef.current.scale * Math.exp(factor), time || 0);
      },
      zoomOut: (factor: number, time?: number) => {
        zoomToCenter(transformStateRef.current.scale * Math.exp(-factor), time || 0);
      },
      resetTransform: (time?: number) => {
        if (time) animateTransform(0, 0, 1, time);
        else applyTransform(0, 0, 1);
      },
      setTransform: (x: number, y: number, scale: number, time?: number) => {
        if (time && time > 0) animateTransform(x, y, scale, time);
        else {
          const bounded = clampToBounds(x, y, scale);
          applyTransform(bounded.x, bounded.y, bounded.scale);
        }
      },
      instance: {
        wrapperComponent: imageContainerRef.current,
        contentComponent: contentRef.current,
        get transformState() {
          return transformStateRef.current;
        },
        get targetTransformState() {
          return animationTargetRef.current ?? transformStateRef.current;
        },
        get applied() {
          return appliedRef.current;
        }
      }
    }),
    [animateTransform, applyTransform, clampToBounds, zoomToCenter]
  );

  useEffect(() => {
    const requested = zoomRequests !== prevZoomRequestsRef.current;
    prevZoomRequestsRef.current = zoomRequests;
    if (!requested && lastReportedZoomRef.current === targetZoom) return;
    lastReportedZoomRef.current = null;

    if (!transformWrapperRef.current || !targetZoom || targetZoom <= 0) return;

    const currentScale = transformStateRef.current.scale || 1;
    const isFit = Math.abs(targetZoom - 1) < 0.001;
    if (
      Math.abs(currentScale - targetZoom) < 0.001 &&
      (!isFit ||
        (Math.abs(transformStateRef.current.positionX) < 0.5 && Math.abs(transformStateRef.current.positionY) < 0.5))
    ) {
      return;
    }

    const animationTime = 200;
    if (isFit) {
      transformWrapperRef.current.resetTransform(animationTime);
    } else if (targetZoom > currentScale) {
      transformWrapperRef.current.zoomIn(Math.log(targetZoom / currentScale), animationTime);
    } else {
      transformWrapperRef.current.zoomOut(Math.log(currentScale / targetZoom), animationTime);
    }
  }, [targetZoom, zoomRequests, transformWrapperRef]);

  const activeSubMask = useMemo(() => {
    if (isMasking && activeMaskId) {
      const container = adjustments.masks.find((c: MaskContainer) =>
        c.subMasks.some((sm: SubMask) => sm.id === activeMaskId)
      );
      return container?.subMasks.find((sm) => sm.id === activeMaskId);
    }
    return null;
  }, [adjustments.masks, activeMaskId, isMasking]);

  const isBrushActive = useMemo(() => {
    return isMasking && (activeSubMask?.type === Mask.Brush || activeSubMask?.type === Mask.Flow);
  }, [isMasking, activeSubMask?.type]);

  const isPanningDisabled =
    tatTarget !== null ||
    isMaskHovered ||
    isMaskTouchInteracting ||
    isCropping ||
    (isMasking &&
      (activeSubMask?.type === Mask.Brush ||
        activeSubMask?.type === Mask.Flow ||
        activeSubMask?.type === Mask.AiSubject ||
        activeSubMask?.type === Mask.Color ||
        activeSubMask?.type === Mask.Luminance ||
        (!!activeSubMask && activeSubMask.id === shapeDrawTarget))) ||
    // The luma range eyedropper takes clicks and (Shift+) drags as samples.
    (isMasking && lumaPickerLayer !== null && lumaPickerLayer === activeMaskContainerId) ||
    isWbPickerActive ||
    isSpotToolActive ||
    (isFaceProtectPainting &&
      !isMasking &&
      !showOriginal &&
      adjustments.faceRetouch?.geometry === JSON.stringify(faceRetouchGeometry(adjustments)));

  /** Zooms the viewer by `factor` about a point in container pixels. */
  const zoomAboutRef = useRef((_factor: number, _x: number, _y: number) => {});
  zoomAboutRef.current = (factor, mouseX, mouseY) => {
    const { scale, positionX, positionY } = transformStateRef.current;
    const newScale = Math.max(minScaleRef.current, Math.min(maxScaleRef.current, scale * factor));
    // The zoom follows the point nearest to the pointer inside the
    // photograph, never the empty canvas beside it (ZOOM1): a wheel, pinch or
    // click over the letterbox keeps the photograph's edge under the pointer.
    const rawX = (mouseX - positionX) / scale;
    const rawY = (mouseY - positionY) / scale;
    const base = clampPointerToPhoto(mouseX, mouseY, { positionX, positionY, scale }, photoRectRef.current);
    const insideX = Math.abs(base.x - rawX) < 1e-6;
    const insideY = Math.abs(base.y - rawY) < 1e-6;
    const newX = mouseX - base.x * newScale;
    const newY = mouseY - base.y * newScale;
    const bounded = clampZoomToBounds(newX, newY, newScale, insideX, insideY);
    applyTransform(bounded.x, bounded.y, bounded.scale);
  };

  const hasPhoto = !!selectedImage;
  // A trackpad pinch on macOS: WebKit sends gesture events, no wheel.
  useEffect(() => {
    const container = imageContainerRef.current;
    if (!container) return;
    let pointer: { x: number; y: number } | null = null;
    const onMove = (e: PointerEvent) => {
      pointer = { x: e.clientX, y: e.clientY };
    };
    container.addEventListener('pointermove', onMove);
    const stop = listenForPinch(
      container,
      (factor, clientX, clientY) => {
        if (cameraPreviewOnScreen(useEditorStore.getState())) return;
        cancelAnimation();
        if (physicsFrameId.current) cancelAnimationFrame(physicsFrameId.current);
        const rect = container.getBoundingClientRect();
        zoomAboutRef.current(factor, clientX - rect.left, clientY - rect.top);
      },
      () => pointer
    );
    return () => {
      stop();
      container.removeEventListener('pointermove', onMove);
    };
    // The viewer exists only with a photograph (the editor renders nothing before).
  }, [cancelAnimation, hasPhoto]);

  // A pinch over the before pane zooms both, as its wheel does.
  useEffect(() => {
    const pane = beforePaneRef.current;
    const viewer = imageContainerRef.current;
    if (!sideBySideLayout || !pane || !viewer) return;
    return listenForPinch(
      pane,
      (factor, clientX, clientY) => {
        if (cameraPreviewOnScreen(useEditorStore.getState())) return;
        const paneRect = pane.getBoundingClientRect();
        const viewerRect = viewer.getBoundingClientRect();
        zoomAboutRef.current(factor, clientX - paneRect.left, clientY - viewerRect.top);
      },
      () => null
    );
  }, [sideBySideLayout]);

  useEffect(() => {
    const container = imageContainerRef.current;
    if (!container) return;

    const handleNativeWheel = (e: WheelEvent) => {
      e.preventDefault();
      // The camera preview shows the camera JPEG to fit: no zoom or pan of
      // the edit underneath.
      if (cameraPreviewOnScreen(useEditorStore.getState())) return;
      cancelAnimation();
      if (physicsFrameId.current) cancelAnimationFrame(physicsFrameId.current);

      if (isCtrlPressedRef.current && selectedImage) {
        const delta = e.deltaY !== 0 ? e.deltaY : e.deltaX;
        const scaleFactor = delta > 0 ? 1.05 : 0.95;
        const orientationSteps = adjustments.orientationSteps || 0;
        const { width: W, height: H } = getOrientedDimensions(
          selectedImage.width,
          selectedImage.height,
          orientationSteps
        );
        const rotation = liveRotation !== null && liveRotation !== undefined ? liveRotation : adjustments.rotation || 0;
        const baseCrop = getEffectiveCrop();

        if (baseCrop) {
          setEditor({ isSliderDragging: true });

          const rect = container.getBoundingClientRect();
          const clientX = e.clientX - rect.left;
          const clientY = e.clientY - rect.top;

          const canvasScale = transformStateRef.current.scale || 1;
          const xUnscaled = (clientX - transformStateRef.current.positionX) / canvasScale;
          const yUnscaled = (clientY - transformStateRef.current.positionY) / canvasScale;

          const imgScale = imageRenderSizeRef.current.scale || 1;
          const mouseX_cropped = (xUnscaled - imageRenderSizeRef.current.offsetX) / imgScale;
          const mouseY_cropped = (yUnscaled - imageRenderSizeRef.current.offsetY) / imgScale;

          const mouseX = baseCrop.x + mouseX_cropped;
          const mouseY = baseCrop.y + mouseY_cropped;

          const nextCrop = zoomCrop(baseCrop, scaleFactor, W, H, rotation, adjustments.aspectRatio, mouseX, mouseY);

          setAdjustments((prev) => ({ ...prev, crop: nextCrop }));
          // At its limit the wheel moves the crop only within the bounds'
          // tolerance (a pixel each side): not a crop of the user's own.
          if ((['x', 'y', 'width', 'height'] as const).some((k) => Math.abs(nextCrop[k] - baseCrop[k]) > 2.5)) {
            noteHandDrawnCrop(baseCrop, nextCrop);
          }

          if (cropWheelTimeoutRef.current) clearTimeout(cropWheelTimeoutRef.current);
          cropWheelTimeoutRef.current = window.setTimeout(() => {
            setEditor({ isSliderDragging: false });
          }, 150);
        }
        return;
      }

      const action = wheelAction(e, appSettings?.canvasInputMode, appSettings?.zoomSpeedMultiplier ?? 1.0);

      if (action.kind === 'zoom') {
        const rect = container.getBoundingClientRect();
        zoomAboutRef.current(action.factor, e.clientX - rect.left, e.clientY - rect.top);
      } else {
        if (transformStateRef.current.scale <= 1.01) return;

        const { positionX: curX, positionY: curY, scale } = transformStateRef.current;
        const bounds = getTransformBounds(scale);

        const { dx, dy } = action;
        const step = panStep(bounds, curX, curY, -dx, -dy);
        if (step.dx !== 0 || step.dy !== 0) {
          applyTransform(curX + step.dx, curY + step.dy, scale);
        }
      }
    };

    container.addEventListener('wheel', handleNativeWheel, { passive: false });
    return () => container.removeEventListener('wheel', handleNativeWheel);
  }, [
    applyTransform,
    cancelAnimation,
    clampToBounds,
    getTransformBounds,
    appSettings?.canvasInputMode,
    appSettings?.zoomSpeedMultiplier,
    selectedImage,
    adjustments.orientationSteps,
    adjustments.rotation,
    adjustments.aspectRatio,
    liveRotation,
    getEffectiveCrop,
    setAdjustments,
    setEditor
  ]);

  /** Starts a pan (or a two-finger pinch) of the viewer's transform from a
   * press on the viewer or on the side-by-side before pane. */
  const beginPan = useCallback(
    (e: React.PointerEvent<HTMLDivElement>, panningDisabled: boolean) => {
      if (e.pointerType === 'mouse' && e.button !== 0 && e.button !== 1) return;

      const isMiddleClick = e.pointerType === 'mouse' && e.button === 1;

      if (panningDisabled && !isMiddleClick) return;

      if (isMiddleClick) {
        isMiddleMousePanning.current = true;
      }

      cancelAnimation();
      if (physicsFrameId.current) cancelAnimationFrame(physicsFrameId.current);

      panVelocityHistory.current = [];
      mouseDownPos.current = { x: e.clientX, y: e.clientY };
      activePointers.current.set(e.pointerId, { x: e.clientX, y: e.clientY });

      if (activePointers.current.size === 1) {
        lastPanPos.current = { x: e.clientX, y: e.clientY };
        setIsPanningState(true);
      } else if (activePointers.current.size === 2) {
        const pts = Array.from(activePointers.current.values());
        lastPinch.current = {
          dist: Math.hypot(pts[0].x - pts[1].x, pts[0].y - pts[1].y),
          midX: (pts[0].x + pts[1].x) / 2,
          midY: (pts[0].y + pts[1].y) / 2
        };
      }

      if (e.pointerType === 'mouse') e.currentTarget.setPointerCapture(e.pointerId);
    },
    [cancelAnimation]
  );

  const handlePointerDown = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      // Capture runs before a canvas handle can stop propagation. Let Relight
      // own its complete gesture; otherwise a stale pan survives its release.
      if ((e.target as Element).closest('.relight-handle')) return;
      // Placing sample points owns the primary gesture through its click:
      // no pan, no click zoom (SamplePointLayer).
      if (e.button === 0 && (e.target as Element).closest('.studio-sample-layer.is-placing')) {
        wasPanningDisabledOnDown.current = true;
        return;
      }
      const panningDisabled = isPanningDisabled || !!maskHitTestRef.current?.(e.clientX, e.clientY);
      wasPanningDisabledOnDown.current = panningDisabled;
      // TAT owns primary editing gestures; middle-button navigation remains.
      // Two-touch handoff is deferred, consistent with the other active tools.
      if (tatTarget !== null && !(e.pointerType === 'mouse' && e.button === 1)) return;

      const isCropHandle = isCropping && e.button === 0 && !!(e.target as HTMLElement).closest('[data-ord]');
      cropResizeStartRef.current = isCropHandle ? lastValidCropRef.current : null;

      // Shift-drag straightens, except where a tool takes the pointer (the
      // spot tool's Shift adds to a removal's selection, masks paint).
      if (e.pointerType === 'mouse' && e.button === 0 && e.shiftKey && !isBrushActive && !panningDisabled) {
        cancelAnimation();
        if (physicsFrameId.current) cancelAnimationFrame(physicsFrameId.current);

        const rect = e.currentTarget.getBoundingClientRect();
        const x = e.clientX - rect.left;
        const y = e.clientY - rect.top;
        straightenDragStartRef.current = { x, y };
        straightenDragCurrentRef.current = { x, y };
        isStraightenDraggingRef.current = false;
        // Changes the rotation on release (Auto's pending answer is out of
        // date then).
        straightenGesture.start();
        e.currentTarget.setPointerCapture(e.pointerId);
        return;
      }

      if (e.pointerType === 'mouse' && e.button === 0 && (e.ctrlKey || e.metaKey) && !isBrushActive) {
        cancelAnimation();
        if (physicsFrameId.current) cancelAnimationFrame(physicsFrameId.current);

        const now = Date.now();
        if (now - lastCtrlClickTimeRef.current < 300) {
          lastCtrlClickTimeRef.current = 0;

          const originalAspectRatio =
            selectedImage?.width && selectedImage?.height ? selectedImage.width / selectedImage.height : null;

          setAdjustments((prev) => ({
            ...prev,
            crop: INITIAL_ADJUSTMENTS.crop,
            rotation: INITIAL_ADJUSTMENTS.rotation ?? 0,
            aspectRatio: originalAspectRatio
          }));

          setEditor({ liveRotation: null, isSliderDragging: false });
          cropResizeStartRef.current = null;
          return;
        }

        lastCtrlClickTimeRef.current = now;

        if (isCropping) return;

        isCropPanningRef.current = true;
        cropPanStartRef.current = { x: e.clientX, y: e.clientY };
        cropPanStartCropRef.current = getEffectiveCrop();
        cropPanLastRef.current = null;
        e.currentTarget.setPointerCapture(e.pointerId);

        setEditor({ isSliderDragging: true });
        return;
      }

      beginPan(e, panningDisabled);
    },
    [
      cancelAnimation,
      isPanningDisabled,
      tatTarget,
      isBrushActive,
      isCropping,
      getEffectiveCrop,
      selectedImage?.width,
      selectedImage?.height,
      setAdjustments,
      setEditor,
      beginPan
    ]
  );

  // The side-by-side before pane mirrors the after pane (one transform): a
  // drag there pans both, a click zooms both, as in the after pane. The
  // edit's tools (masks, crop, straighten, pickers) stay in the after pane.
  const handleBeforePanePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    const isMiddleClick = e.pointerType === 'mouse' && e.button === 1;
    wasPanningDisabledOnDown.current = isPanningDisabled;
    if (tatTarget !== null && !isMiddleClick) return;
    if (e.pointerType === 'mouse' && e.button === 0 && (e.shiftKey || e.ctrlKey || e.metaKey)) return;
    beginPan(e, isPanningDisabled);
  };

  useEffect(() => {
    if (!isPanningDisabled) return;
    if (isMiddleMousePanning.current) return;

    activePointers.current.clear();
    lastPanPos.current = null;
    lastPinch.current = null;
    panVelocityHistory.current = [];
    mouseDownPos.current = null;
    setIsPanningState(false);
  }, [isPanningDisabled]);

  const handlePointerMove = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (straightenDragStartRef.current && e.pointerType === 'mouse') {
        const rect = e.currentTarget.getBoundingClientRect();
        const x = e.clientX - rect.left;
        const y = e.clientY - rect.top;
        const dx = x - straightenDragStartRef.current.x;
        const dy = y - straightenDragStartRef.current.y;

        if (!isStraightenDraggingRef.current && Math.hypot(dx, dy) > 5) {
          isStraightenDraggingRef.current = true;
        }
        if (isStraightenDraggingRef.current) {
          straightenDragCurrentRef.current = { x, y };
          setStraightenDragLine({ start: straightenDragStartRef.current, end: straightenDragCurrentRef.current });
        }
        return;
      }

      if (isCropPanningRef.current && cropPanStartRef.current && cropPanStartCropRef.current && selectedImage) {
        const dx = e.clientX - cropPanStartRef.current.x;
        const dy = e.clientY - cropPanStartRef.current.y;

        const effectiveScale = (imageRenderSize.scale || 1) * (transformStateRef.current.scale || 1);
        const imgDx = dx / effectiveScale;
        const imgDy = dy / effectiveScale;

        const orientationSteps = adjustments.orientationSteps || 0;
        const { width: W, height: H } = getOrientedDimensions(
          selectedImage.width,
          selectedImage.height,
          orientationSteps
        );
        const rotation = liveRotation !== null && liveRotation !== undefined ? liveRotation : adjustments.rotation || 0;

        const newCrop = moveCropInsideBounds(cropPanStartCropRef.current, -imgDx, -imgDy, W, H, rotation);
        cropPanLastRef.current = newCrop;

        setAdjustments((prev) => ({ ...prev, crop: newCrop }));
        return;
      }

      if (!activePointers.current.has(e.pointerId)) return;
      activePointers.current.set(e.pointerId, { x: e.clientX, y: e.clientY });

      const canPan = !isPanningDisabled || isMiddleMousePanning.current;

      if (activePointers.current.size === 1 && lastPanPos.current && isPanningState && canPan) {
        const dx = e.clientX - lastPanPos.current.x;
        const dy = e.clientY - lastPanPos.current.y;
        lastPanPos.current = { x: e.clientX, y: e.clientY };

        const bounds = getTransformBounds(transformStateRef.current.scale);
        const curX = transformStateRef.current.positionX;
        const curY = transformStateRef.current.positionY;
        // A photograph that fits the viewer (on an axis) stays put.
        const step = panStep(bounds, curX, curY, dx, dy);
        const nextX = curX + step.dx;
        const nextY = curY + step.dy;
        const now = performance.now();
        // Clear stale velocity samples on an axis that hit its edge so a
        // subsequent pull-back does not inherit discarded travel toward the edge.
        if (step.dx !== dx) {
          for (const sample of panVelocityHistory.current) sample.x = nextX;
        }
        if (step.dy !== dy) {
          for (const sample of panVelocityHistory.current) sample.y = nextY;
        }
        panVelocityHistory.current.push({ x: nextX, y: nextY, t: now });
        if (panVelocityHistory.current.length > 6) panVelocityHistory.current.shift();

        if (step.dx !== 0 || step.dy !== 0) applyTransform(nextX, nextY, transformStateRef.current.scale);
      } else if (activePointers.current.size === 2 && lastPinch.current) {
        const pts = Array.from(activePointers.current.values());
        const dist = Math.hypot(pts[0].x - pts[1].x, pts[0].y - pts[1].y);
        const midX = (pts[0].x + pts[1].x) / 2;
        const midY = (pts[0].y + pts[1].y) / 2;

        const distDelta = dist / lastPinch.current.dist;
        let newScale = transformStateRef.current.scale * distDelta;
        newScale = Math.max(minScaleRef.current, Math.min(maxScaleRef.current, newScale));

        // The pane pinched (the after pane or the before pane beside it,
        // equal in size and framing).
        const rect = e.currentTarget.getBoundingClientRect();
        if (rect) {
          const mouseX = midX - rect.left;
          const mouseY = midY - rect.top;
          const { scale, positionX, positionY } = transformStateRef.current;
          const rawX = (mouseX - positionX) / scale;
          const rawY = (mouseY - positionY) / scale;
          const base = clampPointerToPhoto(mouseX, mouseY, { positionX, positionY, scale }, photoRectRef.current);
          const insideX = Math.abs(base.x - rawX) < 1e-6;
          const insideY = Math.abs(base.y - rawY) < 1e-6;

          const panX = midX - lastPinch.current.midX;
          const panY = midY - lastPinch.current.midY;

          const newX = mouseX - base.x * newScale + panX;
          const newY = mouseY - base.y * newScale + panY;

          const bounded = clampZoomToBounds(newX, newY, newScale, insideX, insideY);
          applyTransform(bounded.x, bounded.y, bounded.scale);
        }

        lastPinch.current = { dist, midX, midY };
      }
    },
    [
      applyTransform,
      clampZoomToBounds,
      getTransformBounds,
      isPanningDisabled,
      isPanningState,
      selectedImage,
      adjustments.orientationSteps,
      adjustments.rotation,
      liveRotation,
      imageRenderSize.scale,
      setAdjustments
    ]
  );

  const handlePointerUp = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      if (straightenDragStartRef.current) {
        if (isStraightenDraggingRef.current && straightenDragCurrentRef.current) {
          const correction = calculateStraightenAngle(
            straightenDragCurrentRef.current.x - straightenDragStartRef.current.x,
            straightenDragCurrentRef.current.y - straightenDragStartRef.current.y
          );

          handleStraighten(correction);
        }

        straightenDragStartRef.current = null;
        straightenDragCurrentRef.current = null;
        straightenGesture.end();
        isStraightenDraggingRef.current = false;
        setStraightenDragLine(null);

        if (e.currentTarget.hasPointerCapture(e.pointerId)) {
          e.currentTarget.releasePointerCapture(e.pointerId);
        }
        return;
      }

      if (isCropPanningRef.current) {
        isCropPanningRef.current = false;
        // The last position the drag computed (the committed crop may still
        // trail it in the preview draft).
        const moved = cropPanLastRef.current;
        if (
          cropPanStartCropRef.current &&
          moved &&
          JSON.stringify(moved) !== JSON.stringify(cropPanStartCropRef.current)
        ) {
          noteHandDrawnCrop(cropPanStartCropRef.current, moved);
        }
        cropPanLastRef.current = null;
        cropPanStartRef.current = null;
        cropPanStartCropRef.current = null;
        if (e.currentTarget.hasPointerCapture(e.pointerId)) {
          e.currentTarget.releasePointerCapture(e.pointerId);
        }
        setEditor({ isSliderDragging: false });
        return;
      }

      activePointers.current.delete(e.pointerId);

      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }

      if (activePointers.current.size === 1) {
        const pts = Array.from(activePointers.current.values());
        lastPanPos.current = { x: pts[0].x, y: pts[0].y };
        lastPinch.current = null;
      } else if (activePointers.current.size === 0) {
        lastPanPos.current = null;
        lastPinch.current = null;
        setIsPanningState(false);
        isMiddleMousePanning.current = false;

        let vx = 0,
          vy = 0;
        const history = panVelocityHistory.current;
        if (history.length > 1) {
          const first = history[0];
          const last = history[history.length - 1];
          const dt = last.t - first.t;
          if (dt > 0 && performance.now() - last.t < 50) {
            vx = (last.x - first.x) / dt;
            vy = (last.y - first.y) / dt;
          }
        }

        const { positionX, positionY, scale } = transformStateRef.current;
        const bounds = getTransformBounds(scale);
        const locked = lockedAxes(bounds);
        if (locked.x) vx = 0;
        if (locked.y) vy = 0;

        if (Math.abs(vx) > 0.05 || Math.abs(vy) > 0.05) {
          startPhysicsLoop(vx, vy);
        } else if (
          positionX > bounds.maxX ||
          positionX < bounds.minX ||
          positionY > bounds.maxY ||
          positionY < bounds.minY
        ) {
          const clamped = clampToBounds(positionX, positionY, scale);
          applyTransform(clamped.x, clamped.y, clamped.scale);
        }
      }
    },
    [applyTransform, clampToBounds, getTransformBounds, startPhysicsLoop, handleStraighten, setEditor]
  );

  const handleClick = useCallback(
    (e: React.MouseEvent) => {
      if (
        e.button !== 0 ||
        e.shiftKey ||
        e.ctrlKey ||
        e.metaKey ||
        straightenDragLine ||
        isStraightenDraggingRef.current
      )
        return;
      if (isPanningDisabled || wasPanningDisabledOnDown.current) return;
      if ((e.target as Element).closest?.('.studio-sample-layer.is-placing')) return;

      if (mouseDownPos.current) {
        const dx = Math.abs(e.clientX - mouseDownPos.current.x);
        const dy = Math.abs(e.clientY - mouseDownPos.current.y);
        if (dx > 5 || dy > 5) return;
      }

      const currentScale = transformStateRef.current.scale;

      // A click does what Z does, at the clicked point: from fit to the level
      // chosen last (100 % before any), from anywhere else back to fit.
      const level = zoomToggleTarget(currentScale, appSettings?.viewerZoomLevel);
      if (isClickAnimating.current || level === 'fit') {
        animateTransform(0, 0, 1, clickAnimationTime);
        isClickAnimating.current = false;
      } else {
        isClickAnimating.current = true;
        setTimeout(() => {
          isClickAnimating.current = false;
        }, clickAnimationTime + 50);

        // The pane clicked: the viewer, or the before pane beside it (equal
        // in size and framing).
        const container = e.currentTarget as HTMLElement | null;
        if (!container) return;

        const currentPositionX = transformStateRef.current.positionX;
        const currentPositionY = transformStateRef.current.positionY;

        const rect = container.getBoundingClientRect();
        const mouseX = e.clientX - rect.left;
        const mouseY = e.clientY - rect.top;

        const { originalSize, adjustments } = useEditorStore.getState();
        const dpr = window.devicePixelRatio || 1;
        const zoomTarget = zoomTransformScale(
          level,
          dpr,
          zoomFrame(originalSize, adjustments, imageRenderSizeRef.current, false)
        );
        // A level below fit (100 % of a photograph smaller than the viewer),
        // which the gestures' lower limit would stop at fit.
        minScaleRef.current = Math.min(minScaleRef.current, zoomTarget);
        // A click on the empty canvas beside the photograph keeps the
        // photograph's point nearest to it fixed instead of centring the zoom
        // on empty space (ZOOM1, Lightroom's click rule).
        const rawX = (mouseX - currentPositionX) / currentScale;
        const rawY = (mouseY - currentPositionY) / currentScale;
        const base = clampPointerToPhoto(
          mouseX,
          mouseY,
          { positionX: currentPositionX, positionY: currentPositionY, scale: currentScale },
          photoRectRef.current
        );
        const insideX = Math.abs(base.x - rawX) < 1e-6;
        const insideY = Math.abs(base.y - rawY) < 1e-6;

        const newPositionX = mouseX - base.x * zoomTarget;
        const newPositionY = mouseY - base.y * zoomTarget;

        animateTransform(newPositionX, newPositionY, zoomTarget, clickAnimationTime, { x: insideX, y: insideY });
      }
    },
    [isPanningDisabled, animateTransform, straightenDragLine, appSettings?.viewerZoomLevel]
  );

  useEffect(() => {
    if (!isMasking) {
      setIsMaskTouchInteracting(false);
    }
  }, [isMasking]);

  const hasDisplayableImage = finalPreviewUrl || selectedImage?.thumbnailUrl;
  // No loading veil over a photograph that is already on screen (a preview
  // proxy frame or the held previous frame) while the full decode runs.
  // In the multi view with native cells the primary's cell keeps its own
  // native frame until the new primary's first frame: no veil, no opaque
  // background over it.
  const nativeMultiView = multiViewActive && osPlatform !== 'linux' && appSettings?.useWgpuRenderer !== false;
  const showSpinner =
    isLoading && !hasDisplayableImage && !hasRenderedFirstFrame && !holdingNativeFrame && !nativeMultiView;

  useLayoutEffect(() => {
    const container = imageContainerRef.current;
    if (!container || imageRenderSize.width === 0) return;

    const currentRect = container.getBoundingClientRect();
    const scaleOld = transformStateRef.current.scale;
    const posOldX = transformStateRef.current.positionX;
    const posOldY = transformStateRef.current.positionY;

    if (isInstantTransition && !transitionAnchorRef.current && Math.abs(scaleOld - 1) > 0.01) {
      transitionAnchorRef.current = {
        active: true,
        screenImageLeft: prevRenderState.current.containerLeft + posOldX + prevRenderState.current.offsetX * scaleOld,
        screenImageTop: prevRenderState.current.containerTop + posOldY + prevRenderState.current.offsetY * scaleOld,
        physicalImageWidth: prevRenderState.current.width * scaleOld
      };
    }

    if (!isInstantTransition && transitionAnchorRef.current) {
      transitionAnchorRef.current = null;
    }

    if (transitionAnchorRef.current && transitionAnchorRef.current.active) {
      const anchor = transitionAnchorRef.current;

      const scaleNew = anchor.physicalImageWidth / imageRenderSize.width;

      const posNewX = anchor.screenImageLeft - currentRect.left - imageRenderSize.offsetX * scaleNew;
      const posNewY = anchor.screenImageTop - currentRect.top - imageRenderSize.offsetY * scaleNew;

      if (
        Math.abs(scaleNew - scaleOld) > 0.001 ||
        Math.abs(posNewX - posOldX) > 0.5 ||
        Math.abs(posNewY - posOldY) > 0.5
      ) {
        applyTransform(posNewX, posNewY, scaleNew);
      }
    }

    prevRenderState.current = {
      containerLeft: currentRect.left,
      containerTop: currentRect.top,
      offsetX: imageRenderSize.offsetX,
      offsetY: imageRenderSize.offsetY,
      width: imageRenderSize.width
    };
  }, [isFullScreen, imageRenderSize, isInstantTransition, applyTransform]);

  useEffect(() => {
    const timer = setTimeout(() => reportDisplaySize(transformState.scale), 100);
    return () => clearTimeout(timer);
  }, [imageRenderSize, transformState.scale, reportDisplaySize]);

  const maskDisplay = useSettingsStore((state) => maskDisplayOf(state.appSettings));
  const maskColor = useSettingsStore((state) => maskColorOf(state.appSettings));
  const maskOpacity = useSettingsStore((state) => maskOpacityOf(state.appSettings));
  const overlayStyle = useMemo(
    () => ({ grayscale: maskDisplay === 'grayscale', color: maskColorRgb(maskColor), opacity: maskOpacity }),
    [maskDisplay, maskColor, maskOpacity]
  );
  // The native display draws mask layers itself (see ImageCanvas); no PNG then.
  const drawsOverlayNatively = drawsMaskOverlayNatively({
    nativeDisplay: appSettings?.useWgpuRenderer !== false && canRenderSource(selectedImage) && hasRenderedFirstFrame,
    masking: isMasking,
    livePreviews: appSettings?.enableLivePreviews !== false
  });
  // Like Capture One and Lightroom, the overlay shows the mask itself: layer
  // opacity scales the adjustment, not what is drawn on screen. 'never'
  // requests no overlay at all.
  const overlayDefinition = useCallback(
    <T extends object>(definition: T | null) =>
      maskDisplay === 'never' || drawsOverlayNatively || !definition ? null : { ...definition, opacity: 100 },
    [maskDisplay, drawsOverlayNatively]
  );

  const handleLiveMaskPreview = useCallback(
    (maskDef: LiveMaskDefinition, options?: { renderLive?: boolean; stroke?: Omit<LiveStroke, 'maskId'> }) => {
      let normalizedDef: OverlayMaskDefinition = maskDef;
      if (maskDef && !maskDef.adjustments) {
        normalizedDef = {
          ...maskDef,
          adjustments: {},
          opacity: 100
        };
      }
      requestMaskOverlay(overlayDefinition(normalizedDef), imageRenderSize, adjustments, overlayStyle);
      // The mask overlay stays visible; the developed image beneath it follows
      // the uncommitted stroke as well.
      if (options?.renderLive && isMasking && maskDef) {
        const stroke = options.stroke && { ...options.stroke, maskId: maskDef.id };
        requestLiveMaskRender(withLiveMaskContainer(adjustments, maskDef), stroke);
      }
    },
    [imageRenderSize, adjustments, requestMaskOverlay, isMasking, overlayDefinition, overlayStyle]
  );

  const croppedDimensionsRef = useRef(croppedDimensions);
  useEffect(() => {
    croppedDimensionsRef.current = croppedDimensions;
  }, [croppedDimensions]);

  // View only (Shift+\): the native display shows the camera JPEG in the
  // edit's place (utils/cameraPreview); the edit's gestures are inert.
  const cameraPreviewShown = useEditorStore(cameraPreviewOnScreen);

  const wgpuStateRef = useRef<WgpuRenderState>({
    useWgpuRenderer: appSettings?.useWgpuRenderer,
    isReady: canRenderSource(selectedImage),
    hasRenderedFirstFrame,
    holdingFrame: holdingNativeFrame,
    isCropping,
    uncroppedAdjustedPreviewUrl,
    showOriginal,
    cropBox: null,
    cropRotation: 0,
    crop: null,
    bgPrimary: [24 / 255, 24 / 255, 24 / 255, 1.0],
    bgSecondary: [35 / 255, 35 / 255, 35 / 255, 1.0]
  });
  const syncWgpuRef = useRef<() => void>(() => {});

  const orientationSteps = adjustments.orientationSteps || 0;
  const imageWidth = selectedImage?.width;
  const imageHeight = selectedImage?.height;
  const cropBox = useMemo(() => {
    if (!imageWidth || !imageHeight) return null;
    return orientationSteps % 2 === 1
      ? { width: imageHeight, height: imageWidth }
      : { width: imageWidth, height: imageHeight };
  }, [imageWidth, imageHeight, orientationSteps]);
  const cropRotation = liveRotation ?? adjustments.rotation ?? 0;

  useEffect(() => {
    const rootStyle = getComputedStyle(document.documentElement);
    const bgPrimaryStr = rootStyle.getPropertyValue('--app-bg-primary') || 'rgb(38, 38, 38)';
    // The photo alone (F) uses the chosen viewer background over the whole
    // screen too (one background setting, as Capture One keeps its viewer
    // background in full screen); otherwise the app's chrome colour lies
    // outside the viewer.
    const viewerRgba = viewerBackgroundRgba(viewerBackground);

    wgpuStateRef.current = {
      useWgpuRenderer: appSettings?.useWgpuRenderer,
      isReady: canRenderSource(selectedImage),
      hasRenderedFirstFrame,
      holdingFrame: holdingNativeFrame,
      isCropping,
      uncroppedAdjustedPreviewUrl,
      showOriginal,
      cropBox,
      cropRotation,
      crop: cropSelection.getState().crop ?? adjustments.crop,
      bgPrimary: isFullScreen ? viewerRgba : parseRgb(bgPrimaryStr),
      // Only the native backdrop receives the dimming. It follows the
      // photograph's actual placement even while a transform is in flight.
      bgSecondary: viewerBackgroundRgba(viewerBackground, surroundingsBrightness)
    };
  }, [
    appSettings?.interfaceShade,
    appSettings?.useWgpuRenderer,
    viewerBackground,
    surroundingsBrightness,
    isFullScreen,
    selectedImage?.isReady,
    selectedImage?.isPreviewReady,
    hasRenderedFirstFrame,
    holdingNativeFrame,
    isCropping,
    uncroppedAdjustedPreviewUrl,
    showOriginal,
    cropBox,
    cropRotation,
    cropSelection,
    adjustments.crop,
    finalPreviewUrl
  ]);

  useEffect(() => {
    syncWgpuRef.current();
  }, [
    appSettings?.interfaceShade,
    appSettings?.useWgpuRenderer,
    viewerBackground,
    surroundingsBrightness,
    isFullScreen,
    selectedImage?.isReady,
    selectedImage?.isPreviewReady,
    hasRenderedFirstFrame,
    holdingNativeFrame,
    isCropping,
    uncroppedAdjustedPreviewUrl,
    showOriginal,
    cropBox,
    cropRotation,
    adjustments.crop,
    finalPreviewUrl,
    imageRenderSize
  ]);

  useEffect(() => {
    let isEffectActive = true;
    let isInvoking = false;

    const scheduleSync = () => {
      if (!isEffectActive || wgpuSyncRef.current !== null) return;
      wgpuSyncRef.current = requestAnimationFrame(() => {
        wgpuSyncRef.current = null;
        syncWgpu();
      });
    };

    const syncWgpu = () => {
      if (!isEffectActive) return;

      const state = wgpuStateRef.current;
      const container = imageContainerRef.current;
      const nativeZoom = state.isCropping ? null : nativeZoomRef.current;
      if (nativeZoom?.sent) return;

      if (!container) {
        scheduleSync();
        return;
      }

      const currentRect = container.getBoundingClientRect();
      const dpr = window.devicePixelRatio || 1;
      const windowWidth = Math.max(window.innerWidth * dpr, 1);
      const windowHeight = Math.max(window.innerHeight * dpr, 1);

      // Side by side the display draws the before pane too: the clip spans
      // both panes and the before is placed like the after, `paneOffset`
      // device pixels to its left (display.wgsl).
      const beforePane = beforePaneRef.current?.getBoundingClientRect();
      const paneOffset = beforePane && beforePane.width > 0 ? (currentRect.left - beforePane.left) * dpr : null;
      const clipLeft = beforePane && paneOffset ? beforePane.left : currentRect.left;
      const OVERLAP = 2;
      const clipX = (clipLeft - OVERLAP) * dpr;
      const clipY = (currentRect.top - OVERLAP) * dpr;
      const clipW = Math.max((currentRect.right - clipLeft + OVERLAP * 2) * dpr, 1);
      const clipH = Math.max((currentRect.height + OVERLAP * 2) * dpr, 1);
      const irs = imageRenderSizeRef.current;
      // Switching photographs: the old frame stays where it is; the new
      // placement goes along and applies with the new photograph's first
      // frame (natively), so there is no gap and no unedited flash.
      const holding = state.holdingFrame && !state.hasRenderedFirstFrame && state.useWgpuRenderer !== false;
      // The display already shows this photograph (or holds the previous one)
      // while the webview does not know its size yet: leave it as it is; a
      // native activation placed it itself.
      const nativeShows = (holding || state.hasRenderedFirstFrame) && state.useWgpuRenderer !== false;
      if (nativeShows && (!state.isReady || irs.width === 0 || irs.height === 0)) return;

      if (
        !holding &&
        (currentRect.width < 10 ||
          currentRect.height < 10 ||
          state.useWgpuRenderer === false ||
          !state.isReady ||
          !state.hasRenderedFirstFrame ||
          irs.width === 0 ||
          irs.height === 0)
      ) {
        const hiddenTransform = `${windowWidth},${windowHeight},-999999,-999999,1,1,${clipX},${clipY},${clipW},${clipH},${state.bgPrimary?.join(',')},${state.bgSecondary?.join(',')}`;

        if (lastWgpuTransformRef.current !== hiddenTransform && !isInvoking) {
          lastWgpuTransformRef.current = hiddenTransform;
          isInvoking = true;
          invoke(Invokes.UpdateWgpuTransform, {
            payload: {
              windowWidth,
              windowHeight,
              x: -999999,
              y: -999999,
              width: 1,
              height: 1,
              clipX,
              clipY,
              clipWidth: clipW,
              clipHeight: clipH,
              bgPrimary: state.bgPrimary || [0, 0, 0, 1],
              bgSecondary: state.bgSecondary || [0, 0, 0, 1],
              pixelated: false
            }
          })
            .catch(() => {})
            .finally(() => {
              isInvoking = false;
              scheduleSync();
            });
        }
        return;
      }

      const { scale, positionX: posX, positionY: posY } = nativeZoom?.target ?? transformStateRef.current;

      const cw = currentRect.width;
      const ch = currentRect.height;

      const offsetX = irs.width > 0 ? irs.offsetX : 0;
      const offsetY = irs.height > 0 ? irs.offsetY : 0;
      const baseW = irs.width > 0 ? irs.width : cw;
      const baseH = irs.height > 0 ? irs.height : ch;

      const screenX = (currentRect.left + posX + offsetX * scale) * dpr || 0;
      const screenY = (currentRect.top + posY + offsetY * scale) * dpr || 0;
      const screenW = Math.max(baseW * scale * dpr || 1, 1);
      const screenH = Math.max(baseH * scale * dpr || 1, 1);

      // While cropping, the native display shows the uncropped, unrotated
      // frame in the box the crop tool uses (centred in the viewport, as in
      // ImageCanvas) and turns it by the straighten angle itself. The
      // backend picks this placement for crop-editing frames only.
      let cropRect: [number, number, number, number] | null = null;
      let cropSelection: [number, number, number, number] | null = null;
      if (state.cropBox && irs.width > 0 && irs.height > 0) {
        const viewportW = irs.width + 2 * irs.offsetX;
        const viewportH = irs.height + 2 * irs.offsetY;
        const { width: boxW, height: boxH } = cropModeBox(
          viewportW,
          viewportH,
          state.cropBox.width,
          state.cropBox.height,
          irs.margin ?? 0
        );
        cropRect = [
          (currentRect.left + posX + ((viewportW - boxW) / 2) * scale) * dpr,
          (currentRect.top + posY + ((viewportH - boxH) / 2) * scale) * dpr,
          Math.max(boxW * scale * dpr, 1),
          Math.max(boxH * scale * dpr, 1)
        ];
        cropSelection = cropSelectionOnScreen(cropRect, state.cropBox, state.crop);
      }

      // The split's divider: a place in the viewer, not on the photograph,
      // so it stays where it was put while panning and zooming.
      // A held before peek (showOriginal) covers both sides with the before.
      const { splitView, splitPosition, splitOrientation, showOriginal: peeking } = useEditorStore.getState();
      // Side by side keeps its before pane through a held peek.
      const sideBySide = splitOrientation === 'side-by-side' && paneOffset !== null;
      const split =
        splitView && !state.isCropping && (sideBySide || !peeking)
          ? sideBySide
            ? currentRect.left * dpr
            : splitScreenX(
                splitOrientation === 'top-bottom' ? { left: currentRect.top, width: currentRect.height } : currentRect,
                splitPosition,
                dpr
              )
          : null;

      // The viewer's area at any zoom (the proof margin left out): where the
      // camera preview fits natively.
      const margin = irs.margin ?? 0;
      const viewerArea: [number, number, number, number] = [
        (currentRect.left + margin) * dpr,
        (currentRect.top + margin) * dpr,
        Math.max(cw - 2 * margin, 1) * dpr,
        Math.max(ch - 2 * margin, 1) * dpr
      ];

      // A held placement is for the photograph opening: only its frames take it.
      const holdFor = holding ? (useEditorStore.getState().selectedImage?.path ?? null) : null;
      const currentTransform = `${holdFor},${windowWidth},${windowHeight},${screenX},${screenY},${screenW},${screenH},${clipX},${clipY},${clipW},${clipH},${state.bgPrimary?.join(',')},${state.bgSecondary?.join(',')},${cropRect?.join(',')},${state.cropRotation},${holding},${state.isCropping},${split},${splitOrientation},${paneOffset},${viewerArea.join(',')}`;

      // The crop selection moves with every drag step while the frame stays:
      // the display only keeps it (a stand-in after a lost device) and
      // presents nothing for it.
      const selectionKey = cropSelection?.join(',') ?? '';
      const transformChanged = lastWgpuTransformRef.current !== currentTransform;
      if ((transformChanged || lastCropSelectionRef.current !== selectionKey) && !isInvoking) {
        lastWgpuTransformRef.current = currentTransform;
        lastCropSelectionRef.current = selectionKey;
        isInvoking = true;

        const isZoomedIn = drawsSharpPixels(scale, pixelatedScaleRef.current);
        if (nativeZoom) nativeZoom.sent = true;

        invoke(Invokes.UpdateWgpuTransform, {
          payload: {
            windowWidth,
            windowHeight,
            x: screenX,
            y: screenY,
            width: screenW,
            height: screenH,
            clipX,
            clipY,
            clipWidth: clipW,
            clipHeight: clipH,
            bgPrimary: state.bgPrimary || [0, 0, 0, 1],
            bgSecondary: state.bgSecondary || [0, 0, 0, 1],
            pixelated: isZoomedIn,
            cropRect,
            cropSelection,
            selectionOnly: !transformChanged,
            cropRotation: state.cropRotation,
            hold: holding,
            path: holdFor,
            split,
            splitVertical: splitOrientation === 'top-bottom',
            splitOffset: sideBySide && split !== null ? paneOffset : null,
            // At fit the display may place the next photograph itself
            // (native activation, contained and centred like irs).
            viewport:
              !state.isCropping && Math.abs(scale - 1) < 1e-3 && Math.abs(posX) < 0.5 && Math.abs(posY) < 0.5
                ? viewerArea
                : null,
            viewerArea,
            zoom: nativeZoom
              ? {
                  durationMs: Math.max(nativeZoom.startTime + nativeZoom.duration - performance.now(), 0),
                  sharpWidth: baseW * pixelatedScaleRef.current * dpr,
                  screenPoint: [window.screenX + window.innerWidth / 2, window.screenY + window.innerHeight / 2]
                }
              : null
          }
        })
          .catch((err) => {
            console.warn('WGPU Sync Error:', err);
            // The viewer's own frames place the photograph after all.
            if (nativeZoomRef.current === nativeZoom) nativeZoomRef.current = null;
          })
          .finally(() => {
            isInvoking = false;
            if (isEffectActive) syncWgpu();
          });
      }
    };

    syncWgpuRef.current = scheduleSync;
    syncWgpuNowRef.current = syncWgpu;
    syncWgpu();

    const container = imageContainerRef.current;
    // A new size or display scale moves the placement a zoom under way ends
    // at: the viewer's own frames finish that zoom.
    const syncNewSize = () => {
      nativeZoomRef.current = null;
      scheduleSync();
    };
    const resizeObserver = new ResizeObserver(syncNewSize);
    if (container) {
      resizeObserver.observe(container);
    }
    window.addEventListener('resize', syncNewSize);
    // The crop frame moves with every drag step without rendering the
    // editor: its placement goes to the display from here.
    const unsubscribeCrop = cropSelection.subscribe((selection, previous) => {
      if (selection.crop === previous.crop) return;
      wgpuStateRef.current = {
        ...wgpuStateRef.current,
        crop: selection.crop ?? useEditorStore.getState().adjustments.crop
      };
      scheduleSync();
    });
    const unsubscribeSplit = useEditorStore.subscribe((editor, previous) => {
      if (
        editor.splitView !== previous.splitView ||
        editor.splitPosition !== previous.splitPosition ||
        editor.splitOrientation !== previous.splitOrientation ||
        editor.showOriginal !== previous.showOriginal
      ) {
        scheduleSync();
      }
    });

    // A layout change can move the photograph's area without resizing it
    // (the docked filmstrip from the left to the right, the tools to the other
    // side): the observer above sees only size changes, so tell the display.
    const unsubscribeLayout = useUIStore.subscribe((ui, previous) => {
      if (ui.uiVisibility !== previous.uiVisibility || ui.studioToolLayout !== previous.studioToolLayout)
        scheduleSync();
    });

    // A new GPU device after a lost one (utils/gpuRecovery) starts with a
    // display of its own: it gets the placement again, not only the pixels.
    const stopRecovered = onGpuRecovered(() => {
      lastWgpuTransformRef.current = null;
      scheduleSync();
    });

    // A new display scale changes the device pixels the placement is sent in,
    // not the layout: no resize need come with it (DSHOTG4).
    const stopScale = watchDevicePixelRatio(syncNewSize);

    return () => {
      isEffectActive = false;
      syncWgpuRef.current = () => {};
      syncWgpuNowRef.current = () => {};
      unsubscribeCrop();
      unsubscribeSplit();
      unsubscribeLayout();
      stopRecovered();
      stopScale();
      if (wgpuSyncRef.current !== null) {
        cancelAnimationFrame(wgpuSyncRef.current);
        wgpuSyncRef.current = null;
      }
      resizeObserver.disconnect();
      window.removeEventListener('resize', syncNewSize);
    };
  }, [cropSelection]);

  // Right-click on the empty area around the photograph chooses the viewer
  // background (Capture One); on the photograph the editor's menu opens.
  const handleViewerContextMenu = useCallback(
    (event: React.MouseEvent<HTMLDivElement>) => {
      const container = event.currentTarget;
      const irs = imageRenderSizeRef.current;
      const photo = photoScreenRect(container.getBoundingClientRect(), transformStateRef.current, irs);
      if (isCropping || irs.width === 0 || irs.height === 0 || !isOutsidePhoto(event.clientX, event.clientY, photo)) {
        if (container === imageContainerRef.current) onContextMenu(event);
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      showContextMenu(event.clientX, event.clientY, viewerBackgroundMenu());
    },
    [isCropping, onContextMenu, showContextMenu]
  );

  const overlayTriggerHash = useMemo(() => {
    let activeMaskDef = null;
    if (activePanel === Panel.Masks && activeMaskContainerId) {
      activeMaskDef = adjustments.masks?.find((c: MaskContainer) => c.id === activeMaskContainerId);
    }

    if (!activeMaskDef) return null;

    const geometryKeys = [
      'crop',
      'rotation',
      'flipHorizontal',
      'flipVertical',
      'orientationSteps',
      'transformDistortion',
      'perspectiveFocalLength',
      'transformVertical',
      'transformHorizontal',
      'transformRotate',
      'transformAspect',
      'transformScale',
      'transformXOffset',
      'transformYOffset',
      'lensDistortionAmount',
      'lensVignetteAmount',
      'lensManualVignetteAmount',
      'lensManualVignetteMidpoint',
      'lensTcaAmount',
      'lensDistortionParams',
      'lensMaker',
      'lensModel',
      'lensDistortionEnabled',
      'lensTcaEnabled',
      'lensVignetteEnabled'
    ];

    const geometry: Record<string, unknown> = {};
    geometryKeys.forEach((k) => {
      geometry[k] = adjustments[k];
    });

    const subMasks = activeMaskDef.subMasks?.map((sm: SubMask) => {
      const { parameters, ...rest } = sm;
      const cleanParams = { ...parameters };
      const maskDataFingerprint = cleanParams.mask_data_base64
        ? `${cleanParams.mask_data_base64.length}-${cleanParams.mask_data_base64.slice(-20)}`
        : null;
      const maskDataCamelFingerprint = cleanParams.maskDataBase64
        ? `${cleanParams.maskDataBase64.length}-${cleanParams.maskDataBase64.slice(-20)}`
        : null;
      delete cleanParams.mask_data_base64;
      delete cleanParams.maskDataBase64;
      return {
        ...rest,
        parameters: cleanParams,
        _maskDataFingerprint: maskDataFingerprint,
        _maskDataCamelFingerprint: maskDataCamelFingerprint
      };
    });

    return JSON.stringify({
      id: activeMaskDef.id,
      invert: activeMaskDef.invert,
      ...('opacity' in activeMaskDef ? { opacity: activeMaskDef.opacity } : {}),
      subMasks,
      geometry,
      renderSize: { w: imageRenderSize.width, h: imageRenderSize.height }
    });
  }, [activePanel, activeMaskContainerId, adjustments, imageRenderSize.width, imageRenderSize.height]);

  useEffect(() => {
    let maskDefForOverlay = null;

    if (activePanel === Panel.Masks && activeMaskContainerId) {
      // A soloed component is the only one the overlay shows, as on the photo.
      const activeMask = applyLayerSolo(adjustments.masks ?? [], layerSolo).find(
        (c: MaskContainer) => c.id === activeMaskContainerId
      );
      if (activeMask) {
        maskDefForOverlay = {
          ...activeMask,
          adjustments: {}
        };
      }
    }

    requestMaskOverlay(overlayDefinition(maskDefForOverlay), imageRenderSize, adjustments, overlayStyle);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- overlayTriggerHash is the mask-relevant part of adjustments; other edits must not re-request the overlay
  }, [
    overlayTriggerHash,
    requestMaskOverlay,
    overlayDefinition,
    overlayStyle,
    activePanel,
    activeMaskContainerId,
    imageRenderSize,
    layerSolo
  ]);

  useEffect(() => {
    let timer: number;
    if (showSpinner) {
      setIsLoaderVisible(true);
    } else {
      timer = setTimeout(() => setIsLoaderVisible(false), 300);
    }
    return () => clearTimeout(timer);
  }, [showSpinner]);

  useEffect(() => {
    if (!isCropping || !selectedImage?.width || !selectedImage?.height) {
      return;
    }

    const { aspectRatio, orientationSteps = 0, crop: currentAdjCrop, rotation = 0 } = adjustments;
    const effectiveRotation = liveRotation !== null && liveRotation !== undefined ? liveRotation : rotation;

    const geometryChanged =
      prevCropParams.current?.rotation !== rotation ||
      prevCropParams.current?.aspectRatio !== aspectRatio ||
      prevCropParams.current?.orientationSteps !== orientationSteps;

    const isDraggingRotation = liveRotation !== null && liveRotation !== undefined;
    // Auto straighten's answer (its rotation and the crop it fitted to it,
    // useEditorActions) is kept exactly, on opening the tool too.
    const auto = useEditorStore.getState().autoStraightened;
    if (!isDraggingRotation && auto && currentAdjCrop === auto.crop && rotation === auto.rotation) {
      prevCropParams.current = { rotation, aspectRatio, orientationSteps };
      prevCropPath.current = selectedImage.path;
      return;
    }
    // Opening the tool (first time, or on another photograph): a saved crop
    // that fits the frame at its rotation stays as it is (an Auto crop after
    // a restart among them); only one that does not is fitted again.
    const opening = !prevCropParams.current || prevCropPath.current !== selectedImage.path;
    prevCropPath.current = selectedImage.path;
    if (opening && !isDraggingRotation) {
      const oriented = getOrientedDimensions(selectedImage.width, selectedImage.height, orientationSteps);
      if (keepsCropOnEntry(currentAdjCrop, oriented.width, oriented.height, rotation)) {
        prevCropParams.current = { rotation, aspectRatio, orientationSteps };
        return;
      }
      prevCropParams.current = null;
    }
    const needsRecalc = currentAdjCrop === null || geometryChanged || isDraggingRotation;

    if (needsRecalc) {
      const { width: W, height: H } = getOrientedDimensions(
        selectedImage.width,
        selectedImage.height,
        orientationSteps
      );
      const A = aspectRatio || (W > 0 && H > 0 ? W / H : 1);

      let nextPixelCrop = currentAdjCrop;
      const aspectChanged = prevCropParams.current?.aspectRatio !== aspectRatio;
      const orientationChanged = prevCropParams.current?.orientationSteps !== orientationSteps;
      const rotationChanged = prevCropParams.current?.rotation !== rotation || isDraggingRotation;

      let isMaximized = false;
      if (currentAdjCrop) {
        const referenceRotation = prevCropParams.current?.rotation ?? rotation;
        const maxCropForReference = calculateCenteredCrop(
          selectedImage.width,
          selectedImage.height,
          orientationSteps,
          A,
          referenceRotation
        );

        if (
          maxCropForReference &&
          Math.abs(currentAdjCrop.x - maxCropForReference.x) <= 2 &&
          Math.abs(currentAdjCrop.y - maxCropForReference.y) <= 2 &&
          Math.abs(currentAdjCrop.width - maxCropForReference.width) <= 2 &&
          Math.abs(currentAdjCrop.height - maxCropForReference.height) <= 2
        ) {
          isMaximized = true;
        }
      }

      if (!currentAdjCrop || orientationChanged) {
        nextPixelCrop = calculateCenteredCrop(
          selectedImage.width,
          selectedImage.height,
          orientationSteps,
          A,
          effectiveRotation
        );
      } else if (aspectChanged) {
        if (!aspectRatio) {
          nextPixelCrop = currentAdjCrop;
        } else {
          const curW = currentAdjCrop.width;
          const curH = currentAdjCrop.height;
          const curCx = currentAdjCrop.x + curW / 2;
          const curCy = currentAdjCrop.y + curH / 2;

          let newW = curW;
          let newH = curW / A;

          if (newH > curH) {
            newH = curH;
            newW = curH * A;
          }

          nextPixelCrop = {
            unit: 'px',
            x: Math.ceil(curCx - newW / 2),
            y: Math.ceil(curCy - newH / 2),
            width: Math.floor(newW),
            height: Math.floor(newH)
          };
        }

        if (!isCropWithinBounds(nextPixelCrop, W, H, effectiveRotation)) {
          nextPixelCrop = calculateCenteredCrop(
            selectedImage.width,
            selectedImage.height,
            orientationSteps,
            A,
            effectiveRotation
          );
        }
      } else if (isMaximized && rotationChanged) {
        nextPixelCrop = calculateCenteredCrop(
          selectedImage.width,
          selectedImage.height,
          orientationSteps,
          A,
          effectiveRotation
        );
      } else {
        const referenceRotation = prevCropParams.current?.rotation ?? rotation;
        const rotationDelta = rotationChanged ? effectiveRotation - referenceRotation : 0;

        nextPixelCrop = calculateAutoCropForRotation(
          selectedImage.width,
          selectedImage.height,
          orientationSteps,
          A,
          effectiveRotation,
          currentAdjCrop,
          rotationDelta
        );
      }

      if (isDraggingRotation) {
        if (nextPixelCrop) {
          const pc: PercentCrop = {
            unit: '%',
            x: (nextPixelCrop.x / W) * 100,
            y: (nextPixelCrop.y / H) * 100,
            width: (nextPixelCrop.width / W) * 100,
            height: (nextPixelCrop.height / H) * 100
          };
          setCrop(pc);
          lastValidCropRef.current = pc;
        }
      } else {
        prevCropParams.current = { rotation, aspectRatio, orientationSteps };

        // Opening the tool on an uncropped photo shows the whole frame
        // without writing it (isWholeFrame).
        if (
          nextPixelCrop &&
          !(currentAdjCrop === null && isWholeFrame(nextPixelCrop, W, H)) &&
          (!currentAdjCrop ||
            Math.abs(currentAdjCrop.x - nextPixelCrop.x) > 1 ||
            Math.abs(currentAdjCrop.y - nextPixelCrop.y) > 1 ||
            Math.abs(currentAdjCrop.width - nextPixelCrop.width) > 1 ||
            Math.abs(currentAdjCrop.height - nextPixelCrop.height) > 1)
        ) {
          setAdjustments((prev: Adjustments) => ({ ...prev, crop: nextPixelCrop }));
        }
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- reads only aspectRatio, crop, orientationSteps and rotation from adjustments, all listed; unrelated edits need no crop recalculation
  }, [
    adjustments.aspectRatio,
    adjustments.crop,
    adjustments.orientationSteps,
    adjustments.rotation,
    liveRotation,
    isCropping,
    selectedImage,
    setAdjustments
  ]);

  useEffect(() => {
    if (!isCropping || !selectedImage?.width) {
      setCrop(null);
      return;
    }

    if (liveRotation !== null && liveRotation !== undefined) {
      return;
    }

    const orientationSteps = adjustments.orientationSteps || 0;
    const isSwapped = orientationSteps === 1 || orientationSteps === 3;
    const cropBaseWidth = isSwapped ? selectedImage.height : selectedImage.width;
    const cropBaseHeight = isSwapped ? selectedImage.width : selectedImage.height;

    // An uncropped photo shows its full frame (or the frame its rotation and
    // ratio give) without that frame being written to the recipe (UXR4M-18).
    const pixelCrop = adjustments.crop ?? getEffectiveCrop();

    if (pixelCrop) {
      const pct: PercentCrop = {
        unit: '%',
        x: (pixelCrop.x / cropBaseWidth) * 100,
        y: (pixelCrop.y / cropBaseHeight) * 100,
        width: (pixelCrop.width / cropBaseWidth) * 100,
        height: (pixelCrop.height / cropBaseHeight) * 100
      };
      setCrop(pct);
      lastValidCropRef.current = pct;
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- reads only crop and orientationSteps from adjustments, both listed; unrelated edits must not re-derive the displayed crop
  }, [isCropping, adjustments.crop, adjustments.orientationSteps, selectedImage, liveRotation, getEffectiveCrop]);

  const handleCropChange = useCallback(
    (_pixelCrop: Crop, percentCrop: PercentCrop) => {
      if (!selectedImage) return;

      const orientationSteps = adjustments.orientationSteps || 0;
      const isSwapped = orientationSteps === 1 || orientationSteps === 3;
      const W = isSwapped ? selectedImage.height : selectedImage.width;
      const H = isSwapped ? selectedImage.width : selectedImage.height;
      const rotation = liveRotation !== null && liveRotation !== undefined ? liveRotation : adjustments.rotation || 0;

      const MIN_CROP_PX = 64;
      const minPctW = (MIN_CROP_PX / W) * 100;
      const minPctH = (MIN_CROP_PX / H) * 100;

      if (percentCrop.width < minPctW || percentCrop.height < minPctH) {
        return;
      }

      const toPixel = (pc: PercentCrop): Crop => ({
        unit: 'px',
        x: (pc.x / 100) * W,
        y: (pc.y / 100) * H,
        width: (pc.width / 100) * W,
        height: (pc.height / 100) * H
      });

      const resizeStart = cropResizeStartRef.current;
      if (resizeStart && isCtrlPressedRef.current) {
        const width = 2 * percentCrop.width - resizeStart.width;
        const height = 2 * percentCrop.height - resizeStart.height;
        if (width < minPctW || height < minPctH) {
          return;
        }

        const centered: PercentCrop = {
          unit: '%',
          x: resizeStart.x + resizeStart.width / 2 - width / 2,
          y: resizeStart.y + resizeStart.height / 2 - height / 2,
          width,
          height
        };

        const nextCrop = fitCropTowards(resizeStart, centered, (candidate) =>
          checkCropValid(toPixel(candidate), W, H, rotation)
        );

        setCrop(nextCrop);
        lastValidCropRef.current = nextCrop;
        return;
      }

      if (checkCropValid(toPixel(percentCrop), W, H, rotation)) {
        setCrop(percentCrop);
        lastValidCropRef.current = percentCrop;
        return;
      }

      if (!lastValidCropRef.current) {
        setCrop(percentCrop);
        lastValidCropRef.current = percentCrop;
        return;
      }

      if (!checkCropValid(toPixel(lastValidCropRef.current), W, H, rotation)) {
        const lv = lastValidCropRef.current;
        const cx = lv.x + lv.width / 2;
        const cy = lv.y + lv.height / 2;
        let lo = 0;
        let hi = 1;
        let healed: PercentCrop = lv;
        for (let i = 0; i < 15; i++) {
          const mid = (lo + hi) / 2;
          const factor = 1 - mid;
          const test: PercentCrop = {
            unit: '%',
            x: cx - (lv.width / 2) * factor,
            y: cy - (lv.height / 2) * factor,
            width: lv.width * factor,
            height: lv.height * factor
          };
          if (checkCropValid(toPixel(test), W, H, rotation)) {
            healed = test;
            hi = mid;
          } else {
            lo = mid;
          }
        }
        lastValidCropRef.current = healed;
      }

      const lastValid = lastValidCropRef.current;
      const oldL = lastValid.x;
      const oldT = lastValid.y;
      const oldR = lastValid.x + lastValid.width;
      const oldB = lastValid.y + lastValid.height;
      const oldW = lastValid.width;
      const oldH = lastValid.height;

      const newL = percentCrop.x;
      const newT = percentCrop.y;
      const newR = percentCrop.x + percentCrop.width;
      const newB = percentCrop.y + percentCrop.height;
      const newW = percentCrop.width;
      const newH = percentCrop.height;

      if (Math.abs(newW - oldW) < 1e-3 && Math.abs(newH - oldH) < 1e-3) {
        let finalCrop = { ...lastValid };

        const applyAxis = (axis: 'X' | 'Y') => {
          let low = 0,
            high = 1;
          let bestValid = { ...finalCrop };

          for (let i = 0; i < 15; i++) {
            const mid = (low + high) / 2;
            const testCrop = { ...finalCrop };

            if (axis === 'X') {
              testCrop.x = finalCrop.x + (percentCrop.x - lastValid.x) * mid;
            } else {
              testCrop.y = finalCrop.y + (percentCrop.y - lastValid.y) * mid;
            }

            if (checkCropValid(toPixel(testCrop), W, H, rotation)) {
              bestValid = { ...testCrop };
              low = mid;
            } else {
              high = mid;
            }
          }
          finalCrop = bestValid;
        };

        const dx = Math.abs(percentCrop.x - lastValid.x);
        const dy = Math.abs(percentCrop.y - lastValid.y);

        if (dx > dy) {
          applyAxis('X');
          applyAxis('Y');
        } else {
          applyAxis('Y');
          applyAxis('X');
        }

        setCrop(finalCrop);
        lastValidCropRef.current = finalCrop;
        return;
      }

      const lastRatio = oldW / oldH;
      const newRatio = newW / newH;
      const isProportional = adjustments.aspectRatio || Math.abs(lastRatio - newRatio) < 0.005;

      if (isProportional) {
        const oldCX = oldL + oldW / 2;
        const oldCY = oldT + oldH / 2;
        const newCX = newL + newW / 2;
        const newCY = newT + newH / 2;

        const dTL = Math.hypot(newL - oldL, newT - oldT);
        const dTR = Math.hypot(newR - oldR, newT - oldT);
        const dBL = Math.hypot(newL - oldL, newB - oldB);
        const dBR = Math.hypot(newR - oldR, newB - oldB);
        const dTC = Math.hypot(newCX - oldCX, newT - oldT);
        const dBC = Math.hypot(newCX - oldCX, newB - oldB);
        const dLC = Math.hypot(newL - oldL, newCY - oldCY);
        const dRC = Math.hypot(newR - oldR, newCY - oldCY);
        const dC = Math.hypot(newCX - oldCX, newCY - oldCY);

        const minD = Math.min(dTL, dTR, dBL, dBR, dTC, dBC, dLC, dRC, dC);

        let targetCrop: PercentCrop = { ...percentCrop };

        if (minD === dTL) {
          targetCrop = { unit: '%', x: oldL, y: oldT, width: newW, height: newH };
        } else if (minD === dTR) {
          targetCrop = { unit: '%', x: oldR - newW, y: oldT, width: newW, height: newH };
        } else if (minD === dBL) {
          targetCrop = { unit: '%', x: oldL, y: oldB - newH, width: newW, height: newH };
        } else if (minD === dBR) {
          targetCrop = { unit: '%', x: oldR - newW, y: oldB - newH, width: newW, height: newH };
        } else if (minD === dTC) {
          targetCrop = { unit: '%', x: oldCX - newW / 2, y: oldT, width: newW, height: newH };
        } else if (minD === dBC) {
          targetCrop = { unit: '%', x: oldCX - newW / 2, y: oldB - newH, width: newW, height: newH };
        } else if (minD === dLC) {
          targetCrop = { unit: '%', x: oldL, y: oldCY - newH / 2, width: newW, height: newH };
        } else if (minD === dRC) {
          targetCrop = { unit: '%', x: oldR - newW, y: oldCY - newH / 2, width: newW, height: newH };
        } else if (minD === dC) {
          targetCrop = { unit: '%', x: oldCX - newW / 2, y: oldCY - newH / 2, width: newW, height: newH };
        }

        const isValidInitially = checkCropValid(toPixel(targetCrop), W, H, rotation);

        if (newW <= oldW && isValidInitially) {
          setCrop(targetCrop);
          lastValidCropRef.current = targetCrop;
        } else {
          let low = 0;
          let high = 1;
          let bestValid = { ...lastValid };

          for (let i = 0; i < 15; i++) {
            const mid = (low + high) / 2;
            const testCrop: PercentCrop = {
              unit: '%',
              x: oldL + (targetCrop.x - oldL) * mid,
              y: oldT + (targetCrop.y - oldT) * mid,
              width: oldW + (targetCrop.width - oldW) * mid,
              height: oldH + (targetCrop.height - oldH) * mid
            };

            if (checkCropValid(toPixel(testCrop), W, H, rotation)) {
              bestValid = testCrop;
              low = mid;
            } else {
              high = mid;
            }
          }
          setCrop(bestValid);
          lastValidCropRef.current = bestValid;
        }
      } else {
        const eps = 1e-3;
        const tgtL = Math.abs(newL - oldL) < eps ? oldL : newL;
        const tgtT = Math.abs(newT - oldT) < eps ? oldT : newT;
        const tgtR = Math.abs(newR - oldR) < eps ? oldR : newR;
        const tgtB = Math.abs(newB - oldB) < eps ? oldB : newB;

        let currL = tgtL > oldL ? tgtL : oldL;
        let currT = tgtT > oldT ? tgtT : oldT;
        let currR = tgtR < oldR ? tgtR : oldR;
        let currB = tgtB < oldB ? tgtB : oldB;

        const expandEdge = (edge: 'L' | 'T' | 'R' | 'B', target: number) => {
          let low = 0,
            high = 1;
          const startVal = edge === 'L' ? currL : edge === 'T' ? currT : edge === 'R' ? currR : currB;
          let bestVal = startVal;

          for (let i = 0; i < 15; i++) {
            const mid = (low + high) / 2;
            const testVal = startVal + (target - startVal) * mid;

            const testCrop: PercentCrop = {
              unit: '%',
              x: edge === 'L' ? testVal : currL,
              y: edge === 'T' ? testVal : currT,
              width: (edge === 'R' ? testVal : currR) - (edge === 'L' ? testVal : currL),
              height: (edge === 'B' ? testVal : currB) - (edge === 'T' ? testVal : currT)
            };

            if (checkCropValid(toPixel(testCrop), W, H, rotation)) {
              bestVal = testVal;
              low = mid;
            } else {
              high = mid;
            }
          }

          if (edge === 'L') currL = bestVal;
          if (edge === 'T') currT = bestVal;
          if (edge === 'R') currR = bestVal;
          if (edge === 'B') currB = bestVal;
        };

        const expansions: Array<{ edge: 'L' | 'T' | 'R' | 'B'; target: number; delta: number }> = [];
        if (tgtL < oldL) expansions.push({ edge: 'L', target: tgtL, delta: oldL - tgtL });
        if (tgtT < oldT) expansions.push({ edge: 'T', target: tgtT, delta: oldT - tgtT });
        if (tgtR > oldR) expansions.push({ edge: 'R', target: tgtR, delta: tgtR - oldR });
        if (tgtB > oldB) expansions.push({ edge: 'B', target: tgtB, delta: tgtB - oldB });

        expansions.sort((a, b) => b.delta - a.delta);

        for (const exp of expansions) {
          expandEdge(exp.edge, exp.target);
        }

        const finalCrop: PercentCrop = {
          unit: '%',
          x: currL,
          y: currT,
          width: currR - currL,
          height: currB - currT
        };

        setCrop(finalCrop);
        lastValidCropRef.current = finalCrop;
      }
    },
    [selectedImage, adjustments.orientationSteps, adjustments.rotation, adjustments.aspectRatio, liveRotation, setCrop]
  );

  const handleCropComplete = useCallback(
    (_: Crop, pc: PercentCrop) => {
      if (!pc.width || !pc.height || !selectedImage?.width) {
        return;
      }
      if (liveRotation !== null && liveRotation !== undefined) {
        return;
      }

      const orientationSteps = adjustments.orientationSteps || 0;
      const isSwapped = orientationSteps === 1 || orientationSteps === 3;

      const baseW = isSwapped ? selectedImage.height : selectedImage.width;
      const baseH = isSwapped ? selectedImage.width : selectedImage.height;

      const newPixelCrop: Crop = pixelCropFromPercent(pc, baseW, baseH);
      // A crop the user drew, resized or moved: what later ratio changes fit
      // into. ReactCrop's report of the crop it was given equals the recipe's.
      const before = useEditorStore.getState().adjustments.crop;
      if (
        !(before === null && isWholeFrame(newPixelCrop, baseW, baseH)) &&
        JSON.stringify(newPixelCrop) !== JSON.stringify(before)
      ) {
        noteHandDrawnCrop(before, newPixelCrop);
      }

      setAdjustments((prev: Adjustments) => {
        // ReactCrop reports the frame it was first given as complete: the
        // whole frame of an uncropped photo is no crop (UXR4M-18).
        if (prev.crop === null && isWholeFrame(newPixelCrop, baseW, baseH)) return prev;
        if (JSON.stringify(newPixelCrop) !== JSON.stringify(prev.crop)) {
          return { ...prev, crop: newPixelCrop };
        }
        return prev;
      });
    },
    [selectedImage, adjustments.orientationSteps, setAdjustments, liveRotation]
  );

  if (!selectedImage) {
    return null;
  }

  const isZoomActionActive = !isPanningDisabled;
  // Sharp pixels from 200 % (pixelatedScale), as on the native display.
  const isMaxZoom = drawsSharpPixels(transformState.scale, pixelatedScaleRef.current);

  let cursorStyle = 'default';
  if (isPanningState && isMiddleMousePanning.current) {
    cursorStyle = 'grabbing';
  } else if (tatTarget !== null) {
    cursorStyle = isLevelsPicker(tatTarget) ? 'crosshair' : 'ns-resize';
  } else if ((isShiftPressed && !isCropping) || straightenDragLine) {
    cursorStyle = 'crosshair';
  } else if (isCtrlPressed && !isBrushActive && !isCropping) {
    cursorStyle = isCropPanningRef.current ? 'grabbing' : 'move';
  } else if (isZoomActionActive) {
    const fixed = lockedAxes(getTransformBounds(transformState.scale));
    if (isPanningState && !(fixed.x && fixed.y)) {
      cursorStyle = 'grabbing';
    } else if (Math.abs(transformState.scale - 1) >= 0.01) {
      // Also below fit (a level such as 100 % of a small photograph).
      cursorStyle = 'zoom-out';
    } else {
      cursorStyle = 'zoom-in';
    }
  }

  const isWgpuActive = appSettings?.useWgpuRenderer !== false && (hasRenderedFirstFrame || holdingNativeFrame);
  // Read by applyTransform; a hint already set lapses within its settle time.
  browserFramesRef.current = !isWgpuActive;
  nativeZoomSupportedRef.current =
    osPlatform === 'macos' && isWgpuActive && hasRenderedFirstFrame && !isCropping && !nativeMultiView;
  // Both panes draw the same snapped pan (side by side's before pane too).
  const shownView = shownTransform(transformState);
  const zoomTarget = animationTargetRef.current?.scale ?? transformState.scale;
  // The before pane only navigates: the zoom and pan cursors of the viewer.
  const beforePaneCursor =
    isPanningState && (isMiddleMousePanning.current || isZoomActionActive)
      ? 'grabbing'
      : isZoomActionActive
        ? Math.abs(transformState.scale - 1) >= 0.01
          ? 'zoom-out'
          : 'zoom-in'
        : undefined;
  // Cropping shows one photograph. A held or toggled whole before keeps the
  // panes (its before then fills the after pane too), so nothing moves.
  const sideBySideShown =
    splitView && splitOrientation === 'side-by-side' && !isCropping && canRenderSource(selectedImage);
  // The before pane mirrors the after pane: a wheel over it zooms both
  // about the same point of the photograph.
  const forwardBeforePaneWheel = (event: React.WheelEvent<HTMLDivElement>) => {
    const pane = beforePaneRef.current?.getBoundingClientRect();
    const viewer = imageContainerRef.current;
    if (!pane || !viewer) return;
    const dx = viewer.getBoundingClientRect().left - pane.left;
    viewer.dispatchEvent(
      new WheelEvent('wheel', {
        bubbles: true,
        cancelable: true,
        clientX: event.clientX + dx,
        clientY: event.clientY,
        screenX: event.screenX + dx,
        screenY: event.screenY,
        deltaX: event.deltaX,
        deltaY: event.deltaY,
        deltaZ: event.deltaZ,
        deltaMode: event.deltaMode,
        ctrlKey: event.ctrlKey,
        shiftKey: event.shiftKey,
        altKey: event.altKey,
        metaKey: event.metaKey
      })
    );
  };
  const hasRenderedAnyPreview = hasRenderedFirstFrame || !!finalPreviewUrl;

  return (
    <div className={clsx('flex-1 flex flex-col relative overflow-hidden min-h-0 rounded-none p-0 gap-0')}>
      {hasRenderedAnyPreview && <div className="hidden" data-bench-id="editor-first-frame" />}

      <div className="flex-1 flex flex-row min-h-0">
        {/* Side by side: the before pane, as large as the viewer (the after
          pane) and placed alike; the native display draws into it, Linux
          shows its browser before here. Wheel zoom here zooms both. */}
        {sideBySideShown && (
          <div
            ref={beforePaneRef}
            className="flex-1 min-w-0 relative overflow-hidden"
            style={{
              cursor: beforePaneCursor,
              backgroundColor: isWgpuActive ? undefined : viewerBackgroundCss(viewerBackground)
            }}
            data-testid="before-pane"
            data-surroundings-mirror=""
            onContextMenu={handleViewerContextMenu}
            onWheel={forwardBeforePaneWheel}
            onPointerDown={handleBeforePanePointerDown}
            onPointerMove={handlePointerMove}
            onPointerUp={handlePointerUp}
            onPointerCancel={handlePointerUp}
            onClick={handleClick}
          >
            {!isWgpuActive && selectedImage && (
              <BrowserBeforePane
                path={selectedImage.path}
                adjustments={adjustments}
                size={imageRenderSize}
                transform={shownView}
                zoomTarget={zoomTarget}
                enabled={canRenderSource(selectedImage)}
                decoded={selectedImage.isDecoded}
                sharp={drawsSharpPixels(shownView.scale, pixelatedScaleRef.current)}
              />
            )}
          </div>
        )}
        <div
          className={clsx('flex-1 min-w-0 relative overflow-hidden touch-none', 'rounded-none')}
          style={{
            cursor: cursorStyle,
            backgroundColor: viewerPaintsBackground({ nativeFrame: isWgpuActive, nativeMultiView })
              ? viewerBackgroundCss(viewerBackground, isCropping ? surroundingsBrightness : 1)
              : undefined
          }}
          data-surroundings-clip=""
          data-surroundings-protect-pane={isWgpuActive || nativeMultiView || isCropping || undefined}
          onContextMenu={handleViewerContextMenu}
          ref={imageContainerRef}
          onPointerDownCapture={cameraPreviewShown ? undefined : handlePointerDown}
          onPointerMove={cameraPreviewShown ? undefined : handlePointerMove}
          onPointerUp={handlePointerUp}
          onPointerCancel={handlePointerUp}
          onClick={cameraPreviewShown ? undefined : handleClick}
        >
          {/* View only (Shift+\): the pointer never reaches the tools on the
            edit while its camera JPEG is in its place (the container's own
            gestures are off too). */}
          {cameraPreviewShown && <div className="studio-camera-preview-blocker" aria-hidden="true" />}
          <CameraPreview />
          {showSpinner && (
            <div
              className={clsx(
                'absolute inset-0 bg-bg-secondary/80 flex items-center justify-center z-50 transition-opacity duration-300',
                isLoaderVisible ? 'opacity-100' : 'opacity-0 pointer-events-none'
              )}
            >
              <Loader2 size={48} className="animate-spin text-accent" />
            </div>
          )}

          {osPlatform === 'linux' && (
            // The photograph outside the zoomed viewer: the mask and tool
            // canvases in it make WebKitGTK composite the viewer, rasterised
            // at the fit size and magnified (a 100 % view far softer than the
            // export). Moved with the viewer (`applyTransform`); nothing in it
            // is composited at rest, so it is painted at the zoom.
            <div
              ref={registerPhotoPane}
              className="absolute inset-0 origin-top-left pointer-events-none"
              style={{
                transform: `translate(${shownView.positionX}px, ${shownView.positionY}px) scale(${shownView.scale})`
              }}
            />
          )}
          <div
            ref={contentRef}
            className="w-full h-full flex items-center justify-center origin-top-left"
            style={{
              // No `will-change` here: `applyTransform` sets it only while the
              // view moves (utils/layerWhileMoving.ts).
              transform: `translate(${shownView.positionX}px, ${shownView.positionY}px) scale(${shownView.scale})`
            }}
          >
            <div
              aria-hidden="true"
              data-surroundings-photo=""
              className="pointer-events-none absolute"
              style={{
                left: imageRenderSize.offsetX,
                top: imageRenderSize.offsetY,
                width: imageRenderSize.width,
                height: imageRenderSize.height
              }}
            />
            <ImageCanvas
              appSettings={appSettings}
              activeMaskContainerId={activeMaskContainerId}
              activeMaskId={activeMaskId}
              adjustments={adjustments}
              brushSettings={brushSettings}
              cropSelection={cropSelection}
              finalPreviewUrl={finalPreviewUrl}
              handleCropComplete={handleCropComplete}
              imageRenderSize={imageRenderSize}
              interactivePatch={interactivePatch}
              isCropping={isCropping}
              isMaskControlHovered={isMaskControlHovered}
              isMasking={isMasking}
              isStraightenActive={isStraightenActive}
              isRotationActive={isRotationActive}
              isSliderDragging={isSliderDragging}
              maskOverlayUrl={maskOverlayUrl}
              onGenerateAiMask={handleGenerateAiMask}
              onLiveMaskPreview={handleLiveMaskPreview}
              onSelectMask={(id) => setEditor({ activeMaskId: id })}
              onStraighten={handleStraighten}
              selectedImage={selectedImage}
              setCrop={handleCropChange}
              setIsMaskHovered={setIsMaskHovered}
              setIsMaskTouchInteracting={setIsMaskTouchInteracting}
              showOriginal={showOriginal}
              uncroppedAdjustedPreviewUrl={uncroppedAdjustedPreviewUrl}
              updateSubMask={updateSubMaskLocal}
              isWbPickerActive={isWbPickerActive}
              onWbPicked={handleWbPicked}
              setAdjustments={setAdjustments}
              overlayRotation={overlayRotation}
              overlayMode={overlayMode}
              cursorStyle={cursorStyle}
              isMaxZoom={isMaxZoom}
              liveRotation={liveRotation}
              transformState={transformState}
              zoomTarget={zoomTarget}
              photoHost={osPlatform === 'linux' ? photoPane : null}
              hasRenderedFirstFrame={hasRenderedFirstFrame}
              maskHitTestRef={maskHitTestRef}
            />
          </div>
          {straightenDragLine && (
            <svg className="absolute inset-0 pointer-events-none z-[100]" style={{ width: '100%', height: '100%' }}>
              <line
                x1={straightenDragLine.start.x}
                y1={straightenDragLine.start.y}
                x2={straightenDragLine.end.x}
                y2={straightenDragLine.end.y}
                stroke="#0ea5e9"
                strokeWidth="2"
                strokeDasharray="4 4"
              />
            </svg>
          )}
        </div>
      </div>
      {/* Beside the viewer, not in it: its pointer handlers (pan, tools)
          must not see drags of the divider. The viewer fills this box. */}
      {(isWgpuActive || osPlatform === 'linux') && !isCropping && canRenderSource(selectedImage) && (
        <SplitViewOverlay />
      )}
      {canRenderSource(selectedImage) && <ViewerBeforeBadge />}
    </div>
  );
}
