// @vitest-environment jsdom
import '../i18n';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { useActivityStore } from '../store/useActivityStore';
import { useLibraryStore } from '../store/useLibraryStore';
import { offerInterruptedBatches, resetInterruptedBatches, type InterruptedBatch } from './interruptedBatches';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('../activity/notify', () => ({ notify: { error: vi.fn(), success: vi.fn(), warn: vi.fn() } }));

const paste: InterruptedBatch = {
  id: 'run-1-0',
  batch: { kind: 'paste' },
  command: 'apply_adjustments_to_paths',
  args: { adjustments: { exposure: 1 }, paste: { source: '/job/Capture/x.ARW' }, style: null },
  startedMs: 1,
  total: 4,
  applied: 2,
  undo: [
    { path: '/job/Capture/a.ARW', before: { exposure: 0 } },
    { path: '/job/Capture/b.ARW', before: null }
  ],
  rest: ['/job/Capture/c.ARW', '/job/Capture/d.ARW']
};

function answer(batches: InterruptedBatch[], calls: [string, unknown][]) {
  vi.mocked(invoke).mockImplementation(async (command: string, args?: unknown) => {
    calls.push([command, args]);
    if (command === 'interrupted_batches') return batches;
    if (command === 'apply_adjustments_to_paths' || command === 'replace_recipes') return { changes: [] };
    return null;
  });
}

const entry = () => useActivityStore.getState().entries.find((e) => e.id.startsWith('batch:interrupted:'));
const action = (label: string) => entry()!.actions!.find((a) => a.label === label)!;

beforeEach(() => {
  vi.clearAllMocks();
  resetInterruptedBatches();
  useActivityStore.setState({ entries: [] });
  useLibraryStore.setState({ sessionDirectory: '/job' });
});

describe('interrupted batches', () => {
  it('says how far a batch got, under Needs attention, once per run', async () => {
    const calls: [string, unknown][] = [];
    answer([paste], calls);
    await offerInterruptedBatches('/job');
    expect(calls[0]).toEqual(['interrupted_batches', { directory: '/job' }]);
    expect(entry()?.status).toBe('warning');
    expect(entry()?.title).toBe('Interrupted: Paste Adjustments applied to 2 of 4 photos');
    expect(entry()?.actions?.map((a) => a.label)).toEqual(['Apply to the rest', 'Undo the applied part', 'Dismiss']);
    useActivityStore.setState({ entries: [] });
    await offerInterruptedBatches('/job');
    expect(entry()).toBeUndefined();
  });

  it('applies the batch to the photographs it did not reach, then forgets it', async () => {
    const calls: [string, unknown][] = [];
    answer([paste], calls);
    const refresh = vi.fn();
    await offerInterruptedBatches('/job', refresh);
    await action('Apply to the rest').run();
    expect(calls).toContainEqual(['apply_adjustments_to_paths', { ...paste.args, paths: paste.rest }]);
    expect(calls.at(-1)).toEqual(['dismiss_interrupted_batch', { id: paste.id }]);
    expect(refresh).toHaveBeenCalled();
  });

  it('writes back the recipes it changed', async () => {
    const calls: [string, unknown][] = [];
    answer([paste], calls);
    await offerInterruptedBatches('/job');
    await action('Undo the applied part').run();
    expect(calls).toContainEqual([
      'replace_recipes',
      {
        changes: [
          { path: '/job/Capture/a.ARW', adjustments: { exposure: 0 } },
          { path: '/job/Capture/b.ARW', adjustments: null }
        ]
      }
    ]);
    expect(calls.at(-1)).toEqual(['dismiss_interrupted_batch', { id: paste.id }]);
  });

  it('gives each photograph its rating back, grouped by value', async () => {
    const calls: [string, unknown][] = [];
    const rating: InterruptedBatch = {
      ...paste,
      id: 'run-1-1',
      batch: { kind: 'rating', rating: 4 },
      command: 'set_rating_for_paths',
      args: { rating: 4, directory: '/job' },
      undo: [
        { path: '/a', before: 1 },
        { path: '/b', before: 0 },
        { path: '/c', before: 1 }
      ]
    };
    answer([rating], calls);
    await offerInterruptedBatches('/job');
    expect(entry()?.title).toBe('Interrupted: Rating 4 applied to 2 of 4 photos');
    const changed = vi.fn();
    window.addEventListener('rawtonic:catalog-changed', changed);
    await action('Undo the applied part').run();
    await new Promise((resolve) => setTimeout(resolve, 0));
    window.removeEventListener('rawtonic:catalog-changed', changed);
    // Two writes, one catalog change: searches and counts are asked once (XMPQ1).
    expect(changed).toHaveBeenCalledTimes(1);
    const rated = calls.filter(([command]) => command === 'set_rating_for_paths').map(([, args]) => args);
    expect(rated).toEqual([
      { paths: ['/a', '/c'], rating: 1, directory: '/job' },
      { paths: ['/b'], rating: 0, directory: '/job' }
    ]);
  });

  it('puts back every keyword a killed delete took, also one it merged into', async () => {
    const calls: [string, unknown][] = [];
    const deleted: InterruptedBatch = {
      ...paste,
      id: 'run-1-2',
      batch: { kind: 'keywordDelete', path: 'Animals' },
      command: 'delete_keyword_for_paths',
      args: { path: 'Animals' },
      // The photograph's keywords before: the automatic `dog` was replaced by
      // the user's `user:dog` the deleted `Animals|dog` merged into.
      undo: [{ path: '/a', before: ['dog', 'user:Animals|dog'] }]
    };
    answer([deleted], calls);
    await offerInterruptedBatches('/job');
    expect(entry()?.title).toBe('Interrupted: Deleting keyword “Animals” applied to 2 of 4 photos');
    await action('Undo the applied part').run();
    const written = calls.filter(([command]) => command.endsWith('_tag_for_paths'));
    expect(written).toEqual([
      ['add_tag_for_paths', { paths: ['/a'], tag: 'dog' }],
      ['add_tag_for_paths', { paths: ['/a'], tag: 'user:Animals|dog' }],
      ['remove_tag_for_paths', { paths: ['/a'], tag: 'user:dog' }]
    ]);
  });

  it('offers the batch again as it is now when its repair fails part way', async () => {
    const calls: [string, unknown][] = [];
    answer([paste], calls);
    await offerInterruptedBatches('/job');
    const now = {
      ...paste,
      applied: 3,
      undo: [...paste.undo, { path: '/job/Capture/c.ARW', before: null }],
      rest: ['/job/Capture/d.ARW']
    };
    vi.mocked(invoke).mockImplementation(async (command: string) => {
      calls.push([command, null]);
      if (command === 'apply_adjustments_to_paths')
        return {
          changes: [{ path: '/job/Capture/c.ARW', before: null, after: {} }],
          failure: { message: 'disk', failed: ['/job/Capture/d.ARW'] }
        };
      if (command === 'interrupted_batches') return [now];
      return null;
    });
    await action('Apply to the rest').run();
    expect(calls.map(([command]) => command)).not.toContain('dismiss_interrupted_batch');
    await vi.waitFor(() => expect(entry()?.title).toBe('Interrupted: Paste Adjustments applied to 3 of 4 photos'));
    expect(entry()?.status).toBe('warning');
  });

  it('repairs only while its own library is open, and withdraws the offer when another opens', async () => {
    const calls: [string, unknown][] = [];
    answer([paste], calls);
    await offerInterruptedBatches('/job');
    const offeredEntry = entry()!;
    useLibraryStore.setState({ sessionDirectory: '/other' });
    // A click on the entry still on screen writes nothing into the other library.
    await offeredEntry.actions!.find((a) => a.label === 'Apply to the rest')!.run();
    expect(calls.map(([command]) => command)).not.toContain('apply_adjustments_to_paths');
    answer([], calls);
    await offerInterruptedBatches('/other');
    expect(entry()).toBeUndefined();
    // Offered again when its library opens again.
    answer([paste], calls);
    useLibraryStore.setState({ sessionDirectory: '/job' });
    await offerInterruptedBatches('/job');
    expect(entry()?.title).toBe('Interrupted: Paste Adjustments applied to 2 of 4 photos');
  });

  it('forgets the batch when its entry is closed, as Dismiss does', async () => {
    const calls: [string, unknown][] = [];
    answer([paste], calls);
    await offerInterruptedBatches('/job');
    useActivityStore.getState().dismiss(entry()!.id);
    await vi.waitFor(() => expect(calls.at(-1)).toEqual(['dismiss_interrupted_batch', { id: paste.id }]));
    expect(entry()).toBeUndefined();
  });

  it('forgets a batch that reached every photograph before the kill', async () => {
    const calls: [string, unknown][] = [];
    answer([{ ...paste, rest: [], applied: 4 }], calls);
    await offerInterruptedBatches('/job');
    expect(entry()).toBeUndefined();
    expect(calls).toContainEqual(['dismiss_interrupted_batch', { id: paste.id }]);
  });

  it('offers nothing of a library that is no longer open', async () => {
    const calls: [string, unknown][] = [];
    answer([paste], calls);
    const listed = offerInterruptedBatches('/job');
    useLibraryStore.setState({ sessionDirectory: '/other' });
    await listed;
    expect(entry()).toBeUndefined();
  });
});
