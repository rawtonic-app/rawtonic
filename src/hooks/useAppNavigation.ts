import { useCallback, useEffect, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { openDialog } from '../utils/fileDialog';
import i18next from 'i18next';
import { notify } from '../activity/notify';
import { useLibraryStore } from '../store/useLibraryStore';
import { useEditorStore } from '../store/useEditorStore';
import { useUIStore } from '../store/useUIStore';
import { useProcessStore } from '../store/useProcessStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { Invokes, ImageFile, type Activation } from '../components/ui/AppProperties';
import { showsSubfolders } from '../utils/subfolderView';
import type { FolderTree } from '../utils/folderTree';
import { Adjustments, INITIAL_ADJUSTMENTS } from '../utils/adjustments';
import { globalImageCache } from '../utils/ImageLRUCache';
import { debouncedSave, debouncedSetHistory } from './useEditorActions';
import { loadLibraryImages, markLibraryPublication } from '../utils/libraryListing';
import { registerPhotoReload } from '../activity/bridges';
import { noteListedOffline } from '../utils/offline';
import { noteBackgroundAiError } from '../utils/aiErrors';
import { performanceDiagnosticsEnabled, reportPerformance } from './usePerformanceDiagnostics';
import { isBelow } from '../utils/catalogFolders';
import { viewerShown } from '../utils/viewerMode';
import { requestAddFolder } from '../components/session/addFolder';

/** The folder of `roots` that `path` is in (or is), the innermost one: a
 * name prefix is not a parent (`/photos/2024-old` is not in `/photos/2024`). */
export function rootContaining(path: string, roots: string[]): string | undefined {
  return roots
    .filter((root) => path === root || isBelow(path, root))
    .reduce<string | undefined>((best, root) => (!best || root.length > best.length ? root : best), undefined);
}

/** Longest time the previous photograph's frame stands in for the next one. */
const HOLD_FRAME_MS = 700;
/** Longest time the panels keep the previous photograph's look while the
 * next one loads (after that they show it is not ready yet). */
export const HOLD_PANELS_MS = 2000;

type ImageCacheEntry = Parameters<typeof globalImageCache.set>[1];

export interface AppNavigationProps {
  clearThumbnailQueue: () => void;
  refs: {
    transformWrapperRef: React.RefObject<{ resetTransform(time?: number): void } | null>;
    cachedEditStateRef: React.RefObject<ImageCacheEntry | null>;
    selectedImagePathRef: React.RefObject<string | null>;
    isBackendReadyRef: React.RefObject<boolean>;
    latestRenderedJobIdRef: React.RefObject<number>;
    previewJobIdRef: React.RefObject<number>;
    currentResRef: React.RefObject<number>;
    prevAdjustmentsRef: React.RefObject<{ path: string; adjustments: Adjustments } | null>;
  };
}

/** Another folder or album opens: the photo shown in Develop closes (its
 * pending edits saved first), so the file details, metadata and export
 * never act on a photo the new view does not list. */
function closeEditorImage() {
  const { selectedImage, resetHistory, setEditor } = useEditorStore.getState();
  if (!selectedImage) return;
  debouncedSave.flush();
  debouncedSetHistory.flush();
  setEditor({ selectedImage: null, finalPreview: null, uncroppedAdjustedPreviewUrl: null, histogram: null });
  setEditor({ adjustments: INITIAL_ADJUSTMENTS });
  resetHistory(INITIAL_ADJUSTMENTS);
  useEditorStore.getState().patchesSentToBackend.clear();
}

type LibrarySelection = {
  multiSelectedPaths: string[];
  libraryActivePath: string | null;
  selectionAnchorPath: string | null;
};

/** The Library's selection when a loose photograph (one the Library does not
 * list) leaves Develop for the Library: what was selected before it opened,
 * as far as the Library still lists it. */
export function selectionAfterLoosePhoto(before: LibrarySelection | null, listed: (path: string) => boolean) {
  const multiSelectedPaths = (before?.multiSelectedPaths ?? []).filter(listed);
  const keep = (path: string | null | undefined) => (path && listed(path) ? path : null);
  const libraryActivePath = keep(before?.libraryActivePath) ?? multiSelectedPaths[0] ?? null;
  return {
    multiSelectedPaths: multiSelectedPaths.length ? multiSelectedPaths : libraryActivePath ? [libraryActivePath] : [],
    libraryActivePath,
    selectionAnchorPath: keep(before?.selectionAnchorPath) ?? libraryActivePath
  };
}

export function useAppNavigation({ clearThumbnailQueue, refs }: AppNavigationProps) {
  const libraryLoad = useRef<AbortController | null>(null);
  /** Folder and album loads that came to their end (not aborted ones). */
  const finishedLoads = useRef(new WeakSet<AbortController>());
  /** The Library's selection from before a loose photograph opened. */
  const selectionBeforeLoose = useRef<LibrarySelection | null>(null);
  useEffect(() => () => libraryLoad.current?.abort(), []);
  const {
    transformWrapperRef,
    cachedEditStateRef,
    selectedImagePathRef,
    isBackendReadyRef,
    latestRenderedJobIdRef,
    previewJobIdRef,
    currentResRef,
    prevAdjustmentsRef
  } = refs;

  const handleGoHome = useCallback(() => {
    libraryLoad.current?.abort();
    useLibraryStore.getState().setLibrary({
      rootPaths: [],
      currentFolderPath: null,
      activeAlbumId: null,
      imageList: [],
      imageRatings: {},
      folderTrees: [],
      multiSelectedPaths: [],
      libraryActivePath: null,
      expandedFolders: new Set(),
      isViewLoading: false
    });
  }, []);

  const handleBackToLibrary = useCallback(() => {
    const { selectedImage } = useEditorStore.getState();
    const { setLibrary } = useLibraryStore.getState();
    const { setUI } = useUIStore.getState();

    if (selectedImage?.path && cachedEditStateRef.current) {
      globalImageCache.set(selectedImage.path, cachedEditStateRef.current);
    }
    if (transformWrapperRef.current) {
      transformWrapperRef.current.resetTransform(0);
    }
    useEditorStore.getState().setEditor({
      zoom: 1,
      showOriginal: false,
      toolBefore: null,
      previewOverride: null
    });

    debouncedSave.flush();
    debouncedSetHistory.flush();

    const lastActivePath = selectedImage?.path ?? null;
    const { imageList } = useLibraryStore.getState();
    const listed = (path: string) => imageList.some((file) => file.path === path);

    if (lastActivePath && !listed(lastActivePath)) {
      // A loose photograph (opened from outside the Library) is not part of
      // it: the Library comes back with the selection it had before, and
      // the photograph is closed (its edits are saved above), so Navigator,
      // Metadata and the loupe never show or change a photo the Library
      // does not list (G76/WUX11).
      setLibrary(selectionAfterLoosePhoto(selectionBeforeLoose.current, listed));
      selectionBeforeLoose.current = null;
      closeEditorImage();
      selectedImagePathRef.current = null;
      // The photograph may still have been loading: its loader no longer
      // ends that state for a photo that is closed (useImageLoader), and
      // the Library would wait for ever. A folder or album load under way
      // keeps the state and ends it itself.
      const load = libraryLoad.current;
      if (!load || load.signal.aborted || finishedLoads.current.has(load)) setLibrary({ isViewLoading: false });
    } else {
      setLibrary({ libraryActivePath: lastActivePath });
    }
    setUI({ activeView: 'library', slideDirection: 1 });
  }, [cachedEditStateRef, transformWrapperRef, selectedImagePathRef]);

  const handleImageSelect = useCallback(
    async (path: string, openInEditor: boolean = true) => {
      const { selectedImage, resetHistory, setEditor } = useEditorStore.getState();
      const { setLibrary, multiSelectedPaths } = useLibraryStore.getState();
      const { setUI } = useUIStore.getState();

      // Develop, or the Library's loupe or full screen: the native viewer
      // is showing a photograph, so the next one swaps in as there.
      const wasInEditor = viewerShown(useUIStore.getState());
      if (openInEditor) {
        setUI({ activeView: 'editor' });
      }

      if (selectedImage?.path === path) return;

      // Capture One-style switch: the native side shows the next photograph's
      // developed preview at once, before any of the webview's own work below.
      // A still (thumbnail) of the photograph left counts as shown: stepping
      // on before its developed frame keeps swapping natively.
      const frameShown =
        useEditorStore.getState().hasRenderedFirstFrame || useEditorStore.getState().stillPreview !== null;
      if (performanceDiagnosticsEnabled) {
        reportPerformance('activate_decision', {
          wasInEditor: wasInEditor ? 1 : 0,
          shown: frameShown ? 1 : 0
        });
      }
      useEditorStore.getState().setEditor({ stillPreview: null });
      if (wasInEditor && frameShown) {
        void invoke<Activation>(Invokes.ActivatePhoto, {
          path,
          adjustments: globalImageCache.get(path)?.adjustments ?? null
        })
          .then((shown) => {
            // Its thumbnail is on screen natively: held (instead of the
            // previous photograph's frame) until its first developed frame,
            // and marked as a preview meanwhile.
            const now = useEditorStore.getState();
            if (shown === 'still' && now.selectedImage?.path === path && !now.hasRenderedFirstFrame) {
              now.setEditor({ stillPreview: path, holdingNativeFrame: true });
            }
          })
          .catch(() => {});
      }

      useEditorStore.getState().patchesSentToBackend.clear();
      debouncedSave.flush();
      // The last edit is a step of the History the photograph keeps.
      debouncedSetHistory.flush();

      if (selectedImage?.path && cachedEditStateRef.current) {
        globalImageCache.set(selectedImage.path, cachedEditStateRef.current);
      }

      const cachedThumb = useProcessStore.getState().thumbnails[path];
      const cachedMedium = useProcessStore.getState().mediumThumbnails[path] || cachedThumb;

      const cached = globalImageCache.get(path);
      const isFrontendCached = Boolean(cached && cached.selectedImage?.isReady);
      // Every source switch waits for native activation. Meanwhile the old
      // frame stays on screen (as Lightroom and Capture One swap previews)
      // when Develop was already showing one, for at most HOLD_FRAME_MS;
      // the new photograph never renders into the old frame's placement.
      const holdingNativeFrame =
        wasInEditor && frameShown && useSettingsStore.getState().appSettings?.useWgpuRenderer !== false;
      // Stepping from a ready photograph (arrows, filmstrip, multi view):
      // the panels keep showing its values until the next one's arrive.
      const panelsHeld = wasInEditor && Boolean(selectedImage?.isReady);
      setEditor({ hasRenderedFirstFrame: false, nativeCropFrame: false, holdingNativeFrame, panelsHeld });
      if (panelsHeld) {
        setTimeout(() => {
          const now = useEditorStore.getState();
          if (now.selectedImage?.path === path && now.panelsHeld && !now.selectedImage.isReady) {
            useEditorStore.getState().setEditor({ panelsHeld: false });
          }
        }, HOLD_PANELS_MS);
      }
      if (holdingNativeFrame) {
        setTimeout(() => {
          const now = useEditorStore.getState();
          // A still of this photograph stays until its developed frame.
          if (now.selectedImage?.path === path && now.holdingNativeFrame && now.stillPreview !== path) {
            useEditorStore.getState().setEditor({ holdingNativeFrame: false });
          }
        }, HOLD_FRAME_MS);
      }

      selectedImagePathRef.current = path;

      const library = useLibraryStore.getState();
      const listed = (candidate: string) => library.imageList.some((file) => file.path === candidate);
      if (listed(path)) selectionBeforeLoose.current = null;
      else if (!selectedImage || listed(selectedImage.path)) {
        // A loose photograph takes the selection while it is in Develop;
        // the Library gets its own back with handleBackToLibrary.
        selectionBeforeLoose.current = {
          multiSelectedPaths: library.multiSelectedPaths,
          libraryActivePath: library.libraryActivePath,
          selectionAnchorPath: library.selectionAnchorPath
        };
      }

      const newMultiSelectedPaths = multiSelectedPaths.includes(path) ? multiSelectedPaths : [path];

      setLibrary({
        multiSelectedPaths: newMultiSelectedPaths,
        libraryActivePath: path,
        selectionAnchorPath: path
      });

      setEditor({
        showOriginal: false,
        activeMaskId: null,
        activeMaskContainerId: null,
        isWbPickerActive: false,
        colorPickerTarget: null,
        filmBasePicking: false,
        colorRangeShow: null,
        layerSolo: null,
        activeColorRangeId: null,
        toolBefore: null,
        previewOverride: null
      });

      setUI({ compactEditorPanelHeightOverride: null });

      if (isFrontendCached && cached) {
        setEditor({
          selectedImage: {
            ...cached.selectedImage,
            isReady: false,
            isDecoded: false,
            isPreviewReady: false,
            thumbnailUrl: cachedMedium || cached.selectedImage.thumbnailUrl,
            thumbnailSource: cachedMedium ? undefined : cached.selectedImage.thumbnailSource
          },
          originalSize: cached.originalSize,
          previewSize: cached.previewSize,
          histogram: cached.histogram,
          waveform: cached.waveform,
          finalPreview: cached.finalPreview,
          uncroppedAdjustedPreviewUrl: cached.uncroppedPreviewUrl
        });

        setEditor({ adjustments: cached.adjustments });
        resetHistory(cached.adjustments);
        prevAdjustmentsRef.current = null;

        setLibrary({ isViewLoading: true });
        latestRenderedJobIdRef.current = previewJobIdRef.current;
        isBackendReadyRef.current = false;
        currentResRef.current = 0;
        // useImageLoader handles cached and uncached activation together; it
        // refreshes metadata concurrently and publishes readiness only once.

        return;
      }

      isBackendReadyRef.current = true;

      const imageFile = useLibraryStore.getState().imageList.find((img) => img.path === path);
      setEditor((state) => {
        const prev = state.finalPreview?.url;
        if (prev?.startsWith('blob:') && !globalImageCache.isProtected(prev)) {
          setTimeout(() => {
            if (!globalImageCache.isProtected(prev)) URL.revokeObjectURL(prev);
          }, 250);
        }
        return {
          finalPreview: null,
          selectedImage: {
            exif: imageFile?.exif ?? null,
            group_id: imageFile?.group_id ?? null,
            height: 0,
            isRaw: false,
            isReady: false,
            isDecoded: false,
            metadata: null,
            path,
            thumbnailUrl: cachedMedium,
            width: 0
          },
          originalSize: { width: 0, height: 0 },
          previewSize: { width: 0, height: 0 },
          // Held panels keep the last histogram until the next one arrives.
          ...(panelsHeld ? {} : { histogram: null, waveform: null }),
          uncroppedAdjustedPreviewUrl: null
        };
      });

      setLibrary({ isViewLoading: true });

      setEditor((state) => {
        if (state.interactivePatch?.url) URL.revokeObjectURL(state.interactivePatch.url);
        return { interactivePatch: null };
      });
    },
    [
      cachedEditStateRef,
      currentResRef,
      isBackendReadyRef,
      latestRenderedJobIdRef,
      prevAdjustmentsRef,
      previewJobIdRef,
      selectedImagePathRef
    ]
  );

  const handleSelectSubfolder = useCallback(
    async (
      path: string | null,
      isNewRoot = false,
      preloadedImages?: ImageFile[],
      expandParents = true,
      preserveEditor = false,
      skipHistory = false
    ) => {
      libraryLoad.current?.abort();
      const load = new AbortController();
      libraryLoad.current = load;
      if (!path) {
        handleGoHome();
        return;
      }
      const { appSettings, handleSettingsChange } = useSettingsStore.getState();
      const { pinnedFolders } = appSettings || { pinnedFolders: [] };
      const { setLibrary } = useLibraryStore.getState();
      const { setUI } = useUIStore.getState();
      const { setProcess } = useProcessStore.getState();

      if (!skipHistory && path) {
        useLibraryStore.getState().pushNavHistory({ type: 'folder', path });
      }

      if (!preserveEditor) {
        await invoke(Invokes.CancelThumbnailGeneration);
        if (load.signal.aborted) return;
        clearThumbnailQueue();
        setLibrary({ isViewLoading: true, activeAlbumId: null, libraryScrollTop: 0 });
        setProcess({ thumbnails: {}, quickThumbnails: {} });
        globalImageCache.clear();
        setUI({ activeView: 'library' });
      } else {
        setLibrary({ isViewLoading: true });
      }

      try {
        const { rootPaths, expandedFolders: currentExpandedFolders } = useLibraryStore.getState();
        let newExpandedFolders = new Set(currentExpandedFolders);

        if (isNewRoot && path) {
          newExpandedFolders = new Set([path]);
          if (appSettings) {
            handleSettingsChange({ ...appSettings, lastRootPath: path });
          }
        } else if (path && expandParents) {
          const allRoots = [...(rootPaths || []), ...(pinnedFolders || [])].filter(Boolean) as string[];
          const relevantRoot = rootContaining(path, allRoots);

          if (relevantRoot) {
            const separator = path.includes('/') ? '/' : '\\';
            const parentSeparatorIndex = path.lastIndexOf(separator);

            if (parentSeparatorIndex > -1 && path.length > relevantRoot.length) {
              let current = path.substring(0, parentSeparatorIndex);
              while (current && current.length >= relevantRoot.length) {
                newExpandedFolders.add(current);
                const nextParentIndex = current.lastIndexOf(separator);
                if (nextParentIndex === -1 || current === relevantRoot) break;
                current = current.substring(0, nextParentIndex);
              }
            }
            newExpandedFolders.add(relevantRoot);
          }
        }

        setLibrary({
          currentFolderPath: path,
          expandedFolders: newExpandedFolders,
          ...(preserveEditor ? {} : { imageList: [], multiSelectedPaths: [], libraryActivePath: null })
        });

        if (!preserveEditor) closeEditorImage();

        let files: ImageFile[];
        if (preloadedImages) {
          files = preloadedImages;
        } else {
          files = await loadLibraryImages(
            path,
            showsSubfolders(path, appSettings, useLibraryStore.getState().subfolderDefaultRoot),
            load.signal
          );
        }
        if (load.signal.aborted) return;

        const publishStarted = performanceDiagnosticsEnabled ? performance.now() : 0;
        const initialRatings: Record<string, number> = {};
        files.forEach((f) => {
          if (f.rating !== undefined) {
            initialRatings[f.path] = f.rating;
          }
        });
        markLibraryPublication(files);
        setLibrary({ imageRatings: initialRatings, imageList: files });
        noteListedOffline(files);
        if (performanceDiagnosticsEnabled)
          reportPerformance('library_publish', {
            ms: performance.now() - publishStarted,
            assets: files.length
          });

        if (!preserveEditor) {
          invoke(Invokes.StartBackgroundIndexing, { folderPath: path }).catch((err) => {
            console.error('Failed to start background indexing:', err);
            // Automatic keywords are on but the AI runtime is missing.
            noteBackgroundAiError(err);
          });
        }
      } catch (err) {
        if (load.signal.aborted) return;
        console.error('Failed to load folder contents:', err);
        notify.error('Failed to load images from the selected folder.');
      } finally {
        finishedLoads.current.add(load);
        if (!load.signal.aborted) useLibraryStore.getState().setLibrary({ isViewLoading: false });
      }
    },
    [clearThumbnailQueue, handleGoHome]
  );

  const handleSelectAlbum = useCallback(
    async (albumId: string, albumName: string, imagePaths: string[], preserveEditor = false, skipHistory = false) => {
      libraryLoad.current?.abort();
      const load = new AbortController();
      libraryLoad.current = load;
      const { setLibrary } = useLibraryStore.getState();
      const { setUI } = useUIStore.getState();

      if (!skipHistory) {
        useLibraryStore.getState().pushNavHistory({ type: 'album', path: albumId, albumName, images: imagePaths });
      }

      if (!preserveEditor) {
        await invoke(Invokes.CancelThumbnailGeneration);
        if (load.signal.aborted) return;
        clearThumbnailQueue();
        setLibrary({ libraryScrollTop: 0 });
        globalImageCache.clear();
        setUI({ activeView: 'library' });
      }

      const albumFolderPath = `Album: ${albumName}`;

      setLibrary({
        isViewLoading: true,
        currentFolderPath: albumFolderPath,
        activeAlbumId: albumId,
        ...(preserveEditor ? {} : { multiSelectedPaths: [], libraryActivePath: null })
      });
      // As for folders: the previous photo is not left as the edit and export target.
      if (!preserveEditor) closeEditorImage();

      try {
        const files: ImageFile[] = await invoke(Invokes.GetAlbumImages, { paths: imagePaths });
        if (load.signal.aborted) return;

        const initialRatings: Record<string, number> = {};
        files.forEach((f) => {
          if (f.rating !== undefined) initialRatings[f.path] = f.rating;
        });

        markLibraryPublication(files);
        setLibrary({
          imageRatings: initialRatings,
          imageList: files,
          ...(preserveEditor ? {} : { multiSelectedPaths: [], libraryActivePath: null })
        });
      } catch (err) {
        if (load.signal.aborted) return;
        console.error('Failed to load album images:', err);
        notify.error(`Failed to load album: ${err}`);
      } finally {
        finishedLoads.current.add(load);
        if (!load.signal.aborted) setLibrary({ isViewLoading: false });
      }
    },
    [clearThumbnailQueue]
  );

  const handleNavBack = useCallback(async () => {
    const { navHistory, navIndex, setLibrary } = useLibraryStore.getState();

    if (navIndex > 0) {
      const targetIndex = navIndex - 1;
      const target = navHistory[targetIndex];
      setLibrary({ navIndex: targetIndex });

      if (target.type === 'folder') {
        handleSelectSubfolder(target.path, false, undefined, true, false, true);
      } else if (target.type === 'album') {
        handleSelectAlbum(target.path, target.albumName!, target.images!, false, true);
      }
    }
  }, [handleSelectSubfolder, handleSelectAlbum]);

  const handleNavForward = useCallback(async () => {
    const { navHistory, navIndex, setLibrary } = useLibraryStore.getState();

    if (navIndex < navHistory.length - 1) {
      const targetIndex = navIndex + 1;
      const target = navHistory[targetIndex];
      setLibrary({ navIndex: targetIndex });

      if (target.type === 'folder') {
        handleSelectSubfolder(target.path, false, undefined, true, false, true);
      } else if (target.type === 'album') {
        handleSelectAlbum(target.path, target.albumName!, target.images!, false, true);
      }
    }
  }, [handleSelectSubfolder, handleSelectAlbum]);

  /** Lists `selectedPath` in the Folders panel (a browse root) and shows it. */
  const showFolder = useCallback(
    async (selectedPath: string) => {
      const { appSettings, handleSettingsChange } = useSettingsStore.getState();
      const { rootPaths, folderTrees, setLibrary } = useLibraryStore.getState();
      if (!rootPaths.includes(selectedPath)) {
        const newRootPaths = [...rootPaths, selectedPath];
        setLibrary({ rootPaths: newRootPaths });

        if (appSettings) {
          handleSettingsChange({ ...appSettings, rootFolders: newRootPaths });
        }

        setLibrary({ isTreeLoading: true });
        try {
          const newTree = await invoke<FolderTree>(Invokes.GetFolderTree, {
            path: selectedPath,
            expandedFolders: [selectedPath],
            showImageCounts: appSettings?.enableFolderImageCounts || appSettings?.folderTreeSort?.key === 'imageCount'
          });
          setLibrary({ folderTrees: [...folderTrees, newTree] });
        } catch (e) {
          notify.error(`Failed to load folder tree: ${e}`);
        } finally {
          setLibrary({ isTreeLoading: false });
        }
      }
      await handleSelectSubfolder(selectedPath, true);
    },
    [handleSelectSubfolder]
  );

  /** Folders › "Add Folder…": with a library open its dialog decides what
   * the folder becomes (a catalog adds its photographs where they are, a
   * session only shows it; addFolder.ts); else the folder is shown. */
  const handleOpenFolder = useCallback(async () => {
    try {
      const selected = await openDialog({
        directory: true,
        multiple: false,
        title: i18next.t('studio.library.folders.addFolderTitle'),
        purpose: 'addFolder'
      });
      if (typeof selected !== 'string' || !selected) return;
      if (!requestAddFolder({ folder: selected, show: () => showFolder(selected) })) await showFolder(selected);
    } catch (err) {
      console.error('Failed to open directory dialog:', err);
      notify.error('Failed to open folder selection dialog.');
    }
  }, [showFolder]);

  // Reload of a photograph whose file was replaced on disk (the save was
  // refused): opens it again from its file, dropping what was kept of the old
  // image; the recipe the refused save kept is applied on opening. It works
  // from any photograph, library or Develop: the notice stays under Needs
  // attention after the user moved on, and the kept edit is the one thing
  // that must not be lost, so the action takes the user back to that photo.
  useEffect(
    () =>
      registerPhotoReload(async (path) => {
        globalImageCache.delete(path);
        if (useEditorStore.getState().selectedImage?.path === path) {
          useEditorStore.getState().setEditor({ selectedImage: null });
          selectedImagePathRef.current = null;
          // The editor must render without the photograph once: the loader
          // starts a load when the selected path changes, and a selection
          // cleared and restored in one batch would change nothing for it.
          await new Promise((resolve) => setTimeout(resolve, 0));
        }
        await handleImageSelect(path);
      }),
    [handleImageSelect, selectedImagePathRef]
  );

  return {
    handleGoHome,
    handleBackToLibrary,
    handleImageSelect,
    handleSelectSubfolder,
    handleSelectAlbum,
    handleOpenFolder,
    showFolder,
    handleNavBack,
    handleNavForward
  };
}
