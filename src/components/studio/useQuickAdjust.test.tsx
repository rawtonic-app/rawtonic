import '../../i18n';
import { invoke } from '@tauri-apps/api/core';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, renderHook } from '@testing-library/react';
import { useQuickAdjust } from './useQuickAdjust';
import { useKelvinTarget } from './useKelvinTarget';
import { menuBarKeys } from './AppOverflowMenu';
import { kelvinKey, kelvinTargetFor, setKelvinTarget as setTarget } from './sliderKeyState';
import { createWheelSteps, WHEEL_PIXELS_PER_STEP } from './sliderKeys';
import { useEditorStore, debouncedSetHistory } from '../../store/useEditorStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useUIStore } from '../../store/useUIStore';
import { INITIAL_ADJUSTMENTS, INITIAL_MASK_CONTAINER } from '../../utils/adjustments';
import { createSubMask } from '../../utils/maskUtils';
import { Mask } from '../panel/right/Masks';
import { Panel, type AppSettings, type SelectedImage } from '../ui/AppProperties';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

const PATH = '/qa/photo.dng';
/** The balance the white balance tool read for the open recipe. */
const setKelvinTarget = (path: string, balance: { temperature: number; tint: number } | null) =>
  setTarget(path, kelvinKey(useEditorStore.getState().adjustments, null), balance);
const flush = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));
const editor = () => useEditorStore.getState();
const down = (key: string, code: string, init: KeyboardEventInit = {}, target: Element = document.body) =>
  fireEvent.keyDown(target, { key, code, ...init });
const up = (key: string, code: string, init: KeyboardEventInit = {}, target: Element = document.body) =>
  fireEvent.keyUp(target, { key, code, ...init });
const arrow = (code: string, init: KeyboardEventInit = {}) => down(code, code, init);
/** What the rest of the app would see: keys the hold did not take. */
let seen: KeyboardEvent[] = [];
const record = (event: KeyboardEvent) => void seen.push(event);

function setRecipe(patch: Partial<typeof INITIAL_ADJUSTMENTS>) {
  useEditorStore.setState({ adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), ...patch } });
}

beforeEach(() => {
  seen = [];
  window.addEventListener('keydown', record);
  useUIStore.setState({ activeView: 'editor', activePanel: Panel.Adjustments });
  useEditorStore.setState({
    ...useEditorStore.getInitialState(),
    adjustments: structuredClone(INITIAL_ADJUSTMENTS),
    selectedImage: { path: PATH, width: 6000, height: 4000, isRaw: true, isReady: true } as SelectedImage
  });
  useSettingsStore.setState({ appSettings: null, osPlatform: '' });
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockResolvedValue({ temperature: 5200, tint: 8 });
});
afterEach(() => {
  window.removeEventListener('keydown', record);
  cleanup();
  debouncedSetHistory.cancel();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const hook = (active = true) => renderHook(() => useQuickAdjust(active));

describe('a tap and a hold', () => {
  it("replays a tap once so the key keeps its action, and swallows the hold's own key", () => {
    hook();
    down('w', 'KeyW');
    expect(seen).toHaveLength(0);
    up('w', 'KeyW');
    expect(seen.map((event) => event.code)).toEqual(['KeyW']);
    expect(seen[0].shiftKey).toBe(false);
  });

  it('does not replay a hold that changed a value, and ends the readout', () => {
    const { result } = hook();
    down('w', 'KeyW');
    arrow('ArrowUp');
    expect(editor().adjustments.contrast).toBe(5);
    expect(result.current?.label).toBe('Contrast');
    up('w', 'KeyW');
    expect(seen).toHaveLength(0);
    expect(result.current).toBeNull();
    expect(editor().isSliderDragging).toBe(false);
  });

  it('counts a gesture that moved nothing (a limit) as a hold: no tap, no History step', () => {
    setRecipe({ contrast: 100 });
    hook();
    const steps = editor().history.length;
    down('w', 'KeyW');
    arrow('ArrowUp');
    up('w', 'KeyW');
    debouncedSetHistory.flush();
    expect(seen).toHaveLength(0);
    expect(editor().isSliderDragging).toBe(false);
    expect(editor().history).toHaveLength(steps);
  });

  it('starts only on the plain letter: Shift+Q (Remove Objects) and Ctrl+Q pass', () => {
    hook();
    down('Q', 'KeyQ', { shiftKey: true });
    down('q', 'KeyQ', { ctrlKey: true });
    down('q', 'KeyQ', { metaKey: true });
    expect(seen).toHaveLength(3);
    arrow('ArrowUp');
    expect(editor().adjustments.exposure).toBe(0);
  });

  it('takes no key without a ready photo, in a dialog or in a text field', () => {
    hook();
    const field = document.createElement('input');
    field.type = 'text';
    document.body.append(field);
    down('q', 'KeyQ', {}, field);
    expect(seen).toHaveLength(1);
    field.remove();
    const dialog = document.createElement('dialog');
    dialog.setAttribute('open', '');
    document.body.append(dialog);
    down('q', 'KeyQ');
    expect(seen).toHaveLength(2);
    dialog.remove();
    useEditorStore.setState({ selectedImage: { path: PATH, isReady: false } as SelectedImage });
    down('q', 'KeyQ');
    expect(seen).toHaveLength(3);
  });

  it('is off when inactive', () => {
    hook(false);
    down('q', 'KeyQ');
    expect(seen).toHaveLength(1);
  });

  it('holds on a focused slider as well (Tab put the focus there); a text field keeps the letter', () => {
    hook();
    const range = document.createElement('input');
    range.type = 'range';
    document.body.append(range);
    range.focus();
    down('s', 'KeyS', {}, range);
    arrow('ArrowDown');
    expect(editor().adjustments.shadows).toBe(-5);
    up('s', 'KeyS', {}, range);
    range.remove();
  });
});

describe('arrows and steps', () => {
  it('steps whole-unit sliders 5 / Shift 20 / Alt 1, ↑ → up and ↓ ← down', () => {
    hook();
    down('w', 'KeyW');
    arrow('ArrowUp');
    arrow('ArrowRight', { shiftKey: true });
    expect(editor().adjustments.contrast).toBe(25);
    arrow('ArrowDown', { altKey: true });
    expect(editor().adjustments.contrast).toBe(24);
    arrow('ArrowLeft');
    expect(editor().adjustments.contrast).toBe(19);
    up('w', 'KeyW');
  });

  it("steps Exposure by its slider's 0.1 / 0.33 / 0.01", () => {
    hook();
    down('q', 'KeyQ');
    arrow('ArrowUp');
    expect(editor().adjustments.exposure).toBeCloseTo(0.1);
    arrow('ArrowUp', { shiftKey: true });
    expect(editor().adjustments.exposure).toBeCloseTo(0.43);
    arrow('ArrowDown', { altKey: true });
    expect(editor().adjustments.exposure).toBeCloseTo(0.42);
    up('q', 'KeyQ');
  });

  it("stays in the control's range", () => {
    setRecipe({ brightness: 1.99 });
    hook();
    down('e', 'KeyE');
    arrow('ArrowUp', { shiftKey: true });
    expect(editor().adjustments.brightness).toBe(2);
    up('e', 'KeyE');
  });

  it('takes the arrows from the photo browser and from Alt+Arrow (history back)', () => {
    hook();
    down('d', 'KeyD');
    const event = new KeyboardEvent('keydown', {
      key: 'ArrowRight',
      code: 'ArrowRight',
      altKey: true,
      cancelable: true
    });
    document.body.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    expect(seen.filter((e) => e.code === 'ArrowRight')).toHaveLength(0);
    up('d', 'KeyD');
  });

  it('leaves the arrows to photo navigation without a held letter', () => {
    hook();
    const event = new KeyboardEvent('keydown', {
      key: 'ArrowRight',
      code: 'ArrowRight',
      cancelable: true,
      bubbles: true
    });
    document.body.dispatchEvent(event);
    expect(seen).toHaveLength(1);
    expect(event.defaultPrevented).toBe(false);
  });

  it('resets to the default with Space and keeps Space from cycling the zoom', () => {
    setRecipe({ contrast: 40 });
    hook();
    down('w', 'KeyW');
    down(' ', 'Space');
    expect(editor().adjustments.contrast).toBe(0);
    expect(seen).toHaveLength(0);
    up('w', 'KeyW');
  });

  it('works by the key that types the letter, also where the layout types another script', () => {
    hook();
    // Russian layout: the key at Q types й.
    down('й', 'KeyQ');
    arrow('ArrowUp');
    expect(editor().adjustments.exposure).toBeCloseTo(0.1);
    up('й', 'KeyQ');
    // Option makes another character of the released key.
    down('w', 'KeyW');
    arrow('ArrowUp', { altKey: true });
    up('∑', 'KeyW', { altKey: true });
    expect(editor().adjustments.contrast).toBe(1);
    expect(editor().isSliderDragging).toBe(false);
    expect(seen).toHaveLength(0);
  });

  it('takes a key that arrives as a character only (no code)', () => {
    hook();
    down('q', '');
    arrow('ArrowUp');
    up('q', '');
    expect(editor().adjustments.exposure).toBeCloseTo(0.1);
  });
});

describe('History', () => {
  it('is one step for a whole hold: arrows, wheel and drag together', () => {
    hook();
    const steps = editor().history.length;
    down('q', 'KeyQ');
    arrow('ArrowUp');
    arrow('ArrowUp');
    fireEvent.wheel(document.body, { deltaY: -100 });
    up('q', 'KeyQ');
    expect(editor().isSliderDragging).toBe(false);
    debouncedSetHistory.flush();
    expect(editor().history).toHaveLength(steps + 1);
    expect(editor().adjustments.exposure).toBeCloseTo(0.3);
  });

  it('makes the next hold the next step', () => {
    hook();
    const steps = editor().history.length;
    down('q', 'KeyQ');
    arrow('ArrowUp');
    up('q', 'KeyQ');
    debouncedSetHistory.flush();
    down('w', 'KeyW');
    arrow('ArrowUp');
    up('w', 'KeyW');
    debouncedSetHistory.flush();
    expect(editor().history).toHaveLength(steps + 2);
  });
});

describe('History after a hold that came back', () => {
  it('adds no step and keeps the Redo list when the value ends where it began', () => {
    hook();
    const first = { ...structuredClone(INITIAL_ADJUSTMENTS), contrast: 10 };
    editor().pushHistory(first);
    editor().undo();
    const redoable = () => editor().historyIndex < editor().history.length - 1;
    expect(redoable()).toBe(true);
    down('q', 'KeyQ');
    arrow('ArrowUp');
    arrow('ArrowDown');
    up('q', 'KeyQ');
    debouncedSetHistory.flush();
    expect(editor().adjustments.exposure).toBeCloseTo(0);
    expect(editor().historyIndex).toBe(0);
    expect(redoable()).toBe(true);
  });

  it('also keeps the recipe as it was for Kelvin, which first switches the white balance to Custom', () => {
    setKelvinTarget(PATH, { temperature: 5200, tint: 8 });
    hook();
    const first = { ...structuredClone(INITIAL_ADJUSTMENTS), contrast: 10 };
    editor().pushHistory(first);
    editor().undo();
    down('t', 'KeyT');
    arrow('ArrowUp');
    expect(editor().adjustments.whiteBalance).toBe('custom');
    arrow('ArrowDown');
    up('t', 'KeyT');
    debouncedSetHistory.flush();
    expect(editor().adjustments.whiteBalance).toBeUndefined();
    expect(editor().historyIndex).toBe(0);
    expect(editor().historyIndex < editor().history.length - 1).toBe(true);
  });

  it('still makes a step when the hold ends elsewhere', () => {
    hook();
    const steps = editor().history.length;
    down('q', 'KeyQ');
    arrow('ArrowUp');
    arrow('ArrowUp');
    arrow('ArrowDown');
    up('q', 'KeyQ');
    debouncedSetHistory.flush();
    expect(editor().history).toHaveLength(steps + 1);
  });
});

describe('keys pressed during a hold', () => {
  it('swallows a second letter, so the white balance picker does not start under Q', () => {
    hook();
    down('q', 'KeyQ');
    arrow('ArrowUp');
    down('w', 'KeyW');
    up('w', 'KeyW');
    down('1', 'Digit1');
    down('Delete', 'Delete');
    expect(seen).toHaveLength(0);
    // Q still holds.
    arrow('ArrowUp');
    expect(editor().adjustments.exposure).toBeCloseTo(0.2);
    expect(editor().adjustments.contrast).toBe(0);
    up('q', 'KeyQ');
  });

  it('ends on ⌘ or Ctrl, since macOS drops the letter key up after ⌘', () => {
    const { result } = hook();
    down('q', 'KeyQ');
    arrow('ArrowUp');
    down('Meta', 'MetaLeft', { metaKey: true });
    expect(result.current).toBeNull();
    expect(editor().isSliderDragging).toBe(false);
    // The command goes on to the app, and the hold takes no more arrows.
    down('z', 'KeyZ', { metaKey: true });
    expect(seen.map((e) => e.code)).toEqual(['MetaLeft', 'KeyZ']);
    arrow('ArrowUp');
    expect(editor().adjustments.exposure).toBeCloseTo(0.1);
    // No tap replay for the lost key up.
    up('q', 'KeyQ');
    expect(seen).toHaveLength(3);
  });

  it('does not start a new hold from the auto-repeat of a letter that Ctrl ended (X11), but from a fresh press', () => {
    vi.useFakeTimers();
    let now = 1000;
    vi.spyOn(performance, 'now').mockImplementation(() => now);
    const { result } = hook();
    down('q', 'KeyQ');
    down('Control', 'ControlLeft', { ctrlKey: true });
    up('Control', 'ControlLeft');
    expect(result.current).toBeNull();
    // X11: after the repeat delay, a key up and down (no `repeat` flag) for the held Q.
    now += 700;
    up('q', 'KeyQ');
    down('q', 'KeyQ');
    vi.advanceTimersByTime(100);
    // No new hold: ↑ is the arrow of the app (zoom), not Exposure.
    arrow('ArrowUp');
    expect(editor().adjustments.exposure).toBe(0);
    expect(seen.map((e) => e.code)).toEqual(['ControlLeft', 'ArrowUp']);
    // More repeats, and a repeat flagged by the browser, change nothing either.
    up('q', 'KeyQ');
    down('q', 'KeyQ');
    down('q', 'KeyQ', { repeat: true });
    // None of them reaches the app's own Q key (the spot tool).
    expect(seen.map((e) => e.code)).toEqual(['ControlLeft', 'ArrowUp']);
    // Let go for real, then press again: a hold.
    up('q', 'KeyQ');
    vi.advanceTimersByTime(100);
    down('q', 'KeyQ');
    arrow('ArrowUp');
    expect(editor().adjustments.exposure).toBeCloseTo(0.1);
    up('q', 'KeyQ');
    vi.advanceTimersByTime(100);
  });

  it('keeps the auto-repeat of a letter that Ctrl ended away from the app keys (WebKitGTK on X11: first repeat without the flag, then repeat: true)', () => {
    vi.useFakeTimers();
    const { result } = hook();
    down('q', 'KeyQ');
    down('Control', 'ControlLeft', { ctrlKey: true });
    up('Control', 'ControlLeft');
    expect(result.current).toBeNull();
    // Measured in WebKitGTK 2.54 under Xvfb: the repeat after Ctrl starts
    // without the flag, the following ones carry it.
    down('q', 'KeyQ');
    for (let i = 0; i < 20; i++) down('q', 'KeyQ', { repeat: true });
    arrow('ArrowUp');
    // Neither a hold nor the spot tool's Q: only Ctrl and ↑ reach the app.
    expect(editor().adjustments.exposure).toBe(0);
    expect(seen.map((e) => e.code)).toEqual(['ControlLeft', 'ArrowUp']);
    up('q', 'KeyQ');
    vi.advanceTimersByTime(100);
    // The letter let go: a tap on it is the app's again.
    down('q', 'KeyQ');
    up('q', 'KeyQ');
    vi.advanceTimersByTime(100);
    expect(seen.map((e) => e.code)).toEqual(['ControlLeft', 'ArrowUp', 'KeyQ']);
  });

  it('sees the letter let go while another slider key is held, so the next press holds again', () => {
    vi.useFakeTimers();
    hook();
    down('q', 'KeyQ');
    down('Control', 'ControlLeft', { ctrlKey: true });
    up('Control', 'ControlLeft');
    down('w', 'KeyW');
    up('q', 'KeyQ');
    arrow('ArrowUp');
    up('w', 'KeyW');
    vi.advanceTimersByTime(100);
    down('q', 'KeyQ');
    arrow('ArrowUp');
    expect(editor().adjustments.exposure).toBeCloseTo(0.1);
    up('q', 'KeyQ');
    vi.advanceTimersByTime(100);
  });

  it('lets a letter start a hold again after Ctrl ended it and the letter was let go', () => {
    vi.useFakeTimers();
    hook();
    down('q', 'KeyQ');
    down('Control', 'ControlLeft', { ctrlKey: true });
    up('q', 'KeyQ');
    vi.advanceTimersByTime(100);
    up('Control', 'ControlLeft');
    down('q', 'KeyQ');
    arrow('ArrowUp');
    expect(editor().adjustments.exposure).toBeCloseTo(0.1);
    up('q', 'KeyQ');
    vi.advanceTimersByTime(100);
  });

  it('ends on blur and when the window is hidden, without a tap', () => {
    const { result } = hook();
    down('r', 'KeyR');
    arrow('ArrowUp');
    act(() => void window.dispatchEvent(new Event('blur')));
    expect(result.current).toBeNull();
    expect(editor().isSliderDragging).toBe(false);
    down('r', 'KeyR');
    arrow('ArrowUp');
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
    act(() => void document.dispatchEvent(new Event('visibilitychange')));
    delete (document as { hidden?: boolean }).hidden;
    expect(result.current).toBeNull();
    expect(editor().isSliderDragging).toBe(false);
    expect(seen).toHaveLength(0);
  });

  it('ends when it is turned off while held', () => {
    const { rerender } = renderHook(({ on }) => useQuickAdjust(on), { initialProps: { on: true } });
    down('q', 'KeyQ');
    arrow('ArrowUp');
    expect(editor().isSliderDragging).toBe(true);
    rerender({ on: false });
    expect(editor().isSliderDragging).toBe(false);
  });

  it('keeps the hold through the key up and down X11 sends for an auto-repeating letter', () => {
    vi.useFakeTimers();
    let now = 1000;
    vi.spyOn(performance, 'now').mockImplementation(() => now);
    hook();
    down('q', 'KeyQ');
    arrow('ArrowUp');
    now += 600;
    up('q', 'KeyQ');
    down('q', 'KeyQ');
    vi.advanceTimersByTime(100);
    expect(editor().isSliderDragging).toBe(true);
    arrow('ArrowUp');
    expect(editor().adjustments.exposure).toBeCloseTo(0.2);
    up('q', 'KeyQ');
    vi.advanceTimersByTime(100);
    expect(editor().isSliderDragging).toBe(false);
    expect(seen).toHaveLength(0);
  });

  it('lets a quick tap through at once', () => {
    vi.useFakeTimers();
    hook();
    down('w', 'KeyW');
    up('w', 'KeyW');
    expect(seen).toHaveLength(1);
  });

  it('keeps Alt (finer steps) from opening the menu bar when it comes up', () => {
    const toggle = vi.fn();
    const stop = menuBarKeys(toggle);
    hook();
    try {
      down('q', 'KeyQ');
      down('Alt', 'AltLeft', { altKey: true });
      arrow('ArrowUp', { altKey: true });
      up('q', 'KeyQ');
      up('Alt', 'AltLeft');
      expect(toggle).not.toHaveBeenCalled();
      // A plain Alt tap later still opens it.
      down('Alt', 'AltLeft', { altKey: true });
      up('Alt', 'AltLeft');
      expect(toggle).toHaveBeenCalledTimes(1);
    } finally {
      stop();
    }
  });
});

describe('the wheel', () => {
  it('counts a mouse notch (100 px) or a line as one plain step, Shift and Alt as the arrows', () => {
    hook();
    down('w', 'KeyW');
    fireEvent.wheel(document.body, { deltaY: -100 });
    expect(editor().adjustments.contrast).toBe(5);
    fireEvent.wheel(document.body, { deltaY: 3, deltaMode: 1 });
    expect(editor().adjustments.contrast).toBe(0);
    fireEvent.wheel(document.body, { deltaY: -100, shiftKey: true });
    expect(editor().adjustments.contrast).toBe(20);
    // Shift turns the wheel sideways on macOS.
    fireEvent.wheel(document.body, { deltaX: 100, deltaY: 0, shiftKey: true });
    expect(editor().adjustments.contrast).toBe(0);
    fireEvent.wheel(document.body, { deltaY: -100, altKey: true });
    expect(editor().adjustments.contrast).toBe(1);
    up('w', 'KeyW');
  });

  it('works anywhere in the window, panel included, and takes the scroll', () => {
    hook();
    const panel = document.createElement('div');
    panel.className = 'studio-develop';
    document.body.append(panel);
    down('q', 'KeyQ');
    const event = new WheelEvent('wheel', { deltaY: -100, bubbles: true, cancelable: true });
    panel.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    expect(editor().adjustments.exposure).toBeCloseTo(0.1);
    up('q', 'KeyQ');
    panel.remove();
    // Without a held letter the panel scrolls as before.
    const free = new WheelEvent('wheel', { deltaY: -100, bubbles: true, cancelable: true });
    document.body.dispatchEvent(free);
    expect(free.defaultPrevented).toBe(false);
  });

  it('turns a trackpad flick into a bounded number of steps', () => {
    hook();
    down('w', 'KeyW');
    // 60 events of 5 px: 300 px, 7 steps at 40 px each, not 60.
    for (let i = 0; i < 60; i++) fireEvent.wheel(document.body, { deltaY: -5 });
    expect(editor().adjustments.contrast).toBe(35);
    up('w', 'KeyW');
  });

  it('adds up steps within the drag commit interval', () => {
    const { result } = hook();
    down('q', 'KeyQ');
    fireEvent.wheel(document.body, { deltaY: -100 });
    fireEvent.wheel(document.body, { deltaY: -100 });
    expect(result.current?.value).toBeCloseTo(0.2);
    up('q', 'KeyQ');
  });

  it('starts every hold with an empty wheel: a trackpad remainder does not carry to the next slider', () => {
    hook();
    down('q', 'KeyQ');
    fireEvent.wheel(document.body, { deltaY: -30 });
    up('q', 'KeyQ');
    down('w', 'KeyW');
    fireEvent.wheel(document.body, { deltaY: -10 });
    up('w', 'KeyW');
    expect(editor().adjustments.exposure).toBe(0);
    expect(editor().adjustments.contrast).toBe(0);
  });

  describe('createWheelSteps', () => {
    it('gives one step per notch or line, whatever its size', () => {
      const steps = createWheelSteps();
      expect(steps({ deltaY: -100, deltaX: 0, deltaMode: 0 })).toBe(1);
      expect(steps({ deltaY: -120, deltaX: 0, deltaMode: 0 })).toBe(1);
      expect(steps({ deltaY: 300, deltaX: 0, deltaMode: 0 })).toBe(-1);
      expect(steps({ deltaY: -1, deltaX: 0, deltaMode: 1 })).toBe(1);
      expect(steps({ deltaY: 9, deltaX: 0, deltaMode: 1 })).toBe(-1);
    });

    it('adds small pixel deltas up to a step per 40 px and drops the pixels of the other way', () => {
      const steps = createWheelSteps();
      const total = Array.from({ length: 100 }, () => steps({ deltaY: -4, deltaX: 0, deltaMode: 0 })).reduce(
        (a, b) => a + b
      );
      expect(total).toBe(400 / WHEEL_PIXELS_PER_STEP);
      steps({ deltaY: -30, deltaX: 0, deltaMode: 0 });
      expect(steps({ deltaY: 30, deltaX: 0, deltaMode: 0 })).toBe(0);
      expect(steps({ deltaY: 30, deltaX: 0, deltaMode: 0 })).toBe(-1);
    });

    it('reads the sideways delta of Shift+wheel and ignores an empty event', () => {
      const steps = createWheelSteps();
      expect(steps({ deltaY: 0, deltaX: -100, deltaMode: 0 })).toBe(1);
      expect(steps({ deltaY: 0, deltaX: 0, deltaMode: 0 })).toBe(0);
    });
  });
});

describe('a drag over the photo', () => {
  it("moves the value at the pixel rate (Alt a tenth) and swallows the photo's own click", () => {
    vi.useFakeTimers();
    hook();
    const viewer = document.createElement('div');
    viewer.className = 'studio-viewer';
    document.body.append(viewer);
    const clicks = vi.fn();
    window.addEventListener('click', clicks);
    down('w', 'KeyW');
    fireEvent.pointerDown(viewer, { button: 0, clientX: 100, clientY: 100 });
    fireEvent.pointerMove(viewer, { clientX: 140, clientY: 100 });
    fireEvent.pointerUp(viewer, { clientX: 140, clientY: 100 });
    expect(editor().adjustments.contrast).toBe(10);
    fireEvent.pointerDown(viewer, { button: 0, clientX: 100, clientY: 100 });
    fireEvent.pointerMove(viewer, { clientX: 140, clientY: 100, altKey: true });
    expect(editor().adjustments.contrast).toBe(11);
    fireEvent.pointerUp(viewer, { clientX: 140, clientY: 100 });
    fireEvent.click(viewer);
    expect(clicks).not.toHaveBeenCalled();
    up('w', 'KeyW');
    window.removeEventListener('click', clicks);
    vi.advanceTimersByTime(500); // Expire swallowNextClick even without a browser click.
    viewer.remove();
  });
});

describe('a drag in many small moves', () => {
  it('ends where one big move ends, and back again', () => {
    vi.useFakeTimers();
    hook();
    const viewer = document.createElement('div');
    viewer.className = 'studio-viewer';
    document.body.append(viewer);
    down('w', 'KeyW');
    fireEvent.pointerDown(viewer, { button: 0, clientX: 0, clientY: 10 });
    for (let x = 1; x <= 40; x++) fireEvent.pointerMove(viewer, { clientX: x, clientY: 10 });
    expect(editor().adjustments.contrast).toBe(10);
    for (let x = 39; x >= 0; x--) fireEvent.pointerMove(viewer, { clientX: x, clientY: 10 });
    expect(editor().adjustments.contrast).toBe(0);
    fireEvent.pointerUp(viewer, { clientX: 0 });
    up('w', 'KeyW');
    vi.advanceTimersByTime(500); // Expire swallowNextClick even without a browser click.
    viewer.remove();
  });
});

describe('a Kelvin drag', () => {
  it('adds up on the slider track, not on rounded Kelvin', () => {
    setKelvinTarget(PATH, { temperature: 5200, tint: 8 });
    vi.useFakeTimers();
    hook();
    const viewer = document.createElement('div');
    viewer.className = 'studio-viewer';
    document.body.append(viewer);
    const dragged = (moves: number[]) => {
      setRecipe({});
      down('t', 'KeyT');
      fireEvent.pointerDown(viewer, { button: 0, clientX: 0, clientY: 10 });
      let x = 0;
      for (const move of moves) fireEvent.pointerMove(viewer, { clientX: (x += move), clientY: 10, altKey: true });
      fireEvent.pointerUp(viewer, { clientX: x });
      up('t', 'KeyT');
      return editor().adjustments.wbTemperature;
    };
    const big = dragged([40]);
    const small = dragged(Array(40).fill(1));
    expect(small).toBe(big);
    vi.advanceTimersByTime(500); // Expire swallowNextClick even without a browser click.
    viewer.remove();
  });

  it('starts again from a value an arrow, the wheel or Space set during the drag', () => {
    vi.useFakeTimers();
    hook();
    const viewer = document.createElement('div');
    viewer.className = 'studio-viewer';
    document.body.append(viewer);
    down('w', 'KeyW');
    fireEvent.pointerDown(viewer, { button: 0, clientX: 0, clientY: 10 });
    fireEvent.pointerMove(viewer, { clientX: 40, clientY: 10 });
    expect(editor().adjustments.contrast).toBe(10);
    down(' ', 'Space');
    expect(editor().adjustments.contrast).toBe(0);
    fireEvent.pointerMove(viewer, { clientX: 44, clientY: 10 });
    expect(editor().adjustments.contrast).toBe(1);
    arrow('ArrowUp');
    fireEvent.pointerMove(viewer, { clientX: 48, clientY: 10 });
    expect(editor().adjustments.contrast).toBe(7);
    fireEvent.pointerUp(viewer, { clientX: 48 });
    up('w', 'KeyW');
    vi.advanceTimersByTime(500); // Expire swallowNextClick even without a browser click.
    viewer.remove();
  });
});

describe('what the held key changes', () => {
  it('is the selected layer in Masks, else the photo', () => {
    const linear = createSubMask(Mask.Linear, { width: 6000, height: 4000 } as SelectedImage);
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = [{ ...structuredClone(INITIAL_MASK_CONTAINER), id: 'layer', name: 'Sky', subMasks: [linear] }];
    useEditorStore.setState({ adjustments, activeMaskContainerId: 'layer', activeMaskId: linear.id });
    useUIStore.setState({ activePanel: Panel.Masks });
    hook();
    down('r', 'KeyR');
    arrow('ArrowUp');
    up('r', 'KeyR');
    expect(editor().adjustments.masks[0].adjustments.saturation).toBe(5);
    expect(editor().adjustments.saturation).toBe(0);
  });

  it('starts from the default of the photo for Space: the develop defaults, not zero', () => {
    useEditorStore.setState({
      selectedImage: {
        path: PATH,
        isRaw: true,
        isReady: true,
        photoDefaults: { resolved: { settings: { contrast: 12 }, levels: [] } }
      } as unknown as SelectedImage
    });
    setRecipe({ contrast: 40 });
    hook();
    down('w', 'KeyW');
    down(' ', 'Space');
    up('w', 'KeyW');
    expect(editor().adjustments.contrast).toBe(12);
  });

  it('moves Temperature in Kelvin while the white balance tool shows it (50 / 200 / 10 K)', () => {
    setKelvinTarget(PATH, { temperature: 5200, tint: 8 });
    hook();
    down('t', 'KeyT');
    arrow('ArrowUp');
    expect(editor().adjustments).toMatchObject({ whiteBalance: 'custom', wbTemperature: 5250, wbTint: 8 });
    arrow('ArrowUp', { shiftKey: true });
    expect(editor().adjustments.wbTemperature).toBe(5450);
    arrow('ArrowDown', { altKey: true });
    expect(editor().adjustments.wbTemperature).toBe(5440);
    expect(editor().adjustments.temperature).toBe(0);
    // Space goes back to where the hold began: As Shot again.
    down(' ', 'Space');
    expect(editor().adjustments.wbTemperature).toBeUndefined();
    expect(editor().adjustments.whiteBalance).toBeUndefined();
    up('t', 'KeyT');
  });

  it('moves the Kelvin tint, keeps the temperature, and follows a light preset', () => {
    setKelvinTarget(PATH, { temperature: 5200, tint: 8 });
    setRecipe({ whiteBalance: 'tungsten' });
    hook();
    // Tint has no letter by default: assign one.
    useSettingsStore.setState({ appSettings: { keybinds: { slider_tint: ['KeyG'] } } as unknown as AppSettings });
    down('g', 'KeyG');
    arrow('ArrowUp');
    expect(editor().adjustments).toMatchObject({ whiteBalance: 'custom', wbTemperature: 2850, wbTint: 5 });
    up('g', 'KeyG');
  });

  it('moves the relative sliders for a JPEG, a layer or a RAW without a camera white balance', () => {
    useEditorStore.setState({
      selectedImage: { path: '/qa/photo.jpg', isRaw: false, isReady: true } as SelectedImage
    });
    hook();
    down('t', 'KeyT');
    arrow('ArrowUp');
    up('t', 'KeyT');
    expect(editor().adjustments.temperature).toBe(5);
    expect(editor().adjustments.wbTemperature).toBeUndefined();
    useEditorStore.setState({ selectedImage: { path: PATH, isRaw: true, isReady: true } as SelectedImage });
    setRecipe({});
    vi.mocked(invoke).mockResolvedValue(null);
    setKelvinTarget(PATH, null);
    down('t', 'KeyT');
    arrow('ArrowUp');
    up('t', 'KeyT');
    expect(editor().adjustments.temperature).toBe(5);
  });

  it('leaves Temperature alone while the balance of a just opened RAW is not read (no queue, no relative change)', () => {
    useEditorStore.setState({ selectedImage: { path: '/qa/other.dng', isRaw: true, isReady: true } as SelectedImage });
    hook();
    down('t', 'KeyT');
    arrow('ArrowUp');
    up('t', 'KeyT');
    expect(editor().adjustments.temperature).toBe(0);
    expect(editor().adjustments.wbTemperature).toBeUndefined();
    expect(seen).toHaveLength(0);
  });

  it('does not use a balance read for another camera profile', () => {
    setRecipe({ cameraProfile: 'old' } as never);
    setKelvinTarget(PATH, { temperature: 3000, tint: 40 });
    setRecipe({ cameraProfile: 'new' } as never);
    hook();
    down('t', 'KeyT');
    arrow('ArrowUp');
    up('t', 'KeyT');
    expect(editor().adjustments.wbTemperature).toBeUndefined();
  });

  it('has Tint, Vibrance, Structure and Dehaze free by default, assignable in Preferences', () => {
    hook();
    down('g', 'KeyG');
    up('g', 'KeyG');
    expect(seen).toHaveLength(1);
    useSettingsStore.setState({
      appSettings: { keybinds: { slider_vibrance: ['KeyG'], slider_dehaze: ['KeyK'] } } as unknown as AppSettings
    });
    down('g', 'KeyG');
    arrow('ArrowUp');
    up('g', 'KeyG');
    down('k', 'KeyK');
    arrow('ArrowDown');
    up('k', 'KeyK');
    expect(editor().adjustments.vibrance).toBe(5);
    expect(editor().adjustments.dehaze).toBe(-5);
  });

  it('follows a letter the user moved: the old letter is a plain key again', () => {
    useSettingsStore.setState({ appSettings: { keybinds: { slider_exposure: ['KeyK'] } } as unknown as AppSettings });
    hook();
    down('q', 'KeyQ');
    expect(seen).toHaveLength(1);
    up('q', 'KeyQ');
    down('k', 'KeyK');
    arrow('ArrowUp');
    up('k', 'KeyK');
    expect(editor().adjustments.exposure).toBeCloseTo(0.1);
  });
});

describe('the readout', () => {
  it('follows Shift and Alt coming and going while the letter is held', () => {
    const { result } = hook();
    down('q', 'KeyQ');
    arrow('ArrowUp', { shiftKey: true });
    expect(result.current?.mode).toBe('coarse');
    up('Shift', 'ShiftLeft');
    expect(result.current?.mode).toBeNull();
    down('Alt', 'AltLeft', { altKey: true });
    expect(result.current?.mode).toBe('fine');
    up('Alt', 'AltLeft');
    expect(result.current?.mode).toBeNull();
    up('q', 'KeyQ');
  });

  it('shows value, unit and the Shift or Alt mode', () => {
    setKelvinTarget(PATH, { temperature: 5200, tint: 8 });
    const { result } = hook();
    down('t', 'KeyT');
    arrow('ArrowUp', { shiftKey: true });
    expect(result.current).toMatchObject({ label: 'Temperature', value: 5400, unit: 'K', mode: 'coarse' });
    arrow('ArrowUp', { altKey: true });
    expect(result.current).toMatchObject({ value: 5410, mode: 'fine' });
    up('t', 'KeyT');
  });

  it('appears at the pointer and otherwise in the middle of the window', () => {
    const { result } = hook();
    down('w', 'KeyW');
    arrow('ArrowUp');
    expect(result.current).toMatchObject({ x: window.innerWidth / 2, y: window.innerHeight / 2 });
    fireEvent.wheel(document.body, { deltaY: -100, clientX: 300, clientY: 200 });
    expect(result.current).toMatchObject({ x: 300, y: 200 });
    up('w', 'KeyW');
  });
});

describe('the row of the held slider', () => {
  it('lights up after a short hold or the first change, and the hovered arrows keep still', async () => {
    const { sliderKeyHeld, useSliderKeyShown } = await import('./sliderKeyState');
    vi.useFakeTimers();
    hook();
    const row = renderHook(() => useSliderKeyShown('contrast'));
    expect(row.result.current).toBe(false);
    down('w', 'KeyW');
    expect(sliderKeyHeld()).toBe(true);
    expect(row.result.current).toBe(false);
    act(() => void vi.advanceTimersByTime(250));
    expect(row.result.current).toBe(true);
    up('w', 'KeyW');
    // A hold of this length waits out an auto-repeat's key up and down.
    act(() => void vi.advanceTimersByTime(50));
    expect(row.result.current).toBe(false);
    expect(sliderKeyHeld()).toBe(false);
    // A tap does not flash the row.
    down('w', 'KeyW');
    act(() => void up('w', 'KeyW'));
    expect(row.result.current).toBe(false);
  });
});

describe('the Kelvin balance read while Develop is open', () => {
  const recipe = { renderVersion: 24, cameraProfile: 'a', toneMapper: 'agx' };
  const read = (path: string, isRaw: boolean, values = recipe) =>
    renderHook((props) => useKelvinTarget(props.path, props.isRaw, props.values), {
      initialProps: { path, isRaw, values }
    });

  it("is stored for the photo and the recipe's inputs, whichever tab is shown", async () => {
    read('/qa/read.dng', true);
    await flush();
    expect(vi.mocked(invoke)).toHaveBeenCalledWith(
      expect.any(String),
      expect.objectContaining({ imagePath: '/qa/read.dng' })
    );
    expect(kelvinTargetFor('/qa/read.dng', kelvinKey(recipe, null))).toEqual({ temperature: 5200, tint: 8 });
    // Another profile is another reading.
    expect(kelvinTargetFor('/qa/read.dng', kelvinKey({ ...recipe, cameraProfile: 'b' }, null))).toBeUndefined();
  });

  it('is read again for a changed camera profile, and stores the new reading', async () => {
    const { rerender } = read('/qa/profile.dng', true);
    await flush();
    vi.mocked(invoke).mockResolvedValue({ temperature: 4100, tint: -3 });
    rerender({ path: '/qa/profile.dng', isRaw: true, values: { ...recipe, cameraProfile: 'b' } });
    await flush();
    expect(kelvinTargetFor('/qa/profile.dng', kelvinKey({ ...recipe, cameraProfile: 'b' }, null))).toEqual({
      temperature: 4100,
      tint: -3
    });
  });

  it('stores nothing for a JPEG, and the relative sliders (null) when the read fails', async () => {
    vi.mocked(invoke).mockClear();
    read('/qa/pic.jpg', false);
    await flush();
    expect(vi.mocked(invoke)).not.toHaveBeenCalled();
    vi.mocked(invoke).mockRejectedValue(new Error('offline'));
    read('/qa/fail.dng', true);
    await flush();
    expect(kelvinTargetFor('/qa/fail.dng', kelvinKey(recipe, null))).toBeNull();
  });
});
