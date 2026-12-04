import '../../i18n';
import { describe, expect, it, vi } from 'vitest';
import { fireEvent, screen, within } from '@testing-library/react';
import { useEditorStore } from '../../store/useEditorStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import type { AppSettings } from '../ui/AppProperties';
import { setupDevelopTest, mount, openGroups } from './StudioDevelop.testSupport';

// Mounts the Develop panel (jsdom + React): slow on a loaded host (UISH2).
vi.setConfig({ testTimeout: 30_000 });

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn((name: string) => Promise.resolve(name === 'load_metadata' ? {} : undefined))
}));

setupDevelopTest();

// A track 112 px wide: 100 px of thumb travel (12 px thumb), its centre at y = 10.
const box = { left: -1.5, top: 0, width: 112, height: 20 } as DOMRect;
// The Light tool's sliders (Color grading has its own Highlights and Shadows).
const slider = (name: string) => {
  const light = screen.getByRole('slider', { name: 'Exposure' }).closest('details') ?? document.body;
  const element = within(light as HTMLElement).getByRole('slider', { name }) as HTMLInputElement;
  vi.spyOn(element, 'getBoundingClientRect').mockReturnValue(box);
  element.setPointerCapture = vi.fn();
  return element;
};
const view = () => useEditorStore.getState().clippingView;
const value = (key: string) => useEditorStore.getState().adjustments[key] as number;

describe('Option-drag clipping view on the tone sliders (CLP1)', () => {
  it.each([
    { name: 'Exposure', key: 'exposure', side: 'highlights', perPixel: 0.1 },
    { name: 'Highlights', key: 'highlights', side: 'highlights', perPixel: 2 },
    { name: 'Whites', key: 'whites', side: 'highlights', perPixel: 2 },
    { name: 'Shadows', key: 'shadows', side: 'shadows', perPixel: 2 },
    { name: 'Blacks', key: 'blacks', side: 'shadows', perPixel: 2 }
  ])('$name shows the $side view while Option is held, at full speed', ({ name, key, side, perPixel }) => {
    mount();
    openGroups();
    const track = slider(name);
    expect(track.title).toMatch(side === 'highlights' ? /clipped highlights/ : /clipped shadows/);
    const start = value(key);
    // Pressed with Option: the view shows.
    fireEvent.pointerDown(track, { button: 0, clientX: 54.5, clientY: 10, altKey: true, pointerId: 1 });
    expect(view()).toBe(side);
    // The drag keeps the track's own speed (Lightroom's: Option is the view).
    fireEvent.pointerMove(track, { clientX: 64.5, clientY: 10, altKey: true, pointerId: 1 });
    vi.advanceTimersByTime(50);
    expect(value(key)).toBeCloseTo(start + 10 * perPixel, 6);
    // Option let go while the slider holds still: back to the photo, the drag goes on.
    fireEvent.keyUp(window, { key: 'Alt' });
    expect(view()).toBeNull();
    fireEvent.pointerMove(track, { clientX: 59.5, clientY: 10, pointerId: 1 });
    expect(view()).toBeNull();
    // Pressed again mid-drag: it shows again; releasing the slider ends it.
    fireEvent.keyDown(window, { key: 'Alt' });
    expect(view()).toBe(side);
    fireEvent.pointerUp(track, { pointerId: 1 });
    expect(view()).toBeNull();
    vi.advanceTimersByTime(50);
    expect(value(key)).toBeCloseTo(start + 5 * perPixel, 6);
    // Option after the drag shows nothing.
    fireEvent.keyDown(window, { key: 'Alt' });
    expect(view()).toBeNull();
  });

  it('returns to the clipping warnings that were on before the drag', () => {
    useEditorStore.getState().setEditor({ clipHighlights: true, clipShadows: true });
    mount();
    openGroups();
    const track = slider('Whites');
    fireEvent.pointerDown(track, { button: 0, clientX: 54.5, clientY: 10, altKey: true, pointerId: 2 });
    expect(view()).toBe('highlights');
    // The warnings stay switched on underneath; the view hides them.
    expect(useEditorStore.getState()).toMatchObject({ clipHighlights: true, clipShadows: true });
    fireEvent.pointerMove(track, { clientX: 60.5, clientY: 10, altKey: true, pointerId: 2 });
    fireEvent.pointerUp(track, { pointerId: 2, altKey: true });
    expect(view()).toBeNull();
    expect(useEditorStore.getState()).toMatchObject({ clipHighlights: true, clipShadows: true });
    // One side only stays that side.
    useEditorStore.getState().setEditor({ clipHighlights: false, clipShadows: true });
    const blacks = slider('Blacks');
    fireEvent.pointerDown(blacks, { button: 0, clientX: 54.5, clientY: 10, altKey: true, pointerId: 3 });
    expect(view()).toBe('shadows');
    fireEvent.pointerUp(blacks, { pointerId: 3 });
    expect(view()).toBeNull();
    expect(useEditorStore.getState()).toMatchObject({ clipHighlights: false, clipShadows: true });
  });

  it('ends the view when Option is let go during the drag, and when the window loses focus', () => {
    mount();
    openGroups();
    const track = slider('Shadows');
    fireEvent.pointerDown(track, { button: 0, clientX: 54.5, clientY: 10, altKey: true, pointerId: 4 });
    expect(view()).toBe('shadows');
    // A move without Option (the key let go outside the window) ends it too.
    fireEvent.pointerMove(track, { clientX: 58.5, clientY: 10, pointerId: 4 });
    expect(view()).toBeNull();
    fireEvent.pointerMove(track, { clientX: 60.5, clientY: 10, altKey: true, pointerId: 4 });
    expect(view()).toBe('shadows');
    fireEvent.blur(window);
    expect(view()).toBeNull();
    fireEvent.pointerUp(track, { pointerId: 4 });
    expect(view()).toBeNull();
  });

  it('ends the view when a held label is let go without a scrub', () => {
    mount();
    openGroups();
    const light = screen.getByRole('slider', { name: 'Exposure' }).closest('details') as HTMLElement;
    const label = within(light).getByText('Whites');
    label.setPointerCapture = vi.fn();
    // Pressed and held still (no scrub yet), Option pressed, then the mouse let go first.
    fireEvent.pointerDown(label, { button: 0, clientX: 10, pointerId: 7 });
    fireEvent.keyDown(window, { key: 'Alt' });
    expect(view()).toBe('highlights');
    fireEvent.pointerUp(label, { pointerId: 7, altKey: true });
    expect(view()).toBeNull();
    fireEvent.keyUp(window, { key: 'Alt' });
    fireEvent.keyDown(window, { key: 'Alt' });
    expect(view()).toBeNull();
  });

  it('cancels the held label peek at the default when Option takes over', () => {
    useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, whites: 30 } }));
    mount();
    openGroups();
    const light = screen.getByRole('slider', { name: 'Exposure' }).closest('details') as HTMLElement;
    const label = within(light).getByText('Whites');
    label.setPointerCapture = vi.fn();
    const row = label.closest('.adjustment-control')!;
    fireEvent.pointerDown(label, { button: 0, clientX: 10, pointerId: 9 });
    fireEvent.keyDown(window, { key: 'Alt' });
    expect(view()).toBe('highlights');
    // The hold's time passes: no peek at the default starts under the view.
    vi.advanceTimersByTime(1000);
    expect(row.classList.contains('is-peeking')).toBe(false);
    expect(useEditorStore.getState().previewOverride).toBeNull();
    // Moving scrubs, with the view still shown.
    fireEvent.pointerMove(label, { clientX: 30, altKey: true, pointerId: 9 });
    vi.advanceTimersByTime(50);
    expect(value('whites')).not.toBe(30);
    expect(view()).toBe('highlights');
    fireEvent.pointerUp(label, { pointerId: 9 });
    expect(view()).toBeNull();
  });

  it('keeps Option for fine control where Develop renders without the display variants', () => {
    const settings = useSettingsStore.getState();
    useSettingsStore.setState({
      osPlatform: 'macos',
      appSettings: { ...(settings.appSettings ?? {}), useWgpuRenderer: false } as AppSettings
    });
    try {
      mount();
      openGroups();
      const whites = slider('Whites');
      expect(whites.title).not.toMatch(/clipped/);
      fireEvent.pointerDown(whites, { button: 0, clientX: 54.5, clientY: 10, altKey: true, pointerId: 8 });
      fireEvent.pointerMove(whites, { clientX: 74.5, clientY: 10, altKey: true, pointerId: 8 });
      expect(view()).toBeNull();
      fireEvent.pointerUp(whites, { pointerId: 8 });
      vi.advanceTimersByTime(50);
      // 20 px at a tenth of 2 per px.
      expect(value('whites')).toBeCloseTo(4, 6);
    } finally {
      useSettingsStore.setState({ osPlatform: settings.osPlatform, appSettings: settings.appSettings });
    }
  });

  it('keeps fine control: away from the track on tone sliders, Option on the others', () => {
    mount();
    openGroups();
    // Exposure: 96 px below the track a quarter as far per pixel, with Option
    // held (and the view shown) as without.
    const exposure = slider('Exposure');
    fireEvent.pointerDown(exposure, { button: 0, clientX: 54.5, clientY: 10, altKey: true, pointerId: 5 });
    fireEvent.pointerMove(exposure, { clientX: 54.5, clientY: 106, altKey: true, pointerId: 5 });
    fireEvent.pointerMove(exposure, { clientX: 74.5, clientY: 106, altKey: true, pointerId: 5 });
    expect(view()).toBe('highlights');
    fireEvent.pointerUp(exposure, { pointerId: 5 });
    vi.advanceTimersByTime(50);
    expect(value('exposure')).toBeCloseTo(0.5, 6);
    // The arrow keys step finely too (Exposure: 0.01 with Option, sliderFeel).
    fireEvent.keyDown(exposure, { key: 'ArrowRight', altKey: true });
    vi.advanceTimersByTime(50);
    expect(value('exposure')).toBeCloseTo(0.51, 6);
    // Contrast has no view: Option still moves a tenth as far.
    const contrast = slider('Contrast');
    const before = value('contrast');
    fireEvent.pointerDown(contrast, { button: 0, clientX: 54.5, clientY: 10, altKey: true, pointerId: 6 });
    fireEvent.pointerMove(contrast, { clientX: 74.5, clientY: 10, altKey: true, pointerId: 6 });
    expect(view()).toBeNull();
    fireEvent.pointerUp(contrast, { pointerId: 6 });
    vi.advanceTimersByTime(50);
    expect(value('contrast')).toBeCloseTo(before + 4, 6);
    expect(contrast.title).not.toMatch(/clipped/);
  });
});
