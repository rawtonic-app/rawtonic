import '../../i18n';
import { beforeEach, expect, it, onTestFinished, vi } from 'vitest';
import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { invoke } from '@tauri-apps/api/core';
import SessionWorkspace from './SessionWorkspace';
import { backend, setupSessionWorkspaceTest, summary } from './SessionWorkspace.testSupport';
import { ContextMenuProvider } from '../../context/ContextMenuContext';
import { useActivityStore } from '../../store/useActivityStore';
import { useEditorStore } from '../../store/useEditorStore';
import { useLibraryStore } from '../../store/useLibraryStore';
import { clearSavedEdits, refusedRecipe } from '../../utils/unreadableEdits';
import { registerRecipeFlush } from '../../hooks/useEditorActions';
import { useSnapshotStore } from '../../store/useSnapshotStore';
import { ACTIVITY_PHOTOS_VIEW_ID, shownActivityPhotos, viewListing } from '../../activity/showPhotos';
import { PREVIOUS_IMPORT_VIEW_ID } from '../../utils/folderSync';
import { openDialog } from '../../utils/fileDialog';
import { lastPhotoWrite } from '../../utils/photoWrites';

vi.setConfig({ testTimeout: 30_000 });

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => false, invoke: vi.fn() }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn(async () => '/jobs') }));
vi.mock('../../utils/fileDialog', () => ({ openDialog: vi.fn() }));
vi.mock('@tauri-apps/api/path', () => ({
  join: async (base: string, ...parts: string[]) => [base, ...parts].join('/')
}));
vi.mock('@tauri-apps/plugin-os', () => ({ platform: () => 'macos' }));
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {} }));
vi.mock('react-toastify', () => ({
  toast: Object.assign(vi.fn(), {
    success: vi.fn(),
    info: vi.fn(),
    warn: vi.fn(),
    warning: vi.fn(),
    error: vi.fn(),
    dismiss: vi.fn(),
    isActive: vi.fn(() => false),
    update: vi.fn()
  })
}));

setupSessionWorkspaceTest();
beforeEach(() => useActivityStore.setState({ entries: [] }));

const catalog = { ...summary, manifest: { ...summary.manifest, mode: 'catalog' as const } };
const OPEN = '/jobs/Acme/Photos/a.arw';
const SELECTED = ['/jobs/Acme/Photos/a.arw', '/jobs/Acme/Photos/b.arw'];
const NEW = {
  id: 'n',
  target: null,
  matchedBy: null,
  status: 'new',
  changes: [],
  side: null,
  path: '/card/d.arw',
  available: true
};
const counts = {
  added: 0,
  replaced: 0,
  virtualCopies: 0,
  kept: 0,
  albumsCreated: 0,
  stacks: 0,
  unchanged: 3,
  originalsCopied: 0,
  offline: 0,
  missingResources: 0,
  leftOut: 0,
  undo: [],
  batch: 7,
  changedPaths: []
};

/** A catalog is open; its import is started from the menu and held. */
async function startImport(metadata: Record<string, unknown> = {}) {
  let finish!: (receipt: object) => void;
  const run = new Promise<object>((resolve) => (finish = resolve));
  vi.mocked(openDialog).mockResolvedValue('/laptop/Job');
  vi.mocked(invoke).mockImplementation(async (command: string) => {
    if (command === 'session_create' || command === 'session_open' || command === 'session_summary') return catalog;
    if (command === 'library_import_catalog_review')
      return { name: 'Laptop', new: 1, changed: 0, unchanged: 3, leftOut: 0, photos: [NEW] };
    if (command === 'library_import_catalog') return run;
    if (command === 'session_previous_import') return { batch: { id: 7 }, paths: ['/card/d.arw'] };
    if (command === 'load_metadata') return metadata;
    return backend(command, catalog);
  });
  // What App's folder navigation does: a library opened again loses both.
  const onNavigate = vi.fn(async () => {
    useLibraryStore.getState().setLibrary({ multiSelectedPaths: [], libraryActivePath: null });
    useEditorStore.setState({ selectedImage: null });
  });
  const onRefresh = vi.fn(async () => {});
  const user = userEvent.setup();
  render(
    <ContextMenuProvider>
      <SessionWorkspace onNavigate={onNavigate} onRefresh={onRefresh} />
    </ContextMenuProvider>
  );
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(useLibraryStore.getState().sessionDirectory).toBe('/jobs/Acme'));
  await user.click(screen.getByRole('button', { name: /Acme/ }));
  await user.click(await screen.findByText('Import from Catalog…'));
  await user.click(screen.getByRole('button', { name: 'Catalog to import from' }));
  await screen.findByText(/“Laptop”: 1 new/);
  return { user, finish, onNavigate, onRefresh };
}

/** The photographer culls and opens a photograph while the import runs. */
function work() {
  document.body.dispatchEvent(new KeyboardEvent('keydown', { key: '3', bubbles: true }));
  useLibraryStore.getState().setLibrary({ multiSelectedPaths: SELECTED, libraryActivePath: OPEN });
  useEditorStore.setState({ selectedImage: { path: OPEN, isReady: true } as never });
}

const importButton = () =>
  within(document.querySelector<HTMLElement>('.catalog-import-dialog')!).getByRole('button', { name: 'Import' });
const done = () =>
  waitFor(() => expect(useActivityStore.getState().entries.some((entry) => entry.status === 'done')).toBe(true));
const reopened = () => vi.mocked(invoke).mock.calls.filter(([command]) => command === 'session_open').length;
it.each([
  ['new photos', { added: 2 }],
  ['nothing new', {}]
])('keeps the selection and the open photograph at the end of an import with %s', async (_, receipt) => {
  const { user, finish, onNavigate, onRefresh } = await startImport();
  await user.click(importButton());
  work();
  onNavigate.mockClear();
  await act(async () => finish({ ...counts, ...receipt }));
  await done();
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(reopened()).toBe(0);
  expect(onNavigate).not.toHaveBeenCalled();
  expect(useLibraryStore.getState().multiSelectedPaths).toEqual(SELECTED);
  expect(useEditorStore.getState().selectedImage?.path).toBe(OPEN);
  // New photographs: the shown view is listed again in place. Nothing new and
  // nothing changed: only the report.
  expect(onRefresh).toHaveBeenCalledTimes('added' in receipt ? 1 : 0);
});

/** The open photograph is one the import replaced: its saved edit now. */
async function replaceOpenPhoto(unsaved: boolean, beforeEnd = () => {}) {
  const { user, finish } = await startImport({ adjustments: { exposure: 1.5 }, recipeRevision: 'imported' });
  await user.click(importButton());
  work();
  // A save of the open photograph refused since the import changed it.
  if (unsaved) refusedRecipe(OPEN, 'The saved edits changed on disk (a). Nothing was overwritten.');
  beforeEnd();
  await act(async () => finish({ ...counts, replaced: 1, changedPaths: [OPEN] }));
  await done();
}

it('shows an open photograph the import replaced in its new state', async () => {
  const before = lastPhotoWrite(OPEN);
  await replaceOpenPhoto(false);
  // A load still running reads the saved edits again.
  expect(lastPhotoWrite(OPEN)).toBeGreaterThan(before);
  await waitFor(() => expect(useEditorStore.getState().adjustments.exposure).toBe(1.5));
  expect(useEditorStore.getState().selectedImage?.path).toBe(OPEN);
});

it('never reloads an open photograph over an edit that could not be saved', async () => {
  const before = useEditorStore.getState().adjustments;
  await replaceOpenPhoto(true);
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(useEditorStore.getState().adjustments).toBe(before);
  expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === 'load_metadata')).toEqual([]);
  clearSavedEdits();
});

/** Edit All Selected still holds an edit of the photograph that no save could write. */
it('never reloads a photograph whose Edit All Selected edit is not saved', async () => {
  let stop = () => {};
  onTestFinished(() => stop());
  const before = useEditorStore.getState().adjustments;
  await replaceOpenPhoto(false, () => (stop = registerRecipeFlush(async () => [OPEN])));
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(useEditorStore.getState().adjustments).toBe(before);
  expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === 'load_metadata')).toEqual([]);
});

it('lists the snapshots of the open photograph again', async () => {
  useSnapshotStore.setState({ path: OPEN, snapshots: [] });
  await replaceOpenPhoto(false);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('snapshots_list', { path: OPEN }));
  useSnapshotStore.setState({ path: null });
});

it('keeps the batch a photographer culls in Previous Import', async () => {
  const { user, finish } = await startImport();
  await user.click(importButton());
  work();
  useLibraryStore.getState().setLibrary({
    activeAlbumId: PREVIOUS_IMPORT_VIEW_ID,
    imageList: SELECTED.map((path) => ({ path }) as never)
  });
  const listing = viewListing(PREVIOUS_IMPORT_VIEW_ID);
  await act(async () => finish({ ...counts, added: 2 }));
  await done();
  await waitFor(() => expect(useLibraryStore.getState().activeAlbumId).toBe(ACTIVITY_PHOTOS_VIEW_ID));
  // Still the same listing for the grid, so it does not jump to the top; the
  // new batch shown afterwards is another one.
  expect(viewListing(ACTIVITY_PHOTOS_VIEW_ID)).toBe(listing);
  expect(viewListing(PREVIOUS_IMPORT_VIEW_ID)).not.toBe(listing);
  // What a refresh lists from now on: the batch that was shown, not the new one.
  expect(shownActivityPhotos()?.paths).toEqual(SELECTED);
  expect(useLibraryStore.getState().multiSelectedPaths).toEqual(SELECTED);
});
