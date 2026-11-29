// @vitest-environment jsdom
import { cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { useKeyboardShortcuts } from './useKeyboardShortcuts';
import { useLibraryStore } from '../store/useLibraryStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { useUIStore } from '../store/useUIStore';
import { useEditorStore } from '../store/useEditorStore';
import { useMultiViewStore } from '../store/useMultiViewStore';
import { Invokes, type AppSettings, type ImageFile } from '../components/ui/AppProperties';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve()) }));
vi.mock('../activity/notify', () => ({ notify: { error: vi.fn(), success: vi.fn(), info: vi.fn() } }));

const list = ['/s/a.CR3', '/s/b.CR3', '/s/c.CR3', '/s/d.CR3', '/s/e.CR3'].map((path) => ({ path }) as ImageFile);
const props = {
  sortedImageList: list,
  handleBackToLibrary: vi.fn(),
  handleDeleteSelected: vi.fn(),
  handleImageSelect: vi.fn(),
  handlePasteFiles: vi.fn(),
  handleZoomChange: vi.fn()
};
const press = (code: string, init: KeyboardEventInit = {}) =>
  window.dispatchEvent(new KeyboardEvent('keydown', { code, bubbles: true, cancelable: true, ...init }));

function develop(primary: string, selection: string[], active: boolean) {
  useLibraryStore.setState({ multiSelectedPaths: selection, imageRatings: {} });
  useEditorStore.setState({ selectedImage: { path: primary, isReady: true } as never });
  useMultiViewStore.setState({ active, enabled: true, unavailable: false });
}

beforeEach(() => {
  vi.clearAllMocks();
  useSettingsStore.setState({
    appSettings: { keybinds: {} } as unknown as AppSettings,
    osPlatform: 'macos'
  });
  useUIStore.setState({ activeView: 'editor', isSettingsOpen: false });
  renderHook(() => useKeyboardShortcuts(props));
});
afterEach(() => cleanup());

describe('multi view keys', () => {
  it.each([false, true])('extends the Develop filmstrip through survey activation (repeat=%s)', (repeat) => {
    const files = [...list, { path: '/s/f.CR3' } as ImageFile];
    const paths = files.map(({ path }) => path);
    cleanup();
    renderHook(() => useKeyboardShortcuts({ ...props, sortedImageList: files }));
    develop(paths[0], [paths[0]], false);
    useLibraryStore.setState({ libraryActivePath: paths[0], selectionAnchorPath: paths[0] });

    const releaseRight = () =>
      window.dispatchEvent(new KeyboardEvent('keyup', { code: 'ArrowRight', key: 'ArrowRight', shiftKey: true }));
    for (let step = 1; step < paths.length; step++) {
      press('ArrowRight', { key: 'ArrowRight', shiftKey: true, repeat: repeat && step > 1 });
      if (!repeat) releaseRight();
      expect(useLibraryStore.getState().multiSelectedPaths).toEqual(paths.slice(0, step + 1));
      // MultiViewStage activates after the first additional photo is selected.
      if (step === 1) useMultiViewStore.getState().setActive(true);
    }
    if (repeat) releaseRight();
    press('ArrowLeft', { key: 'ArrowLeft', shiftKey: true });
    expect(useLibraryStore.getState().multiSelectedPaths).toEqual(paths.slice(0, -1));
    expect(useLibraryStore.getState().selectionAnchorPath).toBe(paths[0]);
    expect(useEditorStore.getState().selectedImage?.path).toBe(paths[0]);
    expect(props.handleImageSelect).not.toHaveBeenCalled();
  });

  it('opens survey from the Library grid on the active selection', () => {
    useUIStore.setState({ activeView: 'library', libraryLoupe: false });
    useLibraryStore.setState({ libraryActivePath: '/s/b.CR3', multiSelectedPaths: ['/s/b.CR3', '/s/d.CR3'] });
    useEditorStore.setState({ selectedImage: null });
    useMultiViewStore.setState({ enabled: false, libraryEnabled: false, unavailable: false });
    press('KeyN');
    expect(props.handleImageSelect).toHaveBeenCalledWith('/s/b.CR3', false);
    expect(useUIStore.getState().libraryLoupe).toBe(true);
    expect(useMultiViewStore.getState().libraryEnabled).toBe(true);
    expect(useMultiViewStore.getState().enabled).toBe(false);
    expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/s/b.CR3', '/s/d.CR3']);
  });

  it('N toggles the Library loupe survey without changing the Develop preference', () => {
    useUIStore.setState({ activeView: 'library', libraryLoupe: true });
    useLibraryStore.setState({ libraryActivePath: '/s/b.CR3', multiSelectedPaths: ['/s/b.CR3', '/s/d.CR3'] });
    useEditorStore.setState({ selectedImage: { path: '/s/b.CR3', isReady: true } as never });
    useMultiViewStore.setState({ enabled: false, libraryEnabled: false, unavailable: false });
    press('KeyN');
    expect(useMultiViewStore.getState().libraryEnabled).toBe(true);
    expect(useMultiViewStore.getState().enabled).toBe(false);
    press('KeyN');
    expect(useMultiViewStore.getState().libraryEnabled).toBe(false);
  });

  it('keeps the selection when auto-advance fires in a Library survey', async () => {
    const { requestAutoAdvance } = await import('../utils/photoStepping');
    useSettingsStore.setState({ appSettings: { keybinds: {}, autoAdvance: true } as unknown as AppSettings });
    useUIStore.setState({ activeView: 'library', libraryLoupe: true });
    develop('/s/b.CR3', ['/s/b.CR3', '/s/d.CR3'], true);
    requestAutoAdvance('/s/b.CR3');
    expect(props.handleImageSelect).not.toHaveBeenCalled();
    expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/s/b.CR3', '/s/d.CR3']);
  });

  it('steps within a Library survey without leaving it or clearing the selection', () => {
    useUIStore.setState({ activeView: 'library', libraryLoupe: true });
    develop('/s/b.CR3', ['/s/b.CR3', '/s/d.CR3'], true);
    press('ArrowRight');
    expect(props.handleImageSelect).toHaveBeenCalledWith('/s/d.CR3', false);
    expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/s/b.CR3', '/s/d.CR3']);
  });

  it('N switches the multi view on and off (remembered)', () => {
    develop('/s/b.CR3', ['/s/b.CR3', '/s/d.CR3'], true);
    press('KeyN');
    expect(useMultiViewStore.getState().enabled).toBe(false);
    expect(localStorage.getItem('rawtonic.develop.multiView')).toBe('off');
    press('KeyN');
    expect(useMultiViewStore.getState().enabled).toBe(true);
  });

  it('N switches the Linux browser multi view without a native display', () => {
    useSettingsStore.setState({ osPlatform: 'linux' });
    develop('/s/b.CR3', ['/s/b.CR3', '/s/d.CR3'], false);
    press('KeyN');
    expect(useMultiViewStore.getState().enabled).toBe(false);
    press('KeyN');
    expect(useMultiViewStore.getState().enabled).toBe(true);
  });

  it('the arrows step the primary within the selection and wrap', () => {
    develop('/s/d.CR3', ['/s/d.CR3', '/s/b.CR3'], true);
    press('ArrowRight');
    expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/b.CR3', true);
    develop('/s/b.CR3', ['/s/d.CR3', '/s/b.CR3'], true);
    press('ArrowLeft');
    // b is first in browser order: wraps to d.
    expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/d.CR3', true);
  });

  it('Cmd+arrows step the primary too', () => {
    develop('/s/b.CR3', ['/s/b.CR3', '/s/c.CR3', '/s/e.CR3'], true);
    press('ArrowRight', { metaKey: true });
    expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/c.CR3', true);
    press('ArrowLeft', { metaKey: true });
    expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/e.CR3', true);
  });

  it('in the single view the arrows still go through the folder', () => {
    develop('/s/b.CR3', ['/s/b.CR3', '/s/d.CR3'], false);
    press('ArrowRight');
    expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/c.CR3', true);
  });

  it('rating keys rate the primary only', async () => {
    develop('/s/b.CR3', ['/s/b.CR3', '/s/d.CR3'], true);
    press('Digit3');
    expect(useLibraryStore.getState().imageRatings).toEqual({ '/s/b.CR3': 3 });
    await vi.waitFor(() =>
      expect(vi.mocked(invoke)).toHaveBeenCalledWith(Invokes.SetRatingForPaths, {
        paths: ['/s/b.CR3'],
        rating: 3
      })
    );
  });

  it('zoom keys zoom the primary in its cell and keep the multi view', () => {
    develop('/s/b.CR3', ['/s/b.CR3', '/s/d.CR3'], true);
    press('Digit1', { metaKey: true });
    expect(props.handleZoomChange).toHaveBeenLastCalledWith(1.0);
    press('Digit0', { metaKey: true });
    expect(props.handleZoomChange).toHaveBeenLastCalledWith(0, true);
    expect(useMultiViewStore.getState().enabled).toBe(true);
  });

  it('Shift+Return pins the primary as reference and steps on through the rest', () => {
    develop('/s/b.CR3', ['/s/b.CR3', '/s/c.CR3', '/s/e.CR3'], true);
    useMultiViewStore.setState({ reference: null });
    press('Enter', { shiftKey: true });
    expect(useMultiViewStore.getState().reference).toBe('/s/b.CR3');
    // Out of the selection (Capture One), the next one is the primary.
    expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/s/c.CR3', '/s/e.CR3']);
    expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/c.CR3', true);
    // Stepping goes through the rest only; the reference stays.
    develop('/s/c.CR3', ['/s/c.CR3', '/s/e.CR3'], true);
    press('ArrowRight');
    expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/e.CR3', true);
    expect(useMultiViewStore.getState().reference).toBe('/s/b.CR3');
  });

  it('Cmd+Return clears the reference', () => {
    develop('/s/c.CR3', ['/s/c.CR3', '/s/e.CR3'], true);
    useMultiViewStore.setState({ reference: '/s/b.CR3' });
    press('Enter', { metaKey: true });
    expect(useMultiViewStore.getState().reference).toBeNull();
  });

  it('pinning the only selected photograph keeps it open', () => {
    develop('/s/b.CR3', ['/s/b.CR3'], false);
    useMultiViewStore.setState({ reference: null });
    press('Enter', { shiftKey: true });
    expect(useMultiViewStore.getState().reference).toBe('/s/b.CR3');
    expect(props.handleImageSelect).not.toHaveBeenCalled();
    expect(useLibraryStore.getState().multiSelectedPaths).toEqual(['/s/b.CR3']);
  });
});
