import { createElement } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { toast } from 'react-toastify';
import { CONFIRMATION_MS, FAILURE_MS, notify, plainText } from './notify';
import { resetActivityStore, useActivityStore } from '../store/useActivityStore';
import '../i18n';

vi.mock('react-toastify', () => ({
  toast: {
    success: vi.fn(),
    info: vi.fn(),
    error: vi.fn(),
    warn: vi.fn(),
    dismiss: vi.fn(),
    isActive: vi.fn(() => false),
    update: vi.fn()
  }
}));

const entries = () => useActivityStore.getState().entries;

beforeEach(() => {
  resetActivityStore();
  // Resetting dismisses the toasts of the last test's entries: not part of this one.
  vi.clearAllMocks();
});
afterEach(() => vi.clearAllMocks());

it('puts a failure under Needs attention and toasts it as well, a warning in the centre only', () => {
  notify.error('Failed to move 2 files: disk full');
  notify.warn('3 XMP files were changed by another program');
  expect(entries().map((e) => [e.status, e.title])).toEqual([
    ['failure', 'Failed to move 2 files: disk full'],
    ['warning', '3 XMP files were changed by another program']
  ]);
  expect(toast.error).toHaveBeenCalledTimes(1);
  expect(toast.error).toHaveBeenCalledWith(
    'Failed to move 2 files: disk full',
    expect.objectContaining({ autoClose: FAILURE_MS, toastId: expect.stringContaining(entries()[0].id) })
  );
  expect(toast.warn).not.toHaveBeenCalled();
});

it('toasts nothing for a failure of background work, only the activity centre has it', () => {
  notify.error('Download of IMG_0001.NEF failed', { source: 'tether', background: true });
  expect(entries()).toHaveLength(1);
  expect(toast.error).not.toHaveBeenCalled();
});

it('shows a failure again when it happens again: a toast on screen is renewed, a closed one returns', () => {
  notify.error('Undo failed: file is locked', { toastId: 'undo-1', autoClose: false });
  expect(toast.error).toHaveBeenCalledWith('Undo failed: file is locked', {
    toastId: expect.stringMatching(/^undo-1#\d+$/),
    autoClose: false
  });
  // The retry fails too while the first toast is still up: it is replaced, its timer restarts.
  vi.mocked(toast.isActive).mockReturnValue(true);
  notify.update('undo-1', { render: 'Undo failed again: file is locked' });
  const firstToast = vi.mocked(toast.error).mock.calls[0][1]?.toastId;
  expect(toast.dismiss).toHaveBeenCalledWith(firstToast);
  expect(vi.mocked(toast.error).mock.lastCall?.[0]).toBe('Undo failed again: file is locked');
  expect(vi.mocked(toast.error).mock.lastCall?.[1]).toEqual({
    toastId: expect.stringMatching(/^undo-1#\d+$/),
    autoClose: false
  });
  expect(toast.update).not.toHaveBeenCalled();
  // The first toast was closed: the retry's failure comes back as a new toast (a new id, as
  // the faded one may still hold its own for a moment).
  vi.mocked(toast.isActive).mockReturnValue(false);
  notify.update('undo-1', { render: 'Undo failed a third time' });
  const thirdToast = vi.mocked(toast.error).mock.lastCall?.[1]?.toastId;
  expect(vi.mocked(toast.error).mock.lastCall?.[0]).toBe('Undo failed a third time');
  expect(thirdToast).toMatch(/^undo-1#\d+$/);
  expect(thirdToast).not.toBe(firstToast);
});

it('takes the toast away with its entry: dismissed in the activity centre, resolved or evicted', () => {
  notify.error('Undo failed: file is locked', { toastId: 'undo-2', autoClose: false });
  expect(toast.dismiss).not.toHaveBeenCalled();
  // "Skip failed" / the centre's Dismiss settle the store entry only.
  useActivityStore.getState().dismiss('undo-2');
  const toastId = vi.mocked(toast.error).mock.calls[0][1]?.toastId;
  expect(toast.dismiss).toHaveBeenCalledWith(toastId);
  // Nothing is kept for it afterwards: a later failure under the id starts over.
  vi.mocked(toast.dismiss).mockClear();
  notify.error('Undo failed again', { toastId: 'undo-2' });
  expect(vi.mocked(toast.error).mock.lastCall?.[1]).toEqual({
    toastId: expect.stringMatching(/^undo-2#\d+$/),
    autoClose: FAILURE_MS
  });
  expect(vi.mocked(toast.error).mock.lastCall?.[1]?.toastId).not.toBe(toastId);
});

it('keeps a background failure quiet when it is updated, too', () => {
  notify.error('Import of a.NEF failed', { toastId: 'bg-1', source: 'tether', background: true });
  notify.update('bg-1', { render: 'Import of a.NEF failed again' });
  expect(toast.error).not.toHaveBeenCalled();
  expect(toast.update).not.toHaveBeenCalled();
});

it('toasts a failure of rich content by its one line', () => {
  notify.error(createElement('div', null, 'Not saved ', createElement('button', null, 'Retry')));
  expect(toast.error).toHaveBeenCalledWith('Not saved', expect.any(Object));
});

it('confirms the user’s own action with a short toast, also logged under Done', () => {
  notify.success('Renamed 3 photos');
  expect(toast.success).toHaveBeenCalledWith(
    'Renamed 3 photos',
    expect.objectContaining({ autoClose: CONFIRMATION_MS })
  );
  expect(entries()).toEqual([expect.objectContaining({ status: 'done', title: 'Renamed 3 photos' })]);
});

it('keeps one entry for the same failure reported again', () => {
  notify.error('Failed to save changes: disk full');
  notify.error('Failed to save changes: disk full');
  expect(entries()).toHaveLength(1);
});

it('settles an entry by its id: dismiss, isActive and update', () => {
  notify.error('Undo failed', { toastId: 'undo-1' });
  expect(notify.isActive('undo-1')).toBe(true);
  notify.update('undo-1', { render: 'Undo failed again' });
  expect(entries()[0].title).toBe('Undo failed again');
  notify.dismiss('undo-1');
  expect(notify.isActive('undo-1')).toBe(false);
});

it('carries the actions and photographs of a failure', () => {
  const run = vi.fn();
  notify.error('2 photos not saved', { source: 'write', paths: ['/a.dng'], actions: [{ label: 'Try again', run }] });
  expect(entries()[0]).toMatchObject({ source: 'write', paths: ['/a.dng'] });
  entries()[0].actions![0].run();
  expect(run).toHaveBeenCalledOnce();
});

it('reads a rich notice’s words without its buttons', () => {
  const content = createElement(
    'span',
    null,
    'Copies kept on Backup ',
    createElement('button', null, 'Show in Finder')
  );
  expect(plainText(content).trim()).toBe('Copies kept on Backup');
  notify.warn(content);
  expect(entries()[0]).toMatchObject({ title: 'Copies kept on Backup', body: content });
});

it('never titles a notice "[object Object]": a component without words gets a generic line', () => {
  const Custom = () => null;
  notify.error(createElement(Custom));
  expect(entries()[0].title).toBe('Something needs your attention');
  notify.error(createElement(Custom), { title: 'Export failed', toastId: 'x' });
  expect(entries().find((e) => e.id === 'x')?.title).toBe('Export failed');
});
