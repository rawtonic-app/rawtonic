// @vitest-environment jsdom
import { renderHook, waitFor } from '@testing-library/react';
import { useActivityStore } from '../store/useActivityStore';
import { expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { saveFailure, useLibraryActions } from './useLibraryActions';
import { useEditorStore } from '../store/useEditorStore';
import { useLibraryStore } from '../store/useLibraryStore';
import { useUIStore } from '../store/useUIStore';
import { Invokes } from '../components/ui/AppProperties';
import { undo, useCatalogUndoStore, type CullingChange } from '../utils/appUndo';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve()) }));
vi.mock('../activity/notify', () => ({
  notify: { error: vi.fn(), success: vi.fn(), info: vi.fn(), dismiss: vi.fn() }
}));

it('reads which photos a batch save missed', () => {
  expect(saveFailure({ message: 'Could not save 1 of 2 photos', failed: ['/a.jpg'] }, ['/a.jpg', '/b.jpg'])).toEqual({
    message: 'Could not save 1 of 2 photos',
    failed: ['/a.jpg']
  });
  expect(saveFailure('database is locked', ['/a.jpg', '/b.jpg'])).toEqual({
    message: 'database is locked',
    failed: ['/a.jpg', '/b.jpg']
  });
});

it('a rating that was not saved shows the previous one again', async () => {
  vi.mocked(invoke).mockRejectedValueOnce({
    message: 'Could not save 1 of 2 photos: /b.jpg: database is locked',
    failed: ['/b.jpg']
  });
  useEditorStore.setState({ selectedImage: null });
  useLibraryStore.setState({
    imageList: [],
    multiSelectedPaths: ['/a.jpg', '/b.jpg'],
    imageRatings: { '/a.jpg': 4, '/b.jpg': 4 }
  });
  const { result } = renderHook(() => useLibraryActions());
  result.current.handleRate(3);
  // Shown at once, before the save returns.
  expect(useLibraryStore.getState().imageRatings).toEqual({ '/a.jpg': 3, '/b.jpg': 3 });
  // Said under the activity centre's Needs attention, with the photograph.
  const failure = () => useActivityStore.getState().entries.find((entry) => entry.status === 'failure');
  await waitFor(() => expect(failure()).toBeTruthy());
  expect(useLibraryStore.getState().imageRatings).toEqual({ '/a.jpg': 3, '/b.jpg': 4 });
  expect(`${failure()!.title}\n${failure()!.detail ?? ''}`).toContain('/b.jpg: database is locked');
  expect(failure()!.paths).toEqual(['/b.jpg']);
});

it('rates nothing in the Library once the selection was emptied, the open photograph in Develop', () => {
  vi.mocked(invoke).mockClear();
  useEditorStore.setState({ selectedImage: { path: '/open.jpg' } as never });
  useLibraryStore.setState({ imageList: [], multiSelectedPaths: [], imageRatings: {} });
  useUIStore.setState({ activeView: 'library' });
  const { result } = renderHook(() => useLibraryActions());
  result.current.handleRate(2);
  expect(useLibraryStore.getState().imageRatings).toEqual({});
  expect(invoke).not.toHaveBeenCalled();
  useUIStore.setState({ activeView: 'editor' });
  result.current.handleRate(2);
  expect(useLibraryStore.getState().imageRatings).toEqual({ '/open.jpg': 2 });
});

it('undoes each rating action in one step across the selection and preserves the reject flag', async () => {
  const paths = ['/a.jpg', '/b.jpg'];
  const originalRatings = { '/a.jpg': 1, '/b.jpg': 4 };
  const flags = { '/a.jpg': -1, '/b.jpg': 1 };
  const rating = (value: number) => ({ kind: 'rating', value }) as const;
  const changes: CullingChange[] = paths.map((path) => ({
    path,
    before: rating(originalRatings[path as keyof typeof originalRatings]),
    after: rating(3)
  }));
  const nextChanges = changes.map(({ path, after }) => ({ path, before: after, after: rating(5) }));
  const reversed = (items: CullingChange[]) =>
    items.map(({ path, before, after }) => ({ path, before: after, after: before }));
  const mockInvoke = vi.mocked(invoke);
  mockInvoke.mockClear();
  mockInvoke
    .mockResolvedValueOnce(changes)
    .mockResolvedValueOnce(nextChanges)
    .mockResolvedValueOnce(reversed(nextChanges))
    .mockResolvedValueOnce(reversed(changes));
  useCatalogUndoStore.setState(useCatalogUndoStore.getInitialState());
  useUIStore.setState({ activeView: 'library' });
  useEditorStore.setState({ selectedImage: null });
  useLibraryStore.setState({
    sessionDirectory: null,
    imageList: [],
    multiSelectedPaths: paths,
    imageRatings: originalRatings,
    imageFlags: flags
  });
  const { result, unmount } = renderHook(() => useLibraryActions());
  try {
    result.current.handleRate(3);
    result.current.handleRate(5);
    // Undo must follow the photos rated at input time even after selection changes.
    useLibraryStore.setState({ multiSelectedPaths: ['/c.jpg'] });
    await undo();
    expect(useCatalogUndoStore.getState().past).toHaveLength(1);
    expect(useLibraryStore.getState().imageRatings).toEqual({ '/a.jpg': 3, '/b.jpg': 3 });
    await undo();
    expect(useCatalogUndoStore.getState().past).toHaveLength(0);
    expect(useLibraryStore.getState().imageRatings).toEqual(originalRatings);
    expect(useLibraryStore.getState().imageFlags).toEqual(flags);
    expect(mockInvoke.mock.calls).toEqual([
      [Invokes.SetRatingForPaths, { paths, rating: 3 }],
      [Invokes.SetRatingForPaths, { paths, rating: 5 }],
      [Invokes.RestoreCulling, { directory: null, values: paths.map((path) => ({ path, value: rating(3) })) }],
      [
        Invokes.RestoreCulling,
        { directory: null, values: changes.map(({ path, before }) => ({ path, value: before })) }
      ]
    ]);
  } finally {
    unmount();
    useCatalogUndoStore.setState(useCatalogUndoStore.getInitialState());
  }
});

it('labels nothing in the Library once the selection was emptied, the open photograph in Develop', async () => {
  vi.mocked(invoke).mockClear();
  useEditorStore.setState({ selectedImage: { path: '/open.jpg' } as never });
  useLibraryStore.setState({ imageList: [{ path: '/open.jpg', tags: [] } as never], multiSelectedPaths: [] });
  useUIStore.setState({ activeView: 'library' });
  const { result } = renderHook(() => useLibraryActions());
  await result.current.handleSetColorLabel('red');
  expect(invoke).not.toHaveBeenCalled();
  useUIStore.setState({ activeView: 'editor' });
  await result.current.handleSetColorLabel('red');
  expect(vi.mocked(invoke).mock.calls[0][1]).toEqual({ paths: ['/open.jpg'], color: 'red' });
  useUIStore.setState({ activeView: 'library' });
});

it('a Shift-click range skips the hidden members of a collapsed stack', async () => {
  const { setStacks } = await import('../store/useStackStore');
  const file = (name: string) => ({
    path: `/job/${name}.ARW`,
    rating: 0,
    tags: null,
    modified: 0,
    is_edited: false,
    is_raw: true,
    exif: null,
    is_virtual_copy: false,
    is_cloud_placeholder: false,
    group_id: null
  });
  useLibraryStore.setState({
    imageList: ['a', 'b', 'c'].map(file),
    activeAlbumId: null,
    sessionDirectory: '/job',
    multiSelectedPaths: ['/job/a.ARW'],
    libraryActivePath: '/job/a.ARW',
    selectionAnchorPath: '/job/a.ARW',
    filterCriteria: { flag: 'all', rating: 0, colors: [], rawStatus: 'all' as never },
    searchCriteria: { text: '', tags: [], mode: 'OR' },
    sortCriteria: { key: 'name', order: 'asc' as never },
    imageRatings: {},
    imageFlags: {},
    catalogMatches: null
  });
  setStacks('/job', [{ id: 's', collapsed: true, members: ['/job/a.ARW', '/job/b.ARW'] }]);
  const { result } = renderHook(() => useLibraryActions());
  result.current.handleLibraryImageSingleClick('/job/c.ARW', {
    shiftKey: true,
    ctrlKey: false,
    metaKey: false
  } as never);
  expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/job/a.ARW', '/job/c.ARW']);
  setStacks(null, []);
});

it('a Shift-click after collapsing a stack ranges from its shown top', async () => {
  const { setStacks, keepSelectionShown, indexStacks } = await import('../store/useStackStore');
  const file = (name: string) => ({
    path: `/job/${name}.ARW`,
    rating: 0,
    tags: null,
    modified: 0,
    is_edited: false,
    is_raw: true,
    exif: null,
    is_virtual_copy: false,
    is_cloud_placeholder: false,
    group_id: null
  });
  // B (a hidden member once collapsed) was clicked while the stack was expanded.
  useLibraryStore.setState({
    imageList: ['a', 'b', 'c', 'd'].map(file),
    activeAlbumId: null,
    sessionDirectory: '/job',
    multiSelectedPaths: ['/job/b.ARW'],
    libraryActivePath: '/job/b.ARW',
    selectionAnchorPath: '/job/b.ARW',
    filterCriteria: { flag: 'all', rating: 0, colors: [], rawStatus: 'all' as never },
    searchCriteria: { text: '', tags: [], mode: 'OR' },
    sortCriteria: { key: 'name', order: 'asc' as never },
    imageRatings: {},
    imageFlags: {},
    catalogMatches: null
  });
  const collapsed = [{ id: 's', collapsed: true, members: ['/job/a.ARW', '/job/b.ARW'] }];
  keepSelectionShown(indexStacks(collapsed));
  setStacks('/job', collapsed);
  expect(useLibraryStore.getState().selectionAnchorPath).toBe('/job/a.ARW');
  const { result } = renderHook(() => useLibraryActions());
  result.current.handleLibraryImageSingleClick('/job/d.ARW', {
    shiftKey: true,
    ctrlKey: false,
    metaKey: false
  } as never);
  expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/job/a.ARW', '/job/c.ARW', '/job/d.ARW']);
  setStacks(null, []);
});

it.each(['grid', 'filmstrip'])('a Shift-click in the %s keeps the anchor for the next range', (surface) => {
  useLibraryStore.setState({
    imageList: ['a', 'b', 'c', 'd', 'e'].map((name) => ({
      path: `/job/${name}.ARW`,
      rating: 0,
      tags: null,
      modified: 0,
      is_edited: false,
      is_raw: true,
      exif: null,
      is_virtual_copy: false,
      is_cloud_placeholder: false,
      group_id: null
    })),
    activeAlbumId: null,
    sessionDirectory: '/job',
    multiSelectedPaths: ['/job/a.ARW'],
    libraryActivePath: '/job/a.ARW',
    selectionAnchorPath: '/job/a.ARW',
    filterCriteria: { flag: 'all', rating: 0, colors: [], rawStatus: 'all' as never },
    searchCriteria: { text: '', tags: [], mode: 'OR' },
    sortCriteria: { key: 'name', order: 'asc' as never },
    imageRatings: {},
    imageFlags: {},
    catalogMatches: null
  });
  const opened = { path: '/job/a.ARW' } as never;
  useEditorStore.setState({ selectedImage: surface === 'filmstrip' ? opened : null });
  const showPhoto = vi.fn();
  const { result } = renderHook(() => useLibraryActions(showPhoto));
  const select =
    surface === 'filmstrip' ? result.current.handleImageClick : result.current.handleLibraryImageSingleClick;
  const shift = { shiftKey: true, ctrlKey: false, metaKey: false } as never;
  select('/job/d.ARW', shift);
  expect(useLibraryStore.getState().selectionAnchorPath).toBe('/job/a.ARW');
  select('/job/b.ARW', shift);
  expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/job/a.ARW', '/job/b.ARW']);
  expect(useLibraryStore.getState().libraryActivePath).toBe('/job/b.ARW');
  const toggle = { shiftKey: false, ctrlKey: false, metaKey: true } as never;
  select('/job/d.ARW', toggle);
  expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/job/a.ARW', '/job/b.ARW', '/job/d.ARW']);
  select('/job/d.ARW', toggle);
  expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/job/a.ARW', '/job/b.ARW']);
  expect(showPhoto).not.toHaveBeenCalled();
  if (surface === 'filmstrip') expect(useEditorStore.getState().selectedImage).toBe(opened);
  useEditorStore.setState({ selectedImage: null });
});
