import { joinPath } from '../utils/path';
import { isBelow } from '../utils/catalogFolders';
import { withDevelopDefaults, withoutDevelopDefaults } from '../utils/developDefaults';
import { photoDefaultItems } from '../components/studio/developDefaultsMenus';
import { fileManagerLabelKey } from '../utils/platformLabels';
import { ComponentProps, useCallback, useEffect, useMemo } from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
  Aperture,
  AppWindow,
  SquarePen,
  Check,
  ClipboardPaste,
  Copy,
  CopyPlus,
  Edit,
  FileEdit,
  FileInput,
  Folder,
  Sparkles,
  FolderInput,
  FolderPlus,
  Images,
  LayoutTemplate,
  LayoutGrid,
  LayersArrowDown,
  Redo,
  RotateCcw,
  Star,
  SquaresUnite,
  Palette,
  Tag,
  Trash2,
  Undo,
  X,
  Users,
  Gauge,
  Layers,
  Film,
  Plane,
  Mountain,
  Sun,
  Camera,
  Map,
  Heart,
  Car,
  Briefcase,
  User,
  Album as AlbumIcon,
  PencilSparkles,
  Ruler,
  SunMedium,
  Clock,
  Crosshair,
  Repeat,
  FolderMinus
} from 'lucide-react';
import { notify } from '../activity/notify';
import { reportUnresolvedXmp, resolveXmpConflicts } from '../components/session/SessionXmpStatus';
import { loadPresetLibrary, usePresetStore, type UserPreset } from './usePresets';
import { loadBuiltinPresets, presetName, useBuiltinPresets } from '../utils/builtinPresets';
import { useTranslation } from 'react-i18next';
import i18n from 'i18next';
import { changeLibraryAlbums } from '../components/studio/libraryAlbums';
import { useContextMenu } from '../context/ContextMenuContext';
import { canUndo, canRedo, getUndoLabel, getRedoLabel, undo, redo } from '../utils/appUndo';
import { debouncedSetHistory, useEditorStore } from '../store/useEditorStore';
import { hasTemporaryDevelopPreview, useScopeReferenceStore } from '../utils/scopeReference';
import { isRawInLibrary, useLibraryStore } from '../store/useLibraryStore';
import { usableSessionFolder } from '../utils/sessionFolders';
import { useProcessStore } from '../store/useProcessStore';
import { createVirtualCopy } from './useVirtualCopyCommand';
import { CLOSED_MERGE_MODAL, useUIStore } from '../store/useUIStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { shortcutHint } from '../utils/keyboardUtils';
import {
  Invokes,
  Option,
  OPTION_SEPARATOR,
  type RelinkReport,
  Panel,
  AlbumItem,
  Album,
  AlbumGroup,
  ImageMetadata
} from '../components/ui/AppProperties';
import {
  Color,
  COLOR_LABELS,
  initialAdjustmentsFor,
  normalizeLoadedAdjustments,
  withPresetVersions
} from '../utils/adjustments';
import TaggingSubMenu from '../context/TaggingSubMenu';
import SessionAlbumSubMenu from '../components/studio/SessionAlbumSubMenu';
import { exportPreviousState, exportWithPrevious, lastExportSummary } from '../utils/exportPrevious';
import { EditWithSubMenu, OpenWithSubMenu, editWithOptions, openWithOptions } from '../components/studio/OpenWithMenus';
import { SESSION_ALBUM_PREFIX, SESSION_ALBUMS_CHANGED } from '../components/studio/StudioAlbums';
import { isCurrentEditorImage, recipeWrite, useEditorActions } from './useEditorActions';
import { useSeriesMatchDialog } from '../components/studio/SeriesMatchDialog';
import { useCaptureTimeDialog } from '../components/studio/CaptureTimeDialog';
import { saveFailure, useLibraryActions } from './useLibraryActions';
import { globalImageCache } from '../utils/ImageLRUCache';
import { runAutoStraighten } from '../utils/autoStraighten';
import { previewsMenu } from '../utils/previews';
import { MISSING_VIEW_ID, offlineMenu } from '../utils/offline';
import { PREVIOUS_IMPORT_VIEW_ID } from '../utils/folderSync';
import { registerAppCommands } from '../utils/appCommands';
import { noteTool } from '../components/contribute/usageStats';
import { withSourceFrameOf } from '../utils/sourceFrame';
import { useStackStore, stackKey, canMoveInStack, canSplitStack } from '../store/useStackStore';
import { showProofSheet } from '../components/studio/ProofSheetDialog';
import {
  autoStackScope,
  groupIntoStack,
  moveInStack,
  moveToTopOfStack,
  removeFromStack,
  setAllStacks,
  splitStack,
  toggleStacks,
  unstack,
  useAutoStackDialog
} from '../utils/stacks';
import { isCopy, isCopyOf, sourceOf } from '../entities/photo/photoRef';

const MERGE_LIMITS = { panorama: [2, 30], hdr: [2, 9], hdrPanorama: [4, Infinity], focusStack: [2, Infinity] } as const;

type TaggingSubMenuProps = Omit<ComponentProps<typeof TaggingSubMenu>, 'hideContextMenu'>;

/** The command's key at a menu row's right (UX4-06), as the user bound it. */
function menuKey(action: string): string | null {
  const { appSettings, osPlatform } = useSettingsStore.getState();
  return shortcutHint(action, appSettings?.keybinds, osPlatform);
}

export interface UseAppContextMenusProps {
  handleImageSelect: (path: string, openInEditor?: boolean) => void;
  handleBackToLibrary: () => void;
  handleRenameFiles: (paths: string[]) => void;
  /** Capture One's Move to Selects for the selection (sessions only). */
  handleMoveToFolder?: (paths: string[], destination: string) => Promise<void>;
  handleLibraryRefresh: () => Promise<void>;
  refreshImageList: () => Promise<void>;
  executeDelete: (paths: string[], options: { includeAssociated: boolean }) => Promise<void>;
  /** Remove from Library…: asks, then the photos leave the library, files kept. */
  handleRemoveFromLibrary?: (paths: string[]) => void;
  /** Shows the session's Missing Photographs view. */
  handleShowMissing?: () => void;
  /** After Locate Photo / Locate Folder (else the view is refreshed). */
  handleRelinked?: (report: RelinkReport) => Promise<void>;
}

/** Export with Previous for `paths` (Lightroom's ⌥⇧⌘E): greyed out, saying
 * why, before the library's first export; else its tooltip names the
 * recipes it repeats. */
function exportPreviousItem(paths: string[]): Option {
  const state = exportPreviousState(paths);
  return {
    icon: Repeat,
    label: i18n.t('appMenu.items.export_previous'),
    shortcut: menuKey('export_previous'),
    disabled: !state.enabled,
    title: state.enabled ? lastExportSummary() : state.hint,
    onClick: () => void exportWithPrevious(paths)
  };
}

/** The photographs the menu bar's photo commands act on: the one open in
 * Develop, the loupe or the full screen, else the Library's selection. */
export function menuBarPhotos(): string[] {
  const { activeView, isFullScreen, libraryLoupe } = useUIStore.getState();
  const shown = useEditorStore.getState().selectedImage?.path;
  if (activeView === 'editor' || isFullScreen || libraryLoupe) return shown ? [shown] : [];
  return useLibraryStore.getState().multiSelectedPaths;
}

export function useAppContextMenus(props: UseAppContextMenusProps) {
  const { t } = useTranslation();
  const { showContextMenu } = useContextMenu();
  useEffect(() => {
    // The Library's Apply Preset menu needs the list before Develop opens.
    if (usePresetStore.getState().presets.length === 0) void loadPresetLibrary();
    // Rawtonic's own styles and adaptive presets are applied from the same menu.
    void loadBuiltinPresets();
  }, []);

  const {
    handleAutoAdjustments,
    handleAutoLensCorrection,
    handleAutoStraighten,
    handleResetAdjustments,
    handleCopyAdjustments,
    handlePasteAdjustments,
    applyAdjustmentsToPaths
  } = useEditorActions();
  const { handleRate, handleSetColorLabel, applyTagDelta } = useLibraryActions();

  useEffect(
    () =>
      registerAppCommands({
        auto_lens_correction: {
          paletteLabel: t('contextMenus.thumbnail.autoLensCorrection', { count: 2 }),
          enabled: () => useLibraryStore.getState().multiSelectedPaths.length > 0,
          run: () => handleAutoLensCorrection(useLibraryStore.getState().multiSelectedPaths)
        },
        convert_negative: {
          paletteLabel: t('contextMenus.thumbnail.convertNegative', { count: 2 }),
          enabled: () => useLibraryStore.getState().multiSelectedPaths.length > 0,
          run: () =>
            useUIStore.getState().setUI({
              negativeModalState: { isOpen: true, targetPaths: [...useLibraryStore.getState().multiSelectedPaths] }
            })
        },
        ...Object.fromEntries(
          (
            [
              ['merge_panorama', 'panorama', t('contextMenus.editor.stitchPanorama'), ...MERGE_LIMITS.panorama],
              ['merge_hdr', 'hdr', t('contextMenus.editor.mergeHdr'), ...MERGE_LIMITS.hdr],
              ['merge_hdr_panorama', 'hdrPanorama', t('contextMenus.merge.hdrPanorama'), ...MERGE_LIMITS.hdrPanorama],
              ['merge_focus_stack', 'focusStack', t('contextMenus.merge.focusStack'), ...MERGE_LIMITS.focusStack]
            ] as const
          ).map(([id, kind, paletteLabel, min, max]) => [
            id,
            {
              paletteLabel,
              disabledHint: () => {
                const count = useLibraryStore.getState().multiSelectedPaths.length;
                if (count < min)
                  return t(min === 4 ? 'commandPalette.selectFourPhotos' : 'commandPalette.selectTwoPhotos');
                if (count > max) return t('commandPalette.selectAtMostPhotos', { max });
              },
              enabled: () => {
                const count = useLibraryStore.getState().multiSelectedPaths.length;
                return count >= min && count <= max;
              },
              run: () =>
                useUIStore.getState().setUI({
                  mergeModalState: {
                    ...CLOSED_MERGE_MODAL,
                    isOpen: true,
                    kind,
                    sourcePaths: [...useLibraryStore.getState().multiSelectedPaths]
                  }
                })
            }
          ])
        ),
        match_light: {
          disabledHint: () => t('commandPalette.selectTwoPhotos'),
          enabled: () => useLibraryStore.getState().multiSelectedPaths.length >= 2,
          run: () => {
            const { multiSelectedPaths: paths, libraryActivePath } = useLibraryStore.getState();
            const selected = useEditorStore.getState().selectedImage?.path;
            const candidates =
              useUIStore.getState().activeView === 'editor' ? [selected, libraryActivePath] : [libraryActivePath];
            const reference = candidates.find((path) => path && paths.includes(path)) ?? paths[0];
            useSeriesMatchDialog.getState().open({ paths: [...paths], references: [reference] });
          }
        },
        shift_capture_time: {
          disabledHint: () => t('commandPalette.selectPhotos'),
          enabled: () => useLibraryStore.getState().multiSelectedPaths.length > 0,
          run: () => useCaptureTimeDialog.getState().open(useLibraryStore.getState().multiSelectedPaths)
        }
      }),
    [handleAutoLensCorrection, t]
  );

  /** Capture One's Styles / Lightroom's Saved Preset for the selection, in the Library. */
  const presetMenu = (items: UserPreset[], paths: string[]): Option => {
    const entry = (preset: { id: string; name: string; adjustments: unknown; presetType?: string }): Option => ({
      label: preset.name,
      onClick: () => {
        // A style replaces each photo's last applied one, as in the styles list.
        const style =
          preset.presetType !== 'tool' && preset.presetType !== 'adaptive' ? { style: { id: preset.id } } : undefined;
        applyAdjustmentsToPaths(withPresetVersions(structuredClone(preset.adjustments) as never), paths, style);
        noteTool('presets');
      }
    });
    const own = items.flatMap((item): Option[] =>
      item.preset
        ? [entry(item.preset)]
        : item.folder && item.folder.children.length
          ? [{ label: item.folder.name ?? '', icon: Folder, submenu: item.folder.children.map(entry) }]
          : []
    );
    // Built-in styles and adaptive presets (not tool presets), as Develop's
    // list shows them, unless the user hides them: applied to a selection
    // without opening a photo (an adaptive preset's masks are computed in
    // the background).
    const builtins = useBuiltinPresets
      .getState()
      .presets.filter((preset) => preset.presetType === 'style' || preset.presetType === 'adaptive');
    const showBuiltins = useSettingsStore.getState().appSettings?.showBuiltinPresets !== false;
    const submenu =
      showBuiltins && builtins.length
        ? [
            ...own,
            {
              label: t('studio.presets.builtinFolder'),
              icon: Folder,
              submenu: builtins.map((preset) => entry({ ...preset, name: presetName(t, preset) }))
            }
          ]
        : own;
    return {
      icon: Sparkles,
      label: t('editor.masks.actions.applyPreset'),
      disabled: submenu.length === 0,
      submenu: submenu.length ? submenu : [{ label: t('editor.masks.actions.noPresets'), disabled: true }]
    };
  };

  const albumIcons = useMemo(
    () => [
      { label: t('contextMenus.albumIcons.default'), value: undefined, icon: Folder },
      { label: t('contextMenus.albumIcons.travel'), value: 'plane', icon: Plane },
      { label: t('contextMenus.albumIcons.nature'), value: 'mountain', icon: Mountain },
      { label: t('contextMenus.albumIcons.summer'), value: 'sun', icon: Sun },
      { label: t('contextMenus.albumIcons.photography'), value: 'camera', icon: Camera },
      { label: t('contextMenus.albumIcons.locations'), value: 'map', icon: Map },
      { label: t('contextMenus.albumIcons.favorites'), value: 'heart', icon: Heart },
      { label: t('contextMenus.albumIcons.featured'), value: 'star', icon: Star },
      { label: t('contextMenus.albumIcons.people'), value: 'users', icon: Users },
      { label: t('contextMenus.albumIcons.person'), value: 'user', icon: User },
      { label: t('contextMenus.albumIcons.automotive'), value: 'car', icon: Car },
      { label: t('contextMenus.albumIcons.portfolio'), value: 'briefcase', icon: Briefcase }
    ],
    [t]
  );

  const getCommonTags = useCallback((paths: string[]): { tag: string; isUser: boolean }[] => {
    const { imageList } = useLibraryStore.getState();
    if (paths.length === 0) return [];
    const imageFiles = imageList.filter((img) => paths.includes(img.path));
    if (imageFiles.length === 0) return [];

    const allTagsSets = imageFiles.map((img) => {
      const tagsWithPrefix = (img.tags || []).filter((t: string) => !t.startsWith('color:'));
      return new Set(tagsWithPrefix);
    });

    if (allTagsSets.length === 0) return [];

    const commonTagsWithPrefix = allTagsSets.reduce((intersection, currentSet) => {
      return new Set([...intersection].filter((tag) => currentSet.has(tag)));
    });

    return Array.from(commonTagsWithPrefix)
      .map((tag: string) => ({
        tag: tag.startsWith('user:') ? tag.substring(5) : tag,
        isUser: tag.startsWith('user:')
      }))
      .sort((a, b) => a.tag.localeCompare(b.tag));
  }, []);

  const buildAddToAlbumMenu = useCallback(
    (items: AlbumItem[], pathsToAdd: string[]): Option[] => {
      return items.map((item) => {
        const customIconDef = item.icon ? albumIcons.find((i) => i.value === item.icon) : null;
        const ResolvedIcon = customIconDef?.icon || (item.type === 'group' ? Folder : AlbumIcon);

        if (item.type === 'group') {
          return {
            label: item.name,
            icon: ResolvedIcon,
            submenu:
              (item as AlbumGroup).children.length > 0
                ? buildAddToAlbumMenu((item as AlbumGroup).children, pathsToAdd)
                : [{ label: t('contextMenus.album.emptyGroup'), disabled: true }]
          };
        } else {
          return {
            label: item.name,
            icon: ResolvedIcon,
            onClick: () => {
              // In the library's change order: the backend adds the
              // photographs to the stored album, so a change made meanwhile
              // is kept, and quitting waits for it.
              changeLibraryAlbums({ kind: 'addToAlbum', albumId: item.id, paths: pathsToAdd })
                .then(() => console.log(`Added image(s) to ${item.name}`))
                .catch((err) => notify.error(t('contextMenus.toasts.failedAddToAlbum', { err })));
            }
          };
        }
      });
    },
    [albumIcons, t]
  );

  /** Open With / Edit With for `paths` (one or several photographs). */
  const openWithItems = useCallback(
    (paths: string[]): Option[] => [
      {
        icon: AppWindow,
        label: t('contextMenus.openWith.label'),
        submenu: [{ customComponent: OpenWithSubMenu, customProps: { paths } }]
      },
      {
        icon: SquarePen,
        label: t('contextMenus.editWith.label'),
        submenu: [{ customComponent: EditWithSubMenu, customProps: { paths, onRendered: props.refreshImageList } }]
      }
    ],
    [props.refreshImageList, t]
  );

  // The menu bar's Photo › Open With… / Edit With…: its menus cannot list
  // programs, so the same entries open as a menu in the window.
  const refreshImageList = props.refreshImageList;
  useEffect(() => {
    const show = (build: (paths: string[]) => Promise<Option[]>) => {
      const paths = menuBarPhotos();
      if (!paths.length) return;
      build(paths)
        .then((options) => showContextMenu(Math.max(5, window.innerWidth / 2 - 130), 60, options))
        .catch((e) => notify.error(t('contextMenus.openWith.failed', { error: String(e) })));
    };
    return registerAppCommands({
      open_with: {
        enabled: () => menuBarPhotos().length > 0,
        run: () => show((paths) => openWithOptions(paths, t))
      },
      edit_with: {
        enabled: () => menuBarPhotos().length > 0,
        run: () =>
          show((paths) =>
            editWithOptions(paths, t, useSettingsStore.getState().appSettings?.exportPresets, refreshImageList)
          )
      }
    });
  }, [refreshImageList, showContextMenu, t]);

  const handleEditorContextMenu = useCallback(
    (event: React.MouseEvent) => {
      event.preventDefault();
      event.stopPropagation();

      const { selectedImage, copiedAdjustments, setEditor } = useEditorStore.getState();
      const { appSettings } = useSettingsStore.getState();
      const { setPanel, setUI } = useUIStore.getState();

      if (!selectedImage) return;

      const commonTags = getCommonTags([selectedImage.path]);

      // Reset goes back to the photo's develop defaults, Reset to neutral
      // without them; the photo keeps the frame it was edited in
      // (src/utils/sourceFrame.ts). One undoable step; the History before it stays.
      const resetOpen = (neutral: boolean) => {
        const originalAspectRatio =
          selectedImage.width && selectedImage.height ? selectedImage.width / selectedImage.height : null;
        const start = {
          ...initialAdjustmentsFor(!!selectedImage.isRaw),
          aspectRatio: originalAspectRatio,
          aiPatches: []
        };
        const resetData = withSourceFrameOf(
          neutral ? withoutDevelopDefaults(start) : withDevelopDefaults(start, selectedImage.photoDefaults?.resolved),
          useEditorStore.getState().adjustments
        );
        debouncedSetHistory.flush();
        useEditorStore.getState().pushHistory(resetData);
        setEditor({ adjustments: resetData });
      };
      const options: Array<Option> = [
        {
          label: t('contextMenus.editor.exportImage'),
          shortcut: menuKey('toggle_export'),
          icon: FileInput,
          onClick: () => setPanel(Panel.Export)
        },
        exportPreviousItem([selectedImage.path]),
        ...openWithItems([selectedImage.path]),
        { type: OPTION_SEPARATOR },
        {
          label: getUndoLabel(),
          shortcut: menuKey('undo'),
          icon: Undo,
          onClick: () => {
            void undo();
          },
          disabled: !canUndo()
        },
        {
          label: getRedoLabel(),
          shortcut: menuKey('redo'),
          icon: Redo,
          onClick: () => {
            void redo();
          },
          disabled: !canRedo()
        },
        { type: OPTION_SEPARATOR },
        {
          label: t('contextMenus.editor.copyAdjustments'),
          shortcut: menuKey('copy_adjustments'),
          icon: Copy,
          onClick: () => handleCopyAdjustments()
        },
        {
          label: t('contextMenus.editor.pasteAdjustments'),
          shortcut: menuKey('paste_adjustments'),
          icon: ClipboardPaste,
          onClick: () => handlePasteAdjustments(),
          disabled: copiedAdjustments === null
        },
        ...(useScopeReferenceStore.getState().path === selectedImage.path
          ? [
              {
                label: t('contextMenus.editor.clearScopeReference'),
                icon: X,
                onClick: () => useScopeReferenceStore.getState().clear()
              }
            ]
          : [
              {
                label: t('contextMenus.editor.useAsScopeReference'),
                icon: Crosshair,
                onClick: () => {
                  const editor = useEditorStore.getState();
                  const isCropping = useUIStore.getState().activePanel === Panel.Crop;
                  useScopeReferenceStore.getState().pin(selectedImage.path, {
                    adjustments: editor.adjustments as unknown as Record<string, unknown>,
                    useShownFrame: !isCropping && !hasTemporaryDevelopPreview(editor)
                  });
                }
              }
            ]),
        {
          label: t('contextMenus.editor.productivity'),
          icon: Gauge,
          submenu: [
            {
              label: t('contextMenus.editor.autoAdjust'),
              icon: PencilSparkles,
              onClick: handleAutoAdjustments,
              disabled: !selectedImage?.isReady
            },
            {
              label: t('contextMenus.editor.autoLensCorrection'),
              icon: Aperture,
              onClick: () => handleAutoLensCorrection([selectedImage.path]),
              disabled: !selectedImage?.isReady
            },
            {
              label: t('contextMenus.editor.autoStraighten'),
              icon: Ruler,
              onClick: () => void runAutoStraighten(handleAutoStraighten),
              disabled: !selectedImage?.isReady
            },
            {
              label: t('contextMenus.editor.convertNegative'),
              icon: Film,
              onClick: () => {
                if (selectedImage) {
                  setUI({ negativeModalState: { isOpen: true, targetPaths: [selectedImage.path] } });
                }
              }
            },
            {
              icon: LayoutTemplate,
              label: t('contextMenus.editor.frameImage'),
              onClick: () => {
                setUI({ collageModalState: { isOpen: true, sourceImages: [selectedImage] } });
              }
            }
          ]
        },
        {
          label: t('contextMenus.merge.title'),
          icon: LayersArrowDown,
          submenu: [
            { disabled: true, icon: SquaresUnite, label: t('contextMenus.editor.stitchPanorama') },
            { disabled: true, icon: Images, label: t('contextMenus.editor.mergeHdr') },
            { disabled: true, icon: SquaresUnite, label: t('contextMenus.merge.hdrPanorama') },
            { disabled: true, icon: Layers, label: t('contextMenus.merge.focusStack') }
          ]
        },
        { type: OPTION_SEPARATOR },
        {
          label: t('contextMenus.editor.rating'),
          icon: Star,
          submenu: [0, 1, 2, 3, 4, 5].map((rating: number) => ({
            label:
              rating === 0
                ? t('contextMenus.editor.noRating')
                : t('contextMenus.editor.ratingLabel', { count: rating }),
            shortcut: menuKey(`rate_${rating}`),
            onClick: () => handleRate(rating)
          }))
        },
        {
          label: t('contextMenus.editor.colorLabel'),
          icon: Palette,
          submenu: [
            {
              label: t('contextMenus.editor.noLabel'),
              shortcut: menuKey('color_label_none'),
              onClick: () => handleSetColorLabel(null)
            },
            ...COLOR_LABELS.map((label: Color) => ({
              label: t(`contextMenus.colors.${label.name}`, { defaultValue: `contextMenus.colors.${label.name}` }),
              color: label.color,
              shortcut: menuKey(`color_label_${label.name}`),
              onClick: () => handleSetColorLabel(label.name)
            }))
          ]
        },
        {
          label: t('contextMenus.editor.tagging'),
          icon: Tag,
          submenu: [
            {
              customComponent: TaggingSubMenu,
              customProps: {
                paths: [selectedImage.path],
                initialTags: commonTags,
                onTagSaved: applyTagDelta,
                appSettings
              } satisfies TaggingSubMenuProps
            }
          ]
        },
        { type: OPTION_SEPARATOR },
        {
          label: t('contextMenus.editor.resetAdjustments'),
          icon: RotateCcw,
          submenu: [
            { label: t('contextMenus.editor.cancel'), icon: X, onClick: () => {} },
            {
              label: t('contextMenus.editor.confirmReset'),
              icon: Check,
              isDestructive: true,
              onClick: () => resetOpen(false)
            },
            {
              label: t('developDefaults.menu.resetToNeutral'),
              icon: RotateCcw,
              isDestructive: true,
              onClick: () => resetOpen(true)
            }
          ]
        },
        ...photoDefaultItems()
      ];
      showContextMenu(event.clientX, event.clientY, options);
    },
    [
      getCommonTags,
      handleCopyAdjustments,
      handlePasteAdjustments,
      handleAutoAdjustments,
      handleAutoLensCorrection,
      handleAutoStraighten,
      handleRate,
      handleSetColorLabel,
      applyTagDelta,
      showContextMenu,
      openWithItems,
      t
    ]
  );

  /** Stacking (Lightroom's Photo › Stacking) for the right-clicked photo
   * (`path`, the top of a new stack) and the selection it acts on. */
  const stackingMenu = (path: string, paths: string[]): Option => {
    const ordered = [path, ...paths.filter((p) => p !== path)];
    const { byPath, stacks } = useStackStore.getState();
    const stacked = ordered.some((p) => byPath.has(stackKey(p)));
    // Split Stack, Move Up/Down act on the first selected photo that applies
    // (the right-clicked one first): Split below its stack's top in an
    // expanded stack, a move where it has a neighbour on that side.
    const splittable = ordered.some(canSplitStack);
    const movable = (up: boolean) => ordered.some((p) => canMoveInStack(p, up));
    return {
      label: t('appMenu.submenus.stacking'),
      icon: Layers,
      submenu: [
        {
          label: t('appMenu.items.stack_group'),
          disabled: ordered.length < 2,
          onClick: () => void groupIntoStack(ordered)
        },
        { label: t('appMenu.items.stack_unstack'), disabled: !stacked, onClick: () => void unstack(ordered) },
        { label: t('appMenu.items.stack_remove'), disabled: !stacked, onClick: () => void removeFromStack(ordered) },
        {
          label: t('appMenu.items.stack_move_top'),
          disabled: !byPath.has(stackKey(path)),
          onClick: () => void moveToTopOfStack(path)
        },
        { type: OPTION_SEPARATOR },
        { label: t('appMenu.items.stack_split'), disabled: !splittable, onClick: () => void splitStack(ordered) },
        {
          label: t('appMenu.items.stack_move_up'),
          disabled: !movable(true),
          onClick: () => void moveInStack(true, ordered)
        },
        {
          label: t('appMenu.items.stack_move_down'),
          disabled: !movable(false),
          onClick: () => void moveInStack(false, ordered)
        },
        { type: OPTION_SEPARATOR },
        { label: t('appMenu.items.stack_toggle'), disabled: !stacked, onClick: () => void toggleStacks(ordered) },
        {
          label: t('appMenu.items.stack_collapse_all'),
          disabled: !stacks.length,
          onClick: () => void setAllStacks(true)
        },
        {
          label: t('appMenu.items.stack_expand_all'),
          disabled: !stacks.length,
          onClick: () => void setAllStacks(false)
        },
        { type: OPTION_SEPARATOR },
        {
          label: t('appMenu.items.auto_stack'),
          onClick: () => useAutoStackDialog.getState().open(autoStackScope())
        }
      ]
    };
  };

  const handleThumbnailContextMenu = useCallback(
    (event: React.MouseEvent, path: string, forceSingleSelection: boolean = false) => {
      event.preventDefault();
      event.stopPropagation();

      const { selectedImage, copiedAdjustments, setEditor } = useEditorStore.getState();
      const {
        multiSelectedPaths,
        imageList,
        libraryActivePath,
        albumTree,
        activeAlbumId,
        setLibrary,
        sessionDirectory
      } = useLibraryStore.getState();
      const { appSettings } = useSettingsStore.getState();
      const { activeView, setUI, setPanel } = useUIStore.getState();
      const { setProcess } = useProcessStore.getState();

      const isTargetInSelection = multiSelectedPaths.includes(path);
      let finalSelection: string[];

      if (forceSingleSelection) {
        finalSelection = [path];
      } else if (!isTargetInSelection) {
        finalSelection = [path];
        if (activeView === 'library') {
          // In the grid a right-click selects the photograph like a click, so the
          // Navigator and the metadata tools show the one the menu acts on.
          setLibrary({ multiSelectedPaths: [path], libraryActivePath: path, selectionAnchorPath: path });
          props.handleImageSelect(path, false);
        } else {
          setLibrary({ multiSelectedPaths: [path] });
          if (!selectedImage) {
            setLibrary({ libraryActivePath: path });
          }
        }
      } else {
        finalSelection = multiSelectedPaths;
      }

      const commonTags = getCommonTags(finalSelection);

      const selectionCount = finalSelection.length;
      const isSingleSelection = selectionCount === 1;
      const isEditingThisImage = activeView === 'editor' && selectedImage?.path === path;
      const deleteLabel = t('contextMenus.thumbnail.deleteImage', { count: selectionCount });
      const exportLabel = t('contextMenus.thumbnail.exportImage', { count: selectionCount });

      const selectionHasVirtualCopies =
        isSingleSelection &&
        !isCopy(finalSelection[0]) &&
        imageList.some((image) => isCopyOf(image.path, finalSelection[0]));

      const hasAssociatedFiles = finalSelection.some((selectedPath) => {
        // A virtual copy is only its own edit: its original and the other copies
        // are not "associated files" to delete with it.
        if (isCopy(selectedPath)) return false;
        const image = imageList.find((img) => img.path === selectedPath);
        if (image?.group_id != null) return true;

        const getBasePath = (p: string) => {
          const qMark = p.indexOf('?');
          const clean = qMark === -1 ? p : p.substring(0, qMark);
          const dot = clean.lastIndexOf('.');
          return dot === -1 ? clean : clean.substring(0, dot);
        };
        const basePath = getBasePath(selectedPath);

        return imageList.some((img) => img.path !== selectedPath && getBasePath(img.path) === basePath);
      });

      let deleteSubmenu;
      if (selectionHasVirtualCopies) {
        deleteSubmenu = [
          { label: t('contextMenus.editor.cancel'), icon: X, onClick: () => {} },
          {
            label: t('contextMenus.thumbnail.confirmDeleteVc'),
            icon: Check,
            isDestructive: true,
            onClick: () => props.executeDelete(finalSelection, { includeAssociated: false })
          }
        ];
      } else if (hasAssociatedFiles) {
        deleteSubmenu = [
          { label: t('contextMenus.editor.cancel'), icon: X, onClick: () => {} },
          {
            label: t('contextMenus.thumbnail.deleteSelected'),
            icon: Check,
            isDestructive: true,
            onClick: () => props.executeDelete(finalSelection, { includeAssociated: false })
          },
          {
            label: t('contextMenus.thumbnail.deleteAssociated'),
            icon: Check,
            isDestructive: true,
            onClick: () => props.executeDelete(finalSelection, { includeAssociated: true })
          }
        ];
      } else {
        deleteSubmenu = [
          { label: t('contextMenus.editor.cancel'), icon: X, onClick: () => {} },
          {
            label: t('contextMenus.thumbnail.confirmDelete'),
            icon: Check,
            isDestructive: true,
            onClick: () => props.executeDelete(finalSelection, { includeAssociated: false })
          }
        ];
      }

      const pasteLabel = t('contextMenus.thumbnail.pasteAdjustments', { count: selectionCount });
      const resetLabel = t('contextMenus.thumbnail.resetAdjustments', { count: selectionCount });
      const copyLabel = t('contextMenus.thumbnail.copyImage', { count: selectionCount });
      const autoAdjustLabel = t('contextMenus.thumbnail.autoAdjust', { count: selectionCount });
      const renameLabel = t('contextMenus.thumbnail.renameImage', { count: selectionCount });
      const sessionSelects = sessionDirectory
        ? (useLibraryStore.getState().sessionFolders.find((f) => f.role === 'selects')?.path ??
          joinPath(sessionDirectory, 'Selects'))
        : null;
      const collageLabel = t('contextMenus.thumbnail.collage', { count: selectionCount });
      const stitchLabel = t('contextMenus.editor.stitchPanorama');
      const conversionLabel = t('contextMenus.thumbnail.convertNegative', { count: selectionCount });
      const mergeLabel = t('contextMenus.editor.mergeHdr');

      // As ⌘' does: saved edits first, then the copy selected and named.
      const handleCreateVirtualCopy = (sourcePath: string) =>
        createVirtualCopy(sourcePath, props.refreshImageList, props.handleImageSelect);

      const handleApplyAutoAdjustmentsToSelection = () => {
        if (finalSelection.length === 0) return;
        if (selectedImage && !selectedImage.isReady && finalSelection.includes(selectedImage.path)) return;
        finalSelection.forEach((p) => globalImageCache.delete(p));

        // A long command (a decode per photo): it reports each photo's write,
        // which quitting counts, instead of one answer at the end.
        recipeWrite(
          finalSelection,
          (batch) =>
            invoke(Invokes.ApplyAutoAdjustmentsToPaths, { paths: finalSelection, ...(batch ? { batch } : {}) }).then(
              () => [] as string[],
              (err) => {
                // The photos that were saved still update below.
                console.error('Failed to apply auto adjustments to paths:', err);
                const { message, failed } = saveFailure(err, finalSelection);
                notify.error(t('contextMenus.toasts.failedApplyAuto', { err: message }));
                return failed;
              }
            ),
          { kind: 'auto', failedOf: (failed) => failed, batch: true }
        )
          .then(async (failed) => {
            const applied = finalSelection.filter((p) => !failed.includes(p));
            // The open photograph may have changed meanwhile: its editor
            // only takes the result while it is still the one open.
            if (selectedImage && applied.includes(selectedImage.path) && isCurrentEditorImage(selectedImage.path)) {
              const metadata = await invoke<ImageMetadata>(Invokes.LoadMetadata, { path: selectedImage.path });
              if (isCurrentEditorImage(selectedImage.path) && metadata.adjustments && !metadata.adjustments.is_null) {
                const normalized = normalizeLoadedAdjustments(metadata.adjustments, selectedImage.isRaw);
                setEditor({ adjustments: normalized });
                useEditorStore.getState().resetHistory(normalized);
              }
            }
            if (
              libraryActivePath &&
              applied.includes(libraryActivePath) &&
              useLibraryStore.getState().libraryActivePath === libraryActivePath
            ) {
              const metadata = await invoke<ImageMetadata>(Invokes.LoadMetadata, { path: libraryActivePath });
              if (
                useLibraryStore.getState().libraryActivePath === libraryActivePath &&
                metadata.adjustments &&
                !metadata.adjustments.is_null
              ) {
                const normalized = normalizeLoadedAdjustments(metadata.adjustments, isRawInLibrary(libraryActivePath));
                setLibrary({ libraryActiveAdjustments: normalized });
              }
            }
          })
          .catch((err) => {
            console.error('Failed to apply auto adjustments to paths:', err);
            notify.error(t('contextMenus.toasts.failedApplyAuto', { err }));
          });
      };

      const onExportClick = () => {
        setLibrary({ multiSelectedPaths: finalSelection });
        if (activeView === 'editor' && selectedImage && selectedImage.path !== path) {
          props.handleImageSelect(path);
        }
        setPanel(Panel.Export);
      };

      const handleRemoveFromAlbum = async () => {
        if (!activeAlbumId) return;
        if (sessionDirectory && activeAlbumId.startsWith(SESSION_ALBUM_PREFIX)) {
          try {
            await invoke(Invokes.SessionAlbumRemove, {
              directory: sessionDirectory,
              id: activeAlbumId.slice(SESSION_ALBUM_PREFIX.length),
              paths: finalSelection
            });
            window.dispatchEvent(new CustomEvent(SESSION_ALBUMS_CHANGED));
          } catch (err) {
            notify.error(t('contextMenus.toasts.failedAddToAlbum', { err }));
          }
          return;
        }
        try {
          // One place in the library's change order: the stored list, the
          // change and the save, so a change made meanwhile is kept.
          const sortedTree = await changeLibraryAlbums({
            kind: 'removePhotos',
            albumId: activeAlbumId,
            paths: finalSelection
          });
          const find = (nodes: AlbumItem[]): Album | null => {
            for (const n of nodes) {
              if (n.id === activeAlbumId) return n.type === 'album' ? (n as Album) : null;
              const found = n.type === 'group' ? find(n.children) : null;
              if (found) return found;
            }
            return null;
          };
          const albumObj = find(sortedTree);
          if (albumObj) {
            setLibrary({ imageList: imageList.filter((i) => albumObj.images.includes(i.path)) });
          }
        } catch (e) {
          notify.error(t('contextMenus.toasts.failedRemoveImages', { err: e }));
        }
      };

      // Offline photographs: Locate photo / Locate folder first (Lightroom's
      // missing-photo "!" leads to Locate), then the usual entries.
      const offlineItems = offlineMenu(t, {
        directory: sessionDirectory,
        selection: imageList.filter((image) => finalSelection.includes(image.path)),
        onRelinked: (report) =>
          void (props.handleRelinked ? props.handleRelinked(report) : props.handleLibraryRefresh()),
        onShowMissing: props.handleShowMissing
      });
      const options = [
        ...(offlineItems.length ? [...offlineItems, { type: OPTION_SEPARATOR }] : []),
        ...(!isEditingThisImage
          ? [
              {
                disabled: !isSingleSelection,
                icon: Edit,
                label: t('contextMenus.editor.editImage'),
                onClick: () => props.handleImageSelect(finalSelection[0])
              },
              { icon: FileInput, label: exportLabel, shortcut: menuKey('toggle_export'), onClick: onExportClick },
              exportPreviousItem(finalSelection),
              ...openWithItems(finalSelection),
              { type: OPTION_SEPARATOR }
            ]
          : [
              { icon: FileInput, label: exportLabel, shortcut: menuKey('toggle_export'), onClick: onExportClick },
              exportPreviousItem(finalSelection),
              ...openWithItems(finalSelection),
              { type: OPTION_SEPARATOR }
            ]),
        {
          disabled: !isSingleSelection,
          icon: Copy,
          label: t('contextMenus.editor.copyAdjustments'),
          shortcut: menuKey('copy_adjustments'),
          onClick: () => handleCopyAdjustments(finalSelection[0])
        },
        {
          disabled: copiedAdjustments === null,
          icon: ClipboardPaste,
          label: pasteLabel,
          shortcut: menuKey('paste_adjustments'),
          onClick: () => handlePasteAdjustments(finalSelection)
        },
        presetMenu(usePresetStore.getState().presets, finalSelection),
        {
          // The open (Develop) or active (Library) photograph is the
          // reference, else the right-clicked one; more can be chosen there.
          disabled: selectionCount < 2,
          icon: SunMedium,
          label: t('contextMenus.thumbnail.matchLight', { count: selectionCount }),
          onClick: () => {
            const candidates =
              activeView === 'editor' ? [selectedImage?.path, libraryActivePath, path] : [libraryActivePath, path];
            const reference = candidates.find((p) => p && finalSelection.includes(p)) ?? finalSelection[0];
            useSeriesMatchDialog.getState().open({ paths: finalSelection, references: [reference] });
          }
        },
        {
          disabled: selectionCount === 0,
          icon: Clock,
          label: t('contextMenus.thumbnail.shiftCaptureTime'),
          onClick: () => useCaptureTimeDialog.getState().open(finalSelection)
        },
        {
          label: t('contextMenus.editor.productivity'),
          icon: Gauge,
          submenu: [
            { label: autoAdjustLabel, icon: PencilSparkles, onClick: handleApplyAutoAdjustmentsToSelection },
            {
              label: t('contextMenus.thumbnail.autoLensCorrection', { count: selectionCount }),
              icon: Aperture,
              onClick: () => handleAutoLensCorrection(finalSelection)
            },
            {
              label: conversionLabel,
              icon: Film,
              disabled: selectionCount === 0,
              onClick: () => {
                setUI({ negativeModalState: { isOpen: true, targetPaths: finalSelection } });
              }
            },
            {
              icon: LayoutTemplate,
              label: collageLabel,
              onClick: () => {
                const imagesForCollage = imageList.filter((img) => finalSelection.includes(img.path));
                setUI({ collageModalState: { isOpen: true, sourceImages: imagesForCollage } });
              },
              disabled: selectionCount === 0 || selectionCount > 9
            },
            {
              icon: LayoutGrid,
              label: t('contextMenus.thumbnail.proofSheet'),
              onClick: () => showProofSheet(finalSelection),
              disabled: selectionCount === 0
            }
          ]
        },
        {
          label: t('contextMenus.merge.title'),
          icon: LayersArrowDown,
          submenu: [
            {
              disabled: selectionCount < MERGE_LIMITS.panorama[0] || selectionCount > MERGE_LIMITS.panorama[1],
              icon: SquaresUnite,
              label: stitchLabel,
              onClick: () => {
                setUI({
                  mergeModalState: {
                    ...CLOSED_MERGE_MODAL,
                    isOpen: true,
                    kind: 'panorama',
                    sourcePaths: finalSelection
                  }
                });
              }
            },
            {
              disabled: selectionCount < MERGE_LIMITS.hdr[0] || selectionCount > MERGE_LIMITS.hdr[1],
              icon: Images,
              label: mergeLabel,
              onClick: () => {
                setUI({
                  mergeModalState: { ...CLOSED_MERGE_MODAL, isOpen: true, kind: 'hdr', sourcePaths: finalSelection }
                });
              }
            },
            {
              disabled: selectionCount < MERGE_LIMITS.hdrPanorama[0],
              icon: SquaresUnite,
              label: t('contextMenus.merge.hdrPanorama'),
              onClick: () => {
                setUI({
                  mergeModalState: {
                    ...CLOSED_MERGE_MODAL,
                    isOpen: true,
                    kind: 'hdrPanorama',
                    sourcePaths: finalSelection
                  }
                });
              }
            },
            {
              disabled: selectionCount < MERGE_LIMITS.focusStack[0],
              icon: Layers,
              label: t('contextMenus.merge.focusStack'),
              onClick: () => {
                setUI({
                  mergeModalState: {
                    ...CLOSED_MERGE_MODAL,
                    isOpen: true,
                    kind: 'focusStack',
                    sourcePaths: finalSelection
                  }
                });
              }
            }
          ]
        },
        previewsMenu(t, finalSelection),
        ...(isSingleSelection && useScopeReferenceStore.getState().path === finalSelection[0]
          ? [
              {
                label: t('contextMenus.thumbnail.clearScopeReference'),
                icon: X,
                onClick: () => useScopeReferenceStore.getState().clear()
              }
            ]
          : [
              {
                label: t('contextMenus.thumbnail.useAsScopeReference'),
                icon: Crosshair,
                disabled: !isSingleSelection,
                onClick: () => {
                  const targetPath = finalSelection[0];
                  const editor = useEditorStore.getState();
                  const isOpen = editor.selectedImage?.path === targetPath;
                  useScopeReferenceStore.getState().pin(
                    targetPath,
                    isOpen
                      ? {
                          adjustments: editor.adjustments as unknown as Record<string, unknown>,
                          useShownFrame:
                            useUIStore.getState().activePanel !== Panel.Crop && !hasTemporaryDevelopPreview(editor)
                        }
                      : undefined
                  );
                }
              }
            ]),
        // While some XMP file differs from the library: the choice of the
        // status panel, for the selected photos (those without a changed
        // file are skipped).
        ...(sessionDirectory && useLibraryStore.getState().xmpPending > 0
          ? [
              {
                label: t('contextMenus.thumbnail.xmpConflicts'),
                submenu: [
                  { label: t('contextMenus.thumbnail.xmpKeepLibrary'), keep: 'library' as const },
                  { label: t('contextMenus.thumbnail.xmpUseXmp'), keep: 'xmp' as const }
                ].map(({ label, keep }) => ({
                  label,
                  onClick: () =>
                    void resolveXmpConflicts(sessionDirectory, finalSelection, keep)
                      .then(reportUnresolvedXmp)
                      .catch((e) => notify.error(t('session.xmp.retryFailed', { error: String(e) })))
                }))
              }
            ]
          : []),
        { type: OPTION_SEPARATOR },
        {
          label: copyLabel,
          icon: Copy,
          onClick: () => {
            setProcess({ copiedFilePaths: finalSelection, isCopied: true });
          }
        },
        {
          icon: CopyPlus,
          label: t('contextMenus.thumbnail.duplicateImage'),
          submenu: [
            {
              label: t('contextMenus.thumbnail.physicalCopy'),
              icon: Copy,
              disabled: !isSingleSelection,
              onClick: async () => {
                try {
                  await invoke(Invokes.DuplicateFile, {
                    path: finalSelection[0],
                    targetAlbumId: activeAlbumId || null
                  });
                  if (activeAlbumId) {
                    const sortedTree = await invoke<AlbumItem[]>(Invokes.GetAlbums);
                    setLibrary({ albumTree: sortedTree });
                  }
                  await props.refreshImageList();
                } catch (err) {
                  console.error('Failed to duplicate file:', err);
                  notify.error(t('contextMenus.toasts.failedDuplicate', { err }));
                }
              }
            },
            {
              label: t('contextMenus.thumbnail.virtualCopy'),
              shortcut: menuKey('virtual_copy'),
              icon: CopyPlus,
              disabled: !isSingleSelection,
              onClick: () => handleCreateVirtualCopy(finalSelection[0])
            }
          ]
        },
        { icon: FileEdit, label: renameLabel, onClick: () => props.handleRenameFiles(finalSelection) },
        ...(sessionSelects && props.handleMoveToFolder
          ? [
              {
                icon: FolderInput,
                label: t('settings.keybinds.actions.move_to_selects'),
                disabled: finalSelection.every((p) => isBelow(sourceOf(p), sessionSelects)),
                onClick: () =>
                  // A Selects folder outside the session whose drive is away
                  // refuses the move, naming it (G38).
                  void usableSessionFolder(sessionDirectory!, 'selects').then(
                    (selects) => props.handleMoveToFolder?.(finalSelection, selects),
                    () => notify.error(t('session.folders.selectsUnavailable', { folder: sessionSelects }))
                  )
              }
            ]
          : []),
        { type: OPTION_SEPARATOR },
        {
          icon: Star,
          label: t('contextMenus.editor.rating'),
          submenu: [0, 1, 2, 3, 4, 5].map((rating: number) => ({
            label:
              rating === 0
                ? t('contextMenus.editor.noRating')
                : t('contextMenus.editor.ratingLabel', { count: rating }),
            shortcut: menuKey(`rate_${rating}`),
            onClick: () => handleRate(rating, finalSelection)
          }))
        },
        {
          label: t('contextMenus.editor.colorLabel'),
          icon: Palette,
          submenu: [
            {
              label: t('contextMenus.editor.noLabel'),
              shortcut: menuKey('color_label_none'),
              onClick: () => handleSetColorLabel(null, finalSelection)
            },
            ...COLOR_LABELS.map((label: Color) => ({
              label: t(`contextMenus.colors.${label.name}`, { defaultValue: `contextMenus.colors.${label.name}` }),
              color: label.color,
              shortcut: menuKey(`color_label_${label.name}`),
              onClick: () => handleSetColorLabel(label.name, finalSelection)
            }))
          ]
        },
        {
          label: t('contextMenus.editor.tagging'),
          icon: Tag,
          submenu: [
            {
              customComponent: TaggingSubMenu,
              customProps: {
                paths: finalSelection,
                initialTags: commonTags,
                onTagSaved: applyTagDelta,
                appSettings
              } satisfies TaggingSubMenuProps
            }
          ]
        },
        { type: OPTION_SEPARATOR },
        {
          label: t('contextMenus.thumbnail.addToAlbum'),
          icon: FolderPlus,
          // A session keeps its own albums (SQLite, Library › Albums).
          submenu: sessionDirectory
            ? [
                {
                  customComponent: SessionAlbumSubMenu,
                  customProps: { directory: sessionDirectory, paths: finalSelection }
                }
              ]
            : albumTree.length > 0
              ? buildAddToAlbumMenu(albumTree, finalSelection)
              : [{ label: t('contextMenus.thumbnail.noAlbums'), disabled: true }]
        },
        ...(activeAlbumId && activeAlbumId !== MISSING_VIEW_ID && activeAlbumId !== PREVIOUS_IMPORT_VIEW_ID
          ? [
              {
                label: t('contextMenus.thumbnail.removeFromAlbum', { count: selectionCount }),
                icon: Trash2,
                isDestructive: true,
                onClick: handleRemoveFromAlbum
              }
            ]
          : []),
        ...(sessionDirectory ? [stackingMenu(path, finalSelection)] : []),
        { type: OPTION_SEPARATOR },
        {
          disabled: !isSingleSelection,
          icon: Folder,
          label: t(fileManagerLabelKey(useSettingsStore.getState().osPlatform)),
          onClick: () => {
            invoke(Invokes.ShowInFinder, { path: finalSelection[0] }).catch((err) =>
              notify.error(t('contextMenus.toasts.couldNotShowExplorer', { err }))
            );
          }
        },
        {
          label: resetLabel,
          icon: RotateCcw,
          submenu: [
            { label: t('contextMenus.editor.cancel'), icon: X, onClick: () => {} },
            {
              label: t('contextMenus.editor.confirmReset'),
              icon: Check,
              isDestructive: true,
              onClick: () => handleResetAdjustments(finalSelection)
            },
            {
              label: t('developDefaults.menu.resetToNeutral'),
              icon: RotateCcw,
              isDestructive: true,
              onClick: () => handleResetAdjustments(finalSelection, true)
            }
          ]
        },
        {
          label: deleteLabel,
          icon: Trash2,
          isDestructive: true,
          submenu: deleteSubmenu
        },
        ...(props.handleRemoveFromLibrary && sessionDirectory
          ? [
              {
                // Lightroom's and Capture One's Remove from Catalog: the
                // files stay on disk; virtual copies go with Move to Trash.
                label: t('appMenu.items.remove_from_library'),
                icon: FolderMinus,
                shortcut: menuKey('remove_from_library'),
                disabled: finalSelection.every((selected) => isCopy(selected)),
                onClick: () => props.handleRemoveFromLibrary?.(finalSelection)
              }
            ]
          : [])
      ];
      showContextMenu(event.clientX, event.clientY, options);
    },
    [
      getCommonTags,
      buildAddToAlbumMenu,
      handleCopyAdjustments,
      handlePasteAdjustments,
      handleAutoLensCorrection,
      handleRate,
      handleSetColorLabel,
      applyTagDelta,
      handleResetAdjustments,
      showContextMenu,
      openWithItems,
      props,
      t
    ]
  );

  return {
    handleEditorContextMenu,
    handleThumbnailContextMenu
  };
}
