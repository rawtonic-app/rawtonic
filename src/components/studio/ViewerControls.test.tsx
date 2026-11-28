import '../../i18n';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { ZoomSelect } from './ViewerControls';
import { useSettingsStore } from '../../store/useSettingsStore';
import type { AppSettings } from '../ui/AppProperties';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => {}) }));

beforeEach(() => useSettingsStore.setState({ appSettings: {} as AppSettings }));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it('lists Fit and every level, remembers the level chosen and gives the keys back to the viewer (ZOOM-Z)', () => {
  const onZoom = vi.fn();
  render(<ZoomSelect onZoom={onZoom} />);
  const select = screen.getByRole('combobox', { name: 'Zoom' }) as HTMLSelectElement;
  expect([...select.options].map((o) => o.textContent)).toEqual([
    'Zoom',
    'Fit',
    '25%',
    '33%',
    '50%',
    '66%',
    '100%',
    '200%',
    '400%',
    '800%',
    '1600%'
  ]);
  select.focus();
  fireEvent.change(select, { target: { value: '0.25' } });
  expect(onZoom).toHaveBeenLastCalledWith(0.25, false, true);
  expect(useSettingsStore.getState().appSettings?.viewerZoomLevel).toBe(0.25);
  // Z would otherwise go to the focused select (its type-ahead).
  expect(document.activeElement).not.toBe(select);
  fireEvent.change(select, { target: { value: 'fit' } });
  expect(onZoom).toHaveBeenLastCalledWith(1, true);
  expect(useSettingsStore.getState().appSettings?.viewerZoomLevel).toBe(0.25);
});

it("gives the loupe's ⋯ the Zoom submenu with Fit and every level, on the same remembered level (ZOOM-Z)", async () => {
  const { ViewerOverflowMenu } = await import('./ViewerControls');
  const { ContextMenuProvider } = await import('../../context/ContextMenuContext');
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      disconnect() {}
    }
  );
  const onZoom = vi.fn();
  render(
    <ContextMenuProvider>
      <ViewerOverflowMenu onZoom={onZoom} zoomOnly />
    </ContextMenuProvider>
  );
  fireEvent.click(screen.getByRole('button', { name: 'More view options' }));
  // Neither the camera preview nor the proof margin belong in the loupe.
  expect(screen.queryByRole('menuitem', { name: /camera preview|proof margin/i })).toBeNull();
  fireEvent.click(screen.getByRole('menuitem', { name: 'Zoom' }));
  const items = (await screen.findAllByRole('menuitem')).map((item) => item.textContent ?? '');
  for (const label of ['Fit', '25%', '33%', '50%', '66%', '100%', '200%', '400%', '800%', '1600%'])
    expect(
      items.some((text) => text.startsWith(label)),
      label
    ).toBe(true);
  fireEvent.click(screen.getByRole('menuitem', { name: '400%' }));
  expect(onZoom).toHaveBeenLastCalledWith(4, false, true);
  expect(useSettingsStore.getState().appSettings?.viewerZoomLevel).toBe(4);
});
