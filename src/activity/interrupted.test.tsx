// SPDX-License-Identifier: AGPL-3.0-or-later
import { invoke } from '@tauri-apps/api/core';
import { render, screen } from '@testing-library/react';
import { toast } from 'react-toastify';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import '../i18n';
import { resetActivityStore, useActivityStore } from '../store/useActivityStore';
import { reportInterrupted, type InterruptedNotice } from './interrupted';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('react-toastify', () => ({ toast: { warn: vi.fn(), dismiss: vi.fn(), isActive: vi.fn() } }));

const notice = (values: Partial<InterruptedNotice>): InterruptedNotice => ({
  what: 'move',
  outcome: 'restored',
  count: 60,
  done: 0,
  incomplete: false,
  missing: 0,
  name: 'X',
  folder: '/photos/A',
  leftPhotos: 0,
  leftFiles: 0,
  leftFolder: null,
  show: null,
  leftShow: null,
  detail: null,
  ...values
});

const answer = (notices: InterruptedNotice[]) => vi.mocked(invoke).mockResolvedValue(notices);
const entries = () => useActivityStore.getState().entries;

beforeEach(() => {
  resetActivityStore();
  vi.mocked(toast.warn).mockClear();
});

describe('interrupted file operations', () => {
  it('says a rolled-back move left everything where it was', async () => {
    answer([notice({})]);
    await reportInterrupted();
    expect(entries()).toHaveLength(1);
    expect(entries()[0].status).toBe('warning');
    expect(entries()[0].title).toBe('Moving 60 photos to X was interrupted. Everything is where it was before.');
    expect(toast.warn).toHaveBeenCalledTimes(1);
  });

  it('says where a finished move left the photos and the originals, with their folders', async () => {
    answer([
      notice({
        outcome: 'moved',
        count: 500,
        folder: '/disk/X',
        leftPhotos: 181,
        leftFolder: '/photos/Y',
        show: '/disk/X/a.jpg',
        leftShow: '/photos/Y/b.jpg'
      })
    ]);
    await reportInterrupted();
    const body = entries()[0].body;
    render(<>{typeof body === 'function' ? null : body}</>);
    expect(screen.getByText('500 photos are in /disk/X.')).toBeTruthy();
    expect(screen.getByText('181 originals also stayed in /photos/Y.')).toBeTruthy();
    expect(screen.getAllByRole('button').map((button) => button.title)).toEqual(['/disk/X', '/photos/Y']);
  });

  it('does not claim the whole action was undone where it is one of several steps', async () => {
    answer([notice({ what: 'emptyTrash', outcome: 'stillInTrash', name: 'a.jpg', folder: '/s/Trash' })]);
    await reportInterrupted();
    expect(entries()[0].title).toBe(
      'Emptying the Trash was interrupted. a.jpg is still in the library’s Trash. What had already gone to the system Trash stays there.'
    );
  });

  it('names several operations in one notice', async () => {
    answer([notice({}), notice({ what: 'copy', outcome: 'copied', done: 48, folder: '/disk/X' })]);
    await reportInterrupted();
    expect(entries()).toHaveLength(1);
    expect(entries()[0].title).toBe(
      '2 file operations were interrupted. Moving 60 photos to X was interrupted. Copying 60 photos to X was interrupted.'
    );
    const body = entries()[0].body;
    render(<>{typeof body === 'function' ? null : body}</>);
    expect(screen.getByText('48 of 60 photos were copied to /disk/X. The originals are unchanged.')).toBeTruthy();
    expect(toast.warn).toHaveBeenCalledTimes(1);
  });

  it('shows nothing when nothing was broken off', async () => {
    answer([]);
    await reportInterrupted();
    expect(entries()).toHaveLength(0);
    expect(toast.warn).not.toHaveBeenCalled();
  });
});
