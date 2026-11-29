import '../../i18n';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import StudioMetadataFilter, { StudioMetadataChips, dateRows, facetLabel, rangeOf } from './StudioMetadataFilter';
import {
  DEFAULT_COLUMNS,
  rememberedBrowser,
  useMetadataBrowserMemory,
  useMetadataBrowserStore
} from '../../store/useMetadataBrowserStore';
import { FACET_FIELDS, selectionRules } from '../../utils/librarySearch';
import { useLibraryStore } from '../../store/useLibraryStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { LibraryViewMode, RawStatus } from '../ui/AppProperties';
import { catalogChanged } from '../../utils/catalogWrites';
import i18n from 'i18next';
import { treeRows } from '../../utils/keywordTree';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
const mockInvoke = vi.mocked(invoke);
// The keyword column builds its tree on every render of it (and no other
// column does): its calls count the keyword column's renders.
vi.mock('../../utils/keywordTree', async (original) => {
  const actual = await original<typeof import('../../utils/keywordTree')>();
  return { ...actual, treeRows: vi.fn(actual.treeRows) };
});
const keywordRenders = vi.mocked(treeRows);

beforeEach(() => {
  vi.useFakeTimers();
  mockInvoke.mockReset();
  mockInvoke.mockResolvedValue({
    camera: [
      { value: 'ILCE-7RM4', count: 120 },
      { value: 'X-T4', count: 30 },
      { value: '', count: 2 }
    ],
    captureDate: [{ value: '2026-10-07', count: 152 }],
    fileType: [
      { value: 'raw', count: 150 },
      { value: 'jpeg', count: 2 }
    ],
    aperture: [{ value: '2.8', count: 40 }]
  });
  useLibraryStore.setState({
    sessionDirectory: '/job',
    currentFolderPath: '/job/Capture',
    activeAlbumId: null,
    searchCriteria: { text: 'bride', tags: [], mode: 'OR' },
    filterCriteria: { colors: [], rating: 4, rawStatus: RawStatus.All }
  });
  useSettingsStore.setState({ appSettings: { libraryViewMode: LibraryViewMode.Recursive } as never });
  // Every field in a column (the tests of one field each).
  useMetadataBrowserStore.setState({ directory: '/job', open: true, columns: [...FACET_FIELDS] });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const counted = async () => {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(200);
  });
};

it("lists each field's values with counts within the shown folder, search and culling filters", async () => {
  render(<StudioMetadataFilter />);
  await counted();
  const [command, args] = mockInvoke.mock.calls[0] as [
    string,
    { directory: string; requests: { field: string; rule: unknown }[] }
  ];
  expect(command).toBe('session_facets');
  expect(args.directory).toBe('/job');
  expect((args as { listed?: string }).listed).toBe('/job/Capture');
  const camera = args.requests.find((r) => r.field === 'camera');
  expect(camera?.rule).toEqual({
    combine: 'all',
    rules: [
      { field: 'folder', op: 'contains', value: '/job/Capture' },
      { field: 'text', op: 'contains', value: 'bride' },
      { field: 'rating', op: 'ge', value: 4 }
    ]
  });
  const column = screen.getByRole('group', { name: 'Camera' });
  expect(within(column).getByText('ILCE-7RM4')).toBeTruthy();
  expect(within(column).getByText('120')).toBeTruthy();
  expect(within(column).getByText('Unknown camera')).toBeTruthy();
  // A long value is ellipsized in the column: the full text is in its title.
  expect(within(column).getByText('ILCE-7RM4').getAttribute('title')).toBe('ILCE-7RM4');
  expect(within(screen.getByRole('group', { name: 'Aperture' })).getByText('f/2.8')).toBeTruthy();
  expect(within(screen.getByRole('group', { name: 'File type' })).getByText('JPEG')).toBeTruthy();
});

it('chooses values, counts each list without its own choice and follows catalog writes', async () => {
  render(<StudioMetadataFilter />);
  await counted();
  fireEvent.click(within(screen.getByRole('group', { name: 'Camera' })).getByText('X-T4'));
  expect(useLibraryStore.getState().filterCriteria.metadata).toEqual({ camera: ['X-T4'] });
  await counted();
  const requests = (mockInvoke.mock.calls.at(-1)?.[1] as { requests: { field: string; rule: { rules: unknown[] } }[] })
    .requests;
  // The camera list leaves out the chosen camera, so its counts stand and
  // it is not counted again; the others count within it.
  expect(requests.find((r) => r.field === 'camera')).toBeUndefined();
  expect(JSON.stringify(requests.find((r) => r.field === 'lens')?.rule)).toContain('X-T4');
  expect(within(screen.getByRole('group', { name: 'Camera' })).getByText('120')).toBeTruthy();
  const calls = mockInvoke.mock.calls.length;
  act(() => catalogChanged());
  await counted();
  expect(mockInvoke.mock.calls.length).toBe(calls + 1);
  // A write counts every list again, the camera list without its choice.
  const recount = (mockInvoke.mock.calls.at(-1)?.[1] as { requests: { field: string; rule: unknown }[] }).requests;
  expect(recount.map((r) => r.field)).toEqual(FACET_FIELDS);
  expect(JSON.stringify(recount.find((r) => r.field === 'camera')?.rule)).not.toContain('X-T4');
  // "All" takes the choice back.
  fireEvent.click(within(screen.getByRole('group', { name: 'Camera' })).getByText(/^All/));
  expect(useLibraryStore.getState().filterCriteria.metadata).toEqual({ camera: [] });
});

it('shows nothing outside a library', () => {
  useLibraryStore.setState({ sessionDirectory: null });
  const { container } = render(<StudioMetadataFilter />);
  expect(container.innerHTML).toBe('');
});

it('names days, months and photographic values', () => {
  const t = i18n.t.bind(i18n);
  expect(facetLabel('captureDate', '2026-02', t, 'en')).toBe('February 2026');
  expect(facetLabel('captureDate', '2026-11-07', t, 'en')).toBe('Nov 7, 2026');
  expect(facetLabel('iso', '3200', t)).toBe('ISO 3200');
  expect(facetLabel('focalLength', '85', t)).toBe('85 mm');
  expect(facetLabel('keyword', '', t)).toBe('No keyword');
});

it('counts within the RAW / not RAW filter too', async () => {
  useLibraryStore.setState({
    filterCriteria: { colors: [], rating: 0, rawStatus: RawStatus.RawOnly },
    searchCriteria: { text: '', tags: [], mode: 'OR' }
  });
  render(<StudioMetadataFilter />);
  await counted();
  const args = mockInvoke.mock.calls.at(-1)?.[1] as { requests: { field: string; rule: unknown }[] };
  expect(args.requests.find((r) => r.field === 'camera')?.rule).toEqual({
    combine: 'all',
    rules: [
      { field: 'folder', op: 'contains', value: '/job/Capture' },
      { field: 'fileType', op: 'is', value: ['raw', 'dng'] }
    ]
  });
});

it('chooses a run of values with Shift-click (ISO 800 to 3200), not the photographs without one', async () => {
  mockInvoke.mockResolvedValue({
    iso: [
      { value: '400', count: 3 },
      { value: '800', count: 2 },
      { value: '1600', count: 4 },
      { value: '3200', count: 3 },
      { value: '6400', count: 1 },
      { value: '', count: 1 }
    ]
  });
  render(<StudioMetadataFilter />);
  await counted();
  const iso = within(screen.getByRole('group', { name: 'ISO' }));
  fireEvent.click(iso.getByText('ISO 800'));
  fireEvent.click(iso.getByText('ISO 3200'), { shiftKey: true });
  expect(useLibraryStore.getState().filterCriteria.metadata).toEqual({ iso: ['800', '1600', '3200'] });
  // Back down from there: the run joins what is chosen.
  fireEvent.click(iso.getByText('Unknown ISO'), { shiftKey: true });
  expect(useLibraryStore.getState().filterCriteria.metadata?.iso).toEqual(['800', '1600', '3200', '6400', '']);
});

it('lists focal lengths in millimetres with counts in their order, a click choosing one', async () => {
  // The catalog lists whole millimetres ascending, the photographs without one last.
  mockInvoke.mockResolvedValue({
    focalLength: [
      { value: '24', count: 12 },
      { value: '50', count: 30 },
      { value: '105', count: 4 },
      { value: '', count: 2 }
    ]
  });
  render(<StudioMetadataFilter />);
  await counted();
  const column = within(screen.getByRole('group', { name: 'Focal length' }));
  const labels = () =>
    column
      .getAllByRole('button')
      .filter((button) => button.hasAttribute('aria-pressed'))
      .slice(1)
      .map((b) => b.textContent);
  expect(labels()).toEqual(['24 mm12', '50 mm30', '105 mm4', 'Unknown focal length2']);
  // Choosing one filters the grid as a camera does; the count is the photographs it finds.
  fireEvent.click(column.getByText('50 mm'));
  expect(useLibraryStore.getState().filterCriteria.metadata).toEqual({ focalLength: ['50'] });
  await counted();
  // The condition compares the number, not the text.
  const args = mockInvoke.mock.calls.at(-1)?.[1] as {
    requests: { field: string; rule: { rules: { field: string; op: string; value: unknown }[] } }[];
  };
  const focal = (field: string) =>
    (args.requests.find((r) => r.field === field)!.rule.rules as { field: string }[]).filter(
      (r) => r.field === 'focalLength'
    );
  // The focal length list leaves out its own choice (its counts say what
  // choosing another value adds: it is not counted again); every other
  // list narrows by it.
  expect(args.requests.find((r) => r.field === 'focalLength')).toBeUndefined();
  expect(focal('camera')).toEqual([{ field: 'focalLength', op: 'is', value: 50 }]);
  // The photographs without a focal length are chosen as such.
  fireEvent.click(column.getByText('Unknown focal length'));
  expect(useLibraryStore.getState().filterCriteria.metadata?.focalLength).toEqual(['50', '']);
  await counted();
  // Its own list leaves out its own choice: both values are offered again,
  // as counted before.
  const next = (
    mockInvoke.mock.calls.at(-1)?.[1] as {
      requests: { field: string; rule: { rules: { field: string }[] } }[];
    }
  ).requests;
  expect(next.find((r) => r.field === 'focalLength')).toBeUndefined();
  expect(labels()).toEqual(['24 mm12', '50 mm30', '105 mm4', 'Unknown focal length2']);
});

it('lists capture dates by year, month and day, a year chosen in one click, its months and days on demand', async () => {
  mockInvoke.mockResolvedValue({
    captureDate: [
      { value: '2025-03-01', count: 2 },
      { value: '2024-11-08', count: 1 },
      { value: '2024-11-07', count: 4 },
      { value: '2024-02-10', count: 4 },
      { value: '2023-07-04', count: 1 },
      { value: '', count: 3 }
    ]
  });
  render(<StudioMetadataFilter />);
  await counted();
  const dates = within(screen.getByRole('group', { name: 'Capture date' }));
  const chosen = () => useLibraryStore.getState().filterCriteria.metadata?.captureDate;
  // Years with the sum of their days; months hidden until asked for.
  expect(dates.getByText('2024').closest('button')!.textContent).toContain('9');
  expect(dates.queryByText('November')).toBeNull();
  fireEvent.click(dates.getByText('2024'));
  expect(chosen()).toEqual(['2024']);
  fireEvent.click(dates.getByLabelText('Show the months of 2024'));
  expect(dates.getByText('November').closest('button')!.getAttribute('aria-pressed')).toBe('true');
  expect(dates.getByText('November').closest('button')!.textContent).toContain('5');
  fireEvent.click(dates.getByLabelText('Show the days of November 2024'));
  const day = dates.getByLabelText('Nov 7, 2024 4');
  expect(day.getAttribute('aria-pressed')).toBe('true');
  // A day of the chosen year taken back: the year stays chosen without that
  // day (days another filter hides stay chosen).
  fireEvent.click(day);
  expect(chosen()).toEqual(['2024', '!2024-11-07']);
  expect(day.getAttribute('aria-pressed')).toBe('false');
  expect(dates.getByText('November').closest('button')!.getAttribute('aria-pressed')).toBe('true');
  // Chosen again: the exception goes.
  fireEvent.click(day);
  expect(chosen()).toEqual(['2024']);
  // The month taken out of the year, one of its days chosen back.
  fireEvent.click(dates.getByText('November'));
  expect(chosen()).toEqual(['2024', '!2024-11']);
  fireEvent.click(day);
  expect(chosen()).toEqual(['2024', '!2024-11', '2024-11-07']);
  // The year taken back: the day chosen on its own stays.
  fireEvent.click(dates.getByText('2024'));
  expect(chosen()).toEqual(['2024-11-07']);
  fireEvent.click(dates.getByText('November'));
  expect(chosen()).toEqual(['2024-11']);
  // Shift-click over years chooses the years between.
  fireEvent.click(dates.getByText('2025'));
  fireEvent.click(dates.getByText('2023'), { shiftKey: true });
  expect(chosen()).toEqual(['2025', '2024', '2023']);
  await counted();
  // A day chosen asks the catalog for that day.
  fireEvent.click(dates.getByText(/^All/));
  fireEvent.click(dates.getByLabelText('Nov 7, 2024 4'));
  await counted();
  const { requests } = mockInvoke.mock.calls.at(-1)![1] as { requests: { field: string; rule: unknown }[] };
  expect(JSON.stringify(requests.find((r) => r.field === 'camera')?.rule)).toContain(
    JSON.stringify({ field: 'captureDate', op: 'is', value: '2024-11-07' })
  );
});

it('takes "no value" as either end of a range of years, months or days', () => {
  const rows = dateRows(
    ['2025-03-01', '2024-05-02', '2024-05-01', '2023-01-09', ''].map((value) => ({ value, count: 1 }))
  );
  const shown = rows.flatMap((row) =>
    row.value === '2024' ? [row, ...row.children!, ...row.children![0].children!] : [row]
  );
  expect(shown.map((r) => r.value)).toEqual(['2025', '2024', '2024-05', '2024-05-02', '2024-05-01', '2023', '']);
  expect(rangeOf(shown, '2025', '')).toEqual(['2025', '2024', '2023', '']);
  expect(rangeOf(shown, '', '2024')).toEqual(['2024', '2023', '']);
  expect(rangeOf(shown, '2024-05-02', '')).toEqual(['2024-05-02', '2024-05-01', '']);
  expect(rangeOf(shown, '2025', '2024-05')).toBeNull();
});

it('keeps a chosen value no photograph has any more in its place, so a range still follows the order', async () => {
  mockInvoke.mockResolvedValue({
    iso: [
      { value: '800', count: 2 },
      { value: '1600', count: 4 }
    ]
  });
  render(<StudioMetadataFilter />);
  await counted();
  fireEvent.click(within(screen.getByRole('group', { name: 'ISO' })).getByText('ISO 800'));
  // The lists change (another choice, a write) and no photograph has ISO
  // 800 any more: it stays listed at 0, between 400 and 1600.
  mockInvoke.mockResolvedValue({
    iso: ['400', '1600', '3200', '6400'].map((value) => ({ value, count: 1 }))
  });
  act(() => catalogChanged());
  await counted();
  const iso = within(screen.getByRole('group', { name: 'ISO' }));
  expect(iso.getAllByText(/^ISO \d+$/).map((label) => label.textContent)).toEqual([
    'ISO 400',
    'ISO 800',
    'ISO 1600',
    'ISO 3200',
    'ISO 6400'
  ]);
  fireEvent.click(iso.getByText('ISO 3200'), { shiftKey: true });
  expect(useLibraryStore.getState().filterCriteria.metadata?.iso).toEqual(['800', '1600', '3200']);
});

it('keeps a chosen year no photograph has any more among the years, a range across it', async () => {
  mockInvoke.mockResolvedValue({
    captureDate: ['2024-05-01', '2023-02-01', '2022-01-01'].map((value) => ({ value, count: 1 }))
  });
  render(<StudioMetadataFilter />);
  await counted();
  fireEvent.click(within(screen.getByRole('group', { name: 'Capture date' })).getByText('2023'));
  mockInvoke.mockResolvedValue({ captureDate: ['2024-05-01', '2022-01-01'].map((value) => ({ value, count: 1 })) });
  act(() => catalogChanged());
  await counted();
  const dates = within(screen.getByRole('group', { name: 'Capture date' }));
  expect(dates.getAllByText(/^\d{4}$/).map((label) => label.textContent)).toEqual(['2024', '2023', '2022']);
  fireEvent.click(dates.getByText('2022'), { shiftKey: true });
  expect(useLibraryStore.getState().filterCriteria.metadata?.captureDate).toEqual(['2023', '2022']);
});

it('passes Trash folder context for counts, but never for an album', async () => {
  useLibraryStore.setState({ currentFolderPath: '/job/Trash' });
  const { rerender } = render(<StudioMetadataFilter />);
  await counted();
  expect(mockInvoke).toHaveBeenLastCalledWith('session_facets', expect.objectContaining({ listed: '/job/Trash' }));
  act(() => useLibraryStore.setState({ activeAlbumId: 'session-album:p' }));
  rerender(<StudioMetadataFilter />);
  await counted();
  expect(mockInvoke).toHaveBeenLastCalledWith('session_facets', expect.objectContaining({ listed: null }));
});

it('labels AI facts and preserves unfamiliar source-type values', () => {
  const t = i18n.t.bind(i18n);
  expect(facetLabel('ai', 'generated', t)).toBe('Generated areas');
  expect(facetLabel('ai', 'pendingDetection', t)).toBe('AI selection not detected yet');
  expect(facetLabel('ai', '', t)).toBe('No AI edits');
  expect(facetLabel('sourceType', 'trainedAlgorithmicMedia', t)).toBe('Generated by AI');
  expect(facetLabel('sourceType', '', t)).toBe('Not stated');
  expect(facetLabel('sourceType', 'custom-code', t)).toBe('custom-code');
});

it('chooses overlapping AI facts without showing a misleading summed photo count', async () => {
  mockInvoke.mockResolvedValue({
    ai: [
      { value: 'generated', count: 2 },
      { value: 'fillMoebius', count: 2 }
    ]
  });
  render(<StudioMetadataFilter />);
  await counted();
  const ai = within(screen.getByRole('group', { name: 'AI edits' }));
  expect(ai.getByText(/^All/).closest('button')!.querySelector('small')).toBeNull();
  fireEvent.click(ai.getByText('Generated areas'));
  expect(useLibraryStore.getState().filterCriteria.metadata).toEqual({ ai: ['generated'] });
  await counted();
  const { requests } = mockInvoke.mock.calls.at(-1)![1] as { requests: { field: string; rule: unknown }[] };
  expect(requests.find((r) => r.field === 'ai')).toBeUndefined();
  expect(JSON.stringify(requests.find((r) => r.field === 'camera')?.rule)).toContain('"generated"');
});

it('starts with the date, camera, lens and keyword columns, any column taking another field', async () => {
  useMetadataBrowserStore.setState({ columns: [...DEFAULT_COLUMNS] });
  render(<StudioMetadataFilter />);
  await counted();
  const { requests } = mockInvoke.mock.calls.at(-1)![1] as { requests: { field: string }[] };
  // Only the columns shown are counted.
  expect(requests.map((r) => r.field)).toEqual(['captureDate', 'camera', 'lens', 'keyword']);
  expect(screen.queryByRole('group', { name: 'ISO' })).toBeNull();
  // A choice in the keyword column, then the column shows ISO instead: the
  // keyword choice leaves with it (nothing filters unseen).
  act(() => useLibraryStore.getState().setFilterCriteria({ metadata: { keyword: ['bride'] } }));
  fireEvent.change(screen.getByLabelText('Keyword column: show another field'), { target: { value: 'iso' } });
  expect(useMetadataBrowserStore.getState().columns).toEqual(['captureDate', 'camera', 'lens', 'iso']);
  expect(useLibraryStore.getState().filterCriteria.metadata).toEqual({ keyword: [] });
  await counted();
  const next = (mockInvoke.mock.calls.at(-1)![1] as { requests: { field: string }[] }).requests;
  expect(next.map((r) => r.field)).toEqual(['iso']);
  fireEvent.click(screen.getByLabelText('Add a column'));
  expect(useMetadataBrowserStore.getState().columns).toHaveLength(5);
  fireEvent.click(screen.getByLabelText('Remove the Lens column'));
  expect(useMetadataBrowserStore.getState().columns).not.toContain('lens');
});

it('shows the chosen values as chips while the browser is closed, each taken back by its ×', () => {
  useMetadataBrowserStore.setState({ open: false, columns: [...DEFAULT_COLUMNS] });
  useLibraryStore.getState().setFilterCriteria({ metadata: { camera: ['ILCE-7M4'], captureDate: ['2026-11-07'] } });
  const onOpen = vi.fn();
  render(<StudioMetadataChips onOpen={onOpen} />);
  const chips = within(screen.getByRole('group', { name: 'Chosen metadata' }));
  expect(chips.getByText('Capture date: Nov 7, 2026')).toBeTruthy();
  fireEvent.click(chips.getByText('Camera: ILCE-7M4'));
  expect(onOpen).toHaveBeenCalled();
  fireEvent.click(chips.getByLabelText('Take back Camera: ILCE-7M4'));
  expect(useLibraryStore.getState().filterCriteria.metadata).toEqual({ camera: [], captureDate: ['2026-11-07'] });
  // Open, the browser shows its columns' choices; a choice of a field not
  // in a column stays a chip.
  act(() => {
    useMetadataBrowserStore.setState({ open: true });
    useLibraryStore.getState().setFilterCriteria({ metadata: { captureDate: ['2026-11-07'], iso: ['800'] } });
  });
  expect(screen.queryByText('Capture date: Nov 7, 2026')).toBeNull();
  expect(screen.getByText('ISO: ISO 800')).toBeTruthy();
});

it('remembers the browser per library: open, columns and choice come back with the library', () => {
  localStorage.clear();
  function Host() {
    useMetadataBrowserMemory();
    return null;
  }
  render(<Host />);
  act(() => {
    useMetadataBrowserStore.setState({ open: true, columns: ['captureDate', 'iso'] });
    useLibraryStore.getState().setFilterCriteria({ metadata: { iso: ['800'] } });
  });
  expect(rememberedBrowser('/job')).toEqual({
    open: true,
    columns: ['captureDate', 'iso'],
    selection: { iso: ['800'] }
  });
  // Another library: its own (here: never opened, so closed and nothing chosen).
  act(() => useLibraryStore.setState({ sessionDirectory: '/other' }));
  expect(useMetadataBrowserStore.getState()).toMatchObject({
    directory: '/other',
    open: false,
    columns: DEFAULT_COLUMNS
  });
  expect(useLibraryStore.getState().filterCriteria.metadata).toEqual({});
  expect(rememberedBrowser('/job').selection).toEqual({ iso: ['800'] });
  act(() => useLibraryStore.setState({ sessionDirectory: '/job' }));
  expect(useMetadataBrowserStore.getState()).toMatchObject({ open: true, columns: ['captureDate', 'iso'] });
  expect(useLibraryStore.getState().filterCriteria.metadata).toEqual({ iso: ['800'] });
});

it('takes a choice back to the counts from before it without counting again', async () => {
  render(<StudioMetadataFilter />);
  await counted();
  const camera = within(screen.getByRole('group', { name: 'Camera' }));
  fireEvent.click(camera.getByText('X-T4'));
  await counted();
  const calls = mockInvoke.mock.calls.length;
  fireEvent.click(camera.getByText('X-T4'));
  await counted();
  expect(useLibraryStore.getState().filterCriteria.metadata).toEqual({ camera: [] });
  expect(mockInvoke.mock.calls.length).toBe(calls);
  expect(within(screen.getByRole('group', { name: 'Aperture' })).getByText('f/2.8')).toBeTruthy();
  // After a catalog write the earlier counts are not used again.
  act(() => catalogChanged());
  await counted();
  expect(mockInvoke.mock.calls.length).toBe(calls + 1);
});

it('keeps a chosen month whole when one of its days is taken back, whatever another filter hides', async () => {
  // Days of November another camera has are not listed now.
  mockInvoke.mockResolvedValue({ captureDate: [{ value: '2024-11-07', count: 4 }] });
  useMetadataBrowserStore.setState({ columns: ['captureDate', 'camera'] });
  useLibraryStore.getState().setFilterCriteria({ metadata: { captureDate: ['2024-11'], camera: ['X-T4'] } });
  render(<StudioMetadataFilter />);
  await counted();
  const dates = within(screen.getByRole('group', { name: 'Capture date' }));
  // The chosen month's year opens (nothing chosen is out of sight).
  fireEvent.click(dates.getByLabelText('Show the days of November 2024'));
  fireEvent.click(dates.getByLabelText('Nov 7, 2024 4'));
  act(() =>
    useLibraryStore
      .getState()
      .setFilterCriteria({ metadata: { ...useLibraryStore.getState().filterCriteria.metadata, camera: [] } })
  );
  await counted();
  const { requests } = mockInvoke.mock.calls.at(-1)![1] as { requests: { field: string; rule: unknown }[] };
  // November without its 7th, not just the days listed while X-T4 was chosen.
  expect(JSON.stringify(requests.find((r) => r.field === 'camera')?.rule)).toContain(
    JSON.stringify({
      combine: 'all',
      rules: [
        { field: 'captureDate', op: 'between', value: ['2024-11-01', '2024-11-30'] },
        { combine: 'none', rules: [{ field: 'captureDate', op: 'is', value: '2024-11-07' }] }
      ]
    })
  );
});

it('opens the years and months that hold a choice, so a chosen day shows', async () => {
  mockInvoke.mockResolvedValue({ captureDate: [{ value: '2024-11-07', count: 4 }] });
  useMetadataBrowserStore.setState({ columns: ['captureDate'] });
  useLibraryStore.getState().setFilterCriteria({ metadata: { captureDate: ['2024-11-07'] } });
  render(<StudioMetadataFilter />);
  await counted();
  const day = within(screen.getByRole('group', { name: 'Capture date' })).getByLabelText('Nov 7, 2024 4');
  expect(day.getAttribute('aria-pressed')).toBe('true');
});

it('shows a long choice as one chip and runs of days as ranges', () => {
  const days = ['2024-11-01', '2024-11-02', '2024-11-03', '2024-11-05'];
  useMetadataBrowserStore.setState({ open: false });
  useLibraryStore.getState().setFilterCriteria({ metadata: { captureDate: days } });
  render(<StudioMetadataChips />);
  fireEvent.click(screen.getByLabelText('Take back Capture date: 4 chosen'));
  expect(useLibraryStore.getState().filterCriteria.metadata).toEqual({ captureDate: [] });
  expect(selectionRules({ captureDate: days })).toEqual([
    {
      combine: 'any',
      rules: [
        { field: 'captureDate', op: 'between', value: ['2024-11-01', '2024-11-03'] },
        { field: 'captureDate', op: 'is', value: '2024-11-05' }
      ]
    }
  ]);
  // A taken-back day is shown as such.
  cleanup();
  useLibraryStore.getState().setFilterCriteria({ metadata: { captureDate: ['2024-11', '!2024-11-07'] } });
  render(<StudioMetadataChips />);
  expect(screen.getByText('Capture date: not Nov 7, 2024')).toBeTruthy();
});

it('takes a month back with its taken-back days, keeps a taken-back day listed and reads "!" as a keyword elsewhere', async () => {
  useMetadataBrowserStore.setState({ open: false });
  useLibraryStore.getState().setFilterCriteria({
    metadata: { captureDate: ['2024-11', '!2024-11-07'], keyword: ['!Review'] }
  });
  render(<StudioMetadataChips />);
  expect(screen.getByText('Keyword: !Review')).toBeTruthy();
  fireEvent.click(screen.getByLabelText('Take back Capture date: November 2024'));
  expect(useLibraryStore.getState().filterCriteria.metadata?.captureDate).toEqual([]);
  cleanup();
  // A taken-back day no photograph of the other filters has: listed at 0.
  mockInvoke.mockResolvedValue({ captureDate: [{ value: '2024-11-08', count: 2 }] });
  useMetadataBrowserStore.setState({ open: true, columns: ['captureDate'] });
  useLibraryStore.getState().setFilterCriteria({ metadata: { captureDate: ['2024-11', '!2024-11-07'] } });
  render(<StudioMetadataFilter />);
  await counted();
  const day = within(screen.getByRole('group', { name: 'Capture date' })).getByLabelText('Nov 7, 2024 0');
  expect(day.getAttribute('aria-pressed')).toBe('false');
});

it('turns a choice of more than 400 separate days into the span from first to last day', () => {
  const days = Array.from({ length: 501 }, (_, i) => new Date(Date.UTC(2020, 0, 1 + 2 * i)).toISOString().slice(0, 10));
  expect(selectionRules({ captureDate: days })).toEqual([
    { field: 'captureDate', op: 'between', value: [days[0], days[500]] }
  ]);
});

it('renders only the clicked column at a click, the others when their counts change (METW1)', async () => {
  mockInvoke.mockImplementation(async (_command, args) => {
    const { requests } = args as { requests: { field: string }[] };
    // Each answer new arrays, as from the catalog.
    return Object.fromEntries(
      requests.map(({ field }) => [
        field,
        field === 'camera'
          ? [
              { value: 'ILCE-7RM4', count: 120 },
              { value: 'X-T4', count: 30 }
            ]
          : field === 'keyword'
            ? [{ value: 'bride', count: 9 }]
            : field === 'captureDate'
              ? [{ value: '2026-10-07', count: 150 }]
              : []
      ])
    );
  });
  useMetadataBrowserStore.setState({ columns: ['captureDate', 'camera', 'lens', 'keyword'] });
  render(<StudioMetadataFilter />);
  await counted();
  keywordRenders.mockClear();
  // The click: the camera column shows its choice; the keyword column
  // waits for its new counts.
  fireEvent.click(within(screen.getByRole('group', { name: 'Camera' })).getByText('X-T4'));
  expect(
    within(screen.getByRole('group', { name: 'Camera' }))
      .getByText('X-T4')
      .closest('button')
      ?.getAttribute('aria-pressed')
  ).toBe('true');
  expect(keywordRenders).not.toHaveBeenCalled();
  await counted();
  // Its counts within the camera came: once.
  expect(keywordRenders).toHaveBeenCalledTimes(1);
  // Taken back: the counts from before show at once, the keyword column's
  // kept list unchanged since then renders once (its list changed back).
  keywordRenders.mockClear();
  const asked = mockInvoke.mock.calls.length;
  fireEvent.click(within(screen.getByRole('group', { name: 'Camera' })).getByText('X-T4'));
  await counted();
  expect(mockInvoke.mock.calls.length).toBe(asked);
  expect(keywordRenders).toHaveBeenCalledTimes(1);
  // A year opened in the date tree renders no other column.
  keywordRenders.mockClear();
  const date = screen.getByRole('group', { name: 'Capture date' });
  fireEvent.click(within(date).getAllByRole('button', { expanded: false })[0]);
  expect(within(date).getAllByRole('button', { expanded: true })).toHaveLength(1);
  expect(keywordRenders).not.toHaveBeenCalled();
});
