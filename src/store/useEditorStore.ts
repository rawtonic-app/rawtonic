import { create } from 'zustand';
import { DEFAULT_BRUSH_SIZE } from '../utils/brushSize';
import { Adjustments, INITIAL_ADJUSTMENTS } from '../utils/adjustments';
import { SelectedImage, WaveformData, BrushSettings, HistogramData } from '../components/ui/AppProperties';
import { ImageDimensions } from '../hooks/useImageRenderSize';
import { ToolType } from '../components/panel/right/Masks';
import type { OverlayMode } from '../components/panel/editor/overlays/CompositionOverlays';
import { maskOverlayAfterEdit, type MaskOverlayAuto, type NativeMaskOverlay } from '../utils/maskDisplay';
import type { OutputColorSpace } from '../components/ui/ExportImportProperties';
import type { LayerSolo } from '../utils/layerSolo';
import type { SharpenView } from '../utils/sharpenView';
import type { ClippingView } from '../utils/clippingView';
import { referenceForHistoryEntry, rememberCropReference, type CropReference } from '../utils/cropReference';
import type { ColorRangePick, ColorTarget, ColorTargetMeasure } from '../utils/colorTarget';
import { DEFAULT_SPLIT_POSITION, type SplitOrientation } from '../utils/beforeAfter';
import { historyOrders, setHistoryOrders, inheritHistoryOrders, newEditOrder } from '../utils/undoOrder';
import { noteEdit } from '../components/contribute/usageStats';
import { COMMIT_INTERVAL_MS } from '../utils/sliderDraft';

export interface InteractivePatch {
  url: string;
  normX: number;
  normY: number;
  normW: number;
  normH: number;
}

interface BaseRenderSize extends ImageDimensions {
  containerHeight: number;
  containerWidth: number;
  offsetX: number;
  offsetY: number;
  /** Proof margin around the fitted photograph, CSS px (0 or missing when off). */
  margin?: number;
}

export interface FinalPreview {
  url: string;
  lossless: boolean;
  fullZoom: boolean;
  /** Where the recipe it was developed from places the photograph
   * (`placementSignature`); unknown for a frame from elsewhere. */
  framing?: string;
}

/** Linux at 100 % and closer: the settled frame of the visible region
 * (lossless), drawn over `finalPreview` (the last whole frame) when both
 * have the same `framing`. */
export interface FinalRegion extends InteractivePatch {
  path: string;
  framing?: string;
  /** The recipe its request sent (`useRegionBackdrop` develops a whole
   * frame of it when the last one places the photograph otherwise). */
  recipe?: Adjustments;
}

interface EditorState {
  // Core Image & Adjustments
  selectedImage: SelectedImage | null;
  adjustments: Adjustments;
  previewOverride: Adjustments | null;

  // History State
  history: Adjustments[];
  historyIndex: number;
  historyPending: boolean;

  // Previews & Overlays
  finalPreview: FinalPreview | null;
  finalRegion: FinalRegion | null;
  /** Counts the viewer's settled zooms and pans (100 ms after the last move). */
  viewSettled: number;
  /** Counts the zoom commands (Fit, 100 %, zoom in/out, from the keys or the
   * toolbar), also one that asks for the zoom the viewer already shows. */
  zoomRequests: number;
  /** The live transform and its fitted CSS pixels per photo pixel, only for
   * the zoom controls. The settled transform is kept separately in zoom. */
  viewerZoom: { scale: number; fitScale: number; dpr: number } | null;
  /** Preview target at one device pixel per photo pixel or closer. */
  browserFullZoom: boolean;
  /** Counts finished (not dragged) preview frames, native or JPEG. */
  previewFrames: number;
  uncroppedAdjustedPreviewUrl: string | null;
  interactivePatch: InteractivePatch | null;
  showOriginal: boolean;
  /** The tool whose per-tool before shows (its reset in `previewOverride`
   * only, while its reset button is held); null: none. */
  toolBefore: string | null;
  /** Before/after split view; it stays on from photograph to photograph. */
  splitView: boolean;
  splitOrientation: SplitOrientation;
  /** The split's divider as a share (0–1) of the viewer's width or height; kept for the session. */
  splitPosition: number;
  /** The snapshot Before/After compares with (`utils/beforeSnapshot`); null: the unedited photograph. */
  beforeSnapshot: { path: string; id: string } | null;
  /** The snapshot (id) whose before the native split shows now; null: the unedited photograph. */
  splitBeforeShows: string | null;

  // Analytics
  histogram: HistogramData | null;
  waveform: WaveformData | null;
  /** The analytics generation of the shown histogram and scopes (`analytics-update`): samples of another frame are dropped (utils/scopeSamples). */
  scopesGeneration: number | null;
  /** The layer whose mask the shown histogram and scopes counted (`analytics-update`); null: the whole photo. */
  scopesLayer: string | null;
  /** The layer the native side was asked to count for those scopes (null: none). */
  scopesAskedLayer: string | null;
  isWaveformVisible: boolean;
  activeWaveformChannel: string;
  waveformHeight: number;

  // Interaction State
  isSliderDragging: boolean;
  grainSliderDrag: 'amount' | 'detail' | null;
  /** The open RAW is being developed again for AI Denoise. */
  aiDenoiseBusy: boolean;
  zoom: number;
  displaySize: ImageDimensions;
  previewSize: ImageDimensions;
  baseRenderSize: BaseRenderSize;
  originalSize: ImageDimensions;

  // Tools State
  isRotationActive: boolean;
  overlayMode: OverlayMode;
  overlayRotation: number;
  isStraightenActive: boolean;
  isWbPickerActive: boolean;
  /** Targeted Adjustment Tool target, or null when the tool is off. */
  tatTarget: import('../utils/targetedAdjustment').TatTarget | null;
  /** The colour mixer channel the last targeted drag acted on most. */
  tatFocus: string | null;
  /** The Levels channel shown (its pickers set that channel's points). */
  levelsChannel: import('../utils/levels').LevelChannel;
  /** The latest Levels picker press (each press takes the next value;
   * turning a picker off or on voids the presses before it). A picker's
   * sample applies only while its press still holds this value. */
  levelsPickerPress: number;
  /** The point curve channel the curve panel shows (and the targeted
   * curve moves). */
  curveChannel: import('../utils/targetedAdjustment').CurveChannel;
  /** The curve input level (0–255) under the targeted curve's pointer,
   * marked on the curve; null when the pointer is off the photo. */
  tatCurveMarker: number | null;
  /** Spot removal tool: on/off, the selected spot and the settings new
   * spots get (and the selected one shows). */
  isSpotToolActive: boolean;
  activeSpotId: string | null;
  /** Lightroom's Remove tool modes: content-aware remove (an AI patch), heal, clone.
   * `detectObjects` (Remove only): a click or box selects an object with the
   * object mask model and removes it, instead of painting the area. */
  spotSettings: {
    /** `redEye`: red eye and pet eye corrections (`redEyeSettings`). */
    mode: 'remove' | 'heal' | 'clone' | 'redEye';
    size: number;
    feather: number;
    opacity: number;
    detectObjects?: boolean;
    /** Heal: a spot that crosses strong edges is filled with Remove
     * instead (crates/engine/src/spot_removal.rs, `crosses_edges`); on
     * unless turned off. */
    fillAcrossEdges?: boolean;
    /** Detect objects: brush loosely over the object (Lightroom's way) or
     * draw a box around it; a click selects in both. */
    objectSelect?: 'brush' | 'box';
  };
  /** Lightroom's Visualize Spots: the band-pass view under the spots. */
  spotVisualize: { on: boolean; sensitivity: number };
  /** Find Dust's preview (Lightroom's Dust > Apply): the dust spots found
   * at the spot sensitivity, drawn on the photo until Apply or Cancel; null
   * when off. `facesChecked`: faces were left out (face models installed). */
  dustPreview: { spots: Array<{ x: number; y: number; radius: number }>; facesChecked: boolean; busy: boolean } | null;
  /** Red eye mode of the spot tool: what new corrections get (and the
   * selected one shows). `size`: radius of the circle a click searches
   * (a drag sizes it), mask-frame pixels. */
  redEyeSettings: {
    kind: 'red' | 'pet';
    size: number;
    pupilSize: number;
    darken: number;
    catchlight: boolean;
  };
  /** The face retouch's blemishes on the photograph (Retouch tab). */
  showFaceBlemishes: boolean;
  /** The face retouch's protection brush (Retouch tab): painting on the
   * photograph, erasing, and what new strokes get (`size`: radius in
   * mask-frame pixels; `feather`: 0–100 % of it). */
  faceProtect: { painting: boolean; erase: boolean; size: number; feather: number };
  /** The protected areas shown on the photograph (always while painting). */
  showFaceProtection: boolean;
  /** Colour editor picker: 'new' adds a range, an id re-samples that range;
   * 'target' samples a target colour, 'target:<id>' also moves that range
   * onto it (utils/colorRanges `isTargetPick`). */
  colorPickerTarget: string | null;
  /** The Negative tool's film base picker (the white balance picker's
   * click path). */
  filmBasePicking: boolean;
  /** The colour editor's target colour (view state, never in the recipe;
   * kept across photographs so a colour sampled in one can be used in
   * another). */
  colorTarget: ColorTarget | null;
  /** Colour editor ranges (`photo|layer|range id`) last picked through a
   * strong change of the ranges themselves (utils/colorTarget
   * `inverseGain`): their sampled colour, and so a target's readout, is
   * uncertain. View state. */
  colorPicksThroughRanges: string[];
  /** The renderer's sample at each colour editor range's pick
   * (`photo|layer|range id`, utils/colorRanges `rangeInputFor`): the point,
   * the range's colour it set and the colour entering the ranges there.
   * View state. */
  colorRangeInputs: Record<string, ColorRangePick>;
  /** The renderer's measured result at the targeted range's pick (utils/
   * colorRanges `measureColorTarget`), for the recipe it was measured with.
   * View state. */
  colorTargetMeasure: ColorTargetMeasure | null;
  /** The mask layer the picker edits, or null for the photo. */
  colorPickerLayer: string | null;
  /** The colour editor range shown in the tool. */
  activeColorRangeId: string | null;
  /** View only, never in the recipe: the colour range whose selection is
   * shown, and the clipping warnings (red for clipped highlights, blue for
   * clipped shadows; J switches both, utils/clippingWarnings). */
  colorRangeShow: string | null;
  clipHighlights: boolean;
  clipShadows: boolean;
  /** View only: one layer or component shown alone (utils/layerSolo). */
  layerSolo: LayerSolo | null;
  /** View only: the sharpening view while Option drags a Sharpening slider
   * (utils/sharpenView). */
  sharpenView: SharpenView | null;
  /** View only: the clipping view while Option drags a tone slider
   * (utils/clippingView); it hides the clipping warnings while it shows. */
  clippingView: ClippingView | null;
  /** View only: soft proofing (Lightroom's Soft Proofing) shows the photo as
   * an export in `softProofSpace` would look; the warning marks colours
   * outside that space. */
  softProof: boolean;
  softProofSpace: OutputColorSpace;
  softProofWarning: boolean;
  isGuidedPerspectiveActive: boolean;
  liveRotation: number | null;
  /** The last Auto straighten answer applied (rotation and the crop object
   * fitted to it): the crop tool keeps that crop as it is. */
  autoStraightened: { rotation: number; crop: Adjustments['crop'] } | null;
  /** What a crop ratio change fits into (utils/cropReference): the crop
   * drawn by hand or the whole photo, never saved. */
  cropReference: CropReference | null;
  brushSettings: BrushSettings | null;
  /** The tool settings popover is open at the pointer (right-click with a
   * brush or the spot tool): the brush ring stays where the right-click was,
   * so size and feather changes show on the photo while the pointer is over
   * the popover. */
  toolPopoverOpen: boolean;

  // Masks & AI
  activeMaskContainerId: string | null;
  activeMaskId: string | null;
  /** The component picked in the layer's component list (or just added to
   * the layer): Delete removes it instead of the whole layer. Null after a
   * layer is selected. */
  focusedMaskComponentId: string | null;
  isMaskControlHovered: boolean;
  /** A slider that shapes the mask itself (luma range) is dragged: the mask
   * is shown instead of hidden as for adjustment sliders (Capture One). */
  isMaskRangeDragging: boolean;
  isGeneratingAiMask: boolean;
  hasRenderedFirstFrame: boolean;
  /** While the next photograph opens, its predecessor's native frame stays
   * on screen (no placeholder) until the first new frame or a timeout. */
  holdingNativeFrame: boolean;
  /** The native display shows this photograph's cached thumbnail (a still
   * preview, marked as such) until its first developed frame. */
  stillPreview: string | null;
  /** View only (Shift+\): the native display shows this photograph's
   * camera JPEG in place of the edit (`utils/cameraPreview`); null: the
   * edit. Never in the recipe or the history. */
  cameraPreview: { path: string } | null;
  /** Stepping from one ready photograph to the next: the tool panels keep
   * their look (not dimmed, histogram kept) until the next photograph's
   * values arrive and replace them in place; they stay inert meanwhile.
   * See `panelsShowReady`. */
  panelsHeld: boolean;
  /** The native display shows the uncropped crop-editing frame. */
  nativeCropFrame: boolean;
  /** One tool's copied values (Capture One's per-tool copy/apply). */
  toolClipboard: { tool: string; source: string; values: Partial<Adjustments> } | null;
  /** The mask overlay the native display draws with each preview. */
  nativeMaskOverlay: NativeMaskOverlay | null;
  /** M with the select tool shows the selected layer's mask (mask tools show
   * it anyway). */
  showMaskWithSelectTool: boolean;
  /** Lightroom's automatic mask overlay (`MaskOverlayAuto`). */
  maskOverlayAuto: MaskOverlayAuto;
  /** Develop shows a tab that does not edit masks (Color, Detail, Crop,
   * Retouch): the overlay shows only while a mask is drawn there. Kept
   * apart from `maskOverlayAuto`, which edits in those tabs still move. */
  maskOverlayOutsideMaskTab: boolean;
  /** The layer whose luma range the eyedropper sets from the photo, or null
   * when it is off (Lightroom's Luminance Range sampling). */
  lumaPickerLayer: string | null;
  /** A new linear or radial component waiting to be drawn: the first drag
   * on the photo draws it (Lightroom, Capture One); a click keeps its
   * default shape. Never part of the recipe. */
  shapeDrawTarget: string | null;
  patchesSentToBackend: Set<string>;

  // Clipboard
  /** The settings copied (only those chosen: `settingsClipboard`). */
  copiedAdjustments: Adjustments | null;
  /** The photograph they were copied from. */
  copiedFrom: string | null;
  /** The photograph open before this one (Lightroom's Previous). */
  previousPhoto: string | null;
  /** Its size as it was shown (drawn masks leave a photo with its frame). */
  previousPhotoSize: { width: number; height: number } | null;

  // Actions
  setEditor: (updater: Partial<EditorState> | ((state: EditorState) => Partial<EditorState>)) => void;

  /** Arms or turns off a Levels picker (a new `target` in `tatTarget`) and
   * voids every sample of an earlier press: only the latest one applies. */
  setTatTarget: (target: EditorState['tatTarget']) => void;
  /** `order`: the undo order of a batch step this entry is the open
   * photograph's part of (appUndo.ts; default: a new edit's). */
  pushHistory: (newAdjustments: Adjustments, order?: number) => void;
  undo: () => void;
  redo: () => void;
  resetHistory: (initialState: Adjustments) => void;
  goToHistoryIndex: (index: number) => void | Promise<void>;
}

/** Whether the tool panels look ready (controls not dimmed): the open
 * photograph is ready, or the next one is still loading after a ready one
 * (`panelsHeld`; the panels are inert then). Actions still check
 * `selectedImage.isReady`. */
export const panelsShowReady = (state: Pick<EditorState, 'selectedImage' | 'panelsHeld'>) =>
  Boolean(state.selectedImage && (state.selectedImage.isReady || state.panelsHeld));

/** The open photograph's unsaved recipe for an export or size estimate. While
 * the next photograph loads, `adjustments` still hold the previous one's, so
 * only a ready photograph names itself; the export then reads saved recipes. */
export const currentEditForExport = (state: Pick<EditorState, 'selectedImage' | 'adjustments'>) =>
  state.selectedImage?.isReady
    ? { currentEditPath: state.selectedImage.path, currentEditAdjustments: state.adjustments }
    : { currentEditPath: null, currentEditAdjustments: null };

export const useEditorStore = create<EditorState>((set, get) => ({
  selectedImage: null,
  adjustments: INITIAL_ADJUSTMENTS,
  previewOverride: null,
  history: [INITIAL_ADJUSTMENTS],
  historyIndex: 0,
  historyPending: false,

  finalPreview: null,
  finalRegion: null,
  viewSettled: 0,
  zoomRequests: 0,
  viewerZoom: null,
  browserFullZoom: false,
  previewFrames: 0,
  uncroppedAdjustedPreviewUrl: null,
  showOriginal: false,
  toolBefore: null,
  splitView: false,
  splitOrientation: 'left-right',
  splitPosition: DEFAULT_SPLIT_POSITION,
  beforeSnapshot: null,
  splitBeforeShows: null,
  histogram: null,
  waveform: null,
  scopesGeneration: null,
  scopesLayer: null,
  scopesAskedLayer: null,
  isWaveformVisible: false,
  activeWaveformChannel: 'luma',
  waveformHeight: 220,

  isSliderDragging: false,
  grainSliderDrag: null,
  aiDenoiseBusy: false,
  interactivePatch: null,
  activeMaskContainerId: null,
  activeMaskId: null,
  focusedMaskComponentId: null,

  zoom: 1,
  displaySize: { width: 0, height: 0 },
  previewSize: { width: 0, height: 0 },
  baseRenderSize: { width: 0, height: 0, offsetX: 0, offsetY: 0, containerWidth: 0, containerHeight: 0 },
  originalSize: { width: 0, height: 0 },

  isRotationActive: false,
  overlayMode: 'thirds',
  overlayRotation: 0,
  isStraightenActive: false,
  isWbPickerActive: false,
  tatTarget: null,
  tatFocus: null,
  levelsChannel: 'rgb',
  levelsPickerPress: 0,
  curveChannel: 'luma',
  tatCurveMarker: null,
  isSpotToolActive: false,
  activeSpotId: null,
  spotSettings: { mode: 'heal', size: 60, feather: 0, opacity: 100 },
  spotVisualize: { on: false, sensitivity: 50 },
  dustPreview: null,
  redEyeSettings: { kind: 'red', size: 40, pupilSize: 50, darken: 50, catchlight: true },
  showFaceBlemishes: false,
  faceProtect: { painting: false, erase: false, size: 30, feather: 50 },
  showFaceProtection: false,
  colorPickerTarget: null,
  filmBasePicking: false,
  colorTarget: null,
  colorPicksThroughRanges: [],
  colorRangeInputs: {},
  colorTargetMeasure: null,
  colorPickerLayer: null,
  activeColorRangeId: null,
  colorRangeShow: null,
  layerSolo: null,
  sharpenView: null,
  clippingView: null,
  clipHighlights: false,
  clipShadows: false,
  softProof: false,
  softProofSpace: 'srgb',
  softProofWarning: false,
  isGuidedPerspectiveActive: false,
  liveRotation: null,
  autoStraightened: null,
  cropReference: null,

  brushSettings: { size: DEFAULT_BRUSH_SIZE, feather: 50, tool: ToolType.Brush },
  toolPopoverOpen: false,
  copiedAdjustments: null,
  copiedFrom: null,
  previousPhoto: null,
  previousPhotoSize: null,

  isGeneratingAiMask: false,
  isMaskControlHovered: false,
  isMaskRangeDragging: false,
  hasRenderedFirstFrame: false,
  holdingNativeFrame: false,
  stillPreview: null,
  cameraPreview: null,
  panelsHeld: false,
  nativeCropFrame: false,
  toolClipboard: null,
  nativeMaskOverlay: null,
  showMaskWithSelectTool: false,
  maskOverlayAuto: 'auto',
  maskOverlayOutsideMaskTab: false,
  lumaPickerLayer: null,
  shapeDrawTarget: null,
  patchesSentToBackend: new Set<string>(),

  setEditor: (updater) => set((state) => (typeof updater === 'function' ? updater(state) : updater)),

  setTatTarget: (target) =>
    set((state) =>
      state.tatTarget === target ? state : { tatTarget: target, levelsPickerPress: state.levelsPickerPress + 1 }
    ),

  pushHistory: (newAdj, batchOrder) => {
    cancelScheduledHistory();
    heldHistory = null;
    // Usage statistics (only while switched on): the tools this step used.
    noteEdit(get().history[get().historyIndex], newAdj);
    rememberCropReference(get().selectedImage?.path, newAdj, get().cropReference);
    const order = batchOrder ?? newEditOrder();
    set((state) => {
      const newHistory = state.history.slice(0, state.historyIndex + 1);
      newHistory.push(newAdj);
      const orders = [...historyOrders(state.history).slice(0, state.historyIndex + 1), order];
      if (newHistory.length > 50) {
        newHistory.shift();
        orders.shift();
      }
      setHistoryOrders(newHistory, orders);
      return { history: newHistory, historyIndex: newHistory.length - 1, historyPending: false };
    });
  },

  undo: () => {
    debouncedSetHistory.flush();
    set((state) => {
      if (state.historyIndex > 0) {
        const newIndex = state.historyIndex - 1;
        return {
          historyIndex: newIndex,
          adjustments: state.history[newIndex],
          cropReference: referenceForHistoryEntry(
            state.cropReference,
            state.selectedImage?.path,
            state.adjustments,
            state.history[newIndex]
          )
        };
      }
      return state;
    });
  },

  redo: () => {
    // A pending edit branches history and invalidates the old redo chain.
    debouncedSetHistory.flush();
    set((state) => {
      if (state.historyIndex < state.history.length - 1) {
        const newIndex = state.historyIndex + 1;
        return {
          historyIndex: newIndex,
          adjustments: state.history[newIndex],
          cropReference: referenceForHistoryEntry(
            state.cropReference,
            state.selectedImage?.path,
            state.adjustments,
            state.history[newIndex]
          )
        };
      }
      return state;
    });
  },

  resetHistory: (initialState) => {
    cancelScheduledHistory();
    heldHistory = null;
    set({
      history: [initialState],
      historyIndex: 0,
      historyPending: false,
      adjustments: initialState
    });
  },

  goToHistoryIndex: (index) => {
    // Flushing at the 50-entry limit can shift indexes. Keep the clicked entry.
    const target = get().history[index];
    if (!target) return;
    debouncedSetHistory.flush();
    if (groupHistory && get().history.includes(target)) return groupHistory(target);
    set((state) => {
      const currentIndex = state.history.indexOf(target);
      if (currentIndex >= 0) {
        return {
          historyIndex: currentIndex,
          adjustments: target,
          cropReference: referenceForHistoryEntry(
            state.cropReference,
            state.selectedImage?.path,
            state.adjustments,
            target
          )
        };
      }
      // The clicked snapshot was evicted by the size cap or the new branch.
      // Record returning to it, retaining the just-committed edit for Undo.
      const order = newEditOrder();
      const history = [...state.history, target].slice(-50);
      setHistoryOrders(history, [...historyOrders(state.history), order].slice(-50));
      return {
        history,
        historyIndex: history.length - 1,
        adjustments: target,
        cropReference: referenceForHistoryEntry(
          state.cropReference,
          state.selectedImage?.path,
          state.adjustments,
          target
        )
      };
    });
  }
}));

// While Edit All is active a History click also travels the other photos.
let groupHistory: ((target: Adjustments) => Promise<void>) | null = null;
export function registerGroupHistory(travel: (target: Adjustments) => Promise<void>) {
  groupHistory = travel;
  return () => {
    if (groupHistory === travel) groupHistory = null;
  };
}

// The store owns pending history so every navigation path can settle it.
// Slider edits still coalesce, but Undo is available from the first edit.
// Allow for the initial auto-repeat delay before recovering from a lost key-up.
const KEYBOARD_GROUP_IDLE_MS = 2000;
let scheduledHistory: {
  adjustments: Adjustments;
  control: Element | null;
  timer: ReturnType<typeof setTimeout> | null;
} | null = null;

function cancelScheduledHistory() {
  if (scheduledHistory?.timer != null) clearTimeout(scheduledHistory.timer);
  scheduledHistory = null;
}

function flushScheduledHistory() {
  if (scheduledHistory) useEditorStore.getState().pushHistory(scheduledHistory.adjustments);
}

function timeKeyboardGroup(control: Element, delay: number) {
  if (scheduledHistory?.control !== control) return;
  if (scheduledHistory.timer !== null) clearTimeout(scheduledHistory.timer);
  scheduledHistory.timer = setTimeout(flushScheduledHistory, delay);
}

function scheduleHistory(adjustments: Adjustments, control: Element | null = null) {
  cancelScheduledHistory();
  scheduledHistory = {
    adjustments,
    control,
    // Keyboard edits arm their timer after the synchronous update in group().
    timer: control ? null : setTimeout(flushScheduledHistory, 500)
  };
}

// The latest edit of a drag in progress (`isSliderDragging`): a drag is one
// history step however long it pauses; it is scheduled when the drag ends.
let heldHistory: Adjustments | null = null;
let editingControl: Element | null = null;
export const debouncedSetHistory = Object.assign(
  (adjustments: Adjustments) => {
    if (useEditorStore.getState().isSliderDragging) {
      // An edit scheduled before the drag stays its own step.
      if (!heldHistory) flushScheduledHistory();
      heldHistory = adjustments;
    } else {
      heldHistory = null;
      if (scheduledHistory && scheduledHistory.control !== editingControl) flushScheduledHistory();
      scheduleHistory(adjustments, editingControl);
    }
    if (!useEditorStore.getState().historyPending) useEditorStore.setState({ historyPending: true });
  },
  {
    flush: () => {
      if (heldHistory) useEditorStore.getState().pushHistory(heldHistory);
      else flushScheduledHistory();
    },
    cancel: () => {
      cancelScheduledHistory();
      heldHistory = null;
      if (useEditorStore.getState().historyPending) useEditorStore.setState({ historyPending: false });
    },
    /** Rewrites the step a slider drag holds until it ends (the drag's newest
     * commit), without writing it: for a change that must reach the drag's
     * step but not add another. False when no drag holds a step. */
    amendHeld: (update: (adjustments: Adjustments) => Adjustments): boolean => {
      if (!heldHistory) return false;
      heldHistory = update(heldHistory);
      return true;
    },
    // Scope the synchronous adjustment update to the control receiving the keys.
    group: (control: Element, edit: () => void) => {
      const previous = editingControl;
      editingControl = control;
      try {
        edit();
      } finally {
        editingControl = previous;
        timeKeyboardGroup(control, KEYBOARD_GROUP_IDLE_MS);
      }
    },
    releaseGroup: (control: Element) => {
      timeKeyboardGroup(control, COMMIT_INTERVAL_MS);
    },
    endGroup: (control: Element) => {
      if (scheduledHistory?.control && control.contains(scheduledHistory.control)) flushScheduledHistory();
    }
  }
);

/**
 * A correction that belongs to the newest undo step: when the recipe `was`
 * is still the editor's and the newest step (already written, nothing
 * after it), that step becomes `now` and the editor shows it — one step,
 * not two. Returns false (nothing changed) otherwise. A target colour's
 * measured correction uses it when the step of its first solve was written
 * before the measurement came back.
 */
export function amendHistoryStep(was: Adjustments, now: Adjustments): boolean {
  const state = useEditorStore.getState();
  const top = state.history.length - 1;
  if (state.adjustments !== was || state.historyIndex !== top || state.history[top] !== was || state.historyPending)
    return false;
  const history = [...state.history.slice(0, top), now];
  setHistoryOrders(history, historyOrders(state.history));
  useEditorStore.setState({ history, adjustments: now });
  return true;
}

/** Capture only this click's still-pending history entry. A following click
 * at the same track position can replace it with a double-click reset,
 * without holding draft rendering or touching a later edit/another photo. */
export function capturePendingSliderClick() {
  const captured = useEditorStore.getState();
  return () => {
    const current = useEditorStore.getState();
    if (
      captured.historyPending &&
      current.selectedImage?.path === captured.selectedImage?.path &&
      current.adjustments === captured.adjustments &&
      current.history === captured.history &&
      current.historyPending &&
      !current.isSliderDragging &&
      !heldHistory
    ) {
      cancelScheduledHistory();
      // Carry the click into the following interaction. If that press is
      // cancelled before a reset, the first click remains undoable.
      heldHistory = current.adjustments;
    }
  };
}

/** The photograph open last (`previousPhoto`) and its size. */
let lastOpened: { path: string; size: { width: number; height: number } | null } | null = null;

// View state that follows the edits (one place, so every way of editing a
// layer counts: sliders, typed values, presets, undo).
useEditorStore.subscribe((state, previous) => {
  if (state.history !== previous.history)
    inheritHistoryOrders(previous.history, state.history, state.selectedImage?.path === previous.selectedImage?.path);
  const patch: Partial<EditorState> = {};
  if (state.selectedImage?.path !== previous.selectedImage?.path) {
    debouncedSetHistory.cancel();
    // Previous: the photograph open last before this one, also across a
    // closed editor (another folder or album shown in between).
    const opened = state.selectedImage?.path;
    if (opened && lastOpened && lastOpened.path !== opened) {
      patch.previousPhoto = lastOpened.path;
      patch.previousPhotoSize = lastOpened.size;
    }
    if (opened) lastOpened = { path: opened, size: null };
  } else if (!previous.isSliderDragging && state.isSliderDragging && !heldHistory) {
    // An interaction starts: the edit still waiting from the one before (a
    // drag's draft or a key press, committed as it ended) is its own step,
    // however soon this one follows.
    flushScheduledHistory();
  } else if (previous.isSliderDragging && !state.isSliderDragging && heldHistory) {
    // The drag ended: its last edit becomes one step (a final value sent
    // just after the release still joins it).
    const held = heldHistory;
    heldHistory = null;
    scheduleHistory(held);
  }
  // The open photograph's size once it is known (Previous frames its
  // drawn masks with it).
  if (
    lastOpened &&
    state.selectedImage?.path === lastOpened.path &&
    state.selectedImage.width > 0 &&
    state.selectedImage.height > 0
  ) {
    lastOpened.size = { width: state.selectedImage.width, height: state.selectedImage.height };
  }
  // Lightroom's automatic overlay (notes: reference/layers-panel-c1-lr.md):
  // shown while a mask is made or painted, off at the layer's first
  // adjustment; a new photo starts automatic again.
  const overlay =
    state.selectedImage?.path !== previous.selectedImage?.path
      ? 'auto'
      : maskOverlayAfterEdit(
          state.maskOverlayAuto,
          previous.adjustments.masks,
          state.adjustments.masks,
          state.activeMaskContainerId
        );
  if (overlay !== state.maskOverlayAuto) patch.maskOverlayAuto = overlay;
  // The luma range eyedropper belongs to the layer and component it was
  // started with: picking another one ends it.
  if (
    state.lumaPickerLayer &&
    state.lumaPickerLayer === previous.lumaPickerLayer &&
    (state.activeMaskId !== previous.activeMaskId ||
      state.activeMaskContainerId !== previous.activeMaskContainerId ||
      state.selectedImage?.path !== previous.selectedImage?.path)
  )
    patch.lumaPickerLayer = null;
  // So does a shape waiting for its drag.
  if (
    state.shapeDrawTarget &&
    state.shapeDrawTarget === previous.shapeDrawTarget &&
    (state.activeMaskId !== previous.activeMaskId || state.selectedImage?.path !== previous.selectedImage?.path)
  )
    patch.shapeDrawTarget = null;
  if (Object.keys(patch).length > 0) state.setEditor(patch);
});
