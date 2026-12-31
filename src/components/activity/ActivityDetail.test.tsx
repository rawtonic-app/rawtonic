// SPDX-License-Identifier: AGPL-3.0-or-later
// A long detail: "Show all" only when text is cut off (LRLIST1). jsdom has no
// layout, so a line is 16 px here and the clamp shows four of them.
import { act, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import '../../i18n';
import ActivityCentre from './ActivityCentre';
import { resetActivityStore, useActivityStore } from '../../store/useActivityStore';

/** Lines that fit on one line of the panel: narrow it to wrap them. */
let wrap = 1;
let resized: () => void = () => {};

beforeEach(() => {
  resetActivityStore();
  wrap = 1;
  const lines = (element: HTMLElement) => (element.textContent ?? '').split('\n').length * wrap;
  vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockImplementation(function (this: HTMLElement) {
    return lines(this) * 16;
  });
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockImplementation(function (this: HTMLElement) {
    return Math.min(lines(this), this.classList.contains('is-expanded') ? Infinity : 4) * 16;
  });
  vi.stubGlobal(
    'ResizeObserver',
    class {
      constructor(callback: () => void) {
        resized = callback;
      }
      observe() {}
      disconnect() {}
    }
  );
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const open = (detail: string) => {
  render(<ActivityCentre />);
  act(() => {
    useActivityStore.getState().report('warning', { id: 'w', source: 'app', title: 'Not converted', detail });
    useActivityStore.getState().setOpen(true);
  });
};

const groups = Array.from({ length: 16 }, (_, i) => `Setting ${i + 1} · ${16 - i} photos: a/b.CR2`).join('\n');

it('shows all 16 groups on demand and clamps them again, by keyboard', async () => {
  const user = userEvent.setup();
  open(groups);
  const text = document.querySelector('.activity-entry-detail')!;
  expect(text.textContent).toBe(groups);
  const more = screen.getByRole('button', { name: 'Show all' });
  expect(more.getAttribute('aria-expanded')).toBe('false');
  expect(more.getAttribute('aria-controls')).toBe(text.id);
  expect(text.classList.contains('is-expanded')).toBe(false);
  more.focus();
  await user.keyboard('{Enter}');
  expect(more.textContent).toBe('Show less');
  expect(more.getAttribute('aria-expanded')).toBe('true');
  expect(text.classList.contains('is-expanded')).toBe(true);
  // Opened, the groups stand apart.
  expect(text.textContent!.split('\n\n')).toHaveLength(16);
  await user.keyboard(' ');
  expect(more.getAttribute('aria-expanded')).toBe('false');
  expect(text.classList.contains('is-expanded')).toBe(false);
});

it('offers no button for a text that fits, until a resize cuts it off', () => {
  open('one\ntwo');
  expect(screen.queryByRole('button', { name: 'Show all' })).toBeNull();
  wrap = 3;
  act(() => resized());
  expect(screen.getByRole('button', { name: 'Show all' })).toBeTruthy();
  wrap = 1;
  act(() => resized());
  expect(screen.queryByRole('button', { name: 'Show all' })).toBeNull();
});
