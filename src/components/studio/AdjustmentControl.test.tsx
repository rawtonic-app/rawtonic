import '../../i18n';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, act } from '@testing-library/react';
import { useEditorStore, debouncedSetHistory } from '../../store/useEditorStore';
import { INITIAL_ADJUSTMENTS } from '../../utils/adjustments';
import AdjustmentControl, { dragPrecision } from './AdjustmentControl';
import { histogramBins } from './StudioHistogram';
import { visibleRange } from './StudioBrowser';
import { EXPOSURE_KEYS, HSL_TRAVEL_PT, KELVIN_KEYS } from './sliderFeel';
import { KELVIN_SCALE } from '../../utils/whiteBalance';
import { setSliderKeyHeld, showSliderKey } from './sliderKeyState';

beforeEach(() => vi.stubGlobal('requestAnimationFrame', (fn: FrameRequestCallback) => setTimeout(() => fn(0), 16)));
afterEach(() => {
  cleanup();
  debouncedSetHistory.cancel();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});
describe('professional adjustment control', () => {
  // A track 112 px wide from x = -1.5: 100 px of thumb travel (12 px thumb), at 0 the
  // thumb's centre sits at -1.5 + 6 + 50 = 54.5.
  const box = { left: -1.5, top: 0, width: 112, height: 20 } as DOMRect;
  const exposure = (change = vi.fn()) => {
    render(<AdjustmentControl label="Exposure" value={0} min={-5} max={5} step={0.01} onChange={change} />);
    const slider = screen.getByRole('slider', { name: 'Exposure' }) as HTMLInputElement;
    vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue(box);
    slider.setPointerCapture = vi.fn();
    return { slider, change };
  };
  it("grabs the thumb without a jump and moves the track's own distance along it", () => {
    const { slider, change } = exposure();
    // A press 3 px off the thumb's centre: no change (the native slider jumped).
    const press = fireEvent.pointerDown(slider, { button: 0, clientX: 57.5, clientY: 10, pointerId: 1 });
    expect(press).toBe(false);
    expect(change).not.toHaveBeenCalled();
    // 20 px along the track = 20 % of the range.
    fireEvent.pointerMove(slider, { clientX: 77.5, clientY: 10, pointerId: 1 });
    fireEvent.pointerUp(slider, { pointerId: 1 });
    expect(change).toHaveBeenLastCalledWith(2);
    expect(document.activeElement).toBe(document.body);
    expect(slider.closest('.adjustment-control')!.classList.contains('is-active')).toBe(false);
  });
  it('marks a pointer press on the track so its focus never draws a ring', () => {
    const { slider, change } = exposure();
    const focusSpy = vi.spyOn(slider, 'focus');
    fireEvent.pointerDown(slider, { button: 0, clientX: 57.5, clientY: 10, pointerId: 1 });
    expect(change).not.toHaveBeenCalled();
    // A pointer drag focuses the track without :focus-visible and marks it so
    // the CSS can suppress the ring (WebKit that ignored the focus options
    // still matches data-pointer-focus in styles.css).
    expect(focusSpy).toHaveBeenCalledWith({ focusVisible: false });
    expect(slider.getAttribute('data-pointer-focus')).toBe('');
    // Any blur clears the marker: Tab/Arrow back in shows the keyboard ring.
    fireEvent.blur(slider);
    expect(slider.hasAttribute('data-pointer-focus')).toBe(false);
  });
  it('leaves no pointer-focus marker for a purely keyboard focus', () => {
    const { slider } = exposure();
    slider.focus();
    expect(slider.hasAttribute('data-pointer-focus')).toBe(false);
  });
  it('moves the thumb to a press beside it, then drags from there', () => {
    const calls: string[] = [];
    const change = vi.fn((v: number) => calls.push(`change ${v}`));
    render(
      <AdjustmentControl
        label="Exposure"
        value={0}
        min={-5}
        max={5}
        step={0.01}
        onChange={change}
        onInteraction={(active) => calls.push(`interaction ${active}`)}
      />
    );
    const slider = screen.getByRole('slider', { name: 'Exposure' }) as HTMLInputElement;
    vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue(box);
    slider.setPointerCapture = vi.fn();
    fireEvent.pointerDown(slider, { button: 0, clientX: 14.5, clientY: 10, pointerId: 1 });
    expect(change).toHaveBeenLastCalledWith(-4);
    // Codex r1: the jump belongs to the drag (one history step), so the
    // interaction starts before its value is sent.
    expect(calls.slice(0, 2)).toEqual(['interaction true', 'change -4']);
    fireEvent.pointerMove(slider, { clientX: 24.5, clientY: 10, pointerId: 1 });
    fireEvent.pointerUp(slider, { pointerId: 1 });
    expect(change).toHaveBeenLastCalledWith(-3);
  });
  it('ends draft rendering at each release but keeps a double-click reset in one undo step', () => {
    vi.useFakeTimers();
    const store = () => useEditorStore.getState();
    useEditorStore.setState(useEditorStore.getInitialState());
    store().resetHistory({ ...INITIAL_ADJUSTMENTS, exposure: 4.55 });
    const interaction = vi.fn((active: boolean) => store().setEditor({ isSliderDragging: active }));
    render(
      <AdjustmentControl
        label="Exposure"
        value={4.55}
        min={-5}
        max={5}
        step={0.01}
        onChange={(exposure) => {
          const adjustments = { ...store().adjustments, exposure };
          store().setEditor({ adjustments });
          debouncedSetHistory(adjustments);
        }}
        onInteraction={interaction}
      />
    );
    const slider = screen.getByRole('slider');
    vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue(box);
    slider.setPointerCapture = vi.fn();
    const click = () => {
      fireEvent.pointerDown(slider, { button: 0, clientX: 84.5, clientY: 10, pointerId: 1 });
      fireEvent.pointerUp(slider, { pointerId: 1 });
      expect(store().isSliderDragging).toBe(false);
    };
    click();
    expect(store().adjustments.exposure).toBe(3);
    act(() => vi.advanceTimersByTime(100));
    click();
    fireEvent.doubleClick(slider);
    expect(store().isSliderDragging).toBe(false);
    act(() => vi.advanceTimersByTime(600));
    expect(store().history.map((r) => r.exposure)).toEqual([4.55, 0]);
    act(() => store().undo());
    expect(store().adjustments.exposure).toBe(4.55);
    click();
    act(() => vi.advanceTimersByTime(500));
    expect(store().history.map((r) => r.exposure)).toEqual([4.55, 3]);
  });
  it('does not coalesce photo history from a view-only control without an editor interaction', () => {
    vi.useFakeTimers();
    const store = () => useEditorStore.getState();
    useEditorStore.setState(useEditorStore.getInitialState());
    store().resetHistory(INITIAL_ADJUSTMENTS);
    const edited = { ...INITIAL_ADJUSTMENTS, exposure: 2 };
    store().setEditor({ adjustments: edited });
    debouncedSetHistory(edited);
    const { slider } = exposure();
    for (let i = 0; i < 2; i++) {
      fireEvent.pointerDown(slider, { button: 0, clientX: 84.5, clientY: 10, pointerId: 1 });
      fireEvent.pointerUp(slider, { pointerId: 1 });
    }
    act(() => vi.advanceTimersByTime(600));
    expect(store().history.map((r) => r.exposure)).toEqual([0, 2]);
  });
  it('settles a click before a command or another label starts an interaction', () => {
    vi.useFakeTimers();
    const interactions: boolean[] = [];
    render(
      <AdjustmentControl
        label="Exposure"
        value={0}
        min={-5}
        max={5}
        step={0.01}
        onChange={() => {}}
        onInteraction={(active) => interactions.push(active)}
      />
    );
    const slider = screen.getByRole('slider');
    vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue(box);
    slider.setPointerCapture = vi.fn();
    const click = () => {
      fireEvent.pointerDown(slider, { button: 0, clientX: 84.5, clientY: 10, pointerId: 1 });
      fireEvent.pointerUp(slider, { pointerId: 1 });
    };
    click();
    fireEvent.keyDown(slider, { key: 'z', ctrlKey: true });
    expect(interactions).toEqual([true, false]);
    click();
    fireEvent.pointerDown(document.body);
    expect(interactions).toEqual([true, false, true, false]);
    act(() => vi.advanceTimersByTime(600));
    expect(interactions).toHaveLength(4);
  });
  it('keeps two quick clicks at different positions as separate steps', () => {
    vi.useFakeTimers();
    const commits: number[] = [];
    let current = 0;
    render(
      <AdjustmentControl
        label="Exposure"
        value={0}
        min={-5}
        max={5}
        step={0.01}
        onChange={(v) => {
          current = v;
        }}
        onInteraction={(active) => {
          if (!active) commits.push(current);
        }}
      />
    );
    const slider = screen.getByRole('slider');
    vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue(box);
    slider.setPointerCapture = vi.fn();
    for (const x of [84.5, 24.5]) {
      fireEvent.pointerDown(slider, { button: 0, clientX: x, clientY: 10, pointerId: 1 });
      fireEvent.pointerUp(slider, { pointerId: 1 });
    }
    act(() => vi.advanceTimersByTime(500));
    expect(commits).toEqual([3, -3]);
  });
  it('settles a track click before focus leaves for another control', () => {
    vi.useFakeTimers();
    const interaction = vi.fn();
    render(
      <AdjustmentControl
        label="Exposure"
        value={0}
        min={-5}
        max={5}
        step={0.01}
        onChange={() => {}}
        onInteraction={interaction}
      />
    );
    const slider = screen.getByRole('slider');
    vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue(box);
    slider.setPointerCapture = vi.fn();
    fireEvent.pointerDown(slider, { button: 0, clientX: 84.5, clientY: 10, pointerId: 1 });
    fireEvent.pointerUp(slider, { pointerId: 1 });
    expect(interaction.mock.calls).toEqual([[true], [false]]);
    fireEvent.blur(slider);
    act(() => vi.advanceTimersByTime(600));
    expect(interaction.mock.calls).toEqual([[true], [false]]);
  });
  it('moves less per pixel the farther the pointer is from the track', () => {
    const { slider, change } = exposure();
    fireEvent.pointerDown(slider, { button: 0, clientX: 54.5, clientY: 10, pointerId: 1 });
    // 96 px below the track's centre: a quarter, 20 px = 0.5 EV.
    fireEvent.pointerMove(slider, { clientX: 54.5, clientY: 106, pointerId: 1 });
    fireEvent.pointerMove(slider, { clientX: 74.5, clientY: 106, pointerId: 1 });
    expect(change).toHaveBeenLastCalledWith(0.5);
    // Back on the track the next 10 px are at full speed; nothing jumps.
    fireEvent.pointerMove(slider, { clientX: 74.5, clientY: 10, pointerId: 1 });
    expect(change).toHaveBeenLastCalledWith(0.5);
    fireEvent.pointerMove(slider, { clientX: 84.5, clientY: 10, pointerId: 1 });
    fireEvent.pointerUp(slider, { pointerId: 1 });
    expect(change).toHaveBeenLastCalledWith(1.5);
    expect(dragPrecision(0)).toBe(1);
    expect(dragPrecision(24)).toBe(1);
    expect(dragPrecision(48)).toBe(0.5);
    expect(dragPrecision(1000)).toBe(0.1);
  });
  it('moves a tenth as far per pixel when the track is dragged with Option', () => {
    const { slider, change } = exposure();
    // With Option even a press beside the thumb does not jump.
    const fine = fireEvent.pointerDown(slider, { button: 0, clientX: 20, clientY: 10, altKey: true, pointerId: 2 });
    expect(fine).toBe(false);
    fireEvent.pointerMove(slider, { clientX: 40, clientY: 10, altKey: true, pointerId: 2 });
    fireEvent.pointerUp(slider, { pointerId: 2 });
    expect(change).toHaveBeenLastCalledWith(0.2);
  });
  it('shows its Option view while Option is held during a drag, at full speed', () => {
    const shown = vi.fn();
    const change = vi.fn();
    render(
      <AdjustmentControl
        label="Masking"
        value={0}
        min={0}
        max={100}
        optionView={{ onChange: shown, hint: 'hint' }}
        onChange={change}
      />
    );
    const slider = screen.getByRole('slider', { name: 'Masking' }) as HTMLInputElement;
    vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue(box);
    slider.setPointerCapture = vi.fn();
    expect(slider.title).toBe('hint');
    // Pressed with Option: the view shows; the drag keeps the track's speed.
    fireEvent.pointerDown(slider, { button: 0, clientX: 4.5, clientY: 10, altKey: true, pointerId: 4 });
    expect(shown.mock.calls).toEqual([[true]]);
    fireEvent.pointerMove(slider, { clientX: 24.5, clientY: 10, altKey: true, pointerId: 4 });
    expect(change).toHaveBeenLastCalledWith(20);
    // Option let go while the slider holds still: the view ends, the drag goes on.
    fireEvent.keyUp(window, { key: 'Alt' });
    expect(shown.mock.calls).toEqual([[true], [false]]);
    fireEvent.pointerMove(slider, { clientX: 34.5, clientY: 10, pointerId: 4 });
    // Pressed again mid-drag: it shows again; releasing the slider ends it.
    fireEvent.keyDown(window, { key: 'Alt' });
    expect(shown).toHaveBeenLastCalledWith(true);
    fireEvent.pointerUp(slider, { pointerId: 4 });
    expect(change).toHaveBeenLastCalledWith(30);
    expect(shown.mock.calls).toEqual([[true], [false], [true], [false]]);
    // Option after the drag shows nothing.
    fireEvent.keyDown(window, { key: 'Alt' });
    expect(shown).toHaveBeenCalledTimes(4);
  });
  it('shows no Option view on a drag without Option or on a control without one', () => {
    const shown = vi.fn();
    render(
      <AdjustmentControl
        label="Amount"
        value={0}
        min={0}
        max={100}
        optionView={{ onChange: shown, hint: 'h' }}
        onChange={vi.fn()}
      />
    );
    const slider = screen.getByRole('slider', { name: 'Amount' }) as HTMLInputElement;
    vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue(box);
    slider.setPointerCapture = vi.fn();
    fireEvent.pointerDown(slider, { button: 0, clientX: 4.5, clientY: 10, pointerId: 5 });
    fireEvent.pointerMove(slider, { clientX: 14.5, clientY: 10, pointerId: 5 });
    fireEvent.pointerUp(slider, { pointerId: 5 });
    expect(shown).not.toHaveBeenCalled();
    // The label scrub shows it too, with Option.
    const label = screen.getByText('Amount');
    label.setPointerCapture = vi.fn();
    fireEvent.pointerDown(label, { button: 0, clientX: 0, altKey: true, pointerId: 6 });
    expect(shown).toHaveBeenLastCalledWith(true);
    fireEvent.pointerUp(label, { pointerId: 6 });
    expect(shown).toHaveBeenLastCalledWith(false);
    // A control without a view: Option keeps slowing its drag (above; Develop
    // gives Exposure the clipping view, StudioDevelop.clipping.test.tsx).
    const { slider: exposureSlider } = exposure();
    expect(exposureSlider.title).not.toBe('h');
  });
  it('starts an Option-drag from the value just typed, not the old one', () => {
    const change = vi.fn();
    render(<AdjustmentControl label="Exposure" value={0} min={-5} max={5} step={0.01} onChange={change} />);
    const slider = screen.getByRole('slider', { name: 'Exposure' }) as HTMLInputElement;
    vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue({
      left: -1.5,
      top: 0,
      width: 112,
      height: 20
    } as DOMRect);
    slider.setPointerCapture = vi.fn();
    const field = screen.getByRole('textbox');
    field.focus();
    fireEvent.change(field, { target: { value: '2' } });
    // The press moves focus off the field, which commits the typed 2.
    fireEvent.pointerDown(slider, { button: 0, clientX: 50, altKey: true, pointerId: 3 });
    fireEvent.pointerMove(slider, { clientX: 70, altKey: true, pointerId: 3 });
    fireEvent.pointerUp(slider, { pointerId: 3 });
    expect(change).toHaveBeenLastCalledWith(2.2);
  });
  it('marks its row while the slider or its label is dragged, and only then', () => {
    // The pressed state must read without the tooltip (state-legibility rule):
    // the stylesheet lights the label and enlarges the thumb on `is-active`.
    render(<AdjustmentControl label="Exposure" value={0} min={-5} max={5} step={0.01} onChange={vi.fn()} />);
    const slider = screen.getByRole('slider', { name: 'Exposure' });
    const row = slider.closest('.adjustment-control')!;
    expect(row.classList.contains('is-active')).toBe(false);
    fireEvent.pointerDown(slider, { button: 0 });
    expect(row.classList.contains('is-active')).toBe(true);
    fireEvent.pointerUp(slider);
    expect(row.classList.contains('is-active')).toBe(false);
    const label = screen.getByText('Exposure');
    // jsdom has no pointer capture.
    label.setPointerCapture = vi.fn();
    fireEvent.pointerDown(label, { button: 0, clientX: 10, pointerId: 1 });
    expect(row.classList.contains('is-active')).toBe(true);
    fireEvent.pointerUp(label, { pointerId: 1 });
    expect(row.classList.contains('is-active')).toBe(false);
    // Typing a value is no drag.
    const field = screen.getByRole('textbox');
    fireEvent.focus(field);
    expect(row.classList.contains('is-active')).toBe(false);
  });
  it('leaves a stored value outside its range alone when the field is only focused', () => {
    // Codex r1: Brightness was ±5; a stored 3 must survive a focus and blur.
    const change = vi.fn();
    render(<AdjustmentControl label="Brightness" value={3} min={-2} max={2} step={0.01} onChange={change} />);
    const field = screen.getByRole('textbox');
    expect((field as HTMLInputElement).value).toBe('3');
    fireEvent.focus(field);
    fireEvent.blur(field);
    expect(change).not.toHaveBeenCalled();
    // Typing a value is clamped to the range as before.
    fireEvent.focus(field);
    fireEvent.change(field, { target: { value: '3.5' } });
    fireEvent.blur(field);
    expect(change).toHaveBeenLastCalledWith(2);
  });
  it('clamps typed input, rejects invalid input and cancels on Escape', () => {
    const change = vi.fn();
    render(<AdjustmentControl label="Exposure" value={1} min={-5} max={5} step={0.01} onChange={change} />);
    const input = screen.getByRole('textbox');
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: '12' } });
    fireEvent.blur(input);
    expect(change).toHaveBeenLastCalledWith(5);
    change.mockClear();
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: 'invalid' } });
    fireEvent.blur(input);
    expect(change).toHaveBeenLastCalledWith(1);
    change.mockClear();
    input.focus();
    fireEvent.change(input, { target: { value: '-4' } });
    fireEvent.keyDown(input, { key: 'Escape' });
    expect(change).not.toHaveBeenCalled();
    expect((input as HTMLInputElement).value).toBe('1');
  });
  it('keeps the value selected after the click that focuses it', () => {
    render(<AdjustmentControl label="Exposure" value={1.25} onChange={() => {}} />);
    const input = screen.getByRole('textbox') as HTMLInputElement;
    // The focusing click: its mouse-up must not collapse the selection
    // (WebKit does unless the default is prevented), so typing replaces the
    // value without Cmd+A (notes: reference/wp7-use-test-c1-lr.md finding 1).
    fireEvent.mouseDown(input);
    input.focus();
    expect([input.selectionStart, input.selectionEnd]).toEqual([0, input.value.length]);
    expect(fireEvent.mouseUp(input)).toBe(false);
    // A second click into the focused field places the caret as usual.
    fireEvent.mouseDown(input);
    expect(fireEvent.mouseUp(input)).toBe(true);
  });
  it('supports fine and coarse keyboard steps and reset', () => {
    const change = vi.fn();
    render(<AdjustmentControl label="Contrast" value={0} step={0.5} onChange={change} />);
    const slider = screen.getByRole('slider');
    fireEvent.keyDown(slider, { key: 'ArrowRight', altKey: true });
    expect(change).toHaveBeenLastCalledWith(0.05);
    fireEvent.keyDown(slider, { key: 'ArrowRight', shiftKey: true });
    expect(change).toHaveBeenLastCalledWith(5);
    fireEvent.doubleClick(slider);
    expect(change).toHaveBeenLastCalledWith(0);
  });
  it('sends drag input at once, coalesces faster input and flushes the final value on release', () => {
    vi.useFakeTimers();
    const change = vi.fn();
    const interaction = vi.fn();
    render(<AdjustmentControl label="Contrast" value={0} onChange={change} onInteraction={interaction} />);
    const slider = screen.getByRole('slider');
    fireEvent.pointerDown(slider);
    // The first move goes out with its event; moves within 8 ms of it
    // wait for the next animation frame and only the newest is sent.
    [1, 2, 3, 4].forEach((value) => fireEvent.change(slider, { target: { value } }));
    expect(change).toHaveBeenCalledTimes(1);
    expect(change).toHaveBeenLastCalledWith(1);
    act(() => vi.advanceTimersByTime(16));
    expect(change).toHaveBeenCalledTimes(2);
    expect(change).toHaveBeenLastCalledWith(4);
    // A move a 60 Hz mouse later is sent with its event.
    act(() => vi.advanceTimersByTime(16));
    fireEvent.change(slider, { target: { value: 5 } });
    expect(change).toHaveBeenCalledTimes(3);
    expect(change).toHaveBeenLastCalledWith(5);
    act(() => vi.advanceTimersByTime(1));
    fireEvent.change(slider, { target: { value: 7 } });
    expect(change).toHaveBeenCalledTimes(3);
    fireEvent.pointerUp(slider);
    expect(change).toHaveBeenLastCalledWith(7);
    expect(interaction).toHaveBeenLastCalledWith(false);
  });
});
describe('virtual photo browser', () => {
  it('bounds visible work for a 100,000 photograph library', () => {
    const range = visibleRange(100000, 50000, 800, 200, 5);
    expect(range.end - range.start).toBe(30);
    expect(range.start).toBe(1245);
  });
  it('handles empty libraries and the final partial row', () => {
    expect(visibleRange(0, 0, 800, 200, 5)).toEqual({ start: 0, end: 0 });
    expect(visibleRange(13, 400, 800, 200, 5).end).toBe(13);
  });
});

describe('native histogram adapter', () => {
  it('reads native channel arrays and the wrapped curve form', () => {
    expect(histogramBins([0, 10, 20])).toEqual([0, 10, 20]);
    expect(histogramBins({ data: [0, 10, 20] })).toEqual([0, 10, 20]);
    expect(histogramBins(null)).toEqual([]);
    expect(histogramBins([NaN, -4, 12])).toEqual([0, 0, 12]);
  });
});

describe('Lightroom keyboard steps and travel', () => {
  const field = (name: string) => screen.getByLabelText(new RegExp(`${name} value`)) as HTMLInputElement;
  const press = (el: HTMLElement, key: string, mods: { shiftKey?: boolean; altKey?: boolean } = {}) =>
    fireEvent.keyDown(el, { key, ...mods });

  it('numeric fields step 1 / Shift 10 on whole-unit sliders', () => {
    const change = vi.fn();
    render(<AdjustmentControl label="Contrast" value={0} onChange={change} />);
    const input = field('Contrast');
    press(input, 'ArrowUp');
    expect(change).toHaveBeenLastCalledWith(1);
    press(input, 'ArrowUp', { shiftKey: true });
    expect(change).toHaveBeenLastCalledWith(11);
    press(input, 'ArrowDown', { shiftKey: true });
    expect(change).toHaveBeenLastCalledWith(1);
    press(input, 'ArrowDown');
    expect(change).toHaveBeenLastCalledWith(0);
  });

  it('exposure steps 0.10 / Shift 0.33 EV in the field and on the slider, Alt 0.01', () => {
    const change = vi.fn();
    render(
      <AdjustmentControl
        label="Exposure"
        value={0}
        min={-5}
        max={5}
        step={0.01}
        keys={EXPOSURE_KEYS}
        onChange={change}
      />
    );
    press(field('Exposure'), 'ArrowUp');
    expect(change).toHaveBeenLastCalledWith(0.1);
    press(field('Exposure'), 'ArrowUp', { shiftKey: true });
    expect(change).toHaveBeenLastCalledWith(0.43);
    const slider = screen.getByRole('slider', { name: 'Exposure' });
    press(slider, 'ArrowRight');
    expect(change).toHaveBeenLastCalledWith(0.53);
    press(slider, 'ArrowRight', { shiftKey: true });
    expect(change).toHaveBeenLastCalledWith(0.86);
    press(slider, 'ArrowLeft', { altKey: true });
    expect(change).toHaveBeenLastCalledWith(0.85);
  });

  it('Kelvin steps 50 K / Shift 200 K in the field and on the slider', () => {
    const change = vi.fn();
    render(
      <AdjustmentControl
        label="Temperature"
        value={4050}
        min={2000}
        max={50000}
        step={50}
        keys={KELVIN_KEYS}
        scale={KELVIN_SCALE}
        onChange={change}
      />
    );
    press(field('Temperature'), 'ArrowUp');
    expect(change).toHaveBeenLastCalledWith(4100);
    press(field('Temperature'), 'ArrowUp', { shiftKey: true });
    expect(change).toHaveBeenLastCalledWith(4300);
    press(screen.getByRole('slider', { name: 'Temperature' }), 'ArrowRight', { shiftKey: true });
    expect(change).toHaveBeenLastCalledWith(4500);
  });

  it('key steps stop at the range ends, in the field and on the slider', () => {
    const contrast = vi.fn();
    render(<AdjustmentControl label="Contrast" value={95} onChange={contrast} />);
    press(field('Contrast'), 'ArrowUp', { shiftKey: true });
    expect(contrast).toHaveBeenLastCalledWith(100);
    press(screen.getByRole('slider', { name: 'Contrast' }), 'ArrowRight', { shiftKey: true });
    expect(contrast).toHaveBeenCalledTimes(1);
    cleanup();
    const exposure = vi.fn();
    render(
      <AdjustmentControl
        label="Exposure"
        value={-4.9}
        min={-5}
        max={5}
        step={0.01}
        keys={EXPOSURE_KEYS}
        onChange={exposure}
      />
    );
    press(field('Exposure'), 'ArrowDown', { shiftKey: true });
    expect(exposure).toHaveBeenLastCalledWith(-5);
    cleanup();
    const kelvin = vi.fn();
    render(
      <AdjustmentControl
        label="Temperature"
        value={49900}
        min={2000}
        max={50000}
        step={50}
        keys={KELVIN_KEYS}
        scale={KELVIN_SCALE}
        onChange={kelvin}
      />
    );
    press(screen.getByRole('slider', { name: 'Temperature' }), 'ArrowRight', { shiftKey: true });
    expect(kelvin).toHaveBeenLastCalledWith(50000);
  });

  it('makes each key press one interaction from key-down to key-up, repeats included', () => {
    const change = vi.fn();
    const interaction = vi.fn();
    render(<AdjustmentControl label="Clarity" value={0} onChange={change} onInteraction={interaction} />);
    const slider = screen.getByRole('slider', { name: 'Clarity' });
    press(slider, 'ArrowRight');
    fireEvent.keyDown(slider, { key: 'ArrowRight', repeat: true });
    expect(interaction.mock.calls).toEqual([[true]]);
    // Another key coming up (Shift) does not end the press.
    fireEvent.keyUp(slider, { key: 'Shift' });
    fireEvent.keyUp(slider, { key: 'ArrowRight' });
    expect(interaction.mock.calls).toEqual([[true], [false]]);
    expect(change).toHaveBeenLastCalledWith(10);
    // The field's arrows, and a press cut short by the window losing focus.
    press(field('Clarity'), 'ArrowUp');
    fireEvent.blur(window);
    expect(interaction.mock.calls).toEqual([[true], [false], [true], [false]]);
    expect(change).toHaveBeenLastCalledWith(11);
  });

  it('a focused whole-unit slider steps 5 / Shift 20 / Alt 1', () => {
    const change = vi.fn();
    render(<AdjustmentControl label="Clarity" value={0} onChange={change} />);
    const slider = screen.getByRole('slider', { name: 'Clarity' });
    press(slider, 'ArrowRight');
    expect(change).toHaveBeenLastCalledWith(5);
    press(slider, 'ArrowRight', { shiftKey: true });
    expect(change).toHaveBeenLastCalledWith(25);
    press(slider, 'ArrowLeft', { altKey: true });
    expect(change).toHaveBeenLastCalledWith(24);
  });

  it('a hovered slider steps with Up/Down without a click, not under a text field', () => {
    const change = vi.fn();
    render(
      <>
        <AdjustmentControl label="Clarity" value={0} onChange={change} />
        <input aria-label="elsewhere" type="text" />
      </>
    );
    const row = screen.getByRole('slider', { name: 'Clarity' }).closest('.adjustment-control')!;
    fireEvent.keyDown(document.body, { key: 'ArrowUp' });
    expect(change).not.toHaveBeenCalled();
    fireEvent.pointerEnter(row);
    fireEvent.keyDown(document.body, { key: 'ArrowUp' });
    expect(change).toHaveBeenLastCalledWith(5);
    fireEvent.keyDown(document.body, { key: 'ArrowDown', shiftKey: true });
    expect(change).toHaveBeenLastCalledWith(-15);
    fireEvent.keyDown(document.body, { key: 'ArrowDown', altKey: true });
    expect(change).toHaveBeenLastCalledWith(-16);
    change.mockClear();
    fireEvent.keyDown(screen.getByLabelText('elsewhere'), { key: 'ArrowUp' });
    expect(change).not.toHaveBeenCalled();
    fireEvent.pointerLeave(row);
    fireEvent.keyDown(document.body, { key: 'ArrowUp' });
    expect(change).not.toHaveBeenCalled();
  });

  it('a held Slider Key letter takes the hovered slider arrows, names its letter and lights the row', () => {
    const change = vi.fn();
    render(<AdjustmentControl label="Clarity" value={0} sliderKey="clarity" onChange={change} />);
    const row = screen.getByRole('slider', { name: 'Clarity' }).closest('.adjustment-control')!;
    // Z is Clarity's key; the keycap is named in the label's tooltip.
    expect(screen.getByText('Clarity').getAttribute('title')).toContain('Hold Z');
    fireEvent.pointerEnter(row);
    setSliderKeyHeld(true);
    fireEvent.keyDown(document.body, { key: 'ArrowUp' });
    expect(change).not.toHaveBeenCalled();
    act(() => showSliderKey('clarity'));
    expect(row.classList.contains('is-key-held')).toBe(true);
    act(() => showSliderKey('exposure'));
    expect(row.classList.contains('is-key-held')).toBe(false);
    setSliderKeyHeld(false);
    fireEvent.keyDown(document.body, { key: 'ArrowUp' });
    expect(change).toHaveBeenLastCalledWith(5);
  });

  it('names no letter for a control without a Slider Key or whose key was taken away', () => {
    render(<AdjustmentControl label="Radius" value={0} onChange={vi.fn()} />);
    expect(screen.getByText('Radius').getAttribute('title')).not.toContain('Hold');
    cleanup();
    render(<AdjustmentControl label="Tint" value={0} sliderKey="tint" onChange={vi.fn()} />);
    expect(screen.getByText('Tint').getAttribute('title')).not.toContain('Hold');
  });

  it('a focused slider keeps its arrow keys while the pointer rests on another row', () => {
    const contrast = vi.fn();
    const clarity = vi.fn();
    render(
      <>
        <AdjustmentControl label="Contrast" value={0} onChange={contrast} />
        <AdjustmentControl label="Clarity" value={0} onChange={clarity} />
      </>
    );
    fireEvent.pointerEnter(screen.getByRole('slider', { name: 'Contrast' }).closest('.adjustment-control')!);
    const focused = screen.getByRole('slider', { name: 'Clarity' });
    focused.focus();
    fireEvent.keyDown(focused, { key: 'ArrowUp' });
    expect(clarity).toHaveBeenLastCalledWith(5);
    expect(contrast).not.toHaveBeenCalled();
  });

  it('a track shorter than the minimum travel drags as if it had that length', () => {
    const box = { left: -1.5, top: 0, width: 112, height: 20 } as DOMRect; // 100 px of travel
    const drag = (minTravel?: number) => {
      const change = vi.fn();
      const { unmount } = render(<AdjustmentControl label="Hue" value={0} minTravel={minTravel} onChange={change} />);
      const slider = screen.getByRole('slider', { name: 'Hue' });
      vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue(box);
      slider.setPointerCapture = vi.fn();
      fireEvent.pointerDown(slider, { button: 0, clientX: 54.5, clientY: 10, pointerId: 1 });
      fireEvent.pointerMove(slider, { clientX: 74.5, clientY: 10, pointerId: 1 });
      fireEvent.pointerUp(slider, { pointerId: 1 });
      unmount();
      return change.mock.calls.at(-1)![0];
    };
    // ±100 over 100 px: 2 units per px; over a 200 pt travel: 1 per pt.
    expect(drag()).toBe(40);
    expect(drag(HSL_TRAVEL_PT)).toBe(20);
  });
});

describe('Tab between value fields (UX4-01)', () => {
  type Change = (value: number) => void;
  const changes = () => ({
    Exposure: vi.fn<Change>(),
    Contrast: vi.fn<Change>(),
    Hidden: vi.fn<Change>(),
    Clarity: vi.fn<Change>()
  });
  const panel = (changes: Record<string, Change>) =>
    render(
      <div className="studio-develop">
        <details open>
          <summary>Light</summary>
          <AdjustmentControl label="Exposure" value={0} min={-5} max={5} step={0.01} onChange={changes.Exposure} />
          <AdjustmentControl label="Contrast" value={0} onChange={changes.Contrast} />
        </details>
        <details>
          <summary>Closed</summary>
          <AdjustmentControl label="Hidden" value={0} onChange={changes.Hidden} />
        </details>
        <details open>
          <summary>Presence</summary>
          <AdjustmentControl label="Clarity" value={0} onChange={changes.Clarity} />
        </details>
      </div>
    );
  const field = (name: string) => screen.getByRole('textbox', { name: `${name} value` }) as HTMLInputElement;

  it('Tab commits the field and moves to the next value field, so typed digits land there', () => {
    const change = changes();
    panel(change);
    const exposure = field('Exposure');
    act(() => exposure.focus());
    fireEvent.change(exposure, { target: { value: '1.2' } });
    fireEvent.keyDown(exposure, { key: 'Tab' });
    expect(change.Exposure).toHaveBeenLastCalledWith(1.2);
    expect(document.activeElement).toBe(field('Contrast'));
    fireEvent.change(field('Contrast'), { target: { value: '15' } });
    // A closed tool's field is passed over.
    fireEvent.keyDown(field('Contrast'), { key: 'Tab' });
    expect(change.Contrast).toHaveBeenLastCalledWith(15);
    expect(document.activeElement).toBe(field('Clarity'));
    expect(change.Hidden).not.toHaveBeenCalled();
    // Shift+Tab goes back; Escape reverts the field being typed.
    fireEvent.keyDown(field('Clarity'), { key: 'Tab', shiftKey: true });
    expect(document.activeElement).toBe(field('Contrast'));
    fireEvent.change(field('Contrast'), { target: { value: '80' } });
    fireEvent.keyDown(field('Contrast'), { key: 'Escape' });
    expect(change.Contrast).toHaveBeenCalledTimes(1);
  });
});

describe('whole steps of a stored fraction (an old AI Denoise 0.4 or 50.4)', () => {
  it('shows the rounded value but keeps the stored one until it is reset', () => {
    const change = vi.fn();
    render(<AdjustmentControl label="AI Denoise" value={50.4} min={0} max={100} wholeSteps onChange={change} />);
    expect((screen.getByRole('slider', { name: 'AI Denoise' }) as HTMLInputElement).value).toBe('50.4');
    expect(screen.getByDisplayValue('50')).toBeTruthy();
    expect(change).not.toHaveBeenCalled();
  });

  it('keeps the stored value when the field is left untouched (Tab out)', () => {
    const change = vi.fn();
    render(<AdjustmentControl label="AI Denoise" value={50.4} min={0} max={100} wholeSteps onChange={change} />);
    const field = screen.getByDisplayValue('50');
    fireEvent.focus(field);
    fireEvent.blur(field);
    expect(change).not.toHaveBeenCalled();
  });

  it('commits a reset to 0 of a stored 0.4 that reads 0', () => {
    const change = vi.fn();
    render(<AdjustmentControl label="AI Denoise" value={0.4} min={0} max={100} wholeSteps onChange={change} />);
    fireEvent.keyDown(screen.getByRole('slider', { name: 'AI Denoise' }), { key: 'Home' });
    expect(change).toHaveBeenLastCalledWith(0);
  });
});
