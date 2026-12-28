import '../../i18n';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { ZoomButtons, ZoomSelect } from './ViewerControls';
import { useEditorStore } from '../../store/useEditorStore';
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

it('shows Fit, actual pixels and intermediate zooms, and keeps the menu repeatable', () => {
  const onZoom = vi.fn();
  const readout = (scale: number, fitScale: number) =>
    act(() => useEditorStore.getState().setEditor({ viewerZoom: { scale, fitScale, dpr: 2 } }));
  readout(1, 0.2);
  render(
    <>
      <ZoomButtons onZoom={onZoom} />
      <ZoomSelect onZoom={onZoom} />
    </>
  );
  const select = screen.getByRole('combobox', { name: 'Zoom' }) as HTMLSelectElement;
  const label = () => select.selectedOptions[0].textContent;
  const fit = screen.getByRole('button', { name: 'Fit' });
  const actual = screen.getByRole('button', { name: '100%' });
  expect(label()).toBe('Fit');
  expect(fit.getAttribute('aria-pressed')).toBe('true');
  expect(actual.getAttribute('aria-pressed')).toBe('false');
  readout(1, 0.25); // Fit after resizing the window.
  expect(label()).toBe('Fit');
  expect(fit.getAttribute('aria-pressed')).toBe('true');
  readout(2, 0.25);
  expect(label()).toBe('100%');
  expect(fit.getAttribute('aria-pressed')).toBe('false');
  expect(actual.getAttribute('aria-pressed')).toBe('true');
  readout(2.74, 0.25);
  expect(label()).toBe('137%');
  expect(actual.getAttribute('aria-pressed')).toBe('false');
  for (let click = 0; click < 2; click++) {
    select.focus();
    fireEvent.change(select, { target: { value: '2' } });
    expect(document.activeElement).not.toBe(select);
    readout(4, 0.25);
    expect(label()).toBe('200%');
  }
  expect(onZoom.mock.calls).toEqual([
    [2, false, true],
    [2, false, true]
  ]);
  readout(1, 0.25);
  useEditorStore.getState().setEditor({ viewerZoom: null });
});
