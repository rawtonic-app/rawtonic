import '../../i18n';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import IngestPreviewGrid, {
  createThumbnailQueue,
  thumbnailConcurrency,
  type IngestCandidate
} from './IngestPreviewGrid';
import type { LargePreview } from './IngestLoupe';
import { sortByName, sortByTime, toggleDay, type CaptureStamp } from './ingestOrder';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

afterEach(() => {
  cleanup();
  window.localStorage.clear();
});

const files = (count: number, duplicates: number[] = []): IngestCandidate[] =>
  Array.from({ length: count }, (_, i) => ({
    path: `/Volumes/CARD/DCIM/100MSDCF/DSC0${String(i).padStart(4, '0')}.ARW`,
    size: 25_000_000,
    duplicate: duplicates.includes(i)
  }));

function Harness({
  list,
  load,
  onChange,
  times,
  initial,
  preview
}: {
  list: IngestCandidate[];
  load: (path: string) => Promise<string | null>;
  onChange?: (selected: Set<string>) => void;
  times?: (paths: string[]) => Promise<(CaptureStamp | null)[]>;
  initial?: string[];
  preview?: (path: string) => Promise<LargePreview>;
}) {
  const [selected, setSelected] = useState(
    () => new Set(initial ?? list.filter((file) => !file.duplicate).map((file) => file.path))
  );
  return (
    <IngestPreviewGrid
      files={list}
      selected={selected}
      loadTimes={times ?? (async (paths) => paths.map(() => null))}
      loadThumbnail={load}
      loadPreview={preview}
      onSelectedChange={(next) => {
        setSelected(next);
        onChange?.(next);
      }}
    />
  );
}

describe('Ingest preview grid', () => {
  it('shows each photograph with a checkbox, the count and size of the selection, and marks duplicates unchecked', async () => {
    const load = vi.fn(async (path: string) => `blob:${path}`);
    render(<Harness list={files(3, [1])} load={load} />);
    const tiles = screen.getAllByRole('checkbox');
    expect(tiles).toHaveLength(3);
    expect(tiles.map((tile) => tile.getAttribute('aria-checked'))).toEqual(['true', 'false', 'true']);
    expect(screen.getByText('In library')).toBeTruthy();
    expect(screen.getByRole('status').textContent).toContain(
      '2 of 3 photos selected · 50.0 MB · 1 already in the library'
    );
    await waitFor(() => expect(document.querySelectorAll('img')).toHaveLength(3));
    expect(document.querySelector('img')?.getAttribute('src')).toMatch(/^blob:/);
  });

  it('selects all, none, single photographs and Shift-click ranges; only checked ones count', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<Harness list={files(5, [4])} load={async () => null} onChange={onChange} />);
    await user.click(screen.getByRole('button', { name: 'Select none' }));
    expect(screen.getByRole('status').textContent).toContain('0 of 5 photos selected');
    await user.click(screen.getByRole('checkbox', { name: 'DSC00001.ARW' }));
    await user.keyboard('{Shift>}');
    await user.click(screen.getByRole('checkbox', { name: 'DSC00003.ARW' }));
    await user.keyboard('{/Shift}');
    expect(screen.getAllByRole('checkbox').map((tile) => tile.getAttribute('aria-checked'))).toEqual([
      'false',
      'true',
      'true',
      'true',
      'false'
    ]);
    expect(screen.getByRole('status').textContent).toContain('3 of 5 photos selected · 75.0 MB');
    await user.click(screen.getByRole('checkbox', { name: 'DSC00002.ARW' }));
    expect(screen.getByRole('checkbox', { name: 'DSC00002.ARW' }).getAttribute('aria-checked')).toBe('false');
    await user.click(screen.getByRole('button', { name: 'Select all' }));
    expect(screen.getByRole('status').textContent).toContain('5 of 5 photos selected · 125 MB');
    expect([...onChange.mock.calls.at(-1)![0]]).toHaveLength(5);
  });

  it('draws only the visible rows of hundreds of photographs and makes previews only for them', async () => {
    const load = vi.fn(async () => null);
    render(<Harness list={files(600)} load={load} />);
    const drawn = screen.getAllByRole('checkbox').length;
    expect(drawn).toBeGreaterThan(0);
    expect(drawn).toBeLessThan(60);
    await waitFor(() => expect(load).toHaveBeenCalledTimes(drawn));
    expect(screen.getByRole('status').textContent).toContain('600 of 600 photos selected · 15.0 GB');
  });
});

describe('thumbnail queue', () => {
  it('makes a few previews at a time and drops requests whose tile left before their turn', async () => {
    const resolvers: (() => void)[] = [];
    const load = vi.fn(
      (path: string) => new Promise<string | null>((resolve) => resolvers.push(() => resolve(`blob:${path}`)))
    );
    const queue = createThumbnailQueue(load, 2);
    const done: (string | null)[] = [];
    for (const path of ['a', 'b', 'c', 'd']) void queue.request(path).then((url) => done.push(url));
    expect(load).toHaveBeenCalledTimes(2);
    queue.release('c');
    await act(async () => resolvers.shift()!());
    expect(load).toHaveBeenCalledTimes(3);
    expect(load.mock.calls.map((call) => call[0])).toEqual(['a', 'b', 'd']);
    await act(async () => {
      resolvers.shift()!();
      resolvers.shift()!();
    });
    expect(done).toEqual(['blob:a', 'blob:b', 'blob:d']);
  });

  it('makes one preview per core but one, 2 to 8 at a time', () => {
    expect(thumbnailConcurrency(12)).toBe(8);
    expect(thumbnailConcurrency(6)).toBe(5);
    expect(thumbnailConcurrency(2)).toBe(2);
    expect(thumbnailConcurrency(0)).toBe(3);
  });
});

it('opens the large view with Space without ticking or unticking the photo (as in the Library)', async () => {
  const user = userEvent.setup();
  render(<Harness list={files(1)} load={async () => null} />);
  const checkbox = screen.getByRole('checkbox');
  checkbox.focus();
  await user.keyboard(' ');
  expect(screen.queryByRole('region', { name: 'Large view' })).toBeTruthy();
  expect(checkbox.getAttribute('aria-checked')).toBe('true');
  await user.keyboard(' ');
  expect(screen.queryByRole('region', { name: 'Large view' })).toBeNull();
  expect(checkbox.getAttribute('aria-checked')).toBe('true');
});

const stamp = (time: string, dateSource: CaptureStamp['dateSource'] = 'original'): CaptureStamp => ({
  time,
  dateSource
});
// Scan order 0..5; by time: 3, 1, 2, 0, 4 and the unreadable 5 last.
const STAMPS: (CaptureStamp | null)[] = [
  stamp('2026-10-02T09:00:00'),
  stamp('2026-10-01T18:00:00'),
  stamp('2026-10-02T08:00:00'),
  stamp('2026-10-01T10:00:00', 'modified'),
  stamp('2026-10-03T07:00:00'),
  null
];
const readTimes = vi.fn(async (paths: string[]) => paths.map((path) => STAMPS[Number(path.match(/(\d+)\.ARW$/)![1])]));
const tileNames = () =>
  [...document.querySelectorAll('[data-index]')].map((tile) => tile.getAttribute('aria-label')!.replace('.ARW', ''));
const day = (pattern: RegExp) => screen.getByRole('checkbox', { name: pattern });

describe('Ingest preview grid by capture time', () => {
  it('shows the scan order at once, then lists by capture time under a header per day', async () => {
    let finish: (stamps: (CaptureStamp | null)[]) => void = () => {};
    const slow = (paths: string[]) =>
      new Promise<(CaptureStamp | null)[]>((resolve) => (finish = resolve)).then(() =>
        paths.map((p) => STAMPS[Number(p.match(/(\d+)\.ARW$/)![1])])
      );
    render(<Harness list={files(6)} load={async () => null} times={slow} />);
    expect(tileNames()).toEqual(['DSC00000', 'DSC00001', 'DSC00002', 'DSC00003', 'DSC00004', 'DSC00005']);
    expect(screen.getByText(/Reading capture times… 0 of 6/)).toBeTruthy();
    expect(screen.queryByRole('checkbox', { name: /Select all photos of/ })).toBeNull();
    await act(async () => finish([]));
    await waitFor(() => expect(tileNames()).toEqual(['DSC00003', 'DSC00001', 'DSC00002', 'DSC00000', 'DSC00004']));
    expect(screen.queryByText(/Reading capture times/)).toBeNull();
    expect(screen.getByText('Thursday, October 1, 2026')).toBeTruthy();
    expect(screen.getByText('Friday, October 2, 2026')).toBeTruthy();
    expect(screen.getByText('Saturday, October 3, 2026')).toBeTruthy();
    // The unreadable photograph (its group "No date") is below the window of a short grid.
    // Two of the three photographs of the first days are 2 and 1: counts and the file-date note.
    expect(screen.getAllByText('2 photos')).toHaveLength(2);
    expect(screen.getAllByText('1 photo')).toHaveLength(1);
    expect(screen.getAllByText('includes file dates')).toHaveLength(1);
  });

  it('a day header checks all photographs of its day, shows a mix, and clears the day again', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <Harness
        list={files(6)}
        load={async () => null}
        times={readTimes}
        initial={['/Volumes/CARD/DCIM/100MSDCF/DSC00004.ARW']}
        onChange={onChange}
      />
    );
    const first = await screen.findByRole('checkbox', { name: /Select all photos of .*October 1, 2026/ });
    const second = day(/Select all photos of .*October 2, 2026/);
    expect([first, second].map((box) => box.getAttribute('aria-checked'))).toEqual(['false', 'false']);
    await user.click(first);
    expect(first.getAttribute('aria-checked')).toBe('true');
    expect(screen.getByRole('status').textContent).toContain('3 of 6 photos selected');
    // A photograph of the second day alone makes it mixed; one more click completes it.
    await user.click(screen.getByRole('checkbox', { name: 'DSC00002.ARW' }));
    expect(second.getAttribute('aria-checked')).toBe('mixed');
    await user.click(second);
    expect(second.getAttribute('aria-checked')).toBe('true');
    expect(screen.getByRole('status').textContent).toContain('5 of 6 photos selected');
    // Clearing a full day leaves the rest of the selection alone.
    await user.click(first);
    expect(first.getAttribute('aria-checked')).toBe('false');
    expect(screen.getByRole('status').textContent).toContain('3 of 6 photos selected');
    expect([...onChange.mock.calls.at(-1)![0]].sort()).toEqual([
      '/Volumes/CARD/DCIM/100MSDCF/DSC00000.ARW',
      '/Volumes/CARD/DCIM/100MSDCF/DSC00002.ARW',
      '/Volumes/CARD/DCIM/100MSDCF/DSC00004.ARW'
    ]);
  });

  it('Shift-click ranges follow the shown order, also across days, and the selection survives a re-sort', async () => {
    const user = userEvent.setup();
    render(<Harness list={files(6)} load={async () => null} times={readTimes} initial={[]} />);
    await screen.findByRole('checkbox', { name: /October 1, 2026/ });
    // Shown: 3 1 | 2 0 | 4 | 5. A range from 1 to 0 takes 2 in between, not 3.
    await user.click(screen.getByRole('checkbox', { name: 'DSC00001.ARW' }));
    await user.keyboard('{Shift>}');
    await user.click(screen.getByRole('checkbox', { name: 'DSC00000.ARW' }));
    await user.keyboard('{/Shift}');
    expect(screen.getByRole('status').textContent).toContain('3 of 6 photos selected');
    expect(screen.getByRole('checkbox', { name: 'DSC00003.ARW' }).getAttribute('aria-checked')).toBe('false');
    expect(screen.getByRole('checkbox', { name: 'DSC00002.ARW' }).getAttribute('aria-checked')).toBe('true');

    await user.selectOptions(screen.getByRole('combobox', { name: 'Sort by' }), 'name');
    expect(tileNames()).toEqual(['DSC00000', 'DSC00001', 'DSC00002', 'DSC00003', 'DSC00004', 'DSC00005']);
    expect(screen.queryByRole('checkbox', { name: /Select all photos of/ })).toBeNull();
    expect([...document.querySelectorAll('[data-index]')].map((tile) => tile.getAttribute('aria-checked'))).toEqual([
      'true',
      'true',
      'true',
      'false',
      'false',
      'false'
    ]);
    // The range anchor is the photograph, not its place: 0 to 3 in file-name order.
    await user.keyboard('{Shift>}');
    await user.click(screen.getByRole('checkbox', { name: 'DSC00003.ARW' }));
    await user.keyboard('{/Shift}');
    expect(screen.getByRole('status').textContent).toContain('4 of 6 photos selected');
  });

  it('keeps the large view on its photograph when the sort finishes behind it', async () => {
    const user = userEvent.setup();
    let finish: () => void = () => {};
    const slow = (paths: string[]) =>
      new Promise<void>((resolve) => (finish = resolve)).then(() =>
        paths.map((p) => STAMPS[Number(p.match(/(\d+)\.ARW$/)![1])])
      );
    render(
      <Harness
        list={files(6)}
        load={async () => null}
        times={slow}
        preview={async (path) => ({ url: `blob:large${path}`, info: null })}
      />
    );
    await user.dblClick(screen.getByRole('checkbox', { name: 'DSC00000.ARW' }));
    const view = await screen.findByRole('region', { name: 'Large view' });
    expect(view.textContent).toContain('DSC00000.ARW');
    await act(async () => finish());
    await waitFor(() => expect(tileNames()[0]).toBe('DSC00003'));
    expect(screen.getByRole('region', { name: 'Large view' }).textContent).toContain('DSC00000.ARW');
    // Stepping on goes by the new order: after 0 comes 4.
    await user.click(screen.getByRole('button', { name: 'Next photo' }));
    expect(screen.getByRole('region', { name: 'Large view' }).textContent).toContain('DSC00004.ARW');
  });

  it('orders shots of one second by their fractions, then by name', () => {
    const items = ['/c/B.ARW', '/c/A.ARW', '/c/C.ARW'].map((path) => ({ path }));
    const { ordered } = sortByTime(items, {
      '/c/B.ARW': { ...stamp('2026-10-01T10:00:00'), subsec: '5' },
      '/c/A.ARW': { ...stamp('2026-10-01T10:00:00'), subsec: '42' },
      '/c/C.ARW': { ...stamp('2026-10-01T10:00:00'), subsec: '420' }
    });
    // .5 > .42 = .420; A and C tie (name order).
    expect(ordered.map((item) => item.path)).toEqual(['/c/A.ARW', '/c/C.ARW', '/c/B.ARW']);
  });

  it('marks an EXIF save date like a file date', async () => {
    render(
      <Harness list={files(1)} load={async () => null} times={async () => [stamp('2026-10-01T10:00:00', 'fileDate')]} />
    );
    await screen.findByText('includes file dates');
    expect(screen.getByRole('checkbox', { name: 'DSC00000.ARW' }).getAttribute('title')).toContain(
      'File date 2026-10-01 10:00:00'
    );
  });

  it('keeps the sort choice, capture time first', async () => {
    const user = userEvent.setup();
    const { unmount } = render(<Harness list={files(6)} load={async () => null} times={readTimes} />);
    const sort = await screen.findByRole('combobox', { name: 'Sort by' });
    expect((sort as HTMLSelectElement).value).toBe('time');
    await user.selectOptions(sort, 'name');
    unmount();
    render(<Harness list={files(6)} load={async () => null} times={readTimes} />);
    expect((screen.getByRole('combobox', { name: 'Sort by' }) as HTMLSelectElement).value).toBe('name');
  });

  it('arrow keys skip day headers and stay in the column', async () => {
    const user = userEvent.setup();
    render(<Harness list={files(6)} load={async () => null} times={readTimes} />);
    await screen.findByRole('checkbox', { name: /October 1, 2026/ });
    // Shown: 3 1 | 2 0 | 4 | 5 (a 360 px wide grid holds two tiles in a row).
    screen.getByRole('checkbox', { name: 'DSC00001.ARW' }).focus();
    await user.keyboard('{ArrowDown}');
    expect(document.activeElement?.getAttribute('aria-label')).toBe('DSC00000.ARW');
    await user.keyboard('{ArrowDown}');
    expect(document.activeElement?.getAttribute('aria-label')).toBe('DSC00004.ARW');
    await user.keyboard('{ArrowUp}');
    expect(document.activeElement?.getAttribute('aria-label')).toBe('DSC00002.ARW');
    await user.keyboard('{ArrowRight}');
    expect(document.activeElement?.getAttribute('aria-label')).toBe('DSC00000.ARW');
  });

  it("says in a tile's title when it was taken and whether that is a file date", async () => {
    render(<Harness list={files(6)} load={async () => null} times={readTimes} />);
    await screen.findByRole('checkbox', { name: /October 1, 2026/ });
    expect(screen.getByRole('checkbox', { name: 'DSC00001.ARW' }).getAttribute('title')).toContain(
      'Captured 2026-10-01 18:00:00'
    );
    expect(screen.getByRole('checkbox', { name: 'DSC00003.ARW' }).getAttribute('title')).toContain(
      'File date 2026-10-01 10:00:00 (no capture time in the file)'
    );
  });
});

describe('ordering helpers', () => {
  const items = ['/c/IMG_10.ARW', '/c/IMG_9.ARW', '/d/IMG_9.ARW'].map((path) => ({ path }));
  it('sorts names with numbers by value and breaks ties by path', () => {
    expect(sortByName(items).map((item) => item.path)).toEqual(['/c/IMG_9.ARW', '/d/IMG_9.ARW', '/c/IMG_10.ARW']);
  });

  it('puts equal times in file-name order, unreadable ones last, and splits at midnight', () => {
    const stamps = {
      '/c/IMG_10.ARW': stamp('2026-10-01T23:59:59'),
      '/c/IMG_9.ARW': stamp('2026-10-01T23:59:59'),
      '/d/IMG_9.ARW': null
    };
    const { ordered, groups } = sortByTime(items, stamps);
    expect(ordered.map((item) => item.path)).toEqual(['/c/IMG_9.ARW', '/c/IMG_10.ARW', '/d/IMG_9.ARW']);
    expect(groups.map((group) => [group.key, group.start, group.count])).toEqual([
      ['2026-10-01', 0, 2],
      ['unknown', 2, 1]
    ]);
    expect(
      sortByTime(items, { ...stamps, '/c/IMG_10.ARW': stamp('2026-10-02T00:00:00') }).groups.map((g) => g.key)
    ).toEqual(['2026-10-01', '2026-10-02', 'unknown']);
  });

  it('keeps the scan order, ungrouped, when no time is readable', () => {
    const { ordered, groups } = sortByTime(items, {
      '/c/IMG_10.ARW': null,
      '/c/IMG_9.ARW': null,
      '/d/IMG_9.ARW': null
    });
    expect(ordered).toEqual(items);
    expect(groups).toEqual([{ key: null, start: 0, count: 3, fileDates: false }]);
  });

  it('asks once per batch and stops when the backend returns nothing after an abort (import or eject)', async () => {
    const list = files(40);
    const aborted = vi.fn(async () => [] as (CaptureStamp | null)[]);
    const order = vi.fn();
    render(
      <IngestPreviewGrid
        files={list}
        selected={new Set()}
        loadTimes={aborted}
        loadThumbnail={async () => null}
        onSelectedChange={() => {}}
        onOrderChange={order}
      />
    );
    // 40 photographs in batches of 16: three asks, then the times count as unreadable.
    await waitFor(() => expect(screen.queryByText(/Reading capture times/)).toBeNull());
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 50));
    });
    expect(aborted).toHaveBeenCalledTimes(3);
    // Nothing read: the scan order stays the shown (and import) order.
    expect(order).toHaveBeenLastCalledWith(list.map((file) => file.path));
  });

  it('tells the parent the shown order whenever the sort changes it (capture time before the scan order)', async () => {
    const order = vi.fn();
    render(
      <IngestPreviewGrid
        files={files(6)}
        selected={new Set()}
        loadTimes={readTimes}
        loadThumbnail={async () => null}
        onSelectedChange={() => {}}
        onOrderChange={order}
      />
    );
    await waitFor(() => expect(tileNames()).toEqual(['DSC00003', 'DSC00001', 'DSC00002', 'DSC00000', 'DSC00004']));
    // The parent hears of it in an effect after the tiles are drawn.
    await waitFor(() => {
      const shown = order.mock.calls.at(-1)![0] as string[];
      expect(shown.map((path) => path.replace(/.*\/|\.ARW$/g, ''))).toEqual([
        'DSC00003',
        'DSC00001',
        'DSC00002',
        'DSC00000',
        'DSC00004',
        'DSC00005'
      ]);
    });
  });

  it('toggles a day: all of it on, unless it is all on already', () => {
    expect([...toggleDay(new Set(['x', 'a']), ['a', 'b'])].sort()).toEqual(['a', 'b', 'x']);
    expect([...toggleDay(new Set(['x', 'a', 'b']), ['a', 'b'])]).toEqual(['x']);
  });
});
