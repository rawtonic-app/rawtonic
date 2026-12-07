import { Fragment, memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import CachedThumbnail from '../ui/CachedThumbnail';
import { useTranslation } from 'react-i18next';
import { invoke } from '@tauri-apps/api/core';
import {
  ArrowDownAZ,
  ArrowDownToLine,
  ChevronRight,
  ClipboardPaste,
  FileEdit,
  Folder,
  FolderInput,
  FolderMinus,
  FolderOpen,
  FolderPlus,
  FolderSearch,
  FolderX,
  HardDrive,
  RefreshCcw,
  RefreshCw,
  Star,
  StarOff,
  Trash2
} from 'lucide-react';
import { revealKey, FOLDER_REVEAL } from '../../utils/platformLabels';
import { notify } from '../../activity/notify';
import {
  OFFLINE_CHANGED,
  OFFLINE_COUNTED,
  offlineBelow,
  offlineFolders,
  offlinePhotographs,
  type OfflineFolder
} from '../../utils/offline';
import { useContextMenu } from '../../context/ContextMenuContext';
import { IMPORTS_CHANGED, requestFolderSync } from '../../utils/folderSync';
import {
  Invokes,
  OPTION_SEPARATOR,
  SortDirection,
  type FolderTreeSort,
  type OfflineEntry,
  type Option
} from '../ui/AppProperties';
import { showsSubfolders } from '../../utils/subfolderView';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useLibraryStore } from '../../store/useLibraryStore';
import { useEditorStore } from '../../store/useEditorStore';
import { useUIStore } from '../../store/useUIStore';
import { useProcessStore } from '../../store/useProcessStore';
import { useLibraryActions } from '../../hooks/useLibraryActions';
import { ToolGroup } from './StudioDevelop';
import { ToolColumn } from './toolLayout';
import { StudioExif, StudioKeywords, StudioMetadataTool } from './StudioMetadata';
import { StudioKeywordList } from './StudioKeywordList';
import StudioAlbums, { type SelectAlbum } from './StudioAlbums';
import { StudioCulling } from './StudioCulling';
import type { ImageFile } from '../ui/AppProperties';
import {
  DEFAULT_FOLDER_TREE_SORT,
  filterFolderTree,
  sortFolderTree,
  toggleFolder,
  type FolderTree
} from '../../utils/folderTree';
import { FOLDER_ROLES as ROLE_FOLDERS, isInternalSessionFolder, type FolderRole } from '../../utils/sessionFolders';
import { folderAcceptsDrop, requestIngestInto } from '../session/fileDrop';
import {
  catalogTreePaths,
  formatSpace,
  isBelow,
  missingFolders,
  volumeSections,
  withMissingFolders,
  type CatalogFoldersView,
  type VolumeFolders
} from '../../utils/catalogFolders';
import { sourceFileName, sourceOf } from '../../entities/photo/photoRef';

/** File operations on folders: journaled and undoable where they move or
 * trash (useFileOperations); the library list itself never touches disk. */
export interface FolderActions {
  moveHere(paths: string[], folder: string): void;
  /** Moves the folder with everything in it to a folder the user picks
   * (to another drive: copied and checked first). */
  moveFolder?(folder: string): void;
  trash(folder: string): void;
  /** Empties the session's Trash folder for good (asks first; not undoable). */
  emptyTrash?(): void;
  /** Adds a folder to the library (a folder dialog). */
  addFolder?(): void;
  /** Takes a top-level folder off the library list; nothing on disk changes. */
  removeFromLibrary?(folder: string): void;
  /** Pastes the photographs copied with ⌘C into the folder. */
  paste?(mode: 'copy' | 'move', folder: string): void;
  /** Asks where a folder gone from disk is now and relinks its photographs
   * (Lightroom's Find Missing Folder). */
  locateFolder?(folder: string): void;
  /** Makes the folder the session's Capture, Selects or Output folder, as
   * Session Folders does (G38). */
  setRoleFolder?(role: FolderRole, folder: string): void;
}

/** The session's own folders (Capture One's Capture, Selects, Output, Trash). */
const SESSION_FOLDERS = new Set(['Capture', 'Selects', 'Output', 'Trash']);

/** Typed text must be this long before it filters (one letter matches nearly everything). */
const MIN_FILTER = 2;

const SORT_KEYS: FolderTreeSort['key'][] = ['name', 'created', 'modified', 'imageCount'];

/** The trees filtered by folder name (when `filter` is set) and sorted. */
function shapeTrees(list: FolderTree[], filter: string, sort: FolderTreeSort, photoCount: RowContext['photoCount']) {
  const kept = filter
    ? list.map((tree) => filterFolderTree(tree, filter)).filter((tree): tree is FolderTree => tree !== null)
    : list;
  return sortFolderTree(kept, sort, photoCount);
}

interface RowContext {
  current: string | null;
  onNavigate(path: string): void;
  sessionRoot: string | null;
  actions?: FolderActions;
  /** Every folder is shown open (while a filter is typed). */
  allOpen: boolean;
  showCounts: boolean;
  photoCount(node: FolderTree): number;
  /** Folders holding offline photographs (Lightroom marks them). */
  offline: OfflineFolder[];
  /** The tooltip of a folder gone from disk. */
  missingTitle(path: string): string;
  /** The open library is a catalog (its folder list reaches outside it). */
  catalog: boolean;
}

function FolderRow({
  node,
  depth = 0,
  parent,
  context
}: {
  node: FolderTree;
  depth?: number;
  parent?: string;
  context: RowContext;
}) {
  const { current, onNavigate, sessionRoot, actions, allOpen, showCounts, offline, missingTitle, catalog } = context;
  // Photographs can be imported into it (dropped from Finder, or its menu's
  // "Import into this folder…", as Lightroom's).
  const importable = !node.missing && folderAcceptsDrop(node.path, sessionRoot, catalog);
  const { t } = useTranslation();
  const missingHere = offlineBelow(offline, node.path);
  // Gone from disk: known from the library, listed at its place.
  const missing = !!node.missing;
  const { showContextMenu } = useContextMenu();
  const { handleTogglePinFolder, refreshAllFolderTrees } = useLibraryActions();
  const osPlatform = useSettingsStore((s) => s.osPlatform);
  const pinned = useSettingsStore((s) => s.appSettings?.pinnedFolders?.includes(node.path) ?? false);
  const expanded = useLibraryStore((s) => s.expandedFolders.has(node.path));
  const path = node.path;
  const count = context.photoCount(node);
  const children = (node.children ?? []).filter((child) => !isInternalSessionFolder(path, child.name, sessionRoot));
  const isLibraryTrash = !!sessionRoot && parent === sessionRoot && node.name === 'Trash';
  const open = allOpen || expanded;
  const canExpand = children.length > 0 || !!node.hasSubdirs;
  const menu = (e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    // A folder of the open library (a catalog reaches any folder) can be
    // synchronized with what happened to it on disk.
    const syncable = !!sessionRoot && (catalog || path === sessionRoot || isBelow(path, sessionRoot));
    // Capture One's two actions (G38): a folder listed under the session
    // becomes its Capture, Selects or Output folder through the same command
    // Session Folders calls; the check says which one it is now. Only a
    // session has role folders (a catalog keeps two different ones as its
    // own folders, G40), the session folder itself is none, and the backend
    // (`set_session_folder`) refuses anything else, saying why. Without an
    // open library there is no session to give a role folder: no items.
    const roleRefused = catalog ? 'catalog' : path === sessionRoot ? 'sessionRoot' : null;
    const roleActions = sessionRoot ? actions?.setRoleFolder : undefined;
    const roleItems: Option[] =
      roleActions && !roleRefused
        ? ROLE_FOLDERS.map((role) => {
            const isRole = (useLibraryStore.getState().sessionFolders ?? []).some(
              (folder) => folder.role === role && folder.path === path
            );
            return {
              label: t(`studio.library.folders.setRole.${role}` as const),
              checked: isRole,
              disabled: isRole,
              onClick: () => roleActions(role, path)
            };
          })
        : roleActions && roleRefused
          ? [{ label: t(`studio.library.folders.roleRefused.${roleRefused}` as const), disabled: true }]
          : [];
    if (roleItems.length) roleItems.push({ type: OPTION_SEPARATOR });
    if (missing) {
      // Nothing on disk to move, rename or show; it can be located. Its
      // synchronization lists the photographs of a disconnected drive as
      // not available (never moved or removed) and sends a folder gone from
      // disk to Locate Folder.
      showContextMenu(e.clientX, e.clientY, [
        ...roleItems,
        ...(actions?.locateFolder
          ? [{ label: t('offline.menu.locateFolder'), icon: FolderSearch, onClick: () => actions.locateFolder?.(path) }]
          : []),
        ...(syncable
          ? [{ label: t('session.sync.menu'), icon: RefreshCcw, onClick: () => requestFolderSync(path) }]
          : []),
        {
          label: t('studio.library.folders.menu.refresh'),
          icon: RefreshCw,
          onClick: () => void refreshAllFolderTrees()
        }
      ]);
      return;
    }
    const { multiSelectedPaths, rootPaths, sessionFolders } = useLibraryStore.getState();
    const { copiedFilePaths } = useProcessStore.getState();
    const parentOf = (p: string) => p.slice(0, Math.max(p.lastIndexOf('/'), p.lastIndexOf('\\')));
    const toMove = multiSelectedPaths.filter((p) => parentOf(sourceOf(p)) !== path);
    const isRoot = rootPaths.includes(path);
    // The session itself, its standard folders and library roots stay.
    const fixed =
      path === sessionRoot ||
      isRoot ||
      (!!sessionRoot && parent === sessionRoot && SESSION_FOLDERS.has(node.name)) ||
      // The session's Capture, Selects and Output, wherever they are set (G38).
      sessionFolders.some((folder) => folder.path === path);
    const copied = new Set(copiedFilePaths.map((p) => sourceOf(p))).size;
    const { setUI } = useUIStore.getState();
    const fileItems: Option[] = actions
      ? [
          ...(toMove.length
            ? [
                {
                  label: t('studio.library.folders.menu.moveSelectedHere', { count: toMove.length }),
                  icon: FolderInput,
                  onClick: () => actions.moveHere(toMove, path)
                }
              ]
            : []),
          // Photographs copied with ⌘C: copied (copy_files refuses names that
          // exist there) or moved (journaled, undoable) into this folder.
          ...(actions.paste && copied
            ? [
                {
                  label: t('studio.library.folders.menu.pasteCopiesHere', { count: copied }),
                  icon: ClipboardPaste,
                  onClick: () => actions.paste?.('copy', path)
                },
                {
                  label: t('studio.library.folders.menu.moveCopiedHere', { count: copied }),
                  icon: FolderInput,
                  onClick: () => actions.paste?.('move', path)
                }
              ]
            : []),
          {
            label: t('studio.library.folders.menu.newFolder'),
            icon: FolderPlus,
            onClick: () => setUI({ folderActionTarget: path, isCreateFolderModalOpen: true })
          },
          {
            label: t('studio.library.folders.menu.renameFolder'),
            icon: FileEdit,
            disabled: fixed,
            onClick: () => setUI({ folderActionTarget: path, isRenameFolderModalOpen: true })
          },
          ...(actions.moveFolder
            ? [
                {
                  label: t('studio.library.folders.menu.moveFolder'),
                  icon: FolderInput,
                  disabled: fixed,
                  onClick: () => actions.moveFolder?.(path)
                }
              ]
            : []),
          {
            label: t('studio.library.folders.menu.trashFolder'),
            icon: Trash2,
            disabled: fixed,
            isDestructive: true,
            onClick: () => actions.trash(path)
          },
          // Only the open library's own Trash folder.
          ...(actions.emptyTrash && isLibraryTrash
            ? [
                {
                  label: t('studio.library.trash.menu'),
                  icon: Trash2,
                  isDestructive: true,
                  onClick: () => actions.emptyTrash?.()
                }
              ]
            : []),
          { type: OPTION_SEPARATOR }
        ]
      : [];
    showContextMenu(e.clientX, e.clientY, [
      ...(importable
        ? [
            {
              label: t('studio.library.folders.menu.importHere'),
              icon: ArrowDownToLine,
              onClick: () => requestIngestInto(path)
            }
          ]
        : []),
      ...(syncable
        ? [
            {
              label: t('session.sync.menu'),
              icon: RefreshCcw,
              onClick: () => requestFolderSync(path)
            }
          ]
        : []),
      ...(importable || syncable || roleItems.length ? [{ type: OPTION_SEPARATOR }] : []),
      ...roleItems,
      ...fileItems,
      {
        label: pinned
          ? t('studio.library.folders.menu.removeFromFavorites')
          : t('studio.library.folders.menu.addToFavorites'),
        icon: pinned ? StarOff : Star,
        onClick: () => void handleTogglePinFolder(path)
      },
      ...(actions?.removeFromLibrary && isRoot && path !== sessionRoot
        ? [
            {
              // Only the list changes: the folder and its photographs stay on disk.
              label: t('studio.library.folders.menu.removeFromLibrary'),
              icon: FolderMinus,
              onClick: () => actions.removeFromLibrary?.(path)
            }
          ]
        : []),
      { type: OPTION_SEPARATOR },
      {
        label: t(revealKey(osPlatform, FOLDER_REVEAL)),
        icon: FolderSearch,
        onClick: () =>
          void invoke(Invokes.ShowInFinder, { path }).catch((err) =>
            notify.error(t('studio.library.folders.toasts.showFailed', { error: String(err) }))
          )
      },
      {
        label: t('studio.library.folders.menu.refresh'),
        icon: RefreshCw,
        onClick: () => void refreshAllFolderTrees()
      }
    ]);
  };
  return (
    <>
      <div
        className={`studio-folder ${current === path ? 'is-selected' : ''} ${missing ? 'is-offline' : ''}`}
        style={{ paddingLeft: 10 + depth * 12 }}
        // Photographs dragged from Finder onto the folder are imported into it.
        data-folder-drop={importable ? path : undefined}
        onContextMenu={menu}
      >
        <button
          className={open && canExpand ? 'is-expanded' : ''}
          aria-label={
            open
              ? t('studio.library.folders.collapse', { name: node.name })
              : t('studio.library.folders.expand', { name: node.name })
          }
          aria-expanded={canExpand ? open : undefined}
          disabled={!canExpand || allOpen}
          onClick={() => void toggleFolder(path, !missing)}
        >
          <ChevronRight size={11} />
        </button>
        <button onClick={() => onNavigate(path)} title={missing ? missingTitle(path) : path}>
          {isLibraryTrash ? (
            <Trash2 size={14} />
          ) : missing ? (
            <FolderX size={14} />
          ) : current === path ? (
            <FolderOpen size={14} />
          ) : (
            <Folder size={14} />
          )}
          <span>{node.label || node.name || path.split(/[\\/]/).pop()}</span>
          {showCounts && count > 0 && <small>{count}</small>}
          {missingHere > 0 && (
            <small className="studio-folder-offline" title={t('offline.folders.offlineInside', { count: missingHere })}>
              {`?${missingHere}`}
            </small>
          )}
        </button>
      </div>
      {open &&
        children.map((child) => (
          <FolderRow key={child.path} node={child} depth={depth + 1} parent={path} context={context} />
        ))}
    </>
  );
}

/** A drive in a catalog's Folders panel (Lightroom's volume bar): its name,
 * whether it is connected and its free space; a click folds its folders. */
function VolumeHeader({
  volume,
  collapsed,
  onToggle
}: {
  volume: VolumeFolders;
  collapsed: boolean;
  onToggle(): void;
}) {
  const { t } = useTranslation();
  const space = formatSpace(volume.free_bytes, volume.total_bytes);
  const low =
    volume.online && volume.free_bytes !== null && !!volume.total_bytes && volume.free_bytes / volume.total_bytes < 0.1;
  const title = volume.online
    ? space
      ? t('offline.folders.volumeSpaceTitle', { name: volume.name, mount: volume.mount_point, space })
      : t('offline.folders.volumeTitle', { name: volume.name, mount: volume.mount_point })
    : t('offline.folders.volumeOfflineTitle', { name: volume.name });
  return (
    <div
      className={`studio-folder studio-volume ${volume.online ? '' : 'is-offline'}`}
      data-volume={volume.key}
      data-online={volume.online}
    >
      <button
        className={collapsed ? '' : 'is-expanded'}
        aria-label={
          collapsed
            ? t('studio.library.folders.expand', { name: volume.name })
            : t('studio.library.folders.collapse', { name: volume.name })
        }
        aria-expanded={!collapsed}
        onClick={onToggle}
      >
        <ChevronRight size={11} />
      </button>
      <button onClick={onToggle} title={title}>
        <HardDrive size={14} />
        <span>
          {volume.name}
          {volume.kind === 'network' && <> · {t('offline.folders.network')}</>}
        </span>
        <i className={`studio-volume-state ${volume.online ? (low ? 'is-low' : 'is-online') : ''}`} aria-hidden />
        <small className={volume.online ? '' : 'studio-folder-offline'}>
          {volume.online ? (space ?? '') : t('offline.folders.volumeOffline')}
        </small>
      </button>
    </div>
  );
}

/** Lightroom's Folders panel / Capture One's Library folders: the library's
 * folders (a session's own in a session) with favourites on top, filtered by
 * name and sorted; folders are added to and removed from the list without
 * touching disk, and file operations on them are journaled. A catalog lists
 * its folders under the drive they are on, connected or not, including the
 * folders its photographs were followed or relinked to; folders gone from
 * disk stay at their place with a missing marker (utils/catalogFolders.ts). */
// Memoised (its props stay the same, see `useStableFolderActions`): the
// grid's new list after a metadata click or a search renders none of its
// rows (a library of 500 folders, task METW2); its own state still does.
export const StudioFolders = memo(function StudioFolders({
  onNavigate,
  actions
}: {
  onNavigate(path: string): void;
  actions?: FolderActions;
}) {
  const trees = useLibraryStore((s) => s.folderTrees);
  const pinnedTrees = useLibraryStore((s) => s.pinnedFolderTrees);
  const catalogView = useLibraryStore((s) => s.catalogFolders);
  const catalogTrees = useLibraryStore((s) => s.catalogTrees);
  const rootPaths = useLibraryStore((s) => s.rootPaths);
  const sessionRoot = useLibraryStore((s) => s.sessionDirectory);
  const current = useLibraryStore((s) => s.currentFolderPath);
  const loading = useLibraryStore((s) => s.isTreeLoading);
  const countsWanted = useSettingsStore((s) => s.appSettings?.enableFolderImageCounts ?? false);
  const sort = useSettingsStore((s) => s.appSettings?.folderTreeSort) ?? DEFAULT_FOLDER_TREE_SORT;
  const { showContextMenu } = useContextMenu();
  const [query, setQuery] = useState('');
  const [collapsedVolumes, setCollapsedVolumes] = useState<Set<string>>(() => new Set());
  const filter = query.trim();
  const filtering = filter.length >= MIN_FILTER;
  const { t } = useTranslation();
  // Offline photographs of the session or catalog, by folder: existing
  // folders get a marker, folders gone from disk (renamed, moved, drive
  // disconnected) are listed at their place (Lightroom's "?" folders). A
  // catalog's folders come by drive.
  const [offline, setOffline] = useState<OfflineFolder[]>([]);
  const rootsKey = rootPaths.join('\n');
  useEffect(() => {
    const { setLibrary } = useLibraryStore.getState();
    if (!sessionRoot) {
      setOffline([]);
      setLibrary({ catalogFolders: null });
      return;
    }
    let live = true;
    const loadFolders = () =>
      invoke<CatalogFoldersView>(Invokes.CatalogFolders, {
        directory: sessionRoot,
        roots: rootsKey ? rootsKey.split('\n') : []
      })
        .then((view) => {
          if (live) setLibrary({ catalogFolders: view ?? null });
        })
        .catch((error) => {
          if (live) notify.error(t('studio.library.folders.toasts.loadFailed', { error: String(error) }));
        });
    // The folders after the check: it updates which photographs are missing.
    const load = () =>
      void offlinePhotographs(sessionRoot)
        .then((entries) => {
          if (live) setOffline(offlineFolders(entries ?? []));
        })
        .catch(() => {
          if (live) setOffline([]);
        })
        .finally(() => void loadFolders());
    // Another view's check found a different set (a drive followed).
    const counted = (event: Event) => {
      const entries = (event as CustomEvent<OfflineEntry[]>).detail;
      if (live && Array.isArray(entries)) setOffline(offlineFolders(entries));
      void loadFolders();
    };
    load();
    // An import (Capture One, Lightroom, a hot folder, a synchronization)
    // may have put photographs into folders the list has not seen.
    const imported = () => void loadFolders();
    window.addEventListener(OFFLINE_CHANGED, load);
    window.addEventListener(OFFLINE_COUNTED, counted);
    window.addEventListener(IMPORTS_CHANGED, imported);
    return () => {
      live = false;
      window.removeEventListener(OFFLINE_CHANGED, load);
      window.removeEventListener(OFFLINE_COUNTED, counted);
      window.removeEventListener(IMPORTS_CHANGED, imported);
    };
  }, [sessionRoot, trees, rootsKey, t]);

  // Disk trees of top-level catalog folders that are not library roots
  // (photographs found, followed or relinked outside the added folders).
  const catalogPaths = useMemo(() => catalogTreePaths(catalogView, rootPaths), [catalogView, rootPaths]);
  const catalogKey = catalogPaths.join('\n');
  useEffect(() => {
    const { setLibrary } = useLibraryStore.getState();
    if (!catalogKey) {
      if (useLibraryStore.getState().catalogTrees.length) setLibrary({ catalogTrees: [] });
      return;
    }
    let live = true;
    invoke<FolderTree[]>(Invokes.GetPinnedFolderTrees, {
      paths: catalogKey.split('\n'),
      expandedFolders: [...useLibraryStore.getState().expandedFolders],
      // Catalog folders are counted, as the library's are.
      showImageCounts: true
    })
      .then((loaded) => {
        if (live) setLibrary({ catalogTrees: loaded ?? [] });
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [catalogKey]);

  const catalog = !!catalogView?.catalog;
  const missing = useMemo(() => missingFolders(catalogView, offline), [catalogView, offline]);
  const sections = useMemo(
    () => volumeSections(catalogView, [...trees, ...catalogTrees], offline),
    [catalogView, trees, catalogTrees, offline]
  );
  // A session's (or a plain folder list's) trees with its missing folders
  // at their place.
  const libraryTrees = useMemo(() => withMissingFolders(trees, missing), [trees, missing]);
  const listed = useMemo(() => {
    const paths = new Set<string>();
    const walk = (list: FolderTree[]) =>
      list.forEach((node) => {
        paths.add(node.path);
        walk(node.children ?? []);
      });
    if (catalog) sections.forEach((section) => walk(section.trees));
    else walk(libraryTrees);
    walk(pinnedTrees);
    return paths;
  }, [catalog, sections, libraryTrees, pinnedTrees]);
  // Offline photographs' folders outside every listed folder.
  const unlisted = offline.filter(
    (folder) => !listed.has(folder.path) && ![...listed].some((path) => isBelow(folder.path, path))
  );

  const defaultRoot = useLibraryStore((s) => s.subfolderDefaultRoot);
  const subfolderViews = useSettingsStore((s) => s.appSettings?.subfolderViews);
  const libraryViewMode = useSettingsStore((s) => s.appSettings?.libraryViewMode);
  const photoCount = useCallback(
    (node: FolderTree) =>
      (showsSubfolders(node.path, { subfolderViews, libraryViewMode }, defaultRoot)
        ? node.imageCount
        : node.directImageCount) ?? 0,
    [defaultRoot, subfolderViews, libraryViewMode]
  );
  const shownTrees = useMemo(
    () => shapeTrees(libraryTrees, filtering ? filter : '', sort, photoCount),
    [libraryTrees, filter, filtering, sort, photoCount]
  );
  const shownPinned = useMemo(
    () => shapeTrees(pinnedTrees, filtering ? filter : '', sort, photoCount),
    [pinnedTrees, filter, filtering, sort, photoCount]
  );
  const shownSections = useMemo(
    () =>
      sections
        .map((section) => ({ ...section, trees: shapeTrees(section.trees, filtering ? filter : '', sort, photoCount) }))
        .filter((section) => !filtering || section.trees.length > 0),
    [sections, filter, filtering, sort, photoCount]
  );

  const missingTitle = (path: string) => {
    const volume = sections.find(
      (section) =>
        section.volume.folders.some((folder) => folder.path === path || isBelow(path, folder.path)) ||
        section.volume.roots.some((root) => root === path || isBelow(path, root))
    )?.volume;
    const offlineVolume = volume && !volume.online ? volume.name : offline.find((f) => f.path === path)?.volume;
    return offlineVolume
      ? t('offline.folders.onVolume', { path, volume: offlineVolume })
      : t('offline.folders.missing', { path });
  };
  const context: RowContext = {
    current,
    onNavigate,
    sessionRoot,
    actions,
    // A filtered list shows the matches inside their parents.
    allOpen: filtering,
    // Session folders are always counted (folders.rs); elsewhere on request.
    photoCount,
    showCounts: countsWanted || !!sessionRoot,
    offline,
    missingTitle,
    catalog
  };
  const rows = (list: FolderTree[], section: string) =>
    list.map((tree) => <FolderRow key={`${section}-${tree.path}`} node={tree} context={context} />);
  const toggleVolume = (key: string) =>
    setCollapsedVolumes((previous) => {
      const next = new Set(previous);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });

  const setSort = (next: FolderTreeSort) => {
    const { appSettings, handleSettingsChange } = useSettingsStore.getState();
    if (appSettings) handleSettingsChange({ ...appSettings, folderTreeSort: next });
  };
  const sortMenu = (x: number, y: number) =>
    showContextMenu(x, y, [
      ...SORT_KEYS.map((key) => ({
        label: t(`studio.library.folders.sort.${key}`),
        checked: sort.key === key,
        onClick: () => setSort({ key, order: sort.order })
      })),
      { type: OPTION_SEPARATOR },
      {
        label: t('studio.library.folders.sort.ascending'),
        checked: sort.order === SortDirection.Ascending,
        onClick: () => setSort({ ...sort, order: SortDirection.Ascending })
      },
      {
        label: t('studio.library.folders.sort.descending'),
        checked: sort.order === SortDirection.Descending,
        onClick: () => setSort({ ...sort, order: SortDirection.Descending })
      }
    ]);
  const nothing = !trees.length && !pinnedTrees.length && !(catalog && sections.length);
  const nothingShown = catalog ? !shownSections.length : !shownTrees.length;

  return (
    <ToolGroup
      title="Folders"
      label={t('studio.library.folders.title')}
      actions={
        <>
          <button
            type="button"
            title={t('studio.library.folders.sortFolders')}
            aria-label={t('studio.library.folders.sortFolders')}
            onClick={(e) => {
              e.preventDefault();
              const rect = e.currentTarget.getBoundingClientRect();
              sortMenu(rect.left, rect.bottom);
            }}
          >
            <ArrowDownAZ size={12} />
          </button>
          {actions?.addFolder && (
            <button
              type="button"
              title={t('studio.library.folders.addFolderTitle')}
              aria-label={t('studio.library.folders.addFolder')}
              onClick={(e) => {
                e.preventDefault();
                actions.addFolder?.();
              }}
            >
              <FolderPlus size={12} />
            </button>
          )}
        </>
      }
    >
      {!nothing && (
        <input
          className="studio-metadata-input studio-preset-search"
          aria-label={t('studio.library.folders.find')}
          placeholder={t('studio.library.folders.find')}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === 'Escape') setQuery('');
          }}
        />
      )}
      <div className="studio-folder-tree">
        {shownPinned.length > 0 && (
          <>
            <div className="studio-folder-section">{t('studio.library.folders.favorites')}</div>
            {rows(shownPinned, 'pinned')}
            {!catalog && (
              <div className="studio-folder-section">
                {sessionRoot ? t('studio.library.folders.session') : t('studio.library.folders.library')}
              </div>
            )}
          </>
        )}
        {catalog
          ? shownSections.map(({ volume, trees: volumeTrees }) => {
              const collapsed = !filtering && collapsedVolumes.has(volume.key);
              return (
                <Fragment key={`volume-${volume.key}`}>
                  <VolumeHeader volume={volume} collapsed={collapsed} onToggle={() => toggleVolume(volume.key)} />
                  {!collapsed && rows(volumeTrees, volume.key)}
                </Fragment>
              );
            })
          : rows(shownTrees, 'library')}
        {unlisted.length > 0 && (
          <>
            <div className="studio-folder-section">{t('offline.folders.title')}</div>
            {unlisted.map((folder) => (
              <div
                key={`offline-${folder.path}`}
                className={`studio-folder is-offline ${current === folder.path ? 'is-selected' : ''}`}
                style={{ paddingLeft: 10 }}
              >
                <button disabled aria-hidden tabIndex={-1}>
                  <ChevronRight size={11} />
                </button>
                <button
                  onClick={() => onNavigate(folder.path)}
                  title={folder.missing ? missingTitle(folder.path) : folder.path}
                >
                  {folder.missing ? <FolderX size={14} /> : <Folder size={14} />}
                  <span>{folder.path.split(/[\\/]/).pop()}</span>
                  <small className="studio-folder-offline">{`?${folder.count}`}</small>
                </button>
              </div>
            ))}
          </>
        )}
      </div>
      {filtering && nothingShown && !shownPinned.length && (
        <p className="studio-help">{t('studio.library.folders.noMatch', { filter })}</p>
      )}
      {nothing && (
        <p className="studio-help">
          {loading ? t('studio.library.folders.reading') : t('studio.library.folders.empty')}
        </p>
      )}
      {actions?.addFolder && (
        <button className="studio-text-button" onClick={() => actions.addFolder?.()}>
          {t('studio.library.folders.addFolderButton')}
        </button>
      )}
    </ToolGroup>
  );
});

/** The newest `onNavigate` and `actions` behind callbacks that stay the
 * same between renders (an action offered or not is a change: menus offer
 * only those given), so the memoised folder list renders only when its own
 * state changes. */
function useStableFolderProps(onNavigate: (path: string) => void, actions?: FolderActions) {
  const latest = useRef({ onNavigate, actions });
  latest.current = { onNavigate, actions };
  const navigate = useCallback((path: string) => latest.current.onNavigate(path), []);
  const offered = actions
    ? (Object.keys(actions) as (keyof FolderActions)[]).filter((key) => typeof actions[key] === 'function').sort()
    : null;
  const offeredKey = offered ? offered.join(' ') : null;
  const stable = useMemo(() => {
    if (offeredKey === null) return undefined;
    const call =
      (key: keyof FolderActions) =>
      (...args: unknown[]) =>
        (latest.current.actions?.[key] as ((...a: unknown[]) => void) | undefined)?.(...args);
    return Object.fromEntries(
      (offeredKey ? offeredKey.split(' ') : []).map((key) => [key, call(key as keyof FolderActions)])
    ) as unknown as FolderActions;
  }, [offeredKey]);
  return { navigate, actions: stable };
}

export default function StudioNavigation({
  onNavigate,
  onSelectAlbum,
  folderActions,
  develop = false,
  shown
}: {
  onNavigate(path: string): void;
  onSelectAlbum?: SelectAlbum;
  folderActions?: FolderActions;
  /** Beside Develop's tools on the right: only what switches photographs
   * (Navigator, Folders, Albums), as Lightroom's Develop keeps its
   * Collections; keywords and metadata stay Library tasks. Tool order and
   * open states are its own, apart from the Library's. */
  develop?: boolean;
  /** The photos the grid shows, in its order (the Culling panel's Reject
   * acts on these only); null while the loupe or full screen shows one
   * photo instead of the grid. */
  shown?: ImageFile[] | null;
}) {
  const { t } = useTranslation();
  const folderProps = useStableFolderProps(onNavigate, folderActions);
  const selectedPath = useEditorStore((s) => s.selectedImage?.path ?? null);
  const activePath = useLibraryStore((s) => s.libraryActivePath);
  // Develop shows its photograph, also a loose one. The Library shows its own
  // selection, else the Develop photograph when the Library lists it: never
  // a loose photograph, which is not part of the Library (G76/WUX11).
  const path = useLibraryStore((s) => {
    if (develop) return selectedPath;
    const listed = (candidate: string | null) =>
      candidate !== null && s.imageList.some((file) => file.path === candidate);
    return listed(activePath) ? activePath : listed(selectedPath) ? selectedPath : null;
  });
  const image = path ? { path } : null;
  const preview = useProcessStore((s) => (path ? s.thumbnails[path] : undefined));
  const column = (
    <ToolColumn scope={develop ? 'develop:browse' : 'library'} className="studio-navigation">
      <ToolGroup key="navigator" title="Navigator" label={t('studio.library.navigator.title')}>
        <div className="studio-navigator">
          {preview ? (
            <CachedThumbnail
              sourcePath={image!.path}
              src={preview}
              alt={image ? sourceFileName(image.path) : undefined}
            />
          ) : (
            // A selected photograph whose thumbnail is still coming is not "no selection".
            !image && <span>{t('studio.library.navigator.empty')}</span>
          )}
        </div>
        {image && <div className="studio-nav-caption">{sourceFileName(image.path)}</div>}
      </ToolGroup>
      {!develop && <StudioCulling key="culling" shown={shown} />}
      <StudioFolders key="folders" onNavigate={folderProps.navigate} actions={folderProps.actions} />
      {onSelectAlbum && <StudioAlbums key="albums" onSelectAlbum={onSelectAlbum} />}
      {!develop && <StudioKeywords key="keywords" />}
      {!develop && <StudioKeywordList key="keywordList" />}
      {!develop && <StudioMetadataTool key="metadata" />}
      {!develop && <StudioExif key="exif" />}
    </ToolColumn>
  );
  if (!develop) return column;
  return (
    <section className="studio-browse" aria-labelledby="studio-browse-title">
      <h2 id="studio-browse-title" className="studio-panel-heading">
        {t('studio.develop.browse.title')}
      </h2>
      {column}
    </section>
  );
}
