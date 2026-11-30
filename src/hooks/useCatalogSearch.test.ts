// @vitest-environment jsdom
import '../i18n';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { act, cleanup, renderHook } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import { BACKGROUND_REASK_PAUSE_MS, useCatalogSearch, SEARCH_DELAY_MS } from './useCatalogSearch';
import { notify as toast } from '../activity/notify';
import { useLibraryStore } from '../store/useLibraryStore';
import { catalogChanged } from '../utils/catalogWrites';
import { XMP_STATUS_CHANGED } from '../utils/catalogEvents';
import { IMPORTS_CHANGED } from '../utils/folderSync';
import { OFFLINE_CHANGED } from '../utils/offline';
import { RawStatus } from '../components/ui/AppProperties';
import { useMetadataBrowserStore } from '../store/useMetadataBrowserStore';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('../activity/notify', () => ({ notify: { error: vi.fn() } }));
const listeners = new Map<string, () => void>();
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name: string, handler: () => void) => {
    listeners.set(name, handler);
    return () => listeners.delete(name);
  })
}));
const mockInvoke = vi.mocked(invoke);
/** Searches asked, leaving out the question which photographs the catalog
 * knows (`catalogKnown`, asked once per listing and catalog state). */
const searches = () =>
  mockInvoke.mock.calls.filter(
    ([, args]) => JSON.stringify((args as { rule: unknown }).rule) !== '{"combine":"all","rules":[]}'
  ).length;

beforeEach(() => {
  vi.useFakeTimers();
  mockInvoke.mockReset();
  mockInvoke.mockResolvedValue(['/job/Capture/a.arw']);
  useLibraryStore.setState({
    sessionDirectory: '/job',
    searchCriteria: { text: '', tags: [], mode: 'OR' },
    filterCriteria: { colors: [], rating: 0, rawStatus: RawStatus.All },
    catalogMatches: null
  });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const settle = async () => {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(SEARCH_DELAY_MS + 1);
  });
};

it('asks the catalog after typing pauses and again after a catalog write', async () => {
  renderHook(() => useCatalogSearch());
  await settle();
  // Nothing to search: no query, the grid filters by itself.
  expect(mockInvoke).not.toHaveBeenCalled();
  expect(useLibraryStore.getState().catalogMatches).toBeNull();

  act(() => useLibraryStore.getState().setSearchCriteria({ text: 'we' }));
  act(() => useLibraryStore.getState().setSearchCriteria({ text: 'wedding' }));
  await settle();
  expect(searches()).toBe(1);
  expect(mockInvoke).toHaveBeenCalledWith('session_search', {
    directory: '/job',
    listed: null,
    rule: { field: 'text', op: 'contains', value: 'wedding' }
  });
  expect([...(useLibraryStore.getState().catalogMatches ?? [])]).toEqual(['/job/Capture/a.arw']);

  mockInvoke.mockResolvedValue([]);
  act(() => catalogChanged());
  await settle();
  expect(searches()).toBe(2);
  expect(useLibraryStore.getState().catalogMatches?.size).toBe(0);

  act(() => useLibraryStore.getState().setFilterCriteria({ metadata: { camera: ['X-T4'] } }));
  await settle();
  expect(mockInvoke).toHaveBeenCalledWith('session_search', {
    directory: '/job',
    listed: null,
    rule: {
      combine: 'all',
      rules: [
        { field: 'text', op: 'contains', value: 'wedding' },
        { field: 'camera', op: 'is', value: 'X-T4' }
      ]
    }
  });

  act(() => useLibraryStore.getState().setLibrary({ sessionDirectory: null }));
  await settle();
  expect(useLibraryStore.getState().catalogMatches).toBeNull();
});

it('drops an answer for a library closed meanwhile', async () => {
  let answer: (paths: string[]) => void = () => {};
  mockInvoke.mockImplementation(() => new Promise((resolve) => (answer = resolve as typeof answer)));
  useLibraryStore.setState({ searchCriteria: { text: 'x', tags: [], mode: 'OR' } });
  renderHook(() => useCatalogSearch());
  await settle();
  act(() => useLibraryStore.setState({ sessionDirectory: '/other' }));
  await act(async () => answer(['/job/Capture/a.arw']));
  expect(useLibraryStore.getState().catalogMatches).toBeNull();
});

it('searches again when the background pass recorded capture facts', async () => {
  useLibraryStore.setState({ searchCriteria: { text: 'X-T4', tags: [], mode: 'OR' } });
  const { unmount } = renderHook(() => useCatalogSearch());
  await settle();
  expect(searches()).toBe(1);
  act(() => listeners.get('library-facts-recorded')?.());
  await settle();
  // No filter changed meanwhile: asked at once.
  expect(searches()).toBe(2);
  unmount();
  expect(listeners.has('library-facts-recorded')).toBe(false);
});

it('keeps the newest answer when an older search answers late', async () => {
  const answers: Array<(paths: string[]) => void> = [];
  mockInvoke.mockImplementation(() => new Promise((resolve) => answers.push(resolve as (p: string[]) => void)));
  useLibraryStore.setState({ searchCriteria: { text: 'bride', tags: [], mode: 'OR' } });
  renderHook(() => useCatalogSearch());
  await settle();
  act(() => catalogChanged());
  await settle();
  // Two rounds of two questions (matches, known photographs).
  expect(answers).toHaveLength(4);
  await act(async () => {
    answers[2](['/job/new.arw']);
    answers[3](['/job/new.arw']);
  });
  await act(async () => {
    answers[0](['/job/old.arw']);
    answers[1](['/job/old.arw']);
  });
  expect([...(useLibraryStore.getState().catalogMatches ?? [])]).toEqual(['/job/new.arw']);
});

it('searches again after an import, a tethered capture or a relink', async () => {
  useLibraryStore.setState({ searchCriteria: { text: 'bride', tags: [], mode: 'OR' } });
  renderHook(() => useCatalogSearch());
  await settle();
  const before = searches();
  act(() => window.dispatchEvent(new Event(IMPORTS_CHANGED)));
  await settle();
  act(() => window.dispatchEvent(new Event(OFFLINE_CHANGED)));
  await settle();
  expect(searches()).toBe(before + 2);
});

it('asks again when the grid gets a new list (a rename or a refresh)', async () => {
  useLibraryStore.setState({ searchCriteria: { text: 'bride', tags: [], mode: 'OR' } });
  renderHook(() => useCatalogSearch());
  await settle();
  const before = searches();
  act(() => useLibraryStore.setState({ imageList: [] }));
  await settle();
  expect(searches()).toBe(before + 1);
});

it('shows nothing, and says so, when a search fails after an earlier one worked', async () => {
  useLibraryStore.setState({ searchCriteria: { text: 'bride', tags: [], mode: 'OR' } });
  renderHook(() => useCatalogSearch());
  await settle();
  expect(useLibraryStore.getState().catalogMatches?.size).toBe(1);
  mockInvoke.mockRejectedValue('database is locked');
  act(() => useLibraryStore.getState().setSearchCriteria({ text: 'groom' }));
  await settle();
  expect(useLibraryStore.getState().catalogMatches?.size).toBe(0);
  // Typed ahead: told in the activity centre, no toast per keystroke.
  expect(vi.mocked(toast.error)).toHaveBeenCalledWith(expect.stringContaining('database is locked'), {
    background: true
  });
});

it('toasts a failed search that a click on a filter asked for', async () => {
  useLibraryStore.setState({ searchCriteria: { text: 'bride', tags: [], mode: 'OR' } });
  renderHook(() => useCatalogSearch());
  await settle();
  mockInvoke.mockRejectedValue('database is locked');
  vi.mocked(toast.error).mockClear();
  // The text stays; a click on a camera in the metadata filter changes the selection.
  act(() => useLibraryStore.getState().setFilterCriteria({ metadata: { camera: ['X-T4'] } }));
  await settle();
  expect(vi.mocked(toast.error)).toHaveBeenCalledWith(expect.stringContaining('database is locked'), {
    background: false
  });
});

it('asks for answers in the form of the folder the grid lists', async () => {
  useLibraryStore.setState({
    searchCriteria: { text: 'bride', tags: [], mode: 'OR' },
    currentFolderPath: '/alias/Capture',
    activeAlbumId: null
  });
  renderHook(() => useCatalogSearch());
  await settle();
  expect(mockInvoke).toHaveBeenCalledWith('session_search', {
    directory: '/job',
    listed: '/alias/Capture',
    rule: { field: 'text', op: 'contains', value: 'bride' }
  });
  useLibraryStore.setState({ currentFolderPath: null });
});

it('refreshes AI searches after recipe events and removes the listener on close', async () => {
  useLibraryStore.setState({
    filterCriteria: { colors: [], rating: 0, rawStatus: RawStatus.All, metadata: { ai: ['generated'] } }
  });
  const { unmount } = renderHook(() => useCatalogSearch());
  await settle();
  expect(useLibraryStore.getState().catalogMatches?.size).toBe(1);
  mockInvoke.mockResolvedValue([]);
  act(() => listeners.get('library-ai-facts-changed')?.());
  await settle();
  expect(useLibraryStore.getState().catalogMatches?.size).toBe(0);
  unmount();
  expect(listeners.has('library-ai-facts-changed')).toBe(false);
});

it('asks at once at a click and asks which photographs the catalog holds once per listing (METW1)', async () => {
  const known = () => mockInvoke.mock.calls.length - searches();
  renderHook(() => useCatalogSearch());
  await settle();
  // A click on a value: asked without the typing pause.
  act(() => useLibraryStore.getState().setFilterCriteria({ metadata: { camera: ['X-T4'] } }));
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(searches()).toBe(1);
  expect(known()).toBe(1);
  expect(useLibraryStore.getState().catalogMatches?.size).toBe(1);
  // Another click: the catalog's photographs are not asked for again.
  act(() => useLibraryStore.getState().setFilterCriteria({ metadata: { camera: ['X-T4', 'Z 6'] } }));
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(searches()).toBe(2);
  expect(known()).toBe(1);
  // Typing still pauses first.
  act(() => useLibraryStore.getState().setSearchCriteria({ text: 'bride' }));
  await act(async () => {
    await vi.advanceTimersByTimeAsync(SEARCH_DELAY_MS - 1);
  });
  expect(searches()).toBe(2);
  await settle();
  expect(searches()).toBe(3);
  expect(known()).toBe(1);
  // After a catalog write or with a new list they are asked again.
  act(() => catalogChanged());
  await settle();
  expect(known()).toBe(2);
  act(() => useLibraryStore.setState({ imageList: [] }));
  await settle();
  expect(known()).toBe(3);
});

it('asks which photographs the catalog holds when the metadata browser shows, so its first click waits less', async () => {
  useMetadataBrowserStore.setState({ open: true });
  renderHook(() => useCatalogSearch());
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(searches()).toBe(0);
  expect(mockInvoke).toHaveBeenCalledTimes(1);
  act(() => useLibraryStore.getState().setFilterCriteria({ metadata: { camera: ['X-T4'] } }));
  await act(async () => {
    await vi.advanceTimersByTimeAsync(0);
  });
  // The click asks only its own search.
  expect(searches()).toBe(1);
  expect(mockInvoke).toHaveBeenCalledTimes(2);
  expect(useLibraryStore.getState().catalogMatches?.size).toBe(1);
  useMetadataBrowserStore.setState({ open: false });
});

it('asks a folder being opened once, for its loaded list, not also for the emptied one (XMPQ1)', async () => {
  // The filter's searches name the camera; the folder's catalog paths do not.
  const filtered = () =>
    mockInvoke.mock.calls.filter(([, args]) => JSON.stringify((args as { rule: unknown }).rule).includes('X-T4'))
      .length;
  const known = () => mockInvoke.mock.calls.length - filtered();
  const searches = filtered;
  useLibraryStore.getState().setFilterCriteria({ metadata: { camera: ['X-T4'] } });
  useLibraryStore.setState({ currentFolderPath: '/job/Capture', imageList: [{ path: '/job/Capture/a.arw' }] as never });
  renderHook(() => useCatalogSearch());
  await settle();
  expect([searches(), known()]).toEqual([1, 1]);
  // Another folder: its list is emptied while it loads.
  act(() => useLibraryStore.setState({ isViewLoading: true, currentFolderPath: '/job/Selects', imageList: [] }));
  await settle();
  expect([searches(), known()]).toEqual([1, 1]);
  act(() => useLibraryStore.setState({ imageList: [{ path: '/job/Selects/b.arw' }] as never }));
  await settle();
  act(() => useLibraryStore.setState({ isViewLoading: false }));
  await settle();
  expect([searches(), known()]).toEqual([2, 2]);
  // An empty folder is asked once it has loaded.
  act(() => useLibraryStore.setState({ isViewLoading: true, currentFolderPath: '/job/Empty', imageList: [] }));
  await settle();
  expect([searches(), known()]).toEqual([2, 2]);
  act(() => useLibraryStore.setState({ isViewLoading: false }));
  await settle();
  expect([searches(), known()]).toEqual([3, 3]);
  // A photo decoding with the list shown asks nothing.
  act(() => useLibraryStore.setState({ isViewLoading: true }));
  await settle();
  expect(searches()).toBe(3);
  useLibraryStore.setState({ isViewLoading: false, currentFolderPath: null, imageList: [] });
  useLibraryStore.getState().setFilterCriteria({ metadata: {} });
});

it('does not search again after a write that changed only XMP sidecars (XMPQ1)', async () => {
  useLibraryStore.getState().setFilterCriteria({ metadata: { camera: ['X-T4'] } });
  renderHook(() => useCatalogSearch());
  await settle();
  const asked = mockInvoke.mock.calls.length;
  act(() => window.dispatchEvent(new Event(XMP_STATUS_CHANGED)));
  await settle();
  expect(mockInvoke.mock.calls.length).toBe(asked);
  act(() => catalogChanged());
  await settle();
  expect(mockInvoke.mock.calls.length).toBeGreaterThan(asked);
  useLibraryStore.getState().setFilterCriteria({ metadata: {} });
});

it('waits with the facts a background pass recorded until filter clicks pause, then asks once (XMPQ1)', async () => {
  useLibraryStore.getState().setFilterCriteria({ metadata: { camera: ['X-T4'] } });
  renderHook(() => useCatalogSearch());
  await settle();
  expect(searches()).toBe(1);
  // Clicks every second while the pass announces twice.
  for (const camera of ['Z 6', 'X-T4', 'Z 6']) {
    act(() => listeners.get('library-facts-recorded')?.());
    act(() => useLibraryStore.getState().setFilterCriteria({ metadata: { camera: [camera] } }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
  }
  // Only the clicks' own searches.
  expect(searches()).toBe(4);
  await act(async () => {
    await vi.advanceTimersByTimeAsync(BACKGROUND_REASK_PAUSE_MS);
  });
  await settle();
  // One search for the facts recorded meanwhile.
  expect(searches()).toBe(5);
  // A click that clears the last choice counts as a click too (the columns
  // count anew): the facts wait for the pause after it.
  const changes = vi.fn();
  window.addEventListener('rawtonic:catalog-changed', changes);
  act(() => useLibraryStore.getState().setFilterCriteria({ metadata: {} }));
  act(() => listeners.get('library-facts-recorded')?.());
  await act(async () => {
    await vi.advanceTimersByTimeAsync(BACKGROUND_REASK_PAUSE_MS - 100);
  });
  expect(changes).not.toHaveBeenCalled();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(200);
  });
  expect(changes).toHaveBeenCalledTimes(1);
  window.removeEventListener('rawtonic:catalog-changed', changes);
  // So does a rating or flag filter (the grid filters those; the columns
  // count anew).
  window.addEventListener('rawtonic:catalog-changed', changes);
  act(() => useLibraryStore.getState().setFilterCriteria({ rating: 3 }));
  act(() => listeners.get('library-facts-recorded')?.());
  await act(async () => {
    await vi.advanceTimersByTimeAsync(BACKGROUND_REASK_PAUSE_MS - 100);
  });
  expect(changes).toHaveBeenCalledTimes(1);
  await act(async () => {
    await vi.advanceTimersByTimeAsync(200);
  });
  expect(changes).toHaveBeenCalledTimes(2);
  window.removeEventListener('rawtonic:catalog-changed', changes);
  act(() => useLibraryStore.getState().setFilterCriteria({ rating: 0 }));
  // And Text → Content, which takes the typed text filter away.
  useLibraryStore.setState({ searchCriteria: { text: 'bride', tags: [], mode: 'OR' } });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(BACKGROUND_REASK_PAUSE_MS * 2);
  });
  window.addEventListener('rawtonic:catalog-changed', changes);
  act(() => useLibraryStore.setState({ searchMode: 'content' }));
  act(() => listeners.get('library-facts-recorded')?.());
  await act(async () => {
    await vi.advanceTimersByTimeAsync(BACKGROUND_REASK_PAUSE_MS - 100);
  });
  expect(changes).toHaveBeenCalledTimes(2);
  await act(async () => {
    await vi.advanceTimersByTimeAsync(200);
  });
  expect(changes).toHaveBeenCalledTimes(3);
  window.removeEventListener('rawtonic:catalog-changed', changes);
  useLibraryStore.setState({ searchMode: 'text', searchCriteria: { text: '', tags: [], mode: 'OR' } });
  // Choosing again searches once; nothing else is left to ask.
  const before = searches();
  act(() => useLibraryStore.getState().setFilterCriteria({ metadata: { camera: ['X-T4'] } }));
  await settle();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(BACKGROUND_REASK_PAUSE_MS * 2);
  });
  expect(searches()).toBe(before + 1);
  useLibraryStore.getState().setFilterCriteria({ metadata: {} });
});
