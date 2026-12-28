import '../../i18n';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import SecondView from './SecondView';
import { useNeedsCompact } from '../../window/useNeedsCompact';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({
    setTitle: async () => {},
    isFullscreen: async () => false,
    onResized: async () => () => {},
    onScaleChanged: async () => () => {},
    onFocusChanged: async () => () => {}
  })
}));
vi.mock('../../window/useNeedsCompact', () => ({ useNeedsCompact: vi.fn(() => false) }));

beforeEach(() => {
  vi.mocked(invoke).mockImplementation(async (command) =>
    command === 'second_window_state'
      ? { path: '/photos/IMG_0001.NEF', locked: false, zoom: null, shown: null, pageDraws: false }
      : null
  );
});
afterEach(() => {
  cleanup();
  vi.mocked(useNeedsCompact).mockReturnValue(false);
});

/** The second window with a 9504 x 6336 photo at fit and `level` chosen last
 * in the main window; returns the zoom scales it asked for (null: fit). */
async function openPhoto(level: number | undefined) {
  Element.prototype.setPointerCapture = () => {};
  const sent: (number | null)[] = [];
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command === 'load_settings') return { viewerZoomLevel: level };
    if (command === 'second_window_set_zoom')
      sent.push((args as { zoom: { scale: number } | null }).zoom?.scale ?? null);
    if (command === 'second_window_state')
      return { path: '/a.raw', locked: false, zoom: null, shown: [9504, 6336], pageDraws: false };
    return null;
  });
  const { container } = render(<SecondView />);
  await within(await screen.findByRole('toolbar')).findByText('a.raw');
  return { root: container.firstElementChild!, sent };
}

function clickPhoto(root: Element) {
  const at = { clientX: 100, clientY: 100, button: 0, pointerId: 1 };
  fireEvent.pointerDown(root, at);
  fireEvent.pointerUp(root, at);
}

it.each([
  [undefined, 1],
  [2, 2],
  [0.5, 0.5]
])('a click and Z go to the level chosen last (%s) and back to fit', async (level, scale) => {
  const { root, sent } = await openPhoto(level);
  clickPhoto(root);
  await waitFor(() => expect(sent).toEqual([scale]));
  clickPhoto(root);
  await waitFor(() => expect(sent).toEqual([scale, null]));
  fireEvent.keyDown(window, { code: 'KeyZ' });
  await waitFor(() => expect(sent).toEqual([scale, null, scale]));
});

it('Space and the 100 % button stay at 100 %', async () => {
  const { sent } = await openPhoto(2);
  fireEvent.keyDown(window, { code: 'Space' });
  await waitFor(() => expect(sent).toEqual([1]));
  fireEvent.keyDown(window, { code: 'Space' });
  await waitFor(() => expect(sent).toEqual([1, null]));
  fireEvent.keyDown(window, { code: 'KeyZ' });
  await waitFor(() => expect(sent).toEqual([1, null, 2]));
  const actual = screen.getByRole('button', { name: '100 %' });
  // At 200 % the button is not the level shown; it still leads to 100 %.
  expect(actual.getAttribute('aria-pressed')).toBe('false');
  fireEvent.click(actual);
  await waitFor(() => expect(sent).toEqual([1, null, 2, 1]));
});

it('keeps every toolbar label on one line and tooltips on the global tooltip', async () => {
  render(<SecondView />);
  const toolbar = await screen.findByRole('toolbar');
  await within(toolbar).findByText('IMG_0001.NEF');
  expect(toolbar.className).toContain('whitespace-nowrap');
  expect(toolbar.className).toContain('max-w-[calc(100%-1rem)]');
  expect(within(screen.getByRole('toolbar')).getByText('100 %')).toBeTruthy();
  const lock = screen.getByRole('button', { name: 'Lock' });
  expect(lock.getAttribute('data-tooltip')).toContain('Keep showing this photo');
  expect(lock.getAttribute('title')).toBeNull();
});

it('below the width the toolbar needs: no file name, Lock as an icon with its name', async () => {
  vi.mocked(useNeedsCompact).mockReturnValue(true);
  render(<SecondView />);
  const lock = await screen.findByRole('button', { name: 'Lock' });
  await waitFor(() => expect(within(screen.getByRole('toolbar')).queryByText('IMG_0001.NEF')).toBeNull());
  expect(lock.textContent).toBe('');
  expect(lock.getAttribute('data-tooltip')).toBeTruthy();
  expect(within(screen.getByRole('toolbar')).getByText('100 %')).toBeTruthy();
});
