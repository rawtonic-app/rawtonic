// @vitest-environment jsdom
import {
  catalogAction,
  undo as appUndo,
  redo as appRedo,
  useCatalogUndoStore,
  fileOperationTravel
} from '../utils/appUndo';
import { cleanup, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react';
import type { ReactElement } from 'react';
import { listen } from '@tauri-apps/api/event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { notify as toast } from '../activity/notify';
import '../i18n';
import { open } from '@tauri-apps/plugin-dialog';
import {
  describeCrossVolumeFolderMove,
  describeCrossVolumeMove,
  describeEmptyTrash,
  describeFileOperation,
  describeSessionMove,
  FileOperationSummary,
  formatBytes,
  type KeptCopies,
  type MovePlan,
  type SessionMoveOffer,
  noTrashOnDrive,
  noSafeTrashMove,
  trashRefusal,
  sharedFileRefusal,
  showKeptCopies,
  undoHint,
  type TrashContents,
  useFileOperations
} from './useFileOperations';
import { useSettingsStore } from '../store/useSettingsStore';
import { useEditorStore } from '../store/useEditorStore';
import { useLibraryStore } from '../store/useLibraryStore';
import { useProcessStore } from '../store/useProcessStore';
import { useUIStore } from '../store/useUIStore';
import { OPEN_EXPORT_QUEUE } from '../utils/catalogEvents';
import { type ImageFile, Invokes, type SelectedImage } from '../components/ui/AppProperties';
import { OFFLINE_COUNTED } from '../utils/offline';
import { FILE_OPERATIONS_CHANGED } from '../utils/catalogEvents';
import { debouncedSave } from './useEditorActions';
import { useKeyboardShortcuts } from './useKeyboardShortcuts';
import { INITIAL_ADJUSTMENTS } from '../utils/adjustments';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve()) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn(() => Promise.resolve(null)) }));
vi.mock('../activity/notify', () => ({
  notify: {
    error: vi.fn(),
    success: vi.fn(),
    info: vi.fn(),
    warn: vi.fn(),
    update: vi.fn(),
    dismiss: vi.fn(),
    isActive: vi.fn(() => false)
  }
}));

const summary = (part: Partial<FileOperationSummary>): FileOperationSummary => ({
  id: 'op',
  kind: 'trash',
  label: 'Delete 2 photos',
  items: 2,
  sessionTrash: 0,
  systemTrash: 0,
  newPaths: [],
  moves: [],
  ...part
});

it('says where deleted photos went and how to undo it', () => {
  expect(describeFileOperation(summary({ sessionTrash: 2 }), '⌘Z undoes it.')).toBe(
    "Moved 2 items to the session's Trash folder. ⌘Z undoes it."
  );
  expect(describeFileOperation(summary({ items: 1, systemTrash: 1 }), 'Ctrl+Z undoes it.')).toBe(
    'Moved 1 item to the Trash. Ctrl+Z undoes it.'
  );
  expect(describeFileOperation(summary({ sessionTrash: 1, systemTrash: 1 }), '')).toContain(
    "the session's Trash folder and the Trash"
  );
});

it('names a catalog by its own kind, never "session" (UX4-02)', () => {
  useLibraryStore.setState({ libraryKind: 'catalog' });
  try {
    expect(describeFileOperation(summary({ sessionTrash: 2 }), '')).toBe(
      "Moved 2 items to the catalog's Trash folder. "
    );
    expect(describeFileOperation(summary({ sessionTrash: 1, systemTrash: 1 }), '')).toContain(
      "the catalog's Trash folder and the Trash"
    );
  } finally {
    useLibraryStore.setState({ libraryKind: null });
  }
});

it('names the folder photos were moved to, and other operations by their label', () => {
  expect(
    describeFileOperation(
      summary({
        kind: 'move',
        label: 'Move 2 photos to Selects',
        newPaths: ['/job/Selects/A.RAF', '/job/Selects/B.RAF']
      }),
      '⌘Z undoes it.'
    )
  ).toBe('Moved 2 photos to Selects. ⌘Z undoes it.');
  expect(describeFileOperation(summary({ kind: 'renameFolder', label: 'Rename folder Day 1' }), '⌘Z undoes it.')).toBe(
    'Rename folder Day 1. ⌘Z undoes it.'
  );
});

it('names the Library for undoing in Develop, where ⌘Z undoes edits', () => {
  useSettingsStore.setState({ osPlatform: 'macos' });
  useUIStore.setState({ activeView: 'library' });
  expect(undoHint()).toBe('⌘Z undoes it.');
  expect(describeFileOperation(summary({ items: 1, systemTrash: 1 }))).toBe('Moved 1 item to the Trash. ⌘Z undoes it.');
  useUIStore.setState({ activeView: 'editor' });
  expect(undoHint()).toBe('⌘Z in the Library undoes it.');
  expect(describeFileOperation(summary({ items: 1, systemTrash: 1 }))).toBe(
    'Moved 1 item to the Trash. ⌘Z in the Library undoes it.'
  );
  // The Delete dialog in Develop says so too.
  useLibraryStore.setState({ multiSelectedPaths: ['/job/Capture/A.RAF'], imageList: [] });
  const { result } = renderHook(() =>
    useFileOperations(
      vi.fn(() => Promise.resolve()),
      vi.fn(() => Promise.resolve()),
      vi.fn(),
      vi.fn(),
      []
    )
  );
  result.current.handleDeleteSelected();
  expect(useUIStore.getState().confirmModalState.message).toContain('⌘Z in the Library undoes it.');
  useUIStore.setState({ activeView: 'library' });
});

it('renaming the selected photo in the Library stays in the Library and keeps it open', async () => {
  vi.mocked(invoke).mockResolvedValueOnce(['/job/Capture/Grandpa.RAF']);
  const handleImageSelect = vi.fn();
  const { result } = renderHook(() =>
    useFileOperations(
      vi.fn(() => Promise.resolve()),
      vi.fn(() => Promise.resolve()),
      handleImageSelect,
      vi.fn(),
      []
    )
  );
  useUIStore.setState({ activeView: 'library', renameTargetPaths: ['/job/Capture/A.RAF'] });
  useEditorStore.setState({ selectedImage: { path: '/job/Capture/A.RAF' } as never });
  useLibraryStore.setState({ libraryActivePath: '/job/Capture/A.RAF' });
  await result.current.handleSaveRename('Grandpa', []);
  expect(handleImageSelect).toHaveBeenCalledWith('/job/Capture/Grandpa.RAF', false);
  expect(useUIStore.getState().activeView).toBe('library');
  expect(useLibraryStore.getState().libraryActivePath).toBe('/job/Capture/Grandpa.RAF');
  expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/job/Capture/Grandpa.RAF']);
});

it('a renamed pick stays picked, so the pick filter still finds it', async () => {
  vi.mocked(invoke).mockResolvedValueOnce(['/job/Capture/renamed.png']);
  let flagsWhenListed: Record<string, number> | null = null;
  // The list is read again only after the flags have followed.
  const refresh = vi.fn(() => {
    flagsWhenListed = useLibraryStore.getState().imageFlags;
    return Promise.resolve();
  });
  const { result } = renderHook(() =>
    useFileOperations(
      refresh,
      vi.fn(() => Promise.resolve()),
      vi.fn(),
      vi.fn(),
      []
    )
  );
  useUIStore.setState({ activeView: 'library', renameTargetPaths: ['/job/Capture/chart0.png'] });
  useEditorStore.setState({ selectedImage: null });
  useLibraryStore.setState({ imageFlags: { '/job/Capture/chart0.png': 1 } });
  await result.current.handleSaveRename('renamed', []);
  expect(flagsWhenListed).toEqual({ '/job/Capture/renamed.png': 1 });
  expect(useLibraryStore.getState().imageFlags).toEqual({ '/job/Capture/renamed.png': 1 });
});

describe('undo follows the paths it moves back', () => {
  const renamed = '/job/Capture/x_renamed.ARW';
  const original = '/job/Capture/x.ARW';
  const undoneRename = summary({
    kind: 'rename',
    label: 'Rename 1 photo',
    items: 1,
    newPaths: [original],
    moves: [{ from: renamed, to: original }]
  });

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(undefined);
    useLibraryStore.setState({
      sessionDirectory: null,
      currentFolderPath: '/job/Capture',
      rootPaths: ['/job'],
      multiSelectedPaths: [renamed, `${renamed}?vc=c0ffee`],
      libraryActivePath: renamed,
      selectionAnchorPath: renamed,
      imageFlags: { [renamed]: 1 },
      imageRatings: { [renamed]: 4, [`${renamed}?vc=c0ffee`]: 2 }
    });
    useProcessStore.setState({ thumbnails: { [renamed]: 'blob:thumb' } });
    useEditorStore.setState({ selectedImage: { path: renamed } as never });
  });

  it('puts the open photo, the selection, picks, ratings and thumbnails back at the old name', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(undoneRename);
    const handleImageSelect = vi.fn();
    let selectedWhenListed: string[] = [];
    const refresh = vi.fn(() => {
      selectedWhenListed = useLibraryStore.getState().multiSelectedPaths;
      return Promise.resolve();
    });
    const { result } = renderHook(() =>
      useFileOperations(
        refresh,
        vi.fn(() => Promise.resolve()),
        handleImageSelect,
        vi.fn(),
        []
      )
    );
    useUIStore.setState({ activeView: 'library' });
    await result.current.handleUndoFileOperation();

    expect(invoke).toHaveBeenCalledWith(Invokes.UndoFileOperation);
    expect(selectedWhenListed).toEqual([original, `${original}?vc=c0ffee`]);
    const library = useLibraryStore.getState();
    expect(library.libraryActivePath).toBe(original);
    expect(library.selectionAnchorPath).toBe(original);
    expect(library.imageFlags).toEqual({ [original]: 1 });
    expect(library.imageRatings).toEqual({ [original]: 4, [`${original}?vc=c0ffee`]: 2 });
    expect(useProcessStore.getState().thumbnails).toEqual({ [original]: 'blob:thumb' });
    // The open photo opens again at its old name, without leaving the Library.
    expect(handleImageSelect).toHaveBeenCalledWith(original, false);
    expect(useUIStore.getState().activeView).toBe('library');
  });

  it('leaves a whole-session move undone to the session reopening, reading nothing at the old place', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(
      summary({
        kind: 'moveSession',
        label: 'Move session job to Archive',
        items: 1,
        moves: [{ from: '/Archive/job', to: '/job' }]
      })
    );
    const refresh = vi.fn(() => Promise.resolve());
    const refreshTrees = vi.fn(() => Promise.resolve());
    const { result } = renderHook(() => useFileOperations(refresh, refreshTrees, vi.fn(), vi.fn(), []));
    await result.current.handleUndoFileOperation();
    expect(refresh).not.toHaveBeenCalled();
    expect(refreshTrees).not.toHaveBeenCalled();
    expect(toast.success).toHaveBeenCalledWith(expect.stringContaining('Move session job to Archive'));
  });

  it('reopens the photo in Develop when it was open there', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(undoneRename);
    const handleImageSelect = vi.fn();
    const { result } = renderHook(() =>
      useFileOperations(
        vi.fn(() => Promise.resolve()),
        vi.fn(() => Promise.resolve()),
        handleImageSelect,
        vi.fn(),
        []
      )
    );
    useUIStore.setState({ activeView: 'editor' });
    await result.current.handleUndoFileOperation();
    expect(handleImageSelect).toHaveBeenCalledWith(original, true);
  });

  it('a folder rename undone takes the shown folder and the photos in it back', async () => {
    useLibraryStore.setState({
      currentFolderPath: '/job/Day 2',
      rootPaths: ['/job/Day 2'],
      multiSelectedPaths: ['/job/Day 2/A.RAF'],
      libraryActivePath: '/job/Day 2/A.RAF'
    });
    useEditorStore.setState({ selectedImage: null });
    vi.mocked(invoke).mockResolvedValueOnce(
      summary({ kind: 'renameFolder', label: 'Rename folder Day 1', moves: [{ from: '/job/Day 2', to: '/job/Day 1' }] })
    );
    const handleImageSelect = vi.fn();
    const { result } = renderHook(() =>
      useFileOperations(
        vi.fn(() => Promise.resolve()),
        vi.fn(() => Promise.resolve()),
        handleImageSelect,
        vi.fn(),
        []
      )
    );
    await result.current.handleUndoFileOperation();
    const library = useLibraryStore.getState();
    expect(library.currentFolderPath).toBe('/job/Day 1');
    expect(library.rootPaths).toEqual(['/job/Day 1']);
    expect(library.multiSelectedPaths).toEqual(['/job/Day 1/A.RAF']);
    expect(library.libraryActivePath).toBe('/job/Day 1/A.RAF');
    expect(handleImageSelect).not.toHaveBeenCalled();
  });

  it('counts the offline photographs again after the undo', async () => {
    useLibraryStore.setState({ sessionDirectory: '/job' });
    vi.mocked(invoke).mockResolvedValueOnce(undoneRename);
    const counted = vi.fn();
    const catalog = vi.fn();
    window.addEventListener(FILE_OPERATIONS_CHANGED, catalog);
    window.addEventListener(OFFLINE_COUNTED, counted);
    const { result } = renderHook(() =>
      useFileOperations(
        vi.fn(() => Promise.resolve()),
        vi.fn(() => Promise.resolve()),
        vi.fn(),
        vi.fn(),
        []
      )
    );
    await result.current.handleUndoFileOperation();
    await waitFor(() => expect(counted).toHaveBeenCalled());
    window.removeEventListener(OFFLINE_COUNTED, counted);
    window.removeEventListener(FILE_OPERATIONS_CHANGED, catalog);
    expect(catalog).toHaveBeenCalledOnce();
    expect(invoke).toHaveBeenCalledWith(Invokes.SessionOffline, { directory: '/job' });
  });
});

describe('redo', () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(undefined);
    vi.mocked(toast.info).mockClear();
    vi.mocked(toast.success).mockClear();
    vi.mocked(toast.error).mockClear();
    useSettingsStore.setState({ osPlatform: 'macos' });
  });

  it('redoes the operation undone last and follows its moves', async () => {
    const from = '/job/Capture/x.ARW';
    const to = '/job/Capture/x_renamed.ARW';
    useLibraryStore.setState({ multiSelectedPaths: [from], libraryActivePath: from, imageFlags: { [from]: 1 } });
    useEditorStore.setState({ selectedImage: null });
    vi.mocked(invoke).mockResolvedValueOnce(
      summary({ kind: 'rename', label: 'Rename 1 photo', items: 1, newPaths: [to], moves: [{ from, to }] })
    );
    const { result } = renderHook(() =>
      useFileOperations(
        vi.fn(() => Promise.resolve()),
        vi.fn(() => Promise.resolve()),
        vi.fn(),
        vi.fn(),
        []
      )
    );
    await result.current.handleRedoFileOperation();
    expect(invoke).toHaveBeenCalledWith(Invokes.RedoFileOperation);
    expect(useLibraryStore.getState().libraryActivePath).toBe(to);
    expect(useLibraryStore.getState().imageFlags).toEqual({ [to]: 1 });
    expect(toast.success).toHaveBeenCalledWith('Redone: Rename 1 photo. ⌘Z undoes it.');
  });

  it('says when there is nothing to redo, and why a redo was refused', async () => {
    const { result } = renderHook(() =>
      useFileOperations(
        vi.fn(() => Promise.resolve()),
        vi.fn(() => Promise.resolve()),
        vi.fn(),
        vi.fn(),
        []
      )
    );
    vi.mocked(invoke).mockResolvedValueOnce(null);
    await result.current.handleRedoFileOperation();
    expect(toast.info).toHaveBeenCalledWith('There is no file operation to redo.');
    // A newly undone operation makes a fresh native redo available.
    fileOperationTravel('undo', summary({ kind: 'rename' }));
    vi.mocked(invoke).mockRejectedValueOnce('/job/Capture/b.RAF already exists: Nothing was redone');
    await result.current.handleRedoFileOperation();
    expect(toast.error).toHaveBeenCalledWith('Could not redo: /job/Capture/b.RAF already exists: Nothing was redone');
  });

  it('says after an undo how to redo it', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(summary({ kind: 'trash', label: 'Delete 2 photos' }));
    const { result } = renderHook(() =>
      useFileOperations(
        vi.fn(() => Promise.resolve()),
        vi.fn(() => Promise.resolve()),
        vi.fn(),
        vi.fn(),
        []
      )
    );
    await result.current.handleUndoFileOperation();
    expect(toast.success).toHaveBeenCalledWith('Undone: Delete 2 photos. ⇧⌘Z redoes it.');
  });
});

describe('emptying the session Trash', () => {
  const contents: TrashContents = { photos: 3, files: 7, entries: 2 };

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(undefined);
    vi.mocked(toast.info).mockClear();
    vi.mocked(toast.success).mockClear();
    useUIStore.setState({ activeView: 'library', confirmModalState: { isOpen: false } });
    useEditorStore.setState({ selectedImage: { path: '/job/Trash/Capture/A.RAF' } as never });
    useLibraryStore.setState({
      sessionDirectory: '/job',
      libraryKind: null,
      currentFolderPath: '/job/Trash/Capture',
      multiSelectedPaths: ['/job/Trash/Capture/A.RAF', '/job/Capture/K.RAF'],
      libraryActivePath: '/job/Trash/Capture/A.RAF'
    });
  });

  it('names photos and files and promises the computer Trash and recovery', () => {
    expect(describeEmptyTrash(contents)).toContain('3 photos');
    expect(describeEmptyTrash(contents)).toContain('7 files');
    expect(describeEmptyTrash(contents)).toContain('computer’s Trash');
    expect(describeEmptyTrash(contents)).toContain('Undo');
    expect(describeEmptyTrash(contents)).not.toContain('Permanently delete');
  });

  it.each(['session', 'catalog'] as const)(
    'asks first in a %s, then empties exactly what was counted and lets nothing from the Trash stay open',
    async (libraryKind) => {
      useCatalogUndoStore.setState(useCatalogUndoStore.getInitialState());
      useLibraryStore.setState({ libraryKind });
      const handleBackToLibrary = vi.fn();
      vi.mocked(invoke).mockResolvedValueOnce(contents);
      const { result } = renderHook(() =>
        useFileOperations(
          vi.fn(() => Promise.resolve()),
          vi.fn(() => Promise.resolve()),
          vi.fn(),
          handleBackToLibrary,
          []
        )
      );
      await result.current.handleEmptySessionTrash();
      expect(invoke).toHaveBeenCalledWith(Invokes.SessionTrashContents, { session: '/job' });
      const modal = useUIStore.getState().confirmModalState;
      expect(modal.isOpen).toBe(true);
      expect(modal.title).toBe(
        libraryKind === 'catalog' ? 'Empty the Catalog’s Trash Folder?' : 'Empty the Trash Folder?'
      );
      expect(modal.confirmText).toBe('Move to Computer’s Trash');
      expect(modal.confirmVariant).toBe('destructive');
      expect(modal.message).toContain('3 photos');
      // Nothing is deleted before the confirmation.
      expect(invoke).not.toHaveBeenCalledWith(Invokes.EmptySessionTrash, expect.anything());

      vi.mocked(invoke).mockResolvedValueOnce({
        ...contents,
        operations: [summary({ id: 'empty-trash-entry', systemTrash: 1, items: 0 })]
      });
      await modal.onConfirm?.();
      expect(invoke).toHaveBeenCalledWith(Invokes.EmptySessionTrash, {
        session: '/job',
        photos: 3,
        files: 7,
        entries: 2
      });
      expect(toast.success).toHaveBeenCalledWith(expect.stringContaining('computer’s Trash'));
      expect(useEditorStore.getState().selectedImage).toBeNull();
      const library = useLibraryStore.getState();
      expect(library.multiSelectedPaths).toEqual(['/job/Capture/K.RAF']);
      expect(library.libraryActivePath).toBeNull();
      expect(library.currentFolderPath).toBe('/job/Trash');
      expect(useCatalogUndoStore.getState().filesPast.at(-1)?.id).toBe('empty-trash-entry');
      vi.mocked(invoke).mockResolvedValue(summary({ id: 'empty-trash-entry' }));
      await appUndo();
      expect(invoke).toHaveBeenCalledWith(Invokes.UndoFileOperation);
      useLibraryStore.setState({ libraryKind: null });
    }
  );

  it('canceling a catalog Empty Trash leaves the photos and selection alone', async () => {
    useLibraryStore.setState({ libraryKind: 'catalog' });
    vi.mocked(invoke).mockResolvedValueOnce(contents);
    const { result } = renderHook(() =>
      useFileOperations(
        vi.fn(() => Promise.resolve()),
        vi.fn(() => Promise.resolve()),
        vi.fn(),
        vi.fn(),
        []
      )
    );
    await result.current.handleEmptySessionTrash();
    useUIStore.getState().setUI({ confirmModalState: { isOpen: false } });
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).not.toHaveBeenCalledWith(Invokes.EmptySessionTrash, expect.anything());
    expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/job/Trash/Capture/A.RAF', '/job/Capture/K.RAF']);
    expect(useEditorStore.getState().selectedImage?.path).toBe('/job/Trash/Capture/A.RAF');
    useLibraryStore.setState({ libraryKind: null });
  });

  it.each(['session', 'catalog'] as const)(
    'a failed %s move asks separately before purge, and cancel sends nothing',
    async (libraryKind) => {
      useLibraryStore.setState({ libraryKind });
      vi.mocked(invoke).mockResolvedValueOnce(contents);
      const { result } = renderHook(() =>
        useFileOperations(
          vi.fn(async () => {}),
          vi.fn(async () => {}),
          vi.fn(),
          vi.fn(),
          []
        )
      );
      await result.current.handleEmptySessionTrash();
      const first = useUIStore.getState().confirmModalState;
      const remaining = { photos: 1, files: 2, entries: 1 };
      vi.mocked(invoke).mockResolvedValueOnce({ ...contents, failures: ['B.RAF: No system Trash'], remaining });
      await first.onConfirm?.();
      const fallback = useUIStore.getState().confirmModalState;
      expect(fallback.message).not.toContain('has no Trash that Rawtonic can use');
      expect(fallback.confirmText).toBe('Delete Permanently…');
      expect(fallback.confirmVariant).toBe('destructive');
      expect(fallback.message).toContain('B.RAF');
      expect(fallback.message).toContain('cannot be undone');
      expect(vi.mocked(invoke).mock.calls.filter(([name]) => name === Invokes.EmptySessionTrash)).toHaveLength(1);
      useUIStore.getState().setUI({ confirmModalState: { isOpen: false } });
      expect(vi.mocked(invoke).mock.calls.filter(([name]) => name === Invokes.EmptySessionTrash)).toHaveLength(1);
      vi.mocked(invoke).mockResolvedValueOnce(remaining);
      await fallback.onConfirm?.();
      expect(invoke).toHaveBeenCalledWith(Invokes.EmptySessionTrash, {
        session: '/job',
        ...remaining,
        permanently: true
      });
    }
  );

  it('an Empty Trash entry whose drive has no Trash says why it stayed (G40)', async () => {
    useLibraryStore.setState({ libraryKind: 'session' });
    vi.mocked(invoke).mockResolvedValueOnce(contents);
    const { result } = renderHook(() =>
      useFileOperations(
        vi.fn(async () => {}),
        vi.fn(async () => {}),
        vi.fn(),
        vi.fn(),
        []
      )
    );
    await result.current.handleEmptySessionTrash();
    const failure =
      '/job/Trash/Capture: Nothing was changed: Cannot move /job/Trash/Capture to the Trash: /job/Trash/Capture ' +
      'has no usable Trash on its drive; Rawtonic does not copy it to the Trash of another drive\n/job/Trash/Capture/A.RAF';
    const remaining = { photos: 1, files: 1, entries: 1 };
    vi.mocked(invoke).mockResolvedValueOnce({ ...contents, failures: [failure], remaining });
    await useUIStore.getState().confirmModalState.onConfirm?.();
    const fallback = useUIStore.getState().confirmModalState;
    expect(fallback.message).toContain(
      'The drive of these entries has no Trash that Rawtonic can use, and Rawtonic does not copy files into the Trash of another drive.'
    );
    const message = fallback.message ?? '';
    expect(message.indexOf('has no Trash that Rawtonic')).toBeGreaterThan(message.indexOf('A.RAF'));
    useUIStore.getState().setUI({ confirmModalState: { isOpen: false } });
    useLibraryStore.setState({ libraryKind: null });
  });

  it('an Empty Trash entry on a drive that cannot take a free name says why it stayed (G40/HLT3)', async () => {
    useLibraryStore.setState({ libraryKind: 'session' });
    vi.mocked(invoke).mockResolvedValueOnce(contents);
    const { result } = renderHook(() =>
      useFileOperations(
        vi.fn(async () => {}),
        vi.fn(async () => {}),
        vi.fn(),
        vi.fn(),
        []
      )
    );
    await result.current.handleEmptySessionTrash();
    const failure =
      '/job/Trash/Capture: Nothing was changed: Cannot move /job/Trash/Capture to the Trash: ' +
      '/job/Trash/Capture cannot be moved to the Trash: this drive’s file system cannot move a file into ' +
      'the Trash without the risk of replacing another file that is already there';
    const remaining = { photos: 1, files: 1, entries: 1 };
    vi.mocked(invoke).mockResolvedValueOnce({ ...contents, failures: [failure], remaining });
    await useUIStore.getState().confirmModalState.onConfirm?.();
    const fallback = useUIStore.getState().confirmModalState;
    expect(fallback.message).toContain(
      'This drive’s file system cannot move files into the Trash safely, and Rawtonic never replaces a file ' +
        'that is already there.'
    );
    expect(fallback.message).not.toContain('has no Trash that Rawtonic can use');
    const message = fallback.message ?? '';
    expect(message.indexOf('cannot move files into the Trash safely')).toBeGreaterThan(message.indexOf('A.RAF'));
    useUIStore.getState().setUI({ confirmModalState: { isOpen: false } });
    useLibraryStore.setState({ libraryKind: null });
  });

  it.each([
    ['/job', '/job/Trash/Capture/A.RAF', '/job/Trash/B.RAF'],
    ['C:\\job', '\\\\?\\C:\\job\\Trash\\Capture\\A.RAF', 'C:\\job\\Trash\\B.RAF']
  ])('a partial Trash success in %s clears the moved file and keeps a failed file selected', async (root, a, b) => {
    useEditorStore.setState({ selectedImage: { path: a } as never });
    useLibraryStore.setState({ sessionDirectory: root, multiSelectedPaths: [a, b], libraryActivePath: a });
    vi.mocked(invoke).mockResolvedValueOnce(contents);
    const { result } = renderHook(() =>
      useFileOperations(
        vi.fn(async () => {}),
        vi.fn(async () => {}),
        vi.fn(),
        vi.fn(),
        []
      )
    );
    await result.current.handleEmptySessionTrash();
    const modal = useUIStore.getState().confirmModalState;
    vi.mocked(invoke).mockResolvedValueOnce({
      ...contents,
      movedEntries: ['Capture/A.RAF'],
      failures: ['B.RAF: unavailable'],
      remaining: { photos: 1, files: 1, entries: 1 }
    });
    await modal.onConfirm?.();
    expect(useEditorStore.getState().selectedImage).toBeNull();
    expect(useLibraryStore.getState().multiSelectedPaths).toEqual([b]);
    expect(useLibraryStore.getState().libraryActivePath).toBeNull();
  });

  it('an empty Trash asks nothing', async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ photos: 0, files: 0, entries: 0 });
    const { result } = renderHook(() =>
      useFileOperations(
        vi.fn(() => Promise.resolve()),
        vi.fn(() => Promise.resolve()),
        vi.fn(),
        vi.fn(),
        []
      )
    );
    await result.current.handleEmptySessionTrash();
    expect(useUIStore.getState().confirmModalState.isOpen).toBe(false);
    expect(toast.info).toHaveBeenCalledWith('The Trash folder is empty.');
  });
});

describe('moving to the Trash', () => {
  beforeEach(() => useLibraryStore.setState({ libraryKind: null }));
  const hook = () =>
    renderHook(() =>
      useFileOperations(
        vi.fn(() => Promise.resolve()),
        vi.fn(() => Promise.resolve()),
        vi.fn(),
        vi.fn(),
        []
      )
    ).result.current;
  const calls = () => vi.mocked(invoke).mock.calls.map((call) => call[0]);

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(undefined);
  });

  it('announces a settled delete so import and album views reload the catalog', async () => {
    useLibraryStore.setState({ sessionDirectory: '/job' });
    const changed = vi.fn();
    window.addEventListener(FILE_OPERATIONS_CHANGED, changed);
    try {
      await hook().executeDelete(['/job/Capture/a.RAF']);
      expect(changed).toHaveBeenCalledOnce();
    } finally {
      window.removeEventListener(FILE_OPERATIONS_CHANGED, changed);
    }
  });

  it('saves a pending edit before the photo moves, not afterwards at its old place', async () => {
    debouncedSave('/p/A.RAF', { ...INITIAL_ADJUSTMENTS, exposure: 1 });
    await hook().executeDelete(['/p/A.RAF']);
    expect(calls().indexOf(Invokes.SaveMetadataAndUpdateThumbnail)).toBeGreaterThanOrEqual(0);
    expect(calls().indexOf(Invokes.SaveMetadataAndUpdateThumbnail)).toBeLessThan(
      calls().indexOf('delete_files_from_disk')
    );
  });

  const failSaves = () =>
    vi
      .mocked(invoke)
      .mockImplementation((command) =>
        command === Invokes.SaveMetadataAndUpdateThumbnail ? Promise.reject('disk full') : Promise.resolve(undefined)
      );

  it('moves nothing when the edit of a photo to move could not be saved', async () => {
    failSaves();
    debouncedSave('/p/A.RAF', { ...INITIAL_ADJUSTMENTS, exposure: 1 });
    await hook().executeDelete(['/p/A.RAF']);
    expect(calls()).not.toContain('delete_files_from_disk');
    expect(toast.error).toHaveBeenCalledWith('Edits of A.RAF could not be saved, so nothing was moved.');

    debouncedSave('/p/A.RAF', { ...INITIAL_ADJUSTMENTS, exposure: 2 });
    hook().handleTrashFolder('/p');
    await useUIStore.getState().confirmModalState.onConfirm?.();
    expect(calls()).not.toContain(Invokes.DeleteFolder);
  });

  it('with the associated files, a failed save of the RAW+JPEG partner holds the trash up too', async () => {
    failSaves();
    debouncedSave('/s/D.JPG', { ...INITIAL_ADJUSTMENTS, exposure: 1 });
    await hook().executeDelete(['/s/D.RAF'], { includeAssociated: true });
    expect(calls()).not.toContain('delete_files_with_associated');
    await hook().executeDelete(['/s/D.RAF']);
    expect(calls()).toContain('delete_files_from_disk');
  });

  it('offers to trash only the name of a photo sharing its file with another, naming both (G40)', async () => {
    const refusal = '/lib/A.CR2 shares its file with /lib/B.CR2; nothing was trashed';
    vi.mocked(invoke).mockImplementation((command) =>
      command === 'shared_trash_refusal' ? Promise.resolve({ refusal, photos: 1 }) : Promise.resolve(undefined)
    );
    useUIStore.setState({ confirmModalState: { isOpen: false } });
    vi.mocked(toast.error).mockClear();
    const redo = { order: 1, kind: 'file' };
    useCatalogUndoStore.setState({ filesFuture: [redo] as never, fileRedoBlocked: false });
    await hook().executeDelete(['/lib/A.CR2']);
    // No error: a dialog with the way forward, nothing trashed yet, and the
    // Redo list kept (Cancel changes nothing).
    expect(toast.error).not.toHaveBeenCalled();
    expect(vi.mocked(invoke).mock.calls.find((call) => call[0] === 'shared_trash_refusal')?.[1]).toEqual({
      paths: ['/lib/A.CR2'],
      includeAssociated: false
    });
    expect(useCatalogUndoStore.getState().filesFuture).toEqual([redo]);
    const dialog = useUIStore.getState().confirmModalState;
    expect(dialog.isOpen).toBe(true);
    expect(dialog.confirmVariant).toBe('primary');
    expect(dialog.title).toBe('Move Only This Name to the Trash?');
    expect(dialog.confirmText).toBe('Move Only This Name');
    expect(dialog.message).toContain('“A.CR2” and “B.CR2” are two names of one file');
    expect(dialog.message).toContain('“B.CR2” keeps the photo');
    expect(dialog.message).not.toContain('/lib/');
    expect(dialog.message).not.toContain('other selected photos go');
    const trashCalls = () => vi.mocked(invoke).mock.calls.filter((call) => call[0] === 'delete_files_from_disk');
    expect(trashCalls()).toEqual([]);
    await dialog.onConfirm?.();
    expect(trashCalls()).toEqual([['delete_files_from_disk', { paths: ['/lib/A.CR2'], onlyTheseNames: true }]]);
    expect(toast.error).not.toHaveBeenCalled();

    // A link made between the check and the trash: the refusal asks too.
    vi.mocked(invoke).mockImplementation((command, args) =>
      command === 'delete_files_from_disk' && !(args as { onlyTheseNames: boolean }).onlyTheseNames
        ? Promise.reject(refusal)
        : Promise.resolve(command === 'shared_trash_refusal' ? null : undefined)
    );
    useUIStore.setState({ confirmModalState: { isOpen: false } });
    await hook().executeDelete(['/lib/A.CR2']);
    expect(useUIStore.getState().confirmModalState.title).toBe('Move Only This Name to the Trash?');
    expect(toast.error).not.toHaveBeenCalled();
    vi.mocked(invoke).mockImplementation((command) =>
      command === 'shared_trash_refusal' ? Promise.resolve({ refusal, photos: 1 }) : Promise.resolve(undefined)
    );

    // With more photos in the move, the dialog is about the whole move
    // (HLT2): its title and button name the move, not one name.
    vi.mocked(invoke).mockImplementation((command) =>
      command === 'shared_trash_refusal' ? Promise.resolve({ refusal, photos: 3 }) : Promise.resolve(undefined)
    );
    await hook().executeDelete(['/lib/A.CR2', '/lib/C.CR2', '/lib/D.CR2']);
    let batch = useUIStore.getState().confirmModalState;
    expect(batch.title).toBe('Move 3 Photos to the Trash?');
    expect(batch.confirmText).toBe('Move to Trash');
    expect(batch.message).toContain('“A.CR2” and “B.CR2” are two names of one file');
    expect(batch.message).toContain('The other 2 photos go to the Trash as well');
    await batch.onConfirm?.();
    expect(trashCalls().at(-1)).toEqual([
      'delete_files_from_disk',
      { paths: ['/lib/A.CR2', '/lib/C.CR2', '/lib/D.CR2'], onlyTheseNames: true }
    ]);

    // One selected photo with its associated JPEG is a move of two photos:
    // the batch wording, from the planned set, not the selection.
    vi.mocked(invoke).mockImplementation((command) =>
      command === 'shared_trash_refusal' ? Promise.resolve({ refusal, photos: 2 }) : Promise.resolve(undefined)
    );
    await hook().executeDelete(['/lib/A.CR2'], { includeAssociated: true });
    expect(
      vi
        .mocked(invoke)
        .mock.calls.filter((call) => call[0] === 'shared_trash_refusal')
        .at(-1)?.[1]
    ).toEqual({
      paths: ['/lib/A.CR2'],
      includeAssociated: true
    });
    batch = useUIStore.getState().confirmModalState;
    expect(batch.title).toBe('Move 2 Photos to the Trash?');
    expect(batch.confirmText).toBe('Move to Trash');
    expect(batch.message).toContain('The other photo goes to the Trash as well');
    await batch.onConfirm?.();
    expect(
      vi
        .mocked(invoke)
        .mock.calls.filter((call) => call[0] === 'delete_files_with_associated')
        .at(-1)
    ).toEqual(['delete_files_with_associated', { paths: ['/lib/A.CR2'], onlyTheseNames: true }]);
    vi.mocked(invoke).mockImplementation((command) =>
      command === 'shared_trash_refusal' ? Promise.resolve({ refusal, photos: 1 }) : Promise.resolve(undefined)
    );

    // A name whose drive has no Trash Rawtonic can use (Linux, G40): said
    // plainly, nothing moved.
    vi.mocked(toast.error).mockClear();
    const noTrash =
      'Nothing was changed: Cannot move /lib/A.CR2 to the Trash: /lib/A.CR2 has no usable Trash on its drive; ' +
      'Rawtonic does not copy it to the Trash of another drive (a copy splits hard links and cannot be undone)';
    vi.mocked(invoke).mockImplementation((command) =>
      command === 'delete_files_from_disk' ? Promise.reject(noTrash) : Promise.resolve(undefined)
    );
    // After "Move Only This Name" (also when no other name is involved).
    await hook().executeDelete(['/lib/A.CR2'], { includeAssociated: false, onlyTheseNames: true });
    expect(vi.mocked(toast.error).mock.calls.at(-1)?.[0]).toBe(
      '“A.CR2” cannot go to the Trash: its drive has no Trash that Rawtonic can use, and Rawtonic does not copy ' +
        'files into the Trash of another drive (a copy would split hard links and could not be undone). Nothing was moved.'
    );
    expect(noTrashOnDrive({ code: 'internal', message: noTrash })).toBe('A.CR2');
    // An incomplete rollback keeps the journal's warning, not "Nothing was moved".
    const partial = noTrash.replace('Nothing was changed', 'Not everything was put back');
    vi.mocked(invoke).mockImplementation((command) =>
      command === 'delete_files_from_disk' ? Promise.reject(partial) : Promise.resolve(undefined)
    );
    await hook().executeDelete(['/lib/A.CR2'], { includeAssociated: false, onlyTheseNames: true });
    expect(vi.mocked(toast.error).mock.calls.at(-1)?.[0]).toContain('Not everything was put back');
    expect(vi.mocked(toast.error).mock.calls.at(-1)?.[0]).not.toContain('Nothing was moved');
    expect(
      noTrashOnDrive(
        '/job/Trash/Capture: Nothing was changed: x: /job/Trash/Capture has no usable Trash on its drive; y'
      )
    ).toBe('Capture');
    expect(noTrashOnDrive('disk full')).toBeNull();

    // Any other failure stays an error.
    vi.mocked(invoke).mockImplementation((command) =>
      command === 'delete_files_from_disk'
        ? Promise.reject('disk full')
        : Promise.resolve(command === 'shared_trash_refusal' ? null : undefined)
    );
    await hook().executeDelete(['/lib/A.CR2']);
    expect(vi.mocked(toast.error).mock.calls.at(-1)?.[0]).toContain('disk full');
    expect(sharedFileRefusal({ code: 'internal', message: refusal })).toEqual({ name: 'A.CR2', other: 'B.CR2' });
    expect(sharedFileRefusal('/a/IMG.CR2 shares its file with /b/IMG.CR2; nothing was trashed')).toEqual({
      name: 'a/IMG.CR2',
      other: 'b/IMG.CR2'
    });
    expect(
      sharedFileRefusal('/Job A/Capture/IMG.CR2 shares its file with /Job B/Capture/IMG.CR2; nothing was trashed')
    ).toEqual({ name: 'Job A/Capture/IMG.CR2', other: 'Job B/Capture/IMG.CR2' });
    expect(sharedFileRefusal('Could not delete it')).toBeNull();
  });

  it('a drive that cannot take a free name says so instead of risking a file (G40/HLT3)', async () => {
    useLibraryStore.setState({ sessionDirectory: '/job' });
    const unsafe =
      'Nothing was changed: Cannot move /lib/A.CR2 to the Trash: /lib/A.CR2 cannot be moved to the Trash: ' +
      "this drive's file system cannot move a file into the Trash without the risk of replacing another " +
      'file that is already there, and Rawtonic never replaces one';
    vi.mocked(invoke).mockImplementation((command) =>
      command === 'delete_files_from_disk' ? Promise.reject(unsafe) : Promise.resolve(undefined)
    );
    await hook().executeDelete(['/lib/A.CR2'], { includeAssociated: false, onlyTheseNames: true });
    expect(vi.mocked(toast.error).mock.calls.at(-1)?.[0]).toBe(
      '“A.CR2” cannot go to the Trash: this drive’s file system cannot move a file into the Trash safely, ' +
        'and Rawtonic never replaces a file that is already there. Nothing was moved.'
    );
    expect(noSafeTrashMove({ code: 'internal', message: unsafe })).toBe('A.CR2');
    expect(
      noSafeTrashMove('/job/Trash/Capture: Nothing was changed: x: /job/Trash/Capture cannot be moved to the Trash')
    ).toBe('Capture');
    expect(noSafeTrashMove('disk full')).toBeNull();
    expect(trashRefusal(unsafe)).toEqual({ key: 'noSafeTrashMove', name: 'A.CR2' });
    expect(trashRefusal('/lib/A.CR2 has no usable Trash on its drive')).toEqual({
      key: 'noTrashOnDrive',
      name: 'A.CR2'
    });
    expect(trashRefusal('disk full')).toBeNull();
  });

  it('a failed save of another photo does not hold the operation up', async () => {
    failSaves();
    debouncedSave('/q/B.RAF', { ...INITIAL_ADJUSTMENTS, exposure: 1 });
    await hook().executeDelete(['/r/C.RAF']);
    expect(calls()).toContain('delete_files_from_disk');
  });

  describe('the photo shown in the Library loupe (UXR4M-20 / UX4-03)', () => {
    const list = ['/p/A.RAF', '/p/B.RAF', '/p/C.RAF'].map((path) => ({ path }) as ImageFile);
    const open = (path: string, view: Partial<ReturnType<typeof useUIStore.getState>>) => {
      useUIStore.setState({ activeView: 'library', libraryLoupe: false, isFullScreen: false, ...view });
      useEditorStore.setState({ selectedImage: { path, isReady: true } as never });
      useLibraryStore.setState({ libraryActivePath: path, multiSelectedPaths: [path] });
    };
    const run = (select: (path: string, openInEditor?: boolean) => void) =>
      renderHook(() =>
        useFileOperations(
          vi.fn(() => Promise.resolve()),
          vi.fn(() => Promise.resolve()),
          select,
          vi.fn(),
          list
        )
      ).result.current;

    it('Trash keeps the loupe open on the next photo', async () => {
      open('/p/B.RAF', { libraryLoupe: true });
      const select = vi.fn<(path: string, openInEditor?: boolean) => void>();
      await run(select).executeDelete(['/p/B.RAF']);
      expect(select).toHaveBeenCalledWith('/p/C.RAF', false);
      expect(useEditorStore.getState().selectedImage?.path).toBe('/p/B.RAF');
      expect(useLibraryStore.getState().libraryActivePath).toBe('/p/C.RAF');
    });

    it('at the end of the list it goes to the previous photo, also in full screen', async () => {
      open('/p/C.RAF', { isFullScreen: true });
      const select = vi.fn<(path: string, openInEditor?: boolean) => void>();
      await run(select).executeDelete(['/p/C.RAF']);
      expect(select).toHaveBeenCalledWith('/p/B.RAF', false);
    });

    it('the grid still closes the photo and selects the next tile', async () => {
      open('/p/B.RAF', {});
      const select = vi.fn<(path: string, openInEditor?: boolean) => void>();
      await run(select).executeDelete(['/p/B.RAF']);
      expect(select).not.toHaveBeenCalled();
      expect(useEditorStore.getState().selectedImage).toBeNull();
      expect(useLibraryStore.getState().libraryActivePath).toBe('/p/C.RAF');
    });

    it('moving an open virtual copy moves its photo too: the next photo is another file', async () => {
      // Review round 1: [X, A, A?vc] with A?vc open; the move takes A.RAF and
      // its copies, so A.RAF is no photo to go on to.
      const withCopy = ['/p/X.RAF', '/p/A.RAF', '/p/A.RAF?vc=abc123'].map((path) => ({ path }) as ImageFile);
      open('/p/A.RAF?vc=abc123', { libraryLoupe: true });
      vi.mocked(invoke).mockImplementation((command) =>
        Promise.resolve(
          command === Invokes.PlanMoveFiles
            ? { crossVolume: false }
            : command === Invokes.MoveFiles
              ? summary({ kind: 'move', items: 1, moves: [{ from: '/p/A.RAF', to: '/p/Selects/A.RAF' }] })
              : undefined
        )
      );
      const select = vi.fn<(path: string, openInEditor?: boolean) => void>();
      await renderHook(() =>
        useFileOperations(
          vi.fn(() => Promise.resolve()),
          vi.fn(() => Promise.resolve()),
          select,
          vi.fn(),
          withCopy
        )
      ).result.current.handleMoveToFolder(['/p/A.RAF?vc=abc123'], '/p/Selects');
      await waitFor(() => expect(select).toHaveBeenCalledWith('/p/X.RAF', false));
      expect(select).not.toHaveBeenCalledWith('/p/A.RAF', expect.anything());
    });

    it('trashing an open virtual copy removes only that copy: its photo comes next', async () => {
      const withCopy = ['/p/A.RAF', '/p/A.RAF?vc=abc123'].map((path) => ({ path }) as ImageFile);
      open('/p/A.RAF?vc=abc123', { libraryLoupe: true });
      const select = vi.fn<(path: string, openInEditor?: boolean) => void>();
      await renderHook(() =>
        useFileOperations(
          vi.fn(() => Promise.resolve()),
          vi.fn(() => Promise.resolve()),
          select,
          vi.fn(),
          withCopy
        )
      ).result.current.executeDelete(['/p/A.RAF?vc=abc123']);
      expect(select).toHaveBeenCalledWith('/p/A.RAF', false);
    });

    it('Move (to Selects) from the loupe goes on to the next photo too', async () => {
      open('/p/A.RAF', { libraryLoupe: true });
      vi.mocked(invoke).mockImplementation((command) =>
        Promise.resolve(
          command === Invokes.PlanMoveFiles
            ? { crossVolume: false }
            : command === Invokes.MoveFiles
              ? summary({ kind: 'move', items: 1, moves: [{ from: '/p/A.RAF', to: '/p/Selects/A.RAF' }] })
              : undefined
        )
      );
      const select = vi.fn<(path: string, openInEditor?: boolean) => void>();
      await run(select).handleMoveToFolder(['/p/A.RAF'], '/p/Selects');
      await waitFor(() => expect(select).toHaveBeenCalledWith('/p/B.RAF', false));
      expect(useLibraryStore.getState().libraryActivePath).toBe('/p/B.RAF');
    });
  });

  it('saves a pending edit before a folder moves', async () => {
    debouncedSave('/p/A.RAF', { ...INITIAL_ADJUSTMENTS, exposure: 1 });
    hook().handleTrashFolder('/p');
    await useUIStore.getState().confirmModalState.onConfirm?.();
    expect(calls().indexOf(Invokes.SaveMetadataAndUpdateThumbnail)).toBeGreaterThanOrEqual(0);
    expect(calls().indexOf(Invokes.SaveMetadataAndUpdateThumbnail)).toBeLessThan(calls().indexOf(Invokes.DeleteFolder));
  });

  it('leaves a trashed Windows folder shown below it too', async () => {
    useLibraryStore.setState({ currentFolderPath: 'C:\\job\\Day 1\\Picks' });
    hook().handleTrashFolder('C:\\job\\Day 1');
    await useUIStore.getState().confirmModalState.onConfirm?.();
    expect(useLibraryStore.getState().currentFolderPath).toBeNull();
  });
});

describe('moving photos to another drive', () => {
  const plan = (part: Partial<MovePlan>): MovePlan => ({
    crossVolume: true,
    photos: 2,
    files: 5,
    bytes: 123_400_000,
    drive: 'Archive SSD',
    freeBytes: 1_900_000_000_000,
    sourceDrives: ['Macintosh HD'],
    refusal: null,
    ...part
  });
  const moved = summary({
    kind: 'move',
    label: 'Move 2 photos to 2026',
    newPaths: ['/Volumes/Archive SSD/2026/A.RAF']
  });
  const hook = () => renderHook(() => useFileOperations(vi.fn(), vi.fn(), vi.fn(), vi.fn(), []));

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(undefined);
    vi.mocked(toast.error).mockClear();
    vi.mocked(toast.warn).mockClear();
    useUIStore.setState({ confirmModalState: { isOpen: false } });
  });

  it('formats sizes as file browsers do', () => {
    expect(formatBytes(512)).toBe('512 bytes');
    expect(formatBytes(123_400_000)).toBe('123.4 MB');
    expect(formatBytes(1_900_000_000_000)).toBe('1.9 TB');
  });

  it('asks first, naming the drive, the bytes to copy, the free space and where the originals go', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(plan({})).mockResolvedValueOnce(moved);
    const { result } = hook();
    await result.current.handleMoveToFolder(['/Users/a/A.RAF', '/Users/a/B.RAF'], '/Volumes/Archive SSD/2026');
    expect(vi.mocked(invoke)).toHaveBeenCalledTimes(1);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith(Invokes.PlanMoveFiles, {
      sourcePaths: ['/Users/a/A.RAF', '/Users/a/B.RAF'],
      destinationFolder: '/Volumes/Archive SSD/2026'
    });
    const asked = useUIStore.getState().confirmModalState;
    expect(asked.title).toBe('Move to Archive SSD?');
    expect(asked.message).toBe(describeCrossVolumeMove(plan({})));
    expect(asked.message).toContain('5 files, 123.4 MB');
    expect(asked.message).toContain('which has 1.9 TB free');
    expect(asked.message).toContain('the Trash of Macintosh HD');
    asked.onConfirm?.();
    await waitFor(() =>
      expect(vi.mocked(invoke)).toHaveBeenCalledWith(Invokes.MoveFiles, {
        sourcePaths: ['/Users/a/A.RAF', '/Users/a/B.RAF'],
        destinationFolder: '/Volumes/Archive SSD/2026'
      })
    );
  });

  it('says why a move cannot go to that drive and moves nothing', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(plan({ refusal: 'Archive SSD is a network drive' }));
    const { result } = hook();
    await result.current.handleMoveToFolder(['/Users/a/A.RAF'], '/Volumes/Archive SSD');
    expect(toast.error).toHaveBeenCalledWith('Could not move: Archive SSD is a network drive');
    expect(useUIStore.getState().confirmModalState.isOpen).toBe(false);
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith(Invokes.MoveFiles, expect.anything());
  });

  it('moves on one drive without asking, and tells about originals a move kept', async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce(plan({ crossVolume: false }))
      .mockResolvedValueOnce({ ...moved, note: '/Users/a/A.xmp changed while it was moved and was kept' });
    const { result } = hook();
    await result.current.handleMoveToFolder(['/Users/a/A.RAF'], '/Users/a/Selects');
    expect(useUIStore.getState().confirmModalState.isOpen).toBe(false);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith(Invokes.MoveFiles, expect.anything());
    expect(toast.warn).toHaveBeenCalledWith('/Users/a/A.xmp changed while it was moved and was kept', {
      autoClose: false
    });
  });
});

describe('moving photos or a folder out of their session', () => {
  const offer = (part: Partial<SessionMoveOffer>): SessionMoveOffer => ({
    session: '/Users/a/Jobs/S7Job',
    name: 'S7Job',
    destination: '/Volumes/Archive SSD/2026',
    crossVolume: false,
    bytes: 0,
    drive: '',
    freeBytes: 0,
    refusal: null,
    ...part
  });
  const offered = (part: Partial<SessionMoveOffer>) => ({ crossVolume: false, sessionMove: offer(part) });
  const hook = () => renderHook(() => useFileOperations(vi.fn(), vi.fn(), vi.fn(), vi.fn(), []));

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(undefined);
    vi.mocked(toast.error).mockClear();
    vi.mocked(toast.success).mockClear();
    useSettingsStore.setState({ osPlatform: 'macos' });
    useUIStore.setState({ activeView: 'library', confirmModalState: { isOpen: false } });
  });

  it('offers the whole session instead, saying why in one sentence, and moves nothing until asked', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(offered({}));
    const { result } = hook();
    await result.current.handleMoveToFolder(['/Users/a/Jobs/S7Job/Capture/A.RAF'], '/Volumes/Archive SSD/2026');
    const asked = useUIStore.getState().confirmModalState;
    expect(asked.isOpen).toBe(true);
    expect(asked.title).toBe('Move the Whole Session “S7Job”?');
    expect(asked.message).toBe(
      'Photos stay inside their session “S7Job”, so it remains one self-contained folder that moves as a whole; ' +
        'the whole session can go into “2026” instead. It moves on its drive in one step; Undo moves it back.'
    );
    expect(asked.confirmText).toBe('Move the Whole Session to “2026”');
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith(Invokes.MoveFiles, expect.anything());
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith(Invokes.MoveSession, expect.anything());

    vi.mocked(invoke).mockImplementation(async (command) =>
      command === Invokes.MoveSession
        ? summary({ kind: 'moveSession', label: 'Move session S7Job to 2026', items: 1 })
        : undefined
    );
    asked.onConfirm?.();
    await waitFor(() =>
      expect(vi.mocked(invoke)).toHaveBeenCalledWith(Invokes.MoveSession, {
        session: '/Users/a/Jobs/S7Job',
        destination: '/Volumes/Archive SSD/2026'
      })
    );
    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith('Moved the session “S7Job” to “2026”. ⌘Z undoes it.')
    );
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith(Invokes.MoveFiles, expect.anything());
  });

  it('names the other drive, the bytes and the free space when the session is copied', () => {
    expect(
      describeSessionMove(
        offer({ crossVolume: true, bytes: 123_400_000, drive: 'Archive SSD', freeBytes: 1_900_000_000_000 })
      )
    ).toContain(
      'It is copied to Archive SSD (123.4 MB, 1.9 TB free there) and checked byte for byte; ' +
        'only then does the original session folder go to the Trash.'
    );
  });

  it('says why the whole session cannot go there either, and moves nothing', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(
      offered({ refusal: '/Volumes/Archive SSD/2026 already holds something named S7Job; nothing was moved.' })
    );
    const { result } = hook();
    await result.current.handleMoveToFolder(['/Users/a/Jobs/S7Job/Capture/A.RAF'], '/Volumes/Archive SSD/2026');
    expect(toast.error).toHaveBeenCalledWith(
      'Photos stay inside their session “S7Job”, and the whole session cannot go there: ' +
        '/Volumes/Archive SSD/2026 already holds something named S7Job; nothing was moved.'
    );
    expect(useUIStore.getState().confirmModalState.isOpen).toBe(false);
    expect(vi.mocked(invoke)).toHaveBeenCalledTimes(1);
  });

  it('shows the new partner XMP name with the copy error', async () => {
    const { result } = hook();
    useProcessStore.setState({ copiedFilePaths: ['/src/A.NEF', '/src/B.NEF'] });
    vi.mocked(invoke).mockRejectedValueOnce({
      message: 'B.NEF missing',
      renamed: [['/dest/A.xmp', '/dest/A.JPG.xmp']]
    });
    await result.current.handlePasteFiles('copy', '/dest');
    expect(toast.error).toHaveBeenCalledWith(expect.stringMatching(/B.NEF missing[\s\S]*A.xmp.*A.JPG.xmp/));
  });

  it('offers the same for a folder of the session and for a cut and paste', async () => {
    vi.mocked(invoke).mockResolvedValue(offered({}));
    const { result } = hook();
    await result.current.handleMoveFolder('/Users/a/Jobs/S7Job/Capture', '/Volumes/Archive SSD/2026');
    expect(vi.mocked(invoke)).toHaveBeenCalledWith(Invokes.PlanMoveFolder, {
      path: '/Users/a/Jobs/S7Job/Capture',
      destinationFolder: '/Volumes/Archive SSD/2026'
    });
    expect(useUIStore.getState().confirmModalState.title).toBe('Move the Whole Session “S7Job”?');
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith(Invokes.MoveFolder, expect.anything());

    useUIStore.setState({ confirmModalState: { isOpen: false } });
    useProcessStore.setState({ copiedFilePaths: ['/Users/a/Jobs/S7Job/Capture/A.RAF'] });
    await result.current.handlePasteFiles('move', '/Volumes/Archive SSD/2026');
    expect(useUIStore.getState().confirmModalState.title).toBe('Move the Whole Session “S7Job”?');
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith(Invokes.MoveFiles, expect.anything());
  });

  it('asks to finish or cancel the session’s exports first, with the export queue one click away', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(offered({ exportsPending: true }));
    const opened = vi.fn();
    window.addEventListener(OPEN_EXPORT_QUEUE, opened);
    try {
      const { result } = hook();
      await result.current.handleMoveToFolder(['/Users/a/Jobs/S7Job/Capture/A.RAF'], '/Volumes/Archive SSD/2026');
      const asked = useUIStore.getState().confirmModalState;
      expect(asked.message).toBe(
        'Finish or cancel the exports of the session “S7Job” first: they read its photos, which the move would take away. Nothing was moved.'
      );
      expect(asked.confirmText).toBe('Open Export Queue');
      asked.onConfirm?.();
      expect(opened).toHaveBeenCalledOnce();
      expect(vi.mocked(invoke)).not.toHaveBeenCalledWith(Invokes.MoveSession, expect.anything());
    } finally {
      window.removeEventListener(OPEN_EXPORT_QUEUE, opened);
    }
  });

  it('asks the same when an export of the session was queued after the offer', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(offered({}));
    const { result } = hook();
    await result.current.handleMoveToFolder(['/Users/a/Jobs/S7Job/Capture/A.RAF'], '/Volumes/Archive SSD/2026');
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === Invokes.MoveSession)
        throw {
          code: 'exports_pending',
          message: 'Finish or cancel the exports of this session first; nothing was moved.'
        };
      return undefined;
    });
    useUIStore.getState().confirmModalState.onConfirm?.();
    await waitFor(() => expect(useUIStore.getState().confirmModalState.confirmText).toBe('Open Export Queue'));
    expect(toast.error).not.toHaveBeenCalled();
  });

  it('tells when the session could not be moved', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(offered({}));
    const { result } = hook();
    await result.current.handleMoveToFolder(['/Users/a/Jobs/S7Job/Capture/A.RAF'], '/Volumes/Archive SSD/2026');
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === Invokes.MoveSession)
        throw { code: 'internal', message: 'The session S7Job is open in another program' };
      return undefined;
    });
    useUIStore.getState().confirmModalState.onConfirm?.();
    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith(
        'Could not move the session “S7Job”: The session S7Job is open in another program'
      )
    );
  });
});

describe('copies a stopped or failed move left on the other drive', () => {
  const kept: KeptCopies = {
    operationId: 'op-1',
    copies: [
      { path: '/Volumes/CARD/2026/A.RAF', source: '/Users/a/A.RAF', complete: false },
      { path: '/Volumes/CARD/2026/A.xmp', source: '/Users/a/A.xmp', complete: true }
    ]
  };
  const shown = () => {
    const [element, options] = vi.mocked(toast.warn).mock.calls.at(-1)!;
    render(element as ReactElement);
    return options;
  };

  beforeEach(() => {
    cleanup();
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(undefined);
    vi.mocked(toast.warn).mockClear();
    vi.mocked(toast.error).mockClear();
    vi.mocked(toast.success).mockClear();
    useSettingsStore.setState({ osPlatform: 'macos' });
    useUIStore.setState({ activeView: 'library' });
  });

  it('names each copy, marks one that may be incomplete, and stays until closed', () => {
    showKeptCopies(kept, vi.fn());
    expect(shown()).toEqual({ autoClose: false, closeOnClick: false });
    expect(screen.getByText(/2 copies stay on the other drive; their originals were not touched/)).toBeTruthy();
    expect(screen.getByText('A.RAF (maybe incomplete)')).toBeTruthy();
    expect(screen.getByText('A.xmp')).toBeTruthy();
    expect(screen.getAllByText('Show in Finder')).toHaveLength(2);
  });

  it('shows a copy in the Finder', () => {
    showKeptCopies(kept, vi.fn());
    shown();
    fireEvent.click(screen.getAllByText('Show in Finder')[0]);
    expect(invoke).toHaveBeenCalledWith(Invokes.ShowInFinder, { path: '/Volumes/CARD/2026/A.RAF' });
  });

  it('moves exactly that copy of that operation to the Trash', async () => {
    const onTrashed = vi.fn();
    showKeptCopies(kept, onTrashed);
    shown();
    fireEvent.click(screen.getAllByText('Move to Trash')[1]);
    await waitFor(() => expect(onTrashed).toHaveBeenCalled());
    expect(invoke).toHaveBeenCalledWith(Invokes.TrashKeptCopy, {
      operationId: 'op-1',
      path: '/Volumes/CARD/2026/A.xmp'
    });
    expect(toast.success).toHaveBeenCalledWith(
      'A.xmp is in the Trash of its drive; drag it out of the Trash to get it back.'
    );
  });

  it('says why a copy could not go to the Trash', async () => {
    vi.mocked(invoke).mockRejectedValueOnce('it is no longer the copy the move left');
    const onTrashed = vi.fn();
    showKeptCopies(kept, onTrashed);
    shown();
    fireEvent.click(screen.getAllByText('Move to Trash')[0]);
    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith(
        'Could not move A.RAF to the Trash: it is no longer the copy the move left'
      )
    );
    expect(onTrashed).not.toHaveBeenCalled();
  });

  it('the Library listens for them and reads the folder again after one went', async () => {
    vi.mocked(listen).mockClear();
    const refresh = vi.fn(() => Promise.resolve());
    renderHook(() =>
      useFileOperations(
        refresh,
        vi.fn(() => Promise.resolve()),
        vi.fn(),
        vi.fn(),
        []
      )
    );
    const call = vi.mocked(listen).mock.calls.find(([event]) => event === 'file-operation-kept-copies');
    expect(call).toBeTruthy();
    const handler = call![1] as (event: { payload: KeptCopies }) => void;
    handler({ payload: kept });
    shown();
    fireEvent.click(screen.getAllByText('Move to Trash')[0]);
    await waitFor(() => expect(refresh).toHaveBeenCalled());
  });
});

describe('moving a folder', () => {
  const plan = (part: Partial<MovePlan>): MovePlan => ({
    crossVolume: true,
    photos: 3,
    files: 9,
    bytes: 98_700_000,
    drive: 'Archive SSD',
    freeBytes: 1_900_000_000_000,
    sourceDrives: ['Macintosh HD'],
    refusal: null,
    ...part
  });
  const moved = summary({
    kind: 'moveFolder',
    label: 'Move folder Day 1 to 2026',
    moves: [{ from: '/Users/a/Day 1', to: '/Volumes/Archive SSD/2026/Day 1' }]
  });
  const hook = () => renderHook(() => useFileOperations(vi.fn(), vi.fn(), vi.fn(), vi.fn(), []));

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(undefined);
    vi.mocked(open).mockReset();
    vi.mocked(toast.error).mockClear();
    useUIStore.setState({ confirmModalState: { isOpen: false } });
    useLibraryStore.setState({ currentFolderPath: '/Users/a/Day 1/Picks' });
  });

  it('asks where to, then asks before copying it to another drive, naming what it holds', async () => {
    vi.mocked(open).mockResolvedValueOnce('/Volumes/Archive SSD/2026');
    vi.mocked(invoke).mockResolvedValueOnce(plan({})).mockResolvedValueOnce(moved);
    const { result } = hook();
    await result.current.handleMoveFolder('/Users/a/Day 1');
    expect(vi.mocked(open)).toHaveBeenCalledWith(
      expect.objectContaining({ directory: true, title: 'Move “Day 1” to' })
    );
    expect(vi.mocked(invoke)).toHaveBeenCalledWith(Invokes.PlanMoveFolder, {
      path: '/Users/a/Day 1',
      destinationFolder: '/Volumes/Archive SSD/2026'
    });
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith(Invokes.MoveFolder, expect.anything());
    const asked = useUIStore.getState().confirmModalState;
    expect(asked.title).toBe('Move to Archive SSD?');
    expect(asked.message).toBe(describeCrossVolumeFolderMove(plan({}), 'Day 1'));
    expect(asked.message).toContain('The folder “Day 1” with everything in it (3 photos, 9 files, 98.7 MB)');
    expect(asked.message).toContain('the Trash of Macintosh HD');
    asked.onConfirm?.();
    await waitFor(() =>
      expect(vi.mocked(invoke)).toHaveBeenCalledWith(Invokes.MoveFolder, {
        path: '/Users/a/Day 1',
        destinationFolder: '/Volumes/Archive SSD/2026'
      })
    );
    // The shown folder follows it.
    await waitFor(() =>
      expect(useLibraryStore.getState().currentFolderPath).toBe('/Volumes/Archive SSD/2026/Day 1/Picks')
    );
  });

  it('moves on one drive without asking, and nothing when no folder was picked', async () => {
    const { result } = hook();
    await result.current.handleMoveFolder('/Users/a/Day 1');
    expect(vi.mocked(invoke)).not.toHaveBeenCalled();
    vi.mocked(invoke)
      .mockResolvedValueOnce(plan({ crossVolume: false }))
      .mockResolvedValueOnce(moved);
    await result.current.handleMoveFolder('/Users/a/Day 1', '/Users/a/2026');
    expect(useUIStore.getState().confirmModalState.isOpen).toBe(false);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith(Invokes.MoveFolder, {
      path: '/Users/a/Day 1',
      destinationFolder: '/Users/a/2026'
    });
  });

  it('follows a moved Windows folder when the receipt omits its new path', async () => {
    useLibraryStore.setState({ currentFolderPath: 'C:\\job\\Day 1\\Picks' });
    vi.mocked(invoke)
      .mockResolvedValueOnce(plan({ crossVolume: false }))
      .mockResolvedValueOnce(summary({ kind: 'moveFolder' }));
    await hook().result.current.handleMoveFolder('C:\\job\\Day 1', 'C:\\archive\\');
    expect(useLibraryStore.getState().currentFolderPath).toBe('C:\\archive\\Day 1\\Picks');
  });

  it('says why a folder cannot go to that drive and moves nothing', async () => {
    vi.mocked(invoke).mockResolvedValueOnce(plan({ refusal: '/Users/a/Day 1/x is a link or special file' }));
    const { result } = hook();
    await result.current.handleMoveFolder('/Users/a/Day 1', '/Volumes/Archive SSD');
    expect(toast.error).toHaveBeenCalledWith('Could not move the folder: /Users/a/Day 1/x is a link or special file');
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith(Invokes.MoveFolder, expect.anything());
  });
});
it.each(['library', 'editor'] as const)('%s Cmd+Z and Shift+Cmd+Z order a rating and Move to Selects', async (view) => {
  vi.mocked(invoke).mockClear();
  useCatalogUndoStore.setState(useCatalogUndoStore.getInitialState());
  useUIStore.setState({ activeView: view });
  useSettingsStore.setState({ osPlatform: 'macos' });
  const photo = '/job/Capture/a.nef';
  const nextPath = '/job/Capture/b.nef';
  const openPhoto = (path: string): SelectedImage => ({
    path,
    isReady: true,
    isRaw: true,
    width: 100,
    height: 100,
    thumbnailUrl: '',
    exif: null
  });
  const movedPath = '/job/Selects/a.nef';
  useEditorStore.setState({ selectedImage: view === 'editor' ? openPhoto(photo) : null });
  const moved = summary({
    id: 'move-after-rating',
    kind: 'move',
    items: 1,
    moves: [{ from: photo, to: movedPath }]
  });
  const order: string[] = [];
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command === Invokes.PlanMoveFiles) return { crossVolume: false };
    if (command === Invokes.MoveFiles) return moved;
    if (command === Invokes.UndoFileOperation) {
      order.push('undo move');
      return { ...moved, moves: [{ from: movedPath, to: photo }] };
    }
    if (command === Invokes.RedoFileOperation) {
      order.push('redo move');
      return moved;
    }
    if (command === Invokes.RestoreCulling) {
      const { values } = args as { values: { path: string; value: { kind: 'rating'; value: number } }[] };
      expect(values[0].path).toBe(photo);
      order.push(values[0].value.value === 0 ? 'undo rating' : 'redo rating');
      return values.map(({ path, value }) => ({ path, before: value, after: value }));
    }
    return [];
  });
  const sortedImageList = [photo, nextPath].map((path) => ({ path }) as ImageFile);
  const handleImageSelect = vi.fn((path: string) => useEditorStore.setState({ selectedImage: openPhoto(path) }));
  const handleBackToLibrary = vi.fn();
  const { result } = renderHook(() => {
    const operations = useFileOperations(
      vi.fn(async () => {}),
      vi.fn(async () => {}),
      handleImageSelect,
      handleBackToLibrary,
      sortedImageList
    );
    useKeyboardShortcuts({
      ...operations,
      sortedImageList,
      handleImageSelect,
      handleBackToLibrary,
      handleDeleteSelected: vi.fn(),
      handleZoomChange: vi.fn()
    });
    return operations;
  });
  await catalogAction('rating', async () => [
    {
      path: photo,
      before: { kind: 'rating', value: 0 },
      after: { kind: 'rating', value: 4 }
    }
  ]);
  await result.current.handleMoveToFolder([photo], '/job/Selects');
  expect(useUIStore.getState().activeView).toBe(view);
  if (view === 'editor') expect(handleImageSelect).toHaveBeenCalledWith(nextPath, true);
  const pressUndoKey = async (expected: string[], shiftKey = false) => {
    fireEvent.keyDown(window, { code: 'KeyZ', key: 'z', metaKey: true, shiftKey });
    await waitFor(() => {
      expect(order).toEqual(expected);
      expect(useCatalogUndoStore.getState().busy).toBe(false);
    });
  };
  await pressUndoKey(['undo move']);
  await pressUndoKey(['undo move', 'undo rating']);
  await pressUndoKey(['undo move', 'undo rating', 'redo rating'], true);
  await pressUndoKey(['undo move', 'undo rating', 'redo rating', 'redo move'], true);
  cleanup();
});

it.each(['move', 'paste', 'trash', 'trash-associated'] as const)(
  'metadata waits for a companion affected by %s',
  async (operation) => {
    useCatalogUndoStore.setState(useCatalogUndoStore.getInitialState());
    useUIStore.setState({ activeView: 'library' });
    useEditorStore.setState({ selectedImage: null });
    useLibraryStore.setState({
      sessionDirectory: null,
      currentFolderPath: '/dest',
      imageList: [],
      libraryActivePath: null
    });
    useProcessStore.setState({ copiedFilePaths: ['/capture/a.nef'] });
    let finish!: (value: FileOperationSummary) => void;
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === Invokes.PlanMoveFiles) return { crossVolume: false };
      if (
        [Invokes.MoveFiles, Invokes.DeleteFilesFromDisk, Invokes.DeleteFilesWithAssociated].includes(command as Invokes)
      )
        return new Promise<FileOperationSummary>((resolve) => {
          finish = resolve;
        });
      return [];
    });
    const hook = renderHook(() =>
      useFileOperations(
        vi.fn(async () => {}),
        vi.fn(async () => {}),
        vi.fn(),
        vi.fn(),
        []
      )
    );
    const running =
      operation === 'move'
        ? hook.result.current.handleMoveToFolder(['/capture/a.nef'], '/dest')
        : operation === 'paste'
          ? hook.result.current.handlePasteFiles('move', '/dest')
          : hook.result.current.executeDelete(['/capture/a.nef'], {
              includeAssociated: operation === 'trash-associated'
            });
    await waitFor(() => expect(finish).toBeTypeOf('function'));
    let target: string | null = null;
    const rated = catalogAction(
      'rating',
      async ({ resolvePaths }) => {
        target = resolvePaths(['/capture/a.jpg'])[0];
        return [{ path: target, before: { kind: 'rating', value: 0 }, after: { kind: 'rating', value: 4 } }];
      },
      ['/capture/a.jpg']
    );
    try {
      await new Promise((resolve) => setTimeout(resolve, 20));
      expect(target).toBeNull();
    } finally {
      finish(
        summary({
          kind: 'move',
          moves: [
            { from: '/capture/a.nef', to: '/dest/a.nef' },
            { from: '/capture/a.jpg', to: '/dest/a.jpg' }
          ]
        })
      );
      await running;
      await rated;
      hook.unmount();
    }
    expect(target).toBe('/dest/a.jpg');
  }
);

it("says that Delete on a photo already in the library's Trash goes on to the computer's Trash (UXR4L-05)", () => {
  useUIStore.setState({ activeView: 'library', confirmModalState: { isOpen: false } });
  useLibraryStore.setState({
    sessionDirectory: '/job',
    multiSelectedPaths: ['/job/Trash/Photos/A.NEF'],
    imageList: []
  });
  const { result } = renderHook(() =>
    useFileOperations(
      vi.fn(() => Promise.resolve()),
      vi.fn(() => Promise.resolve()),
      vi.fn(),
      vi.fn(),
      []
    )
  );
  result.current.handleDeleteSelected();
  let modal = useUIStore.getState().confirmModalState;
  expect(modal.title).toBe("Move Out of the Library's Trash Folder?");
  expect(modal.message).toContain("already in the library's Trash folder");
  expect(modal.confirmText).toBe("Move to Computer's Trash");

  useLibraryStore.setState({ multiSelectedPaths: ['/job/Photos/B.NEF', '/job/Trash/Photos/A.NEF'] });
  result.current.handleDeleteSelected();
  modal = useUIStore.getState().confirmModalState;
  expect(modal.title).toBe('Move to Trash');
  expect(modal.message).toContain("Those already in the library's Trash folder go on to the computer's Trash.");

  // A folder of the same name outside the library's Trash: the usual text.
  useLibraryStore.setState({ multiSelectedPaths: ['/job/Photos/Trash/C.NEF'] });
  result.current.handleDeleteSelected();
  expect(useUIStore.getState().confirmModalState.title).toBe('Move to Trash');
  useLibraryStore.setState({ sessionDirectory: null, multiSelectedPaths: [] });
});

it('creates a folder below a Windows drive root using its native separator', async () => {
  useUIStore.setState({ folderActionTarget: 'C:\\' });
  const { result } = renderHook(() =>
    useFileOperations(
      vi.fn(async () => {}),
      vi.fn(async () => {}),
      vi.fn(),
      vi.fn(),
      []
    )
  );
  try {
    await result.current.handleCreateFolder('Capture');
    expect(invoke).toHaveBeenCalledWith(Invokes.CreateFolder, { path: 'C:\\Capture' });
  } finally {
    useUIStore.setState({ folderActionTarget: null });
  }
});

describe('Remove from Library (RFL1, G40)', () => {
  const list = ['/job/Capture/A.ARW', '/job/Capture/B.ARW', '/job/Capture/C.ARW'].map(
    (path) => ({ path }) as ImageFile
  );
  const trees = vi.fn(() => Promise.resolve());
  const hook = (refresh = vi.fn(() => Promise.resolve())) =>
    renderHook(() => useFileOperations(refresh, trees, vi.fn(), vi.fn(), list)).result.current;
  const removal = { steps: [{ library: '/job', removed: ['id-a'] }], notInLibrary: [], failed: [] };

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation((command) =>
      Promise.resolve(command === Invokes.LibraryRemovePhotos ? removal : undefined)
    );
    vi.mocked(toast.success).mockClear();
    vi.mocked(toast.info).mockClear();
    useCatalogUndoStore.setState({ past: [], future: [] });
    useEditorStore.setState({ selectedImage: null });
    useUIStore.setState({ activeView: 'library', confirmModalState: { isOpen: false } });
    useLibraryStore.setState({
      sessionDirectory: '/job',
      libraryActivePath: '/job/Capture/A.ARW',
      multiSelectedPaths: ['/job/Capture/A.ARW']
    });
  });

  it('asks, saying the files stay, then removes the selection, moves on and is one Undo step', async () => {
    const refresh = vi.fn(() => Promise.resolve());
    const ops = hook(refresh);
    ops.handleRemoveFromLibrary();
    const dialog = useUIStore.getState().confirmModalState;
    expect(dialog.title).toBe('Remove 1 Photo from the Library?');
    expect(dialog.confirmText).toBe('Remove from Library');
    expect(dialog.confirmVariant).toBe('primary');
    expect(dialog.message).toContain('The files stay where they are on disk, untouched');
    // Nothing changes before the answer.
    expect(invoke).not.toHaveBeenCalledWith(Invokes.LibraryRemovePhotos, expect.anything());

    dialog.onConfirm?.();
    await waitFor(() => expect(toast.success).toHaveBeenCalled());
    expect(invoke).toHaveBeenCalledWith(Invokes.LibraryRemovePhotos, { paths: ['/job/Capture/A.ARW'] });
    expect(vi.mocked(toast.success).mock.calls[0][0]).toContain('Removed 1 photo from the library');
    expect(refresh).toHaveBeenCalled();
    // The next photo is selected.
    expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/job/Capture/B.ARW']);
    const step = useCatalogUndoStore.getState().past.at(-1);
    expect(step?.action).toBe('libraryRemoval');

    // Undo puts it back, Redo removes it again: the same records; the
    // Folders panel's counts follow.
    trees.mockClear();
    await appUndo();
    expect(trees).toHaveBeenCalled();
    expect(invoke).toHaveBeenCalledWith(Invokes.LibrarySetRemoved, { library: '/job', ids: ['id-a'], removed: false });
    expect(useCatalogUndoStore.getState().future).toContain(step);
    await appRedo();
    expect(invoke).toHaveBeenCalledWith(Invokes.LibrarySetRemoved, { library: '/job', ids: ['id-a'], removed: true });
    expect(useCatalogUndoStore.getState().past).toContain(step);
  });

  it('Redo in Develop leaves the photo it removes again, as the removal did', async () => {
    const select = vi.fn();
    const ops = renderHook(() =>
      useFileOperations(
        vi.fn(() => Promise.resolve()),
        vi.fn(() => Promise.resolve()),
        select,
        vi.fn(),
        list
      )
    ).result.current;
    ops.handleRemoveFromLibrary(['/job/Capture/B.ARW']);
    useUIStore.getState().confirmModalState.onConfirm?.();
    await waitFor(() => expect(useCatalogUndoStore.getState().past.at(-1)?.action).toBe('libraryRemoval'));
    await appUndo();
    // Back in Develop on the restored photo, then Redo.
    useUIStore.setState({ activeView: 'editor' });
    useEditorStore.setState({ selectedImage: { path: '/job/Capture/B.ARW' } as SelectedImage });
    select.mockClear();
    await appRedo();
    expect(select).toHaveBeenCalledWith('/job/Capture/C.ARW');
  });

  it('leaves virtual copies to Move to Trash and says so when only copies are selected', async () => {
    const ops = hook();
    ops.handleRemoveFromLibrary(['/job/Capture/A.ARW?vc=1']);
    expect(useUIStore.getState().confirmModalState.isOpen).toBe(false);
    expect(toast.info).toHaveBeenCalledWith(expect.stringContaining('Move to Trash'));

    ops.handleRemoveFromLibrary(['/job/Capture/A.ARW?vc=1', '/job/Capture/C.ARW']);
    useUIStore.getState().confirmModalState.onConfirm?.();
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(Invokes.LibraryRemovePhotos, { paths: ['/job/Capture/C.ARW'] })
    );
  });

  it('offers Remove from Library in the hard-link trash dialog as the way that keeps every file (HLT1)', async () => {
    const refusal = '/job/Capture/A.ARW shares its file with /job/Selects/A.ARW; nothing was trashed';
    vi.mocked(invoke).mockImplementation((command) =>
      Promise.resolve(
        command === 'shared_trash_refusal'
          ? { refusal, photos: 1 }
          : command === Invokes.LibraryRemovePhotos
            ? removal
            : undefined
      )
    );
    await hook().executeDelete(['/job/Capture/A.ARW']);
    const dialog = useUIStore.getState().confirmModalState;
    expect(dialog.title).toBe('Move Only This Name to the Trash?');
    expect(dialog.secondaryText).toBe('Remove This Name from the Library');
    expect(dialog.message).toContain('Or remove it from the library instead');
    dialog.onSecondary?.();
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(Invokes.LibraryRemovePhotos, { paths: ['/job/Capture/A.ARW'] })
    );
    // Nothing went to the Trash.
    expect(vi.mocked(invoke).mock.calls.some((call) => call[0] === 'delete_files_from_disk')).toBe(false);
    expect(useCatalogUndoStore.getState().past.at(-1)?.action).toBe('libraryRemoval');
  });
});
