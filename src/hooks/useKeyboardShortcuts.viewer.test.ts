// @vitest-environment jsdom
import '../i18n';
import { createElement } from 'react';
import userEvent from '@testing-library/user-event';
import AdjustmentControl from '../components/studio/AdjustmentControl';
import { cleanup, fireEvent, render, renderHook, screen } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { useKeyboardShortcuts } from './useKeyboardShortcuts';
import { useLibraryStore } from '../store/useLibraryStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { useUIStore } from '../store/useUIStore';
import { useEditorStore } from '../store/useEditorStore';
import { Panel, type AppSettings, type ImageFile, type SelectedImage } from '../components/ui/AppProperties';
import { readModuleLayout } from '../utils/panelLayout';
import { toggleWindowFullScreen } from '../utils/photoFullScreen';
import { appCommand } from '../utils/appCommands';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(() => Promise.resolve())
}));
vi.mock('../activity/notify', () => ({
  notify: { error: vi.fn(), success: vi.fn(), info: vi.fn() }
}));
vi.mock('../utils/photoFullScreen', () => ({
  toggleWindowFullScreen: vi.fn(() => Promise.resolve())
}));

const files = ['/s/a.dng', '/s/b.dng', '/s/c.dng'].map((path) => ({ path, is_raw: true }) as ImageFile);
const props = {
  sortedImageList: files,
  handleUndoFileOperation: vi.fn(),
  handleBackToLibrary: vi.fn(),
  handleDeleteSelected: vi.fn(),
  handleImageSelect: vi.fn(),
  handlePasteFiles: vi.fn(),
  handleZoomChange: vi.fn()
};
const press = (code: string, init: KeyboardEventInit = {}) =>
  window.dispatchEvent(
    new KeyboardEvent('keydown', {
      code,
      key: code.startsWith('Key') ? code.slice(3).toLowerCase() : code === 'Space' ? ' ' : code,
      bubbles: true,
      cancelable: true,
      ...init
    })
  );
const open = (path: string) => useEditorStore.setState({ selectedImage: { path, isReady: true } as SelectedImage });

beforeEach(() => {
  vi.clearAllMocks();
  useSettingsStore.setState({
    appSettings: { keybinds: {} } as unknown as AppSettings,
    osPlatform: 'macos'
  });
  useLibraryStore.setState({
    imageList: files,
    multiSelectedPaths: ['/s/b.dng'],
    libraryActivePath: '/s/b.dng'
  });
  useUIStore.setState((s) => ({
    activeView: 'library',
    isSettingsOpen: false,
    isFullScreen: false,
    libraryLoupe: false,
    infoOverlay: false,
    gridColumns: 3,
    uiVisibility: { ...s.uiVisibility, modules: undefined }
  }));
  open('/s/b.dng');
  renderHook(() => useKeyboardShortcuts(props));
});
afterEach(() => {
  cleanup();
  useEditorStore.setState({ selectedImage: null });
});

function renderSlider() {
  useUIStore.setState({ activeView: 'editor' });
  const onChange = vi.fn();
  render(
    createElement(AdjustmentControl, {
      label: 'Exposure',
      value: 0,
      min: -5,
      max: 5,
      step: 0.01,
      defaultValue: 0,
      onChange
    })
  );
  return { slider: screen.getByRole('slider') as HTMLInputElement, onChange };
}

it('navigates to the next photo after a pointer drag without changing the slider again', async () => {
  const { slider, onChange } = renderSlider();
  slider.getBoundingClientRect = () => ({ left: 0, top: 0, width: 120, height: 20 }) as DOMRect;
  slider.setPointerCapture = vi.fn();
  fireEvent.pointerDown(slider, { button: 0, clientX: 60, clientY: 10 });
  fireEvent.pointerMove(slider, { clientX: 80, clientY: 10 });
  fireEvent.pointerUp(slider, { clientX: 80, clientY: 10 });
  expect(Number(slider.value)).toBeGreaterThan(0);
  const draggedValue = slider.value;
  onChange.mockClear();
  await userEvent.keyboard('{ArrowRight}');
  expect(props.handleImageSelect).toHaveBeenCalledWith('/s/c.dng', true);
  expect(slider.value).toBe(draggedValue);
  expect(onChange).not.toHaveBeenCalled();
});

it('gives the arrow to the slider after Tab focuses it', async () => {
  const { slider, onChange } = renderSlider();
  const user = userEvent.setup();
  // With no focused control, Develop reserves Tab for hiding panels.
  const previous = document.createElement('button');
  slider.closest('.adjustment-control')!.prepend(previous);
  previous.focus();
  await user.tab();
  expect(document.activeElement).toBe(slider);
  await user.keyboard('{ArrowRight}');
  expect(Number(slider.value)).toBeGreaterThan(0);
  expect(onChange).toHaveBeenCalledOnce();
  expect(props.handleImageSelect).not.toHaveBeenCalled();
});

it('shows the photograph alone with F in Develop and leaves with F or Escape, staying in Develop', () => {
  useUIStore.setState({ activeView: 'editor' });
  press('KeyF');
  expect(useUIStore.getState().isFullScreen).toBe(true);
  press('KeyF');
  expect(useUIStore.getState().isFullScreen).toBe(false);
  press('KeyF');
  press('Escape');
  expect(useUIStore.getState().isFullScreen).toBe(false);
  expect(useUIStore.getState().activeView).toBe('editor');
  expect(props.handleBackToLibrary).not.toHaveBeenCalled();
  expect(toggleWindowFullScreen).not.toHaveBeenCalled();
});

it("shows the Library's photograph alone with F and leaves it with Escape back to the grid", () => {
  press('KeyF');
  expect(useUIStore.getState().isFullScreen).toBe(true);
  press('Escape');
  expect(useUIStore.getState()).toMatchObject({ isFullScreen: false, libraryLoupe: false, activeView: 'library' });
});

it("ignores F's key repeat, so holding F does not flicker in and out", () => {
  press('KeyF');
  press('KeyF', { repeat: true });
  expect(useUIStore.getState().isFullScreen).toBe(true);
});

it("keeps the window's full screen on F11", () => {
  press('F11');
  expect(toggleWindowFullScreen).toHaveBeenCalledOnce();
  expect(useUIStore.getState().isFullScreen).toBe(false);
});

it('opens the loupe with Space in the grid and goes back to the grid with Escape', () => {
  useEditorStore.setState({ selectedImage: null });
  press('Space');
  expect(useUIStore.getState().libraryLoupe).toBe(true);
  // The active photograph is opened for the viewer when it was not yet.
  expect(props.handleImageSelect).toHaveBeenCalledWith('/s/b.dng', false);
  press('Escape');
  expect(useUIStore.getState().libraryLoupe).toBe(false);
});

it('steps one photograph with the arrows in the loupe, wrapping, and zooms with Up/Down', () => {
  useUIStore.setState({ libraryLoupe: true });
  press('ArrowRight');
  expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/c.dng', false);
  expect(useLibraryStore.getState()).toMatchObject({ libraryActivePath: '/s/c.dng', multiSelectedPaths: ['/s/c.dng'] });
  open('/s/c.dng');
  press('ArrowRight');
  expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/a.dng', false);
  // Up/Down zoom as in Develop instead of moving a grid row.
  props.handleImageSelect.mockClear();
  press('ArrowDown');
  expect(props.handleImageSelect).not.toHaveBeenCalled();
  expect(props.handleZoomChange).toHaveBeenCalled();
  expect(useUIStore.getState().activeView).toBe('library');
});

it('steps with the arrows in the full screen opened from the Library', () => {
  useUIStore.setState({ isFullScreen: true });
  press('ArrowLeft');
  expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/a.dng', false);
  expect(useUIStore.getState().isFullScreen).toBe(true);
});

it("keeps the grid's arrows on rows while no loupe is shown", () => {
  press('ArrowUp');
  // b is in the first row of three: Up stays.
  expect(props.handleImageSelect).not.toHaveBeenCalled();
  press('ArrowRight');
  expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/c.dng', false);
});

it('leaves Tab and Shift+Tab without effect in the full screen, and keeps them outside it', () => {
  useUIStore.setState({ activeView: 'editor', isFullScreen: true });
  const before = useUIStore.getState().uiVisibility.modules;
  press('Tab');
  press('Tab', { shiftKey: true });
  expect(useUIStore.getState().uiVisibility.modules).toBe(before);
  useUIStore.setState({ isFullScreen: false });
  press('Tab');
  expect(readModuleLayout(useUIStore.getState().uiVisibility.modules, 'develop')).toMatchObject({ left: false });
});

it("shows the photograph's facts with I in Develop and the full screen, not in the Library grid", () => {
  useUIStore.setState({ activeView: 'editor' });
  press('KeyI');
  expect(useUIStore.getState().infoOverlay).toBe(true);
  press('KeyI');
  expect(useUIStore.getState().infoOverlay).toBe(false);
  useUIStore.setState({ activeView: 'library' });
  press('KeyI');
  expect(useUIStore.getState().infoOverlay).toBe(false);
  useUIStore.setState({ isFullScreen: true });
  press('KeyI');
  expect(useUIStore.getState().infoOverlay).toBe(true);
});

it('rates the shown photograph in the full screen', () => {
  useUIStore.setState({ isFullScreen: true });
  press('Digit4', { key: '4' });
  expect(useLibraryStore.getState().imageRatings['/s/b.dng']).toBe(4);
});

it('leaves the full screen first on Escape, even with a picker or the crop open', () => {
  useUIStore.setState({ activeView: 'editor', isFullScreen: true, activePanel: Panel.Crop });
  useEditorStore.setState({ isStraightenActive: true });
  press('Escape');
  expect(useUIStore.getState()).toMatchObject({ isFullScreen: false, activePanel: Panel.Crop });
  expect(useEditorStore.getState().isStraightenActive).toBe(true);
  useEditorStore.setState({ isStraightenActive: false });
  useUIStore.setState({ activePanel: Panel.Adjustments });
});

it('keeps the crop key from opening the crop tool in the full screen', () => {
  useUIStore.setState({ activeView: 'editor', isFullScreen: true, activePanel: Panel.Adjustments });
  press('KeyS');
  expect(useUIStore.getState().activePanel).toBe(Panel.Adjustments);
});

it('rates and labels only the photograph shown in the full screen and the loupe, not the rest of the selection', () => {
  useLibraryStore.setState({ multiSelectedPaths: ['/s/a.dng', '/s/b.dng', '/s/c.dng'], imageRatings: {} });
  useUIStore.setState({ activeView: 'editor', isFullScreen: true });
  press('Digit2', { key: '2' });
  expect(useLibraryStore.getState().imageRatings).toEqual({ '/s/b.dng': 2 });
  useUIStore.setState({ activeView: 'library', isFullScreen: false, libraryLoupe: true });
  press('Digit5', { key: '5' });
  expect(useLibraryStore.getState().imageRatings).toEqual({ '/s/b.dng': 5 });
});

it('keeps the crop Escape restores across a full screen in the middle of cropping', () => {
  const before = { x: 0, y: 0, width: 100, height: 100, unit: '%' };
  const edited = { x: 10, y: 10, width: 50, height: 50, unit: '%' };
  useUIStore.setState({ activeView: 'editor', activePanel: Panel.Adjustments });
  useEditorStore.setState((s) => ({ adjustments: { ...s.adjustments, crop: before } as never }));
  useUIStore.getState().setPanel(Panel.Crop);
  useEditorStore.setState((s) => ({ adjustments: { ...s.adjustments, crop: edited } as never }));
  // F: the crop tool is put aside and comes back after (StudioWorkspace).
  useUIStore.setState({ isFullScreen: true });
  useUIStore.getState().setPanel(Panel.Adjustments);
  useUIStore.setState({ isFullScreen: false });
  useUIStore.getState().setPanel(Panel.Crop);
  press('Escape');
  expect(useEditorStore.getState().adjustments.crop).toEqual(before);
  expect(useUIStore.getState().activePanel).toBe(Panel.Adjustments);
});

it('ignores recipe-changing keys in the full screen and keeps them outside it', () => {
  useUIStore.setState({ activeView: 'editor', isFullScreen: true });
  useEditorStore.setState((s) => ({ adjustments: { ...s.adjustments, orientationSteps: 0 } as never }));
  press('BracketRight', { key: ']' });
  expect(useEditorStore.getState().adjustments.orientationSteps).toBe(0);
  useUIStore.setState({ isFullScreen: false });
  press('BracketRight', { key: ']' });
  expect(useEditorStore.getState().adjustments.orientationSteps).toBe(1);
});

it("loads the Library's active photograph before F shows it alone", () => {
  useLibraryStore.setState({ libraryActivePath: '/s/c.dng', multiSelectedPaths: ['/s/b.dng', '/s/c.dng'] });
  press('KeyF');
  expect(props.handleImageSelect).toHaveBeenCalledWith('/s/c.dng', false);
  expect(useUIStore.getState().isFullScreen).toBe(true);
});

it("ignores recipe keys in the Library's loupe, but keeps undoing file operations there", () => {
  useUIStore.setState({ activeView: 'library', libraryLoupe: true });
  useEditorStore.setState((s) => ({ adjustments: { ...s.adjustments, orientationSteps: 0 } as never }));
  press('BracketRight', { key: ']' });
  expect(useEditorStore.getState().adjustments.orientationSteps).toBe(0);
  press('KeyZ', { metaKey: true });
  expect(props.handleUndoFileOperation).toHaveBeenCalledOnce();
});

it('ignores F in the middle of a stroke or drag, also with a second pointer released meanwhile', () => {
  useUIStore.setState({ activeView: 'editor', activePanel: Panel.Masks });
  useEditorStore.setState({ activeMaskContainerId: 'layer-1', activeMaskId: 'brush-1' });
  const pointer = (type: string, pointerId: number) =>
    window.dispatchEvent(new PointerEvent(type, { bubbles: true, pointerId }));
  try {
    // The stroke keeps its points in screen coordinates until its release:
    // the viewer must not change its size before that.
    pointer('pointerdown', 1);
    press('KeyF');
    expect(useUIStore.getState().isFullScreen).toBe(false);
    expect(useEditorStore.getState()).toMatchObject({ activeMaskContainerId: 'layer-1', activeMaskId: 'brush-1' });
    // A second touch comes and goes: the first stroke is still held.
    pointer('pointerdown', 2);
    pointer('pointerup', 2);
    press('KeyF');
    expect(useUIStore.getState().isFullScreen).toBe(false);
    // Released: nothing was waiting; the next F opens it.
    pointer('pointerup', 1);
    expect(useUIStore.getState().isFullScreen).toBe(false);
    press('KeyF');
    expect(useUIStore.getState().isFullScreen).toBe(true);
    press('KeyF');
    // A release missed (focus lost mid-stroke) keeps F ignored only until then.
    pointer('pointerdown', 3);
    window.dispatchEvent(new Event('blur'));
    press('KeyF');
    expect(useUIStore.getState().isFullScreen).toBe(true);
  } finally {
    useEditorStore.setState({ activeMaskContainerId: null, activeMaskId: null });
    useUIStore.setState({ isFullScreen: false });
  }
});

/** The native display shows the camera JPEG (show_camera_preview answers
 * true) and takes it away again (hide_camera_preview). */
function nativeCameraPreview() {
  vi.mocked(invoke).mockImplementation(((command: string) =>
    Promise.resolve(command === 'show_camera_preview' ? true : null)) as never);
}
const hides = () => vi.mocked(invoke).mock.calls.filter(([command]) => command === 'hide_camera_preview').length;
const shiftBackslash = () => press('Backslash', { key: '|', shiftKey: true });

it('switches the camera preview on with Shift+\\ and off with it again', async () => {
  useUIStore.setState({ activeView: 'editor', activePanel: Panel.Adjustments });
  // The camera preview is for RAWs (the JPEG lives in the RAW file).
  useEditorStore.setState({ selectedImage: { path: '/s/b.dng', isReady: true, isRaw: true } as SelectedImage });
  nativeCameraPreview();
  shiftBackslash();
  await vi.waitFor(() => expect(useEditorStore.getState().cameraPreview?.path).toBe('/s/b.dng'));
  expect(invoke).toHaveBeenCalledWith('show_camera_preview', { path: '/s/b.dng' });
  // A toggle: the key again returns to the edit.
  shiftBackslash();
  expect(useEditorStore.getState().cameraPreview).toBeNull();
  expect(hides()).toBe(1);
  // Plain \ stays the before/after view.
  press('Backslash', { key: '\\' });
  expect(useEditorStore.getState().cameraPreview).toBeNull();
  expect(useEditorStore.getState().showOriginal).toBe(true);
  useEditorStore.setState({ showOriginal: false });
});

it('Escape only ends the camera preview: it neither leaves the full screen nor Develop', async () => {
  useUIStore.setState({ activeView: 'editor', activePanel: Panel.Adjustments });
  useEditorStore.setState({ selectedImage: { path: '/s/b.dng', isReady: true, isRaw: true } as SelectedImage });
  nativeCameraPreview();
  const recipe = useEditorStore.getState().adjustments;
  // In Develop: Escape would go back to the Library.
  shiftBackslash();
  await vi.waitFor(() => expect(useEditorStore.getState().cameraPreview).not.toBeNull());
  press('Escape');
  expect(useEditorStore.getState().cameraPreview).toBeNull();
  expect(hides()).toBe(1);
  expect(props.handleBackToLibrary).not.toHaveBeenCalled();
  expect(useEditorStore.getState().adjustments).toBe(recipe);
  // With the photograph alone: the full screen stays; the next Escape leaves it.
  useUIStore.setState({ isFullScreen: true });
  shiftBackslash();
  await vi.waitFor(() => expect(useEditorStore.getState().cameraPreview).not.toBeNull());
  press('Escape');
  expect(useEditorStore.getState().cameraPreview).toBeNull();
  expect(useUIStore.getState().isFullScreen).toBe(true);
  press('Escape');
  expect(useUIStore.getState().isFullScreen).toBe(false);
  expect(props.handleBackToLibrary).not.toHaveBeenCalled();
});

it('shows Camera Preview in View checked only while it is on screen, enabled for a ready RAW', () => {
  useUIStore.setState({ activeView: 'editor' });
  useEditorStore.setState({ selectedImage: { path: '/s/b.dng', isReady: true, isRaw: true } as SelectedImage });
  const command = appCommand('toggle_camera_preview');
  // A ready RAW can show it, but it is not on: not checked.
  expect(command?.enabled?.()).toBe(true);
  expect(command?.checked?.()).toBe(false);
  useEditorStore.getState().setEditor({ cameraPreview: { path: '/s/b.dng' } });
  expect(command?.checked?.()).toBe(true);
  // A preview left for another photograph is not this one's.
  useEditorStore.setState({ selectedImage: { path: '/s/c.dng', isReady: true, isRaw: true } as SelectedImage });
  expect(command?.checked?.()).toBe(false);
  useEditorStore.getState().setEditor({ cameraPreview: null });
  expect(command?.checked?.()).toBe(false);
  // A JPEG has no camera JPEG of its own (it lives in a RAW file)…
  useLibraryStore.setState({ imageList: [...files, { path: '/s/b.jpg', is_raw: false } as ImageFile] });
  useEditorStore.setState({ selectedImage: { path: '/s/b.jpg', isReady: true, isRaw: false } as SelectedImage });
  expect(command?.enabled?.()).toBe(false);
  // …and a RAW that is not opened yet has nothing to show.
  useLibraryStore.setState({ imageList: files });
  useEditorStore.setState({ selectedImage: { path: '/s/c.dng', isReady: false, isRaw: true } as SelectedImage });
  expect(command?.enabled?.()).toBe(false);
});

it('steps into the results from a photograph a filter leaves out (Develop, docked filmstrip filter)', () => {
  useUIStore.setState({ activeView: 'editor' });
  open('/s/excluded.dng');
  press('ArrowRight');
  expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/a.dng', true);
  press('ArrowLeft');
  expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/c.dng', true);
});

it('goes to the first and last photograph with Home and End in the loupe, Develop and the grid (G36)', () => {
  useUIStore.setState({ libraryLoupe: true });
  press('End');
  expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/c.dng', false);
  expect(useLibraryStore.getState()).toMatchObject({ libraryActivePath: '/s/c.dng', multiSelectedPaths: ['/s/c.dng'] });
  open('/s/c.dng');
  press('Home');
  expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/a.dng', false);
  // Develop's filmstrip.
  useUIStore.setState({ libraryLoupe: false, activeView: 'editor' });
  open('/s/b.dng');
  press('End');
  expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/c.dng', true);
  press('Home');
  expect(props.handleImageSelect).toHaveBeenLastCalledWith('/s/a.dng', true);
  // The grid.
  useUIStore.setState({ activeView: 'library' });
  props.handleImageSelect.mockClear();
  press('End');
  expect(useLibraryStore.getState().libraryActivePath).toBe('/s/c.dng');
  // With a modifier it is not ours.
  props.handleImageSelect.mockClear();
  press('Home', { shiftKey: true });
  expect(props.handleImageSelect).not.toHaveBeenCalled();
});

it.each([{ activeView: 'editor' } as const, { libraryLoupe: true }])(
  'cycles the surroundings and restores them with Escape in %j',
  (view) => {
    useUIStore.setState({ ...view, surroundings: 'normal' });
    press('KeyL', { shiftKey: true });
    expect(useUIStore.getState().surroundings).toBe('dim');
    press('KeyL', { shiftKey: true, repeat: true });
    expect(useUIStore.getState().surroundings).toBe('dim');
    press('KeyL', { shiftKey: true });
    expect(useUIStore.getState().surroundings).toBe('black');
    press('KeyL', { shiftKey: true });
    expect(useUIStore.getState().surroundings).toBe('normal');
    press('KeyL', { shiftKey: true });
    press('Escape');
    expect(useUIStore.getState()).toMatchObject({ ...view, surroundings: 'normal' });
  }
);

it('runs the View command and honours a rebound surroundings shortcut', () => {
  useUIStore.setState({ libraryLoupe: true, surroundings: 'normal' });
  useSettingsStore.setState({
    appSettings: { keybinds: { cycle_surroundings: ['shift', 'KeyY'] } } as unknown as AppSettings
  });
  press('KeyL');
  press('KeyL', { shiftKey: true });
  expect(useUIStore.getState().surroundings).toBe('normal');
  press('KeyY', { shiftKey: true });
  expect(useUIStore.getState().surroundings).toBe('dim');
  appCommand('cycle_surroundings')?.run();
  expect(useUIStore.getState().surroundings).toBe('black');
  press('Escape');
});

it('cycles Space in the pixels of the crop the viewer fits, and Z goes fit ↔ the remembered level (ZOOM-Z)', () => {
  // 6000×4000 cropped to 3000×2000 in a 1500×1000 viewer at 1×: fit is 50 %.
  useUIStore.setState({ activeView: 'editor', activePanel: Panel.Adjustments });
  useEditorStore.setState({
    originalSize: { width: 6000, height: 4000 },
    adjustments: {
      ...useEditorStore.getState().adjustments,
      crop: { unit: 'px', x: 0, y: 0, width: 3000, height: 2000 }
    },
    baseRenderSize: { width: 1500, height: 1000, offsetX: 0, offsetY: 0, containerWidth: 1500, containerHeight: 1000 },
    zoom: 1
  });
  press('Space');
  // 2× fit is 100 %: Space goes there, not to a doubled full-frame fit.
  expect(props.handleZoomChange).toHaveBeenLastCalledWith(1.0);
  press('KeyZ');
  expect(props.handleZoomChange).toHaveBeenLastCalledWith(1, false, true);
  useSettingsStore.setState((s) => ({ appSettings: { ...s.appSettings!, viewerZoomLevel: 0.25 } }));
  press('KeyZ');
  expect(props.handleZoomChange).toHaveBeenLastCalledWith(0.25, false, true);
  useEditorStore.setState({ zoom: 0.5 });
  press('KeyZ');
  expect(props.handleZoomChange).toHaveBeenLastCalledWith(0, true);
  useEditorStore.setState({ adjustments: { ...useEditorStore.getState().adjustments, crop: null }, zoom: 1 });
});

it('steps Space on from 2× fit to 100 % when the photograph fits at a few percent', () => {
  // 8000 px wide in a 160 px cell at 1×: fit 2 %, 2× fit 4 %.
  useUIStore.setState({ activeView: 'editor', activePanel: Panel.Adjustments });
  useEditorStore.setState({
    originalSize: { width: 8000, height: 5000 },
    baseRenderSize: { width: 160, height: 100, offsetX: 0, offsetY: 0, containerWidth: 160, containerHeight: 100 },
    zoom: 1
  });
  press('Space');
  expect(props.handleZoomChange).toHaveBeenLastCalledWith(0.04);
  useEditorStore.setState({ zoom: 2 });
  press('Space');
  expect(props.handleZoomChange).toHaveBeenLastCalledWith(1.0);
  useEditorStore.setState({ zoom: 50 });
  press('Space');
  expect(props.handleZoomChange).toHaveBeenLastCalledWith(0, true);
  useEditorStore.setState({ zoom: 1 });
});
