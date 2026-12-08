import { quickSettingsCopy } from '../utils/platformLabels';
import { useSecondWindowStore } from '../store/useSecondWindowStore';
import { toggleSecondWindow } from './useSecondWindow';
import { useCallback, useEffect, useRef } from 'react';
import { notify } from '../activity/notify';
import i18n from 'i18next';
import { BrushSettings, ImageFile, Panel } from '../components/ui/AppProperties';
import { buildComboMap, eventCode, fieldOwnsKey, normalizeCombo } from '../utils/keyboardUtils';
import { toggleWindowFullScreen } from '../utils/photoFullScreen';
import { MAX_ZOOM_LEVEL, zoomFrame, zoomToggleTarget } from '../utils/viewerDisplay';
import { rememberZoomLevel } from '../utils/zoomLevel';
import { readModuleLayout } from '../utils/panelLayout';
import { readFilmstripDock } from '../utils/filmstripDock';
import { selectionRange } from '../utils/selectionRange';
import { runAutoStraighten } from '../utils/autoStraighten';
import { cropEditCancelled } from '../utils/cropGesture';
import { nextClipSides } from '../utils/clippingWarnings';
import { COMPARE_MODE_ACTIONS, type SplitOrientation } from '../utils/beforeAfter';
import { isMaskOverlayShown, maskDisplayOf, toggleGrayscaleMask, toggleMaskDisplay } from '../utils/maskDisplay';
import { Mask } from '../components/panel/right/Masks';
import { DEFAULT_BRUSH_SIZE, stepBrushSize } from '../utils/brushSize';
import { deleteMaskSelection } from '../utils/maskUtils';
import { useEditorStore } from '../store/useEditorStore';
import { useLibraryStore } from '../store/useLibraryStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { isAnyModalOpen, useUIStore } from '../store/useUIStore';
import { useProcessStore } from '../store/useProcessStore';
import {
  endBeforePeek,
  startBeforePeek,
  toggleBeforeView,
  updateAdjustments,
  useEditorActions
} from './useEditorActions';
import { useLibraryActions } from './useLibraryActions';
import { libraryTool, ownsPanelShortcut, revealLibraryTool } from '../components/studio/workspaceInteractions';
import { useMultiViewStore, type CellZoomKey } from '../store/useMultiViewStore';
import { orderedSelection, stepPrimary } from '../utils/multiView';
import { AUTO_ADVANCE_EVENT, autoAdvanceTarget, requestAutoAdvance } from '../utils/photoStepping';
import { isTetherConnected, TETHER_CAPTURE_EVENT } from '../components/session/tether';
import { flagTargets, libraryViewer, viewerOnly, viewerShown } from '../utils/viewerMode';
import { canUndo, canRedo, undo, redo, nonRecipeUndoAvailable, useCatalogUndoStore } from '../utils/appUndo';
import { pointerHeld } from '../utils/heldPointer';
import {
  COMMAND_DIALOG_SELECTOR,
  heldOnlyByNativeDialogs,
  OVER_DIALOG_COMMANDS,
  registerAppCommands,
  runAppCommand,
  type AppCommand
} from '../utils/appCommands';
import {
  cameraPreviewShown,
  cameraPreviewTarget,
  hideCameraPreview,
  toggleCameraPreview
} from '../utils/cameraPreview';
import { sourceOf } from '../entities/photo/photoRef';
import { imageFlag } from '../utils/culling';
import { defaultSnapshotName, takeSnapshot } from '../utils/snapshots';

function showMaskDisplayNotice(mode: ReturnType<typeof maskDisplayOf>): void {
  notify.info(
    i18n.t('studio.develop.maskOverlay.currentMode', {
      mode: i18n.t(`studio.develop.maskOverlay.modes.${mode}`)
    }),
    { autoClose: 1800 }
  );
}

/** The photograph an arrow key moves to in the Library, from `index` of
 * `count`. Left/Right step one and wrap around; in the grid (`columns` per
 * row, 0 = no grid shown) Up/Down move a row as in Lightroom and Capture One:
 * from the row above a shorter last row Down goes to the last photograph,
 * and at the first or last row they stay. Without a grid Up/Down step one. */
export function gridStep(index: number, count: number, code: string, columns: number): number {
  if (code === 'ArrowLeft' || code === 'ArrowRight' || columns < 1) {
    const step = code === 'ArrowRight' || code === 'ArrowDown' ? 1 : -1;
    return (index + step + count) % count;
  }
  if (code === 'ArrowUp') return index >= columns ? index - columns : index;
  const lastRow = Math.floor((count - 1) / columns);
  if (Math.floor(index / columns) >= lastRow) return index;
  return Math.min(index + columns, count - 1);
}

/** Shortcuts that change a recipe; the loupe and the full screen ignore
 * them; catalog undo/redo and the Library's file-operation fallback stay). */
export const RECIPE_ACTIONS = new Set([
  'paste_adjustments',
  'paste_from_previous',
  'reset_adjustments',
  'reset_to_neutral',
  'sync_settings',
  'auto_adjust',
  'auto_white_balance',
  'auto_straighten',
  'rotate_left',
  'rotate_right',
  'undo',
  'redo',
  'toggle_crop',
  'toggle_masks'
]);

/** No shortcut reaches the app behind Preferences, a dialog or a modal.
 * Also used by capture-phase key handlers outside this hook (the spot
 * overlay), which would otherwise act while a shortcut is being recorded. */
export function uiHoldsShortcuts(ui: ReturnType<typeof useUIStore.getState>, chooser = false): boolean {
  return (
    ui.isSettingsOpen ||
    !!document.querySelector(chooser ? COMMAND_DIALOG_SELECTOR : 'dialog[open], [aria-modal="true"]') ||
    isAnyModalOpen(ui)
  );
}

function shortcutsHeld(state: ShortcutState, chooser = false): boolean {
  return uiHoldsShortcuts(state.ui, chooser);
}

/** A native modal dialog holds the shortcuts, except the keys of the commands
 * that open above it (the Activity panel, `OVER_DIALOG_COMMANDS`). */
function runOverDialogShortcut(event: KeyboardEvent, state: ShortcutState): void {
  if (!heldOnlyByNativeDialogs(state.ui.isSettingsOpen || isAnyModalOpen(state.ui))) return;
  const comboMap = buildComboMap(state.settings.appSettings?.keybinds);
  const normalized = normalizeCombo(event, state.settings.osPlatform, state.ui.activeView === 'library');
  const action = (comboMap.get(normalized.join('+')) ?? []).find((name) => OVER_DIALOG_COMMANDS.has(name));
  if (action && runAppCommand(action)) event.preventDefault();
}

/** The loupe and full screen hold recipe shortcuts. Undo and redo of
 * catalog and file operations remain available there. */
function recipeHeld(action: string, state: ShortcutState): boolean {
  return (
    viewerOnly(state.ui) &&
    RECIPE_ACTIONS.has(action) &&
    !((action === 'undo' || action === 'redo') && (state.ui.activeView !== 'editor' || nonRecipeUndoAvailable(action)))
  );
}

/** Held keys, not toggles: no menu item. */
const KEY_ONLY_ACTIONS = new Set(['show_original']);

/** Photo menu items that act on photographs: greyed out without one. */
const PHOTO_ACTIONS =
  /^(rate_\d|color_label_\w+|delete_selected|remove_from_library|move_to_selects|copy_adjustments|paste_adjustments)$/;
/** The photographs a Reset from the keys or the menu resets: the open one
 * in Develop (as the tool bar's Reset), else the Library's selection. */
const resetTargets = (s: ShortcutState): string[] =>
  s.ui.activeView === 'editor'
    ? s.editor.selectedImage?.isReady
      ? [s.editor.selectedImage.path]
      : []
    : flagTargets(s.ui, s.editor.selectedImage?.path, s.library.multiSelectedPaths);
/** Rating, flag and colour label keys: they act on the photographs shown or selected. */
const CULLING_ACTIONS = /^(rate_\d|color_label_\w+|flag_(pick|unflag|reject))$/;
const NO_PHOTO_NOTICE = 'no-photo-to-rate';
/** The picked photographs of the view on screen (Lightroom's Select Flagged
 * Photos): `sortedImageList` is what the Library grid or the filmstrip shows. */
const flaggedPaths = (images: ImageFile[], flags: Record<string, number>): string[] =>
  images.filter((image) => imageFlag(flags, image.path) === 1).map((image) => image.path);
const hasPhotoTarget = (s: ShortcutState) =>
  flagTargets(s.ui, s.editor.selectedImage?.path, s.library.multiSelectedPaths).length > 0 ||
  (s.ui.activeView === 'editor' && !!s.editor.selectedImage);

/** What a View menu item checks (useAppMenu). */
const CHECKED: Record<string, (s: ShortcutState) => boolean> = {
  toggle_fullscreen: (s) => s.ui.isFullScreen,
  toggle_metadata: (s) => s.ui.infoOverlay && (s.ui.activeView === 'editor' || s.ui.isFullScreen),
  toggle_split_view: (s) => !!s.editor.splitView,
  ...Object.fromEntries(
    (Object.entries(COMPARE_MODE_ACTIONS) as [SplitOrientation, string][]).map(([mode, action]) => [
      action,
      (s: ShortcutState) => !!s.editor.splitView && s.editor.splitOrientation === mode
    ])
  ),
  dock_filmstrip_bottom: (s) => readFilmstripDock(s.ui.uiVisibility.filmstripDock).side === 'bottom',
  dock_filmstrip_left: (s) => readFilmstripDock(s.ui.uiVisibility.filmstripDock).side === 'left',
  dock_filmstrip_right: (s) => readFilmstripDock(s.ui.uiVisibility.filmstripDock).side === 'right',
  toggle_original: (s) => !!s.editor.showOriginal,
  toggle_multi_view: () => useMultiViewStore.getState().active,
  toggle_second_window: () => useSecondWindowStore.getState().state.open,
  toggle_analytics: (s) => !!s.editor.isWaveformVisible,
  cycle_surroundings: (s) => s.ui.surroundings !== 'normal' && viewerShown(s.ui) && !!s.editor.selectedImage,
  toggle_clipping: (s) => !!s.editor.clipHighlights || !!s.editor.clipShadows,
  toggle_soft_proof: (s) => !!s.editor.softProof,
  // Checked only while the camera JPEG is on screen (`enabled` says
  // whether it can be switched on).
  toggle_camera_preview: () => cameraPreviewShown(),
  toggle_auto_advance: (s) => !!s.settings.appSettings?.autoAdvance,
  toggle_proof_margin: (s) => !!s.settings.appSettings?.viewerProofMargin,
  toggle_pointer_readout: (s) => !!s.settings.appSettings?.pointerReadout
};

interface KeyboardShortcutsProps {
  sortedImageList: Array<ImageFile>;
  handleBackToLibrary(): void;
  handleDeleteSelected(): void;
  /** Remove from Library…: the selection leaves the library, files kept. */
  handleRemoveFromLibrary?(): void;
  /** Undoes the last rename, move or delete (Library). */
  handleUndoFileOperation?(): void;
  /** Redoes the file operation undone last (Library). */
  handleRedoFileOperation?(): void;
  /** Moves the selection into the session's Selects folder. */
  handleMoveToSelects?(): void;
  handleImageSelect(path: string, openInEditor?: boolean): void;
  handlePasteFiles(str: string): void;
  handleZoomChange(zoomValue: number, fitToWindow?: boolean, belowFit?: boolean): void;
}

interface ShortcutState {
  editor: ReturnType<typeof useEditorStore.getState>;
  library: ReturnType<typeof useLibraryStore.getState>;
  ui: ReturnType<typeof useUIStore.getState>;
  settings: ReturnType<typeof useSettingsStore.getState>;
  process: ReturnType<typeof useProcessStore.getState>;
}

/** Fit and the zoom shown, 1 = 100 % of what the viewer fits (the crop, or
 * in the crop tool the whole frame), as handleZoomChange counts them. */
function shownZoom(s: ShortcutState): { fit: number; current: number } {
  const dpr = typeof window !== 'undefined' ? window.devicePixelRatio || 1 : 1;
  const { image, fitted } = zoomFrame(
    s.editor.originalSize,
    s.editor.adjustments,
    s.editor.baseRenderSize,
    s.ui.activePanel === Panel.Crop
  );
  if (!(image.width > 0 && fitted.width > 0)) return { fit: 1, current: 1 };
  const fit = (fitted.width * dpr) / image.width;
  return { fit, current: fit * (s.editor.zoom > 0 ? s.editor.zoom : 1) };
}

function toggleScopes(s: ShortcutState): void {
  const nextVisibility = !s.editor.isWaveformVisible;
  s.editor.setEditor({ isWaveformVisible: nextVisibility });
  // Treated as loaded settings; a null value is spread unchanged, as before.
  s.settings.handleSettingsChange({
    ...s.settings.appSettings!,
    isWaveformVisible: nextVisibility
  });
}

interface ShortcutAction {
  shouldFire?(s: ShortcutState): boolean | undefined;
  execute(e: KeyboardEvent, s: ShortcutState): void;
  executeCommand?(s: ShortcutState): void;
}

export const useKeyboardShortcuts = ({
  sortedImageList,
  handleBackToLibrary,
  handleDeleteSelected,
  handleRemoveFromLibrary,
  handleUndoFileOperation,
  handleRedoFileOperation,
  handleMoveToSelects,
  handleImageSelect,
  handlePasteFiles,
  handleZoomChange
}: KeyboardShortcutsProps) => {
  const {
    handleRotate,
    handleCopyAdjustments,
    handlePasteAdjustments,
    handlePasteFromPrevious,
    handleSyncSettings,
    handleResetAdjustments,
    toggleSplitView,
    cycleCompareMode,
    toggleCompareMode,
    handleAutoAdjustments,
    handleAutoWhiteBalance,
    handleAutoStraighten
  } = useEditorActions();
  const { handleRate, handleSetColorLabel } = useLibraryActions();

  // The crop as it was when the crop tool opened: Escape restores it and
  // leaves the tool (Lightroom), Enter keeps the change.
  const cropEntry = useRef<{ path: string; values: Record<string, unknown> } | null>(null);
  useEffect(() => {
    const take = (panel: Panel | null) => {
      const { adjustments, selectedImage } = useEditorStore.getState();
      cropEntry.current =
        panel === Panel.Crop && selectedImage
          ? {
              path: selectedImage.path,
              values: {
                crop: adjustments.crop,
                aspectRatio: adjustments.aspectRatio,
                rotation: adjustments.rotation,
                orientationSteps: adjustments.orientationSteps
              }
            }
          : null;
    };
    take(useUIStore.getState().activePanel);
    // The loupe and the full screen put the crop tool aside and bring it
    // back (StudioWorkspace): its entry crop stays the one Escape restores.
    let parked = false;
    return useUIStore.subscribe((state, previous) => {
      if (state.activePanel === previous.activePanel) return;
      if (previous.activePanel === Panel.Crop && viewerOnly(state)) {
        parked = true;
        return;
      }
      const resumed =
        parked &&
        state.activePanel === Panel.Crop &&
        cropEntry.current?.path === useEditorStore.getState().selectedImage?.path;
      parked = false;
      if (!resumed) take(state.activePanel);
    });
  }, []);

  // The key holding the before peek (show_original), released on its keyup
  // or when the window loses the focus, so the peek can never stick.
  const peekKeyRef = useRef<string | null>(null);
  useEffect(() => {
    const release = () => {
      if (peekKeyRef.current === null) return;
      peekKeyRef.current = null;
      endBeforePeek();
    };
    const onKeyUp = (event: KeyboardEvent) => {
      if (eventCode(event) === peekKeyRef.current) release();
    };
    const onVisibility = () => {
      if (document.hidden) release();
    };
    window.addEventListener('keyup', onKeyUp);
    window.addEventListener('blur', release);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      window.removeEventListener('keyup', onKeyUp);
      window.removeEventListener('blur', release);
      document.removeEventListener('visibilitychange', onVisibility);
      release();
    };
  }, []);

  const sortedListRef = useRef(sortedImageList);
  useEffect(() => {
    sortedListRef.current = sortedImageList;
  }, [sortedImageList]);

  // Auto-advance (Preferences, off by default; Lightroom's Auto Advance): a
  // rating or flag key on the photograph shown or a single grid selection
  // steps to the next one, one key per
  // photograph while culling. The rating or flag is bound to the rated
  // photograph before the step; Undo keeps its meaning (Develop: the open
  // photograph's edits).
  // The loupe and the full screen of the Library keep it (the photograph
  // becomes the Library's selection); Develop opens it.
  const showInViewer = useCallback(
    (path: string) => {
      if (libraryViewer(useUIStore.getState())) {
        useLibraryStore
          .getState()
          .setLibrary({ libraryActivePath: path, multiSelectedPaths: [path], selectionAnchorPath: path });
        handleImageSelect(path, false);
      } else handleImageSelect(path, true);
    },
    [handleImageSelect]
  );
  useEffect(() => {
    const advance = (event: Event) => {
      const rated = (event as CustomEvent<string>).detail;
      if (useSettingsStore.getState().appSettings?.autoAdvance !== true) return;
      const ui = useUIStore.getState();
      if (useMultiViewStore.getState().active) return;
      const grid = ui.activeView === 'library' && !viewerShown(ui);
      const library = useLibraryStore.getState();
      if (grid && (library.multiSelectedPaths.length !== 1 || library.multiSelectedPaths[0] !== rated)) return;
      const next = autoAdvanceTarget(
        sortedListRef.current.map((image) => image.path),
        grid ? library.libraryActivePath : (useEditorStore.getState().selectedImage?.path ?? null),
        rated
      );
      if (next && grid) {
        library.setLibrary({ libraryActivePath: next, multiSelectedPaths: [next], selectionAnchorPath: next });
        handleImageSelect(next, false);
      } else if (next) showInViewer(next);
    };
    window.addEventListener(AUTO_ADVANCE_EVENT, advance);
    return () => window.removeEventListener(AUTO_ADVANCE_EVENT, advance);
  }, [showInViewer, handleImageSelect]);

  const handleCopyImagePaths = useCallback(async (paths: Array<string>) => {
    const physicalPaths = [...new Set(paths.map((path) => sourceOf(path)))];
    if (physicalPaths.length === 0) {
      return;
    }
    try {
      await navigator.clipboard.writeText(physicalPaths.join('\n'));
    } catch (err) {
      console.error('Failed to copy image path to clipboard', err);
      notify.error(`Failed to copy path: ${err}`);
    }
  }, []);

  useEffect(() => {
    const getStoreState = (): ShortcutState => ({
      editor: useEditorStore.getState(),
      library: useLibraryStore.getState(),
      ui: useUIStore.getState(),
      settings: useSettingsStore.getState(),
      process: useProcessStore.getState()
    });

    const getImagePathsForCopy = (s: ShortcutState): Array<string> => {
      if (s.editor.selectedImage) {
        return [s.editor.selectedImage.path];
      }
      const { libraryActivePath, multiSelectedPaths } = s.library;
      if (multiSelectedPaths.length > 0) {
        const listOrder = new Map(sortedListRef.current.map((image: ImageFile, index: number) => [image.path, index]));
        return [...multiSelectedPaths].sort(
          (a: string, b: string) =>
            (listOrder.get(a) ?? Number.MAX_SAFE_INTEGER) - (listOrder.get(b) ?? Number.MAX_SAFE_INTEGER)
        );
      }
      return libraryActivePath ? [libraryActivePath] : [];
    };

    // Multi view: the arrows step the primary through the selection (wrapping)
    // instead of through the folder, and rating keys rate the primary only.
    const multiViewActive = (s: ShortcutState) =>
      viewerShown(s.ui) && !!s.editor.selectedImage && useMultiViewStore.getState().active;
    const stepMultiView = (s: ShortcutState, step: number) => {
      const selection = orderedSelection(
        sortedListRef.current.map((image) => image.path),
        s.library.multiSelectedPaths
      );
      const next = stepPrimary(selection, s.editor.selectedImage?.path ?? null, step);
      if (next && next !== s.editor.selectedImage?.path) handleImageSelect(next, s.ui.activeView === 'editor');
    };
    // The Library's loupe and full screen step through the grid's order, the
    // photograph becoming the Library's selection as a click on it would.
    const stepLibraryViewer = (s: ShortcutState, step: number) => {
      const list = sortedListRef.current;
      const current = s.editor.selectedImage?.path ?? s.library.libraryActivePath;
      const index = list.findIndex((img) => img.path === current);
      if (index === -1 || list.length < 2) return;
      const next = list[(index + step + list.length) % list.length].path;
      s.library.setLibrary({ libraryActivePath: next, multiSelectedPaths: [next], selectionAnchorPath: next });
      handleImageSelect(next, false);
    };
    // The loupe and the full screen rate, flag and label what they show,
    // not the rest of the selection.
    const shownOnly = (s: ShortcutState) =>
      (s.ui.isFullScreen || libraryViewer(s.ui)) && s.editor.selectedImage ? [s.editor.selectedImage.path] : undefined;
    const ratedPaths = (s: ShortcutState) =>
      shownOnly(s) ?? (multiViewActive(s) && s.editor.selectedImage ? [s.editor.selectedImage.path] : undefined);
    const rateAndAdvance = (rating: number, s: ShortcutState) => {
      handleRate(rating, ratedPaths(s));
      requestAutoAdvance(viewerShown(s.ui) ? s.editor.selectedImage?.path : (s.library.libraryActivePath ?? undefined));
    };
    // In the multi view the zoom keys zoom the primary in its cell; with the
    // zoom lock every other cell follows (MultiViewStage). Without the lock
    // they zoom the cell under the pointer.
    const zoomAction = (kind: CellZoomKey, zoom: (s: ShortcutState) => void): ShortcutAction => ({
      // Develop, the Library's loupe and the full screen show the viewer.
      shouldFire: (s) => viewerShown(s.ui) && !!s.editor.selectedImage,
      execute: (e, s) => {
        e.preventDefault();
        if (useMultiViewStore.getState().active && useMultiViewStore.getState().zoomHoveredCell?.(kind)) return;
        zoom(s);
      }
    });

    const actions: Record<string, ShortcutAction> = {
      open_image: {
        shouldFire: (s) => s.ui.activeView === 'library' && s.library.libraryActivePath !== null,
        execute: (e, s) => {
          e.preventDefault();
          handleImageSelect(s.library.libraryActivePath!, true);
        }
      },
      copy_adjustments: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          handleCopyAdjustments(undefined, {
            quick: quickSettingsCopy(s.settings.osPlatform, s.ui.activeView, e.shiftKey)
          });
        }
      },
      paste_adjustments: {
        shouldFire: () => true,
        execute: (e) => {
          e.preventDefault();
          handlePasteAdjustments();
        }
      },
      paste_from_previous: {
        shouldFire: (s) => !!s.editor.previousPhoto,
        execute: (e) => {
          e.preventDefault();
          void handlePasteFromPrevious();
        }
      },
      // Reset: back to each photo's develop defaults (Lightroom's Reset);
      // Reset to neutral: without them.
      reset_adjustments: {
        shouldFire: (s) => resetTargets(s).length > 0,
        execute: (e, s) => {
          e.preventDefault();
          handleResetAdjustments(resetTargets(s));
        }
      },
      reset_to_neutral: {
        shouldFire: (s) => resetTargets(s).length > 0,
        execute: (e, s) => {
          e.preventDefault();
          handleResetAdjustments(resetTargets(s), true);
        }
      },
      sync_settings: {
        shouldFire: (s) =>
          s.ui.activeView === 'editor' &&
          !!s.editor.selectedImage?.isReady &&
          s.library.multiSelectedPaths.some((path) => path !== s.editor.selectedImage?.path),
        execute: (e) => {
          e.preventDefault();
          void handleSyncSettings();
        }
      },
      copy_image_path: {
        shouldFire: (s) => getImagePathsForCopy(s).length > 0,
        execute: (e, s) => {
          e.preventDefault();
          handleCopyImagePaths(getImagePathsForCopy(s));
        }
      },
      move_to_selects: {
        shouldFire: (s) => !!handleMoveToSelects && !!s.library.sessionDirectory,
        execute: (e) => {
          e.preventDefault();
          handleMoveToSelects?.();
        }
      },
      copy_files: {
        shouldFire: (s) => s.library.multiSelectedPaths.length > 0,
        execute: (e, s) => {
          e.preventDefault();
          s.process.setProcess({ copiedFilePaths: s.library.multiSelectedPaths });
        }
      },
      paste_files: {
        shouldFire: () => true,
        execute: (e) => {
          e.preventDefault();
          handlePasteFiles('copy');
        }
      },
      // Lightroom's Select Flagged Photos: every picked photograph of the
      // view, as the culling keys flag them. In Develop it is the Sync
      // Settings target set (the filmstrip's photographs): the open
      // photograph stays the one on screen, as the culling keys keep it.
      select_flagged: {
        shouldFire: (s) => flaggedPaths(sortedListRef.current, s.library.imageFlags).length > 0,
        execute: (e, s) => {
          e.preventDefault();
          const paths = flaggedPaths(sortedListRef.current, s.library.imageFlags);
          if (s.ui.activeView !== 'library') {
            s.library.setLibrary({ multiSelectedPaths: paths });
            return;
          }
          // The Library: the active photograph, kept when it is one of them.
          const active = s.library.libraryActivePath;
          const primary = active && paths.includes(active) ? active : paths[0];
          s.library.setLibrary({
            multiSelectedPaths: paths,
            libraryActivePath: primary,
            selectionAnchorPath: primary
          });
          handleImageSelect(primary, false);
        }
      },
      select_all: {
        shouldFire: () => sortedListRef.current.length > 0,
        execute: (e, s) => {
          e.preventDefault();
          s.library.setLibrary({ multiSelectedPaths: sortedListRef.current.map((f: ImageFile) => f.path) });
          if (s.ui.activeView === 'library') {
            const lastPath = sortedListRef.current[sortedListRef.current.length - 1].path;
            s.library.setLibrary({ libraryActivePath: lastPath });
            handleImageSelect(lastPath, false);
          }
        }
      },
      delete_selected: {
        shouldFire: (s) => !s.editor.activeMaskContainerId,
        execute: (e) => {
          e.preventDefault();
          handleDeleteSelected();
        }
      },
      remove_from_library: {
        shouldFire: (s) => !!handleRemoveFromLibrary && !!s.library.sessionDirectory && !s.editor.activeMaskContainerId,
        execute: (e) => {
          e.preventDefault();
          handleRemoveFromLibrary?.();
        }
      },
      preview_prev: {
        shouldFire: (s) => viewerShown(s.ui) && !!s.editor.selectedImage,
        execute: (e, s) => {
          e.preventDefault();
          if (multiViewActive(s)) {
            stepMultiView(s, -1);
            return;
          }
          if (libraryViewer(s.ui)) {
            stepLibraryViewer(s, -1);
            return;
          }
          const currentIndex = sortedListRef.current.findIndex((img) => img.path === s.editor.selectedImage!.path);
          // A photograph a filter leaves out: the step enters the results.
          if (currentIndex === -1 && !sortedListRef.current.length) return;
          const nextIndex = currentIndex - 1 < 0 ? sortedListRef.current.length - 1 : currentIndex - 1;
          handleImageSelect(sortedListRef.current[nextIndex].path, true);
        }
      },
      preview_next: {
        shouldFire: (s) => viewerShown(s.ui) && !!s.editor.selectedImage,
        execute: (e, s) => {
          e.preventDefault();
          if (multiViewActive(s)) {
            stepMultiView(s, 1);
            return;
          }
          if (libraryViewer(s.ui)) {
            stepLibraryViewer(s, 1);
            return;
          }
          const currentIndex = sortedListRef.current.findIndex((img) => img.path === s.editor.selectedImage!.path);
          if (currentIndex === -1 && !sortedListRef.current.length) return;
          const nextIndex = currentIndex + 1 >= sortedListRef.current.length ? 0 : currentIndex + 1;
          handleImageSelect(sortedListRef.current[nextIndex].path, true);
        }
      },
      zoom_in_step: zoomAction('stepIn', (s) => {
        const currentPercent = shownZoom(s).current;
        handleZoomChange(Math.min(currentPercent + 0.1, MAX_ZOOM_LEVEL));
      }),
      zoom_out_step: zoomAction('stepOut', (s) => {
        const currentPercent = shownZoom(s).current;
        handleZoomChange(Math.max(currentPercent - 0.1, 0.1));
      }),
      cycle_zoom: zoomAction('cycle', (s) => {
        // (The Library grid's Space opens the loupe: see the builtins.)
        // Fit, 2× fit (below 100 %), 100 %, in what the viewer fits.
        // The stage is read from the viewer's transform (1 = fit), so a
        // photograph that fits at a few percent still steps on.
        const doubleFit = shownZoom(s).fit * 2;
        const zoom = s.editor.zoom > 0 ? s.editor.zoom : 1;
        if (Math.abs(zoom - 1) < 0.02) {
          handleZoomChange(doubleFit < 1 ? doubleFit : 1.0);
        } else if (Math.abs(zoom - 2) < 0.04 && doubleFit < 1) {
          handleZoomChange(1.0);
        } else {
          handleZoomChange(0, true);
        }
      }),
      zoom_in: zoomAction('in', (s) => {
        const currentPercent = shownZoom(s).current;
        handleZoomChange(Math.min(currentPercent * 1.2, MAX_ZOOM_LEVEL));
      }),
      zoom_out: zoomAction('out', (s) => {
        const currentPercent = shownZoom(s).current;
        handleZoomChange(Math.max(currentPercent / 1.2, 0.1));
      }),
      zoom_fit: zoomAction('fit', () => handleZoomChange(0, true)),
      zoom_100: zoomAction('actual', () => {
        rememberZoomLevel(1);
        handleZoomChange(1.0);
      }),
      // Lightroom's Z: fit ↔ the level chosen last.
      zoom_toggle: zoomAction('toggle', (s) => {
        const target = zoomToggleTarget(s.editor.zoom, s.settings.appSettings?.viewerZoomLevel);
        if (target === 'fit') handleZoomChange(0, true);
        else handleZoomChange(target, false, true);
      }),
      toggle_zoom_lock: {
        shouldFire: () => useMultiViewStore.getState().active,
        execute: (e) => {
          e.preventDefault();
          const multi = useMultiViewStore.getState();
          multi.setZoomLock(!multi.zoomLock);
        }
      },
      toggle_multi_view: {
        shouldFire: (s) =>
          (s.ui.activeView === 'editor' && !!s.editor.selectedImage) ||
          (s.ui.activeView === 'library' && !!s.library.libraryActivePath && s.library.multiSelectedPaths.length > 1),
        execute: (e, s) => {
          e.preventDefault();
          const { osPlatform, appSettings } = s.settings;
          const multi = useMultiViewStore.getState();
          if (osPlatform !== 'linux' && (appSettings?.useWgpuRenderer === false || multi.unavailable)) return;
          if (s.ui.activeView === 'library' && !s.ui.libraryLoupe) {
            const path = s.library.libraryActivePath!;
            if (s.editor.selectedImage?.path !== path) handleImageSelect(path, false);
            s.ui.setUI({ libraryLoupe: true });
            multi.setLibraryEnabled(true);
          } else if (s.ui.activeView === 'library') multi.setLibraryEnabled(!multi.libraryEnabled);
          else multi.toggle();
        }
      },
      pin_reference: {
        // Capture One's ⇧Return: the primary becomes the reference, shown
        // first and kept while the primary steps on through the rest.
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e, s) => {
          e.preventDefault();
          const primary = s.editor.selectedImage!.path;
          const selection = orderedSelection(
            sortedListRef.current.map((image) => image.path),
            s.library.multiSelectedPaths
          );
          const next = stepPrimary(selection, primary, 1);
          useMultiViewStore.getState().setReference(primary);
          if (!next || next === primary) return;
          s.library.setLibrary({ multiSelectedPaths: selection.filter((path) => path !== primary) });
          handleImageSelect(next, true);
        }
      },
      clear_reference: {
        shouldFire: () => useMultiViewStore.getState().reference !== null,
        execute: (e) => {
          e.preventDefault();
          useMultiViewStore.getState().setReference(null);
        }
      },
      rotate_left: {
        shouldFire: (s) => !!s.editor.selectedImage || !!s.library.libraryActivePath,
        execute: (e) => {
          e.preventDefault();
          handleRotate(-90);
        }
      },
      rotate_right: {
        shouldFire: (s) => !!s.editor.selectedImage || !!s.library.libraryActivePath,
        execute: (e) => {
          e.preventDefault();
          handleRotate(90);
        }
      },
      undo: {
        shouldFire: (s) =>
          canUndo() ||
          (s.ui.activeView !== 'editor' &&
            !!handleUndoFileOperation &&
            !useCatalogUndoStore.getState().busy &&
            !useCatalogUndoStore.getState().fileUndoEmpty),
        execute: (e, s) => {
          e.preventDefault();
          void undo(s.ui.activeView !== 'editor' ? handleUndoFileOperation : undefined);
        }
      },
      redo: {
        shouldFire: (s) =>
          canRedo() ||
          (s.ui.activeView !== 'editor' &&
            !!handleRedoFileOperation &&
            !useCatalogUndoStore.getState().busy &&
            !useCatalogUndoStore.getState().fileRedoBlocked),
        execute: (e, s) => {
          e.preventDefault();
          void redo(s.ui.activeView !== 'editor' ? handleRedoFileOperation : undefined);
        }
      },
      auto_adjust: {
        // Background only, like the Auto button.
        shouldFire: (s) =>
          s.ui.activeView === 'editor' &&
          !!s.editor.selectedImage?.isReady &&
          !(s.ui.activePanel === Panel.Masks && s.editor.activeMaskContainerId),
        execute: (e) => {
          e.preventDefault();
          handleAutoAdjustments();
        }
      },
      auto_white_balance: {
        // Background only, like the Auto button.
        shouldFire: (s) =>
          s.ui.activeView === 'editor' &&
          !!s.editor.selectedImage?.isReady &&
          !(s.ui.activePanel === Panel.Masks && s.editor.activeMaskContainerId),
        execute: (e) => {
          e.preventDefault();
          void handleAutoWhiteBalance();
        }
      },
      auto_straighten: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage?.isReady,
        execute: (e) => {
          e.preventDefault();
          // Held down: one request, not one per key repeat.
          if (e.repeat) return;
          void runAutoStraighten(handleAutoStraighten);
        }
      },
      toggle_second_window: {
        shouldFire: () => useSecondWindowStore.getState().state.available,
        execute: (e) => {
          e.preventDefault();
          if (e.repeat) return;
          toggleSecondWindow();
        }
      },
      toggle_fullscreen: {
        // The photograph alone (Lightroom's F), from the Library and Develop.
        shouldFire: (s) =>
          s.ui.isFullScreen ||
          !!s.editor.selectedImage ||
          (s.ui.activeView !== 'editor' && !!s.library.libraryActivePath),
        execute: (e, s) => {
          e.preventDefault();
          if (e.repeat) return;
          // Not in the middle of a stroke or drag: the viewer would change
          // its size under it (utils/heldPointer).
          if (!s.ui.isFullScreen && pointerHeld()) return;
          // In the Library the active photograph, loaded first when a
          // modified click moved the active one without opening it.
          const active = s.library.libraryActivePath;
          if (!s.ui.isFullScreen && s.ui.activeView !== 'editor' && active && active !== s.editor.selectedImage?.path) {
            handleImageSelect(active, false);
          }
          useUIStore.getState().toggleFullScreen();
        }
      },
      toggle_window_fullscreen: {
        // The window's full screen with the interface as it is.
        shouldFire: () => true,
        execute: (e) => {
          e.preventDefault();
          void toggleWindowFullScreen();
        }
      },
      show_original: {
        // Held, not toggled: the key's release (or the window losing the
        // focus) ends the peek. Auto-repeat keeps it as it is.
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e) => {
          e.preventDefault();
          if (e.repeat || peekKeyRef.current) return;
          if (startBeforePeek()) peekKeyRef.current = eventCode(e);
        }
      },
      toggle_original: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e) => {
          e.preventDefault();
          if (e.repeat) return;
          // A held \ under way is no longer ended by its key's release.
          peekKeyRef.current = null;
          toggleBeforeView();
        }
      },
      toggle_split_view: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e) => {
          e.preventDefault();
          toggleSplitView();
        }
      },
      cycle_compare_mode: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e) => {
          e.preventDefault();
          if (!e.repeat) cycleCompareMode();
        }
      },
      compare_left_right: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e) => {
          e.preventDefault();
          if (!e.repeat) toggleCompareMode('left-right');
        }
      },
      compare_top_bottom: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e) => {
          e.preventDefault();
          if (!e.repeat) toggleCompareMode('top-bottom');
        }
      },
      compare_side_by_side: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e) => {
          e.preventDefault();
          if (!e.repeat) toggleCompareMode('side-by-side');
        }
      },
      cycle_surroundings: {
        shouldFire: (s) => viewerShown(s.ui) && !!s.editor.selectedImage,
        execute: (e, s) => {
          e.preventDefault();
          if (e.repeat) return;
          const next = { normal: 'dim', dim: 'black', black: 'normal' } as const;
          s.ui.setUI({ surroundings: next[s.ui.surroundings] });
        }
      },
      toggle_clipping: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e, s) => {
          e.preventDefault();
          // Both on unless one is on already: then both off.
          const { highlights, shadows } = nextClipSides({
            highlights: s.editor.clipHighlights,
            shadows: s.editor.clipShadows
          });
          s.editor.setEditor({ clipHighlights: highlights, clipShadows: shadows });
        }
      },
      toggle_auto_advance: {
        shouldFire: (s) => !!s.settings.appSettings,
        execute: (e, s) => {
          e.preventDefault();
          if (e.repeat) return;
          const appSettings = s.settings.appSettings!;
          void s.settings.handleSettingsChange({ ...appSettings, autoAdvance: !appSettings.autoAdvance });
        }
      },
      toggle_proof_margin: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage && !!s.settings.appSettings,
        execute: (e, s) => {
          e.preventDefault();
          const appSettings = s.settings.appSettings!;
          void s.settings.handleSettingsChange({ ...appSettings, viewerProofMargin: !appSettings.viewerProofMargin });
        }
      },
      toggle_pointer_readout: {
        shouldFire: (s) => !!s.settings.appSettings,
        execute: (e, s) => {
          e.preventDefault();
          if (e.repeat) return;
          const appSettings = s.settings.appSettings!;
          void s.settings.handleSettingsChange({ ...appSettings, pointerReadout: !appSettings.pointerReadout });
        }
      },
      toggle_soft_proof: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e, s) => {
          e.preventDefault();
          s.editor.setEditor({ softProof: !s.editor.softProof });
        }
      },
      toggle_camera_preview: {
        // A view that never edits, in Develop (the full screen too). With
        // another view of the photograph (the multi view, before/after) or a
        // tool that edits it cannot switch on.
        shouldFire: () => cameraPreviewShown() || cameraPreviewTarget() !== null,
        execute: (e) => {
          e.preventDefault();
          toggleCameraPreview();
        }
      },
      toggle_mask_overlay: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e, s) => {
          e.preventDefault();
          const settings = s.settings.appSettings;
          // The layer's first adjustment switched the overlay off (Lightroom,
          // notes: reference/layers-panel-c1-lr.md): M shows it again, and an
          // overlay shown by M stays on until the next mask is made or painted.
          const autoHidden = s.editor.maskOverlayAuto === 'hidden';
          // With the select tool (a layer selected, no mask tool) M shows or
          // hides that layer's mask; mask tools keep the display setting's M.
          if (s.ui.activePanel === Panel.Masks && s.editor.activeMaskContainerId && !s.editor.activeMaskId) {
            const show = autoHidden || !s.editor.showMaskWithSelectTool;
            s.editor.setEditor(
              show ? { showMaskWithSelectTool: true, maskOverlayAuto: 'pinned' } : { showMaskWithSelectTool: false }
            );
            if (show && settings && maskDisplayOf(settings) === 'never') {
              const next = toggleMaskDisplay(settings);
              s.settings.handleSettingsChange({ ...settings, ...next });
            }
            showMaskDisplayNotice(show ? maskDisplayOf(useSettingsStore.getState().appSettings) : 'never');
            return;
          }
          if (autoHidden && isMaskOverlayShown(maskDisplayOf(settings), false)) {
            s.editor.setEditor({ maskOverlayAuto: 'pinned' });
            showMaskDisplayNotice(maskDisplayOf(settings));
            return;
          }
          if (!settings) return;
          const next = toggleMaskDisplay(settings);
          s.settings.handleSettingsChange({ ...settings, ...next });
          if (next.maskDisplay !== 'never') s.editor.setEditor({ maskOverlayAuto: 'pinned' });
          showMaskDisplayNotice(maskDisplayOf(next));
        }
      },
      toggle_mask_grayscale: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e, s) => {
          e.preventDefault();
          const settings = s.settings.appSettings;
          if (!settings) return;
          // Choosing a display mode shows the overlay, also after the
          // automatic switch-off.
          const next = toggleGrayscaleMask(settings);
          s.settings.handleSettingsChange({ ...settings, ...next });
          showMaskDisplayNotice(maskDisplayOf(next));
          s.editor.setEditor({ maskOverlayAuto: 'pinned' });
        }
      },
      toggle_layer_solo: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.activeMaskContainerId,
        execute: (e, s) => {
          e.preventDefault();
          const layerId = s.editor.activeMaskContainerId;
          if (!layerId) return;
          // A component picked in the list solos that component.
          const componentId = s.editor.focusedMaskComponentId;
          s.editor.setEditor({
            layerSolo: s.editor.layerSolo ? null : { layerId, componentId: componentId ?? null }
          });
        }
      },
      toggle_adjustments: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          s.ui.setPanel(Panel.Adjustments);
        }
      },
      toggle_masks: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          s.ui.setPanel(Panel.Masks);
        }
      },
      // The library column's Metadata and Folders tools, where it is shown
      // (the Library's grid and loupe). In Develop and the full screen, I
      // shows the photograph's facts over it, read only (Lightroom's info
      // overlay); keywords and metadata are edited in the Library.
      toggle_metadata: {
        shouldFire: (s) =>
          ((s.ui.activeView === 'editor' || s.ui.isFullScreen) && !!s.editor.selectedImage) ||
          !!libraryTool('Metadata'),
        execute: (e, s) => {
          e.preventDefault();
          if ((s.ui.activeView === 'editor' || s.ui.isFullScreen) && s.editor.selectedImage) {
            s.ui.setUI({ infoOverlay: !s.ui.infoOverlay });
          } else revealLibraryTool('Metadata');
        }
      },
      toggle_folder_tree: {
        shouldFire: () => !!libraryTool('Folders'),
        execute: (e) => {
          e.preventDefault();
          revealLibraryTool('Folders');
        }
      },
      toggle_analytics: {
        shouldFire: (s) => !!s.editor.selectedImage,
        execute: (e, s) => {
          e.preventDefault();
          // With the brush on a layer, A toggles Auto Mask (Lightroom's key).
          const layer =
            s.ui.activePanel === Panel.Masks
              ? s.editor.adjustments.masks.find((m) => m.id === s.editor.activeMaskContainerId)
              : undefined;
          const component = layer?.subMasks.find((m) => m.id === s.editor.activeMaskId);
          if (component?.type === Mask.Brush) {
            const brush = s.editor.brushSettings || ({ size: DEFAULT_BRUSH_SIZE } as BrushSettings);
            s.editor.setEditor({ brushSettings: { ...brush, autoMask: !brush.autoMask } });
            return;
          }
          toggleScopes(s);
        },
        executeCommand: toggleScopes
      },
      toggle_export: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          s.ui.setPanel(Panel.Export);
        }
      },
      toggle_side_panels: {
        shouldFire: (s) => !s.ui.isFullScreen,
        execute: (e, s) => {
          e.preventDefault();
          s.ui.togglePanels('sides');
        }
      },
      toggle_all_panels: {
        shouldFire: (s) => !s.ui.isFullScreen,
        execute: (e, s) => {
          e.preventDefault();
          s.ui.togglePanels('all');
        }
      },
      toggle_left_panel: {
        shouldFire: (s) => !s.ui.isFullScreen,
        execute: (e, s) => {
          e.preventDefault();
          s.ui.togglePanels('left');
        }
      },
      toggle_right_panel: {
        shouldFire: (s) => !s.ui.isFullScreen,
        execute: (e, s) => {
          e.preventDefault();
          s.ui.togglePanels('right');
        }
      },
      dock_filmstrip_bottom: {
        shouldFire: (s) => s.ui.activeView !== 'library' && !s.ui.isFullScreen,
        execute: (e, s) => {
          e.preventDefault();
          s.ui.setFilmstripDock({ side: 'bottom' });
        }
      },
      dock_filmstrip_left: {
        shouldFire: (s) => s.ui.activeView !== 'library' && !s.ui.isFullScreen,
        execute: (e, s) => {
          e.preventDefault();
          s.ui.setFilmstripDock({ side: 'left' });
        }
      },
      dock_filmstrip_right: {
        shouldFire: (s) => s.ui.activeView !== 'library' && !s.ui.isFullScreen,
        execute: (e, s) => {
          e.preventDefault();
          s.ui.setFilmstripDock({ side: 'right' });
        }
      },
      toggle_bottom_panel: {
        shouldFire: (s) => s.ui.activeView !== 'library' && !s.ui.isFullScreen,
        execute: (e, s) => {
          e.preventDefault();
          s.ui.togglePanels('filmstrip');
        }
      },
      open_settings: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          s.ui.setUI({ isSettingsOpen: true });
        }
      },
      tether_capture: {
        shouldFire: () => isTetherConnected(),
        execute: (e) => {
          e.preventDefault();
          window.dispatchEvent(new Event(TETHER_CAPTURE_EVENT));
        }
      },
      // Lightroom's New Snapshot: the open edit kept under a name of its own,
      // as the Snapshot tool's + button does (StudioSnapshots). Taken in
      // Develop only: a snapshot belongs to a photograph's edit.
      new_snapshot: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage?.isReady,
        execute: (e, s) => {
          e.preventDefault();
          void takeSnapshot(defaultSnapshotName(new Date(), i18n.language), s.editor.adjustments).catch((error) =>
            notify.error(i18n.t('studio.develop.snapshots.failed', { error: String(error) }))
          );
        }
      },
      // ⌘/Ctrl+F: the Library's search field, from Develop too (the field is
      // not on screen there, so the Library comes back first). A focused text
      // field keeps the key for itself (fieldOwnsKey), so typing is never cut.
      focus_search: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          if (s.ui.activeView !== 'library' || s.ui.libraryLoupe || s.ui.isFullScreen) {
            s.ui.setUI({ libraryLoupe: false, isFullScreen: false });
            handleBackToLibrary();
          }
          s.ui.requestSearchFocus();
        }
      },
      focus_keywords: {
        shouldFire: (s) => s.ui.activeView === 'library',
        execute: (e, s) => {
          e.preventDefault();
          if (s.ui.isFullScreen) s.ui.setUI({ isFullScreen: false });
          s.ui.showPanels(['left']);
          s.ui.requestKeywordFocus();
        }
      },
      toggle_crop: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage,
        execute: (e, s) => {
          e.preventDefault();
          if (s.ui.activePanel === Panel.Crop) {
            s.editor.setEditor({ isStraightenActive: !s.editor.isStraightenActive });
          } else {
            s.ui.setPanel(Panel.Crop);
            s.editor.setEditor({ isStraightenActive: true });
          }
        }
      },
      rate_0: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          rateAndAdvance(0, s);
        }
      },
      rate_1: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          rateAndAdvance(1, s);
        }
      },
      rate_2: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          rateAndAdvance(2, s);
        }
      },
      rate_3: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          rateAndAdvance(3, s);
        }
      },
      rate_4: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          rateAndAdvance(4, s);
        }
      },
      rate_5: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          rateAndAdvance(5, s);
        }
      },
      color_label_none: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          handleSetColorLabel(null, shownOnly(s));
        }
      },
      color_label_red: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          handleSetColorLabel('red', shownOnly(s));
        }
      },
      color_label_yellow: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          handleSetColorLabel('yellow', shownOnly(s));
        }
      },
      color_label_green: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          handleSetColorLabel('green', shownOnly(s));
        }
      },
      color_label_blue: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          handleSetColorLabel('blue', shownOnly(s));
        }
      },
      color_label_purple: {
        shouldFire: () => true,
        execute: (e, s) => {
          e.preventDefault();
          handleSetColorLabel('purple', shownOnly(s));
        }
      },
      brush_size_up: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage && s.ui.activePanel === Panel.Masks,
        execute: (e, s) => {
          e.preventDefault();
          // Without brush settings yet, only a size is stored (pre-existing behaviour).
          const currentSettings = s.editor.brushSettings || ({ size: DEFAULT_BRUSH_SIZE } as BrushSettings);
          const newSize = stepBrushSize(currentSettings.size || DEFAULT_BRUSH_SIZE, 1);
          s.editor.setEditor({
            brushSettings: { ...currentSettings, size: newSize }
          });
        }
      },
      brush_size_down: {
        shouldFire: (s) => s.ui.activeView === 'editor' && !!s.editor.selectedImage && s.ui.activePanel === Panel.Masks,
        execute: (e, s) => {
          e.preventDefault();
          // Without brush settings yet, only a size is stored (pre-existing behaviour).
          const currentSettings = s.editor.brushSettings || ({ size: DEFAULT_BRUSH_SIZE } as BrushSettings);
          const newSize = stepBrushSize(currentSettings.size || DEFAULT_BRUSH_SIZE, -1);
          s.editor.setEditor({
            brushSettings: { ...currentSettings, size: newSize }
          });
        }
      }
    };

    const builtinShortcuts = [
      {
        // Capture One's Cmd+Left / Cmd+Right step the primary in its multi view too.
        match: (e: KeyboardEvent, s: ShortcutState) =>
          (eventCode(e) === 'ArrowLeft' || eventCode(e) === 'ArrowRight') &&
          (s.settings.osPlatform === 'macos' ? e.metaKey : e.ctrlKey) &&
          !e.altKey &&
          !e.shiftKey &&
          multiViewActive(s),
        execute: (e: KeyboardEvent, s: ShortcutState) => {
          e.preventDefault();
          stepMultiView(s, eventCode(e) === 'ArrowRight' ? 1 : -1);
        }
      },
      {
        // Home / End: the first / last photograph, as in Lightroom — in the
        // grid, the loupe, the full screen and Develop's filmstrip (in the
        // multi view: of the selection, as its arrows step).
        match: (e: KeyboardEvent, s: ShortcutState) =>
          (eventCode(e) === 'Home' || eventCode(e) === 'End') &&
          !e.altKey &&
          !e.shiftKey &&
          !e.metaKey &&
          !e.ctrlKey &&
          (viewerShown(s.ui) ? !!s.editor.selectedImage : s.ui.activeView === 'library'),
        execute: (e: KeyboardEvent, s: ShortcutState) => {
          e.preventDefault();
          const last = eventCode(e) === 'End';
          if (multiViewActive(s)) {
            const selection = orderedSelection(
              sortedListRef.current.map((image) => image.path),
              s.library.multiSelectedPaths
            );
            const target = last ? selection[selection.length - 1] : selection[0];
            if (target && target !== s.editor.selectedImage?.path)
              handleImageSelect(target, s.ui.activeView === 'editor');
            return;
          }
          const list = sortedListRef.current;
          const target = (last ? list[list.length - 1] : list[0])?.path;
          if (!target) return;
          if (s.ui.activeView === 'editor' && viewerShown(s.ui)) {
            if (target !== s.editor.selectedImage?.path) handleImageSelect(target, true);
            return;
          }
          // The Library (grid, loupe, full screen): it becomes the selection,
          // as a click on it would.
          if (target === (libraryViewer(s.ui) ? s.editor.selectedImage?.path : s.library.libraryActivePath)) return;
          s.library.setLibrary({
            libraryActivePath: target,
            multiSelectedPaths: [target],
            selectionAnchorPath: target
          });
          handleImageSelect(target, false);
        }
      },
      {
        match: (e: KeyboardEvent) => eventCode(e) === 'Escape',
        execute: (e: KeyboardEvent, s: ShortcutState) => {
          e.preventDefault();
          if (s.ui.surroundings !== 'normal' && viewerShown(s.ui) && s.editor.selectedImage) {
            s.ui.setUI({ surroundings: 'normal' });
            return;
          }
          // The camera preview (Shift+\) returns to the edit, and only that:
          // Escape does not also leave the view it was switched on in.
          if (cameraPreviewShown()) hideCameraPreview();
          // The full screen next: its tools are put aside (StudioWorkspace).
          else if (s.ui.isFullScreen) s.ui.toggleFullScreen();
          else if (s.editor.isStraightenActive) s.editor.setEditor({ isStraightenActive: false });
          else if (s.editor.colorPickerTarget !== null) s.editor.setEditor({ colorPickerTarget: null });
          else if (s.editor.filmBasePicking) s.editor.setEditor({ filmBasePicking: false });
          else if (s.editor.isWbPickerActive) s.editor.setEditor({ isWbPickerActive: false, filmBasePicking: false });
          // The spot tool's overlay deselects first; then Escape ends the tool.
          else if (s.editor.isSpotToolActive) s.editor.setEditor({ isSpotToolActive: false, activeSpotId: null });
          else if (s.editor.lumaPickerLayer) s.editor.setEditor({ lumaPickerLayer: null });
          else if (s.editor.tatTarget) s.editor.setEditor({ tatTarget: null });
          else if (s.editor.activeMaskId) s.editor.setEditor({ activeMaskId: null });
          else if (s.editor.activeMaskContainerId) s.editor.setEditor({ activeMaskContainerId: null });
          else if (s.ui.activePanel === Panel.Crop) {
            const entry = cropEntry.current;
            if (entry && entry.path === s.editor.selectedImage?.path) {
              const now = s.editor.adjustments as unknown as Record<string, unknown>;
              const changed = Object.entries(entry.values).some(
                ([key, value]) => JSON.stringify(now[key]) !== JSON.stringify(value)
              );
              if (changed) updateAdjustments((prev) => ({ ...prev, ...entry.values }));
            }
            // A pending Auto straighten answer is for the cancelled edit.
            cropEditCancelled();
            s.ui.setPanel(Panel.Adjustments);
          } else if (s.ui.activeView === 'editor') handleBackToLibrary();
          // The Library's loupe goes back to the grid.
          else if (s.ui.libraryLoupe) s.ui.setUI({ libraryLoupe: false });
          // In the Library, Escape does nothing further (Lightroom, Capture One):
          // RapidRAW's step back to its start screen emptied the session's view.
        }
      },
      {
        // Enter applies the crop and leaves the crop tool, as in Lightroom and
        // Capture One (the crop itself is already live), also when a crop
        // button kept the focus after a click (Space still presses it).
        match: (e: KeyboardEvent, s: ShortcutState) =>
          (eventCode(e) === 'Enter' || eventCode(e) === 'NumpadEnter') &&
          !e.metaKey &&
          !e.ctrlKey &&
          !e.altKey &&
          s.ui.activePanel === Panel.Crop &&
          !s.editor.isStraightenActive &&
          !document.activeElement?.closest('select, [contenteditable="true"]'),
        execute: (e: KeyboardEvent, s: ShortcutState) => {
          e.preventDefault();
          s.ui.setPanel(Panel.Adjustments);
        }
      },
      {
        match: (e: KeyboardEvent, s: ShortcutState) => {
          const isDeleteKey =
            s.settings.osPlatform === 'macos' ? eventCode(e) === 'Backspace' : eventCode(e) === 'Delete';
          return isDeleteKey && s.editor.selectedImage?.isReady && !!s.editor.activeMaskContainerId;
        },
        execute: (e: KeyboardEvent, s: ShortcutState) => {
          e.preventDefault();
          // The component picked in the list goes (Lightroom), else the layer.
          const { activeMaskContainerId, activeMaskId, focusedMaskComponentId } = s.editor;
          const picked = focusedMaskComponentId === activeMaskId ? focusedMaskComponentId : null;
          s.editor.setEditor((state) => {
            const { masks, removed } = deleteMaskSelection(state.adjustments.masks, activeMaskContainerId!, picked);
            return {
              adjustments: { ...state.adjustments, masks },
              activeMaskContainerId: removed === 'component' ? activeMaskContainerId : null,
              activeMaskId: null,
              focusedMaskComponentId: null
            };
          });
        }
      },
      {
        // Space in the Library's grid opens the loupe on the active
        // photograph (Lightroom); in the loupe it zooms as in Develop.
        match: (e: KeyboardEvent, s: ShortcutState) =>
          eventCode(e) === 'Space' &&
          !e.metaKey &&
          !e.ctrlKey &&
          !e.altKey &&
          !e.shiftKey &&
          !viewerShown(s.ui) &&
          !!s.library.libraryActivePath &&
          // From a photograph tile or with nothing focused; Space presses
          // other buttons.
          ownsPanelShortcut(document.activeElement),
        execute: (e: KeyboardEvent, s: ShortcutState) => {
          e.preventDefault();
          const path = s.library.libraryActivePath!;
          if (s.editor.selectedImage?.path !== path) handleImageSelect(path, false);
          s.ui.setUI({ libraryLoupe: true });
        }
      },
      {
        // The grid's arrows and the filmstrip's Shift+Left/Right share the
        // Library's anchor and range endpoint. Develop keeps its open photo
        // even if adding the second photo activates Survey.
        match: (e: KeyboardEvent, s: ShortcutState) => {
          const code = eventCode(e);
          const horizontal = code === 'ArrowLeft' || code === 'ArrowRight';
          if (s.ui.activeView === 'library' && !viewerShown(s.ui)) {
            return horizontal || code === 'ArrowUp' || code === 'ArrowDown';
          }
          return (
            horizontal &&
            e.shiftKey &&
            !e.metaKey &&
            !e.ctrlKey &&
            !e.altKey &&
            s.ui.activeView === 'editor' &&
            !!s.editor.selectedImage &&
            !s.ui.isFullScreen &&
            readModuleLayout(s.ui.uiVisibility.modules, 'develop').filmstrip
          );
        },
        execute: (e: KeyboardEvent, s: ShortcutState) => {
          e.preventDefault();
          const inDevelop = s.ui.activeView === 'editor';
          const activePath = s.library.libraryActivePath ?? (inDevelop ? s.editor.selectedImage?.path : null);
          if (!activePath || sortedListRef.current.length === 0) return;
          const currentIndex = sortedListRef.current.findIndex((img) => img.path === activePath);
          if (currentIndex === -1) return;
          const nextIndex = gridStep(
            currentIndex,
            sortedListRef.current.length,
            eventCode(e),
            inDevelop ? 0 : s.ui.gridColumns
          );
          if (nextIndex === currentIndex) return;
          const nextImage = sortedListRef.current[nextIndex];
          const extend = e.shiftKey && !e.metaKey && !e.ctrlKey && !e.altKey;
          const forward = eventCode(e) === 'ArrowRight' || eventCode(e) === 'ArrowDown';
          // A range does not wrap round the grid's ends: past the last (first) photo it stays.
          if (extend && (forward ? nextIndex < currentIndex : nextIndex > currentIndex)) return;
          if (nextImage && extend) {
            // Shift+arrow extends the selection from the anchor to the new photo
            // (Lightroom, Capture One); the anchor stays, so the range can shrink again.
            const anchorPath = s.library.selectionAnchorPath ?? activePath;
            const anchorIndex = sortedListRef.current.findIndex((img) => img.path === anchorPath);
            s.library.setLibrary({
              libraryActivePath: nextImage.path,
              multiSelectedPaths: selectionRange(
                sortedListRef.current,
                anchorIndex === -1 ? currentIndex : anchorIndex,
                nextIndex
              ),
              selectionAnchorPath: anchorPath
            });
          } else if (nextImage) {
            s.library.setLibrary({
              libraryActivePath: nextImage.path,
              multiSelectedPaths: [nextImage.path],
              selectionAnchorPath: nextImage.path
            });
            handleImageSelect(nextImage.path, false);
          }
        }
      }
    ];

    // The same actions for the menu bar (useAppMenu): its items run these
    // handlers, held by the same rules as the keys.
    const menuCommands: Record<string, AppCommand> = {};
    for (const [action, handler] of Object.entries(actions)) {
      if (KEY_ONLY_ACTIONS.has(action)) continue;
      const checked = CHECKED[action];
      menuCommands[action] = {
        enabled: () => {
          const state = getStoreState();
          return (
            !shortcutsHeld(state, true) &&
            !recipeHeld(action, state) &&
            (!PHOTO_ACTIONS.test(action) || hasPhotoTarget(state)) &&
            (!handler.shouldFire || !!handler.shouldFire(state))
          );
        },
        run: () => {
          const state = getStoreState();
          if (handler.executeCommand) handler.executeCommand(state);
          else handler.execute(new KeyboardEvent('keydown'), state);
        },
        ...(checked ? { checked: () => checked(getStoreState()) } : {})
      };
    }
    const unregisterCommands = registerAppCommands(menuCommands);

    // On macOS WebKit may report Caps Lock locking as keydown and unlocking
    // as keyup. Follow the lock state on both transitions, not the event count.
    const syncMacCapsLock = (event: KeyboardEvent, state: ShortcutState) => {
      if (
        state.settings.osPlatform !== 'macos' ||
        eventCode(event) !== 'CapsLock' ||
        event.repeat ||
        event.metaKey ||
        event.ctrlKey ||
        event.altKey ||
        event.shiftKey ||
        !state.settings.appSettings ||
        !(buildComboMap(state.settings.appSettings.keybinds).get('CapsLock') ?? []).includes('toggle_auto_advance')
      )
        return false;
      event.preventDefault();
      const appSettings = state.settings.appSettings;
      const autoAdvance = event.getModifierState('CapsLock');
      if (appSettings.autoAdvance !== autoAdvance)
        void state.settings.handleSettingsChange({ ...appSettings, autoAdvance });
      return true;
    };

    const handleKeyUp = (event: KeyboardEvent) => {
      const state = getStoreState();
      if (
        event.defaultPrevented ||
        state.ui.isSettingsOpen ||
        shortcutsHeld(state) ||
        fieldOwnsKey(document.activeElement, eventCode(event), event.metaKey || event.ctrlKey)
      )
        return;
      syncMacCapsLock(event, state);
    };

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      const state = getStoreState();
      // Preferences is an aria-modal overlay: Escape closes it (unless a dialog
      // opened over it), and no other shortcut reaches the app behind it.
      if (state.ui.isSettingsOpen) {
        if (eventCode(event) === 'Escape' && !document.querySelector('dialog[open]')) {
          event.preventDefault();
          state.ui.setUI({ isSettingsOpen: false });
        }
        return;
      }
      if (shortcutsHeld(state)) {
        runOverDialogShortcut(event, state);
        return;
      }

      // A select's arrows, Enter and type-to-find belong to it, as a text
      // field's keys do; a slider keeps only the keys that move it.
      const rangeFocused =
        document.activeElement instanceof HTMLInputElement && document.activeElement.type === 'range';
      const rangeOwnsKey =
        rangeFocused && fieldOwnsKey(document.activeElement, eventCode(event), event.metaKey || event.ctrlKey);
      if (!rangeFocused && fieldOwnsKey(document.activeElement, eventCode(event), event.metaKey || event.ctrlKey))
        return;
      // Tab moves the focus between fields and controls; it hides panels only
      // from the photograph, the browser tiles or with nothing focused.
      if (eventCode(event) === 'Tab' && !ownsPanelShortcut(document.activeElement)) return;

      if (!rangeOwnsKey && syncMacCapsLock(event, state)) return;

      for (const builtin of builtinShortcuts) {
        if (!rangeOwnsKey && builtin.match(event, state)) {
          builtin.execute(event, state);
          return;
        }
      }

      // Read per key press so that edited keybinds apply at once. Cursor tool
      // keys (tool_*) are handled by the studio workspace.
      const comboMap = buildComboMap(state.settings.appSettings?.keybinds);
      const normalized = normalizeCombo(event, state.settings.osPlatform, state.ui.activeView === 'library');
      for (const action of comboMap.get(normalized.join('+')) ?? []) {
        if (rangeOwnsKey) continue;
        if (recipeHeld(action, state)) continue;
        // A rating, flag or label key with no photograph to act on says so
        // instead of doing nothing (an import that ended had emptied the
        // selection, and a whole cull's stars went nowhere: RATE2).
        if (CULLING_ACTIONS.test(action) && !hasPhotoTarget(state)) {
          event.preventDefault();
          notify.info(i18n.t('studio.library.noPhotoToRate'), { toastId: NO_PHOTO_NOTICE });
          return;
        }
        const handler = actions[action];
        if (handler) {
          if (!handler.shouldFire || handler.shouldFire(state)) {
            handler.execute(event, state);
            return;
          }
        } else if (!rangeOwnsKey && runAppCommand(action)) {
          // A table key whose command another part of the app owns (New
          // library, Import, Show in Finder…), as its menu item runs it.
          event.preventDefault();
          return;
        }
      }
    };

    window.addEventListener('keydown', handleKeyDown);
    window.addEventListener('keyup', handleKeyUp);
    return () => {
      window.removeEventListener('keydown', handleKeyDown);
      window.removeEventListener('keyup', handleKeyUp);
      unregisterCommands();
    };
  }, [
    handleBackToLibrary,
    handleDeleteSelected,
    handleRemoveFromLibrary,
    handleUndoFileOperation,
    handleRedoFileOperation,
    handleMoveToSelects,
    handleImageSelect,
    showInViewer,
    handlePasteFiles,
    handleZoomChange,
    handleRotate,
    handleCopyAdjustments,
    handleCopyImagePaths,
    handlePasteAdjustments,
    handlePasteFromPrevious,
    handleSyncSettings,
    handleRate,
    handleSetColorLabel,
    toggleSplitView,
    cycleCompareMode,
    toggleCompareMode,
    handleAutoAdjustments,
    handleAutoWhiteBalance,
    handleAutoStraighten
  ]);
};
