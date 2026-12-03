import '../../i18n';
import { useState } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { INITIAL_ADJUSTMENTS, type Curves } from '../../utils/adjustments';
import { debouncedSetHistory, useEditorStore } from '../../store/useEditorStore';
import { updateAdjustments } from '../../hooks/useEditorActions';
import { COMMIT_INTERVAL_MS } from '../../utils/sliderDraft';
import { PointCurve } from './StudioDevelop';
import { ContextMenuProvider } from '../../context/ContextMenuContext';
import { copyCurve } from '../../utils/curveClipboard';
import { pointCurveValue } from '../../utils/pointCurve';

afterEach(() => {
  cleanup();
  debouncedSetHistory.cancel();
  useEditorStore.setState(useEditorStore.getInitialState());
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const identity = { a: 1, b: 0, c: 0, d: 1, e: 0, f: 0 };
const stubPointerCapture = (element: Element) =>
  Object.assign(element, { setPointerCapture: () => {}, hasPointerCapture: () => false });

function stubCurvePointer(container: HTMLElement, matrix = identity, inverse = identity) {
  vi.stubGlobal('PointerEvent', MouseEvent);
  const svg = container.querySelector('svg')!;
  stubPointerCapture(svg);
  return Object.assign(svg, { getScreenCTM: () => ({ ...matrix, inverse: () => inverse }) });
}

it('reads the curve and the matching histogram bin on hover without editing', () => {
  const red = Array(256).fill(0);
  red[100] = 0.25;
  useEditorStore.setState({
    curveChannel: 'red',
    histogram: { red, luma: Array(256).fill(0), green: [], blue: [] }
  });
  const onChange = vi.fn();
  const curves = {
    ...INITIAL_ADJUSTMENTS.curves,
    red: [
      { x: 0, y: 0 },
      { x: 100, y: 140 },
      { x: 255, y: 255 }
    ]
  };
  const { container } = render(
    <PointCurve curves={curves} onChange={onChange} disabled={false} onInteraction={vi.fn()} />
  );
  const svg = stubCurvePointer(container);
  fireEvent.pointerMove(svg, { clientX: 100, clientY: 200 });
  expect(screen.getByText('100 → 140')).toBeTruthy();
  expect(screen.getByText('Histogram 25%')).toBeTruthy();
  expect(onChange).not.toHaveBeenCalled();
  fireEvent.pointerLeave(svg);
  expect(screen.queryByText('100 → 140')).toBeNull();
});

describe('point curve targeted marker', () => {
  it("marks the sampled input on the shown channel's curve, only for the targeted curve", () => {
    const curves = {
      ...INITIAL_ADJUSTMENTS.curves,
      red: [
        { x: 0, y: 0 },
        { x: 100, y: 140 },
        { x: 255, y: 255 }
      ]
    };
    useEditorStore.setState({
      curveChannel: 'red',
      tatTarget: 'curve',
      tatCurveMarker: 100
    });
    const { container, rerender } = render(
      <PointCurve curves={curves} onChange={() => {}} disabled={false} onInteraction={() => {}} targeted />
    );
    // The channel tab is the store's (the targeted curve moves that one).
    expect(screen.getByRole('button', { name: 'R' }).getAttribute('aria-pressed')).toBe('true');
    const marker = screen.getByTestId('curve-target-marker');
    expect(marker.querySelector('line')!.getAttribute('x1')).toBe('100');
    expect(marker.querySelector('circle')!.getAttribute('cy')).toBe(String(255 - 140));
    // Another channel: the old channel's input is not shown on it.
    fireEvent.click(screen.getByRole('button', { name: 'G' }));
    expect(useEditorStore.getState().curveChannel).toBe('green');
    expect(container.querySelector('.curve-target')).toBeNull();
    act(() => useEditorStore.setState({ tatCurveMarker: 100 }));
    expect(screen.getByTestId('curve-target-marker').querySelector('circle')!.getAttribute('cy')).toBe('155');
    // A layer's curves (not the targeted ones) and other targets: no marker.
    rerender(<PointCurve curves={curves} onChange={() => {}} disabled={false} onInteraction={() => {}} />);
    expect(container.querySelector('.curve-target')).toBeNull();
    rerender(<PointCurve curves={curves} onChange={() => {}} disabled={false} onInteraction={() => {}} targeted />);
    act(() => useEditorStore.setState({ tatTarget: 'regionCurve' }));
    expect(container.querySelector('.curve-target')).toBeNull();
  });
});

describe('point curve keyboard', () => {
  function mountHistory() {
    vi.useFakeTimers();
    useEditorStore.setState({
      selectedImage: { path: '/qa/photo.dng', width: 6000, height: 4000, isReady: true } as never
    });
    useEditorStore.getState().resetHistory(INITIAL_ADJUSTMENTS);
    function Harness() {
      const { curves, regionCurve } = useEditorStore((state) => state.adjustments);
      return (
        <PointCurve
          curves={curves}
          region={regionCurve}
          onRegionChange={(regionCurve) => updateAdjustments((prev) => ({ ...prev, regionCurve }))}
          onChange={(curves) => updateAdjustments((prev) => ({ ...prev, curves }))}
          disabled={false}
          onInteraction={(isSliderDragging) => useEditorStore.setState({ isSliderDragging })}
        />
      );
    }
    return render(<Harness />);
  }

  it('undoes consecutive nudges to one point together and starts a new step after the slider interval', () => {
    mountHistory();
    const first = screen.getByRole('button', { name: /Point 1,/ });
    fireEvent.keyDown(first, { key: 'ArrowUp' });
    fireEvent.keyUp(first, { key: 'ArrowUp' });
    act(() => vi.advanceTimersByTime(COMMIT_INTERVAL_MS - 1));
    fireEvent.keyDown(first, { key: 'ArrowUp' });
    fireEvent.keyUp(first, { key: 'ArrowUp' });
    expect(first.getAttribute('aria-label')).toContain('output 2');
    act(() => vi.advanceTimersByTime(COMMIT_INTERVAL_MS));
    fireEvent.keyDown(first, { key: 'ArrowUp' });
    expect(first.getAttribute('aria-label')).toContain('output 3');
    act(() => useEditorStore.getState().undo());
    expect(first.getAttribute('aria-label')).toContain('output 2');
    act(() => useEditorStore.getState().undo());
    expect(first.getAttribute('aria-label')).toContain('output 0');
  });

  it.each([
    ['point', 'button', /Point 1,/, 'ArrowUp'],
    ['split handle', 'slider', 'Region curve shadow split', 'ArrowRight']
  ])('undoes a held arrow on a %s in one step despite the initial key repeat delay', (_kind, role, name, key) => {
    mountHistory();
    const control = screen.getByRole(role, { name });
    fireEvent.keyDown(control, { key });
    // The OS can wait longer than the slider interval before repeating a held key.
    act(() => vi.advanceTimersByTime(2 * COMMIT_INTERVAL_MS));
    fireEvent.keyDown(control, { key, repeat: true });
    fireEvent.keyDown(control, { key, repeat: true });
    fireEvent.keyUp(control, { key });
    act(() => useEditorStore.getState().undo());
    expect(useEditorStore.getState().adjustments).toEqual(INITIAL_ADJUSTMENTS);
  });

  it.each([
    ['point', 'button', /Point 1,/, 'ArrowUp'],
    ['split handle', 'slider', 'Region curve shadow split', 'ArrowRight']
  ])('settles a %s nudge after inactivity if key-up is lost', (_kind, role, name, key) => {
    mountHistory();
    const control = screen.getByRole(role, { name });
    act(() => control.focus());
    fireEvent.keyDown(control, { key });
    act(() => vi.advanceTimersByTime(1500));
    fireEvent.keyDown(control, { key, repeat: true });
    act(() => vi.advanceTimersByTime(1500));
    const state = useEditorStore.getState;
    expect(state().historyPending).toBe(true);
    act(() => vi.advanceTimersByTime(500));
    expect(state().historyPending).toBe(false);
    const firstRun = state().adjustments;
    fireEvent.keyDown(control, { key });
    act(() => state().undo());
    expect(state().adjustments).toEqual(firstRun);
    act(() => state().undo());
    expect(state().adjustments).toEqual(INITIAL_ADJUSTMENTS);
  });

  it('keeps different controls in separate steps even without a pause', () => {
    mountHistory();
    const first = screen.getByRole('button', { name: /Point 1,/ });
    const second = screen.getByRole('button', { name: /Point 2,/ });
    const shadow = screen.getByRole('slider', { name: 'Region curve shadow split' });
    const midtone = screen.getByRole('slider', { name: 'Region curve midtone split' });
    fireEvent.keyDown(first, { key: 'ArrowUp' });
    fireEvent.keyDown(first, { key: 'ArrowUp', repeat: true });
    fireEvent.keyDown(second, { key: 'ArrowDown' });
    fireEvent.keyDown(shadow, { key: 'ArrowRight' });
    fireEvent.keyDown(shadow, { key: 'ArrowRight', repeat: true });
    fireEvent.keyDown(midtone, { key: 'ArrowRight' });
    // An ordinary edit elsewhere in Develop also starts its own step.
    act(() => updateAdjustments((prev) => ({ ...prev, exposure: 1 })));
    const state = useEditorStore.getState;
    act(() => state().undo());
    expect(state().adjustments.exposure).toBe(INITIAL_ADJUSTMENTS.exposure);
    expect(midtone.getAttribute('aria-valuenow')).toBe('51');
    act(() => state().undo());
    expect(midtone.getAttribute('aria-valuenow')).toBe('50');
    expect(shadow.getAttribute('aria-valuenow')).toBe('27');
    act(() => state().undo());
    expect(shadow.getAttribute('aria-valuenow')).toBe('25');
    expect(second.getAttribute('aria-label')).toContain('output 254');
    act(() => state().undo());
    expect(second.getAttribute('aria-label')).toContain('output 255');
    expect(first.getAttribute('aria-label')).toContain('output 2');
    act(() => state().undo());
    expect(first.getAttribute('aria-label')).toContain('output 0');
  });

  it('starts a new step when changing channels without a focus change', () => {
    mountHistory();
    const first = screen.getByRole('button', { name: /Point 1,/ });
    act(() => first.focus());
    fireEvent.keyDown(first, { key: 'ArrowUp' });
    // A pointer click can leave the point focused, e.g. on macOS WebKit.
    fireEvent.click(screen.getByRole('button', { name: 'R' }));
    expect(document.activeElement).toBe(first);
    fireEvent.keyDown(first, { key: 'ArrowUp' });
    act(() => useEditorStore.getState().undo());
    const { luma, red } = useEditorStore.getState().adjustments.curves;
    expect(luma[0].y).toBe(1);
    expect(red[0].y).toBe(0);
  });

  it('uses the focus label for selection and announces a changed coordinate once', () => {
    const { container } = mountHistory();
    const status = container.querySelector('[aria-live]')!;
    const first = screen.getByRole('button', { name: /Point 1,/ });
    act(() => first.focus());
    expect(status.textContent).toBe('');
    fireEvent.keyDown(first, { key: 'ArrowUp' });
    expect(status.textContent).toBe('Input 0, Output 1');
    const observer = new MutationObserver(() => {});
    observer.observe(status, { childList: true, subtree: true, characterData: true });
    fireEvent.keyDown(first, { key: 'ArrowLeft' });
    act(() => updateAdjustments((prev) => ({ ...prev, exposure: 1 })));
    expect(observer.takeRecords()).toHaveLength(0);
    observer.disconnect();
    act(() => screen.getByRole('button', { name: /Point 2,/ }).focus());
    expect(status.textContent).toBe('');
  });

  it('marks disabled points and ignores focus, keys and pointer input', () => {
    const changed = vi.fn();
    const { container } = render(
      <PointCurve curves={INITIAL_ADJUSTMENTS.curves} onChange={changed} disabled onInteraction={() => {}} />
    );
    const svg = stubCurvePointer(container);
    const first = screen.getByRole('button', { name: /Point 1,/ });
    expect(first.getAttribute('aria-disabled')).toBe('true');
    expect(first.getAttribute('tabindex')).toBe('-1');
    fireEvent.focus(first);
    expect(screen.queryByRole('spinbutton', { name: 'Output' })).toBeNull();
    fireEvent.keyDown(first, { key: 'ArrowUp' });
    fireEvent.pointerDown(svg, { button: 0, clientX: 64, clientY: 191 });
    expect(changed).not.toHaveBeenCalled();
  });

  it('uses the drawing transform for creation and dragging in every channel', () => {
    const changed = vi.fn();
    function Harness() {
      const [curves, setCurves] = useState(INITIAL_ADJUSTMENTS.curves);
      return (
        <PointCurve
          curves={curves}
          onChange={(next) => {
            changed(next);
            setCurves(next);
          }}
          disabled={false}
          onInteraction={() => {}}
        />
      );
    }
    const { container } = render(<Harness />);
    const svg = stubCurvePointer(
      container,
      { ...identity, a: 210 / 255, d: 210 / 255, e: 32.5 },
      { ...identity, a: 255 / 210, d: 255 / 210, e: (-32.5 * 255) / 210 }
    );
    for (const [button, channel] of [
      ['RGB', 'luma'],
      ['Luminance', 'luminance'],
      ['R', 'red'],
      ['G', 'green'],
      ['B', 'blue']
    ] as const) {
      fireEvent.click(screen.getByRole('button', { name: button }));
      fireEvent.pointerDown(svg, { button: 0, clientX: 75, clientY: 105 });
      expect(changed.mock.lastCall![0][channel][1].x).toBeCloseTo((42.5 * 255) / 210);
      fireEvent.pointerMove(svg, { buttons: 1, clientX: 100, clientY: 100 });
      fireEvent.pointerUp(svg);
      expect(changed.mock.lastCall![0][channel][1].x).toBeCloseTo((67.5 * 255) / 210);
    }
  });
  it('adds, moves and removes a point and keeps endpoint constraints', () => {
    const changed = vi.fn();
    function Harness() {
      const [curves, setCurves] = useState(INITIAL_ADJUSTMENTS.curves);
      return (
        <PointCurve
          curves={curves}
          onChange={(next) => {
            changed(next);
            setCurves(next);
          }}
          disabled={false}
          onInteraction={() => {}}
        />
      );
    }
    render(<Harness />);
    const first = screen.getByRole('button', { name: /Point 1, input 0, output 0/i });
    fireEvent.focus(first);
    fireEvent.keyDown(first, { key: 'ArrowLeft' });
    expect(changed).not.toHaveBeenCalled();
    fireEvent.keyDown(first, { key: 'a' });
    expect(changed).toHaveBeenCalledTimes(1);
    const added = screen.getByRole('button', { name: /Point 2, input 128, output 128/i });
    fireEvent.focus(added);
    fireEvent.keyDown(added, { key: 'ArrowUp' });
    expect(changed).toHaveBeenCalledTimes(2);
    const moved = screen.getByRole('button', { name: /Point 2, input 128, output 129/i });
    fireEvent.keyDown(moved, { key: 'Delete' });
    expect(changed).toHaveBeenCalledTimes(3);
    expect(screen.queryByRole('button', { name: /Point 2, input 128/i })).toBeNull();
    fireEvent.keyDown(first, { key: 'Delete' });
    expect(changed).toHaveBeenCalledTimes(3);
  });
});

describe('point curve reading aids (UXR1 D3)', () => {
  const histogram = {
    luma: [0, 4, 9, 4, 0],
    red: [9, 0, 0, 4, 9],
    green: [0, 9, 0, 9, 0],
    blue: [0, 0, 9, 0, 0]
  };
  afterEach(() => useEditorStore.setState({ histogram: null }));

  it("draws the shown channel's histogram behind the curve", () => {
    useEditorStore.setState({ histogram: histogram as never });
    const { container } = render(
      <PointCurve curves={INITIAL_ADJUSTMENTS.curves} onChange={() => {}} disabled={false} onInteraction={() => {}} />
    );
    const shown = () => container.querySelector('.curve-histogram');
    expect(shown()?.getAttribute('data-channel')).toBe('luma');
    // Behind everything else: the first thing drawn.
    expect(container.querySelector('svg')!.firstElementChild).toBe(shown());
    fireEvent.click(screen.getByRole('button', { name: 'R' }));
    expect(shown()?.getAttribute('data-channel')).toBe('red');
    // Red alone starts with a full first bin (luminance and blue start at 0,
    // green at the bottom), so a path left stale at another channel's bins
    // fails here however often the channel label changes.
    expect(shown()?.getAttribute('d')).toContain('L0.00 15.00');
    // Drawn without rendering the curve; without a histogram, nothing.
    act(() => useEditorStore.setState({ histogram: null }));
    expect(shown()?.hasAttribute('d')).toBe(false);
  });

  it('draws the red, green and blue channels over the luma fill on the RGB curve only', () => {
    useEditorStore.setState({ histogram: histogram as never });
    const { container } = render(
      <PointCurve curves={INITIAL_ADJUSTMENTS.curves} onChange={() => {}} disabled={false} onInteraction={() => {}} />
    );
    const lines = () => [...container.querySelectorAll('.curve-histogram-line')];
    expect(lines().map((l) => l.getAttribute('data-channel'))).toEqual(['red', 'green', 'blue']);
    // One scale for all four: red's full first bin reaches the top like luma's peak.
    expect(lines()[0].getAttribute('d')).toContain('L0.00 15.00');
    expect(container.querySelector('.curve-histogram')?.getAttribute('d')).toContain('L127.50 15.00');
    fireEvent.click(screen.getByRole('button', { name: 'R' }));
    expect(lines()).toHaveLength(0);
    fireEvent.click(screen.getByRole('button', { name: /luminance/i }));
    expect(lines()).toHaveLength(0);
  });

  it('grabs a point within the same screen distance however large the plot is', () => {
    const changed = vi.fn();
    const curves = {
      ...INITIAL_ADJUSTMENTS.curves,
      luma: [
        { x: 0, y: 0 },
        { x: 128, y: 128 },
        { x: 255, y: 255 }
      ]
    };
    const { container } = render(
      <PointCurve curves={curves} onChange={changed} disabled={false} onInteraction={() => {}} />
    );
    // A 510 px plot: two screen px per curve unit.
    const svg = stubCurvePointer(container, { ...identity, a: 2, d: 2 }, { ...identity, a: 0.5, d: 0.5 });
    // 20 screen px right of the midpoint (10 curve units): a new point, not the old one.
    fireEvent.pointerDown(svg, { button: 0, clientX: 276, clientY: 254, pointerId: 1 });
    expect(changed).toHaveBeenCalledTimes(1);
    expect(changed.mock.calls[0][0].luma).toHaveLength(4);
  });

  it('neither adds nor grabs a point on an existing input level out of its reach', () => {
    const changed = vi.fn();
    const interaction = vi.fn();
    const curves = {
      ...INITIAL_ADJUSTMENTS.curves,
      luma: [
        { x: 0, y: 0 },
        { x: 128, y: 128 },
        { x: 255, y: 255 }
      ]
    };
    const { container } = render(
      <PointCurve curves={curves} onChange={changed} disabled={false} onInteraction={interaction} />
    );
    const svg = stubCurvePointer(container, { ...identity, a: 2, d: 2 }, { ...identity, a: 0.5, d: 0.5 });
    // 50 screen px straight below the midpoint.
    fireEvent.pointerDown(svg, { button: 0, clientX: 256, clientY: 304, pointerId: 1 });
    expect(changed).not.toHaveBeenCalled();
    expect(interaction).not.toHaveBeenCalled();
  });

  it('shows a crosshair through the dragged point only while it is dragged', () => {
    function Harness() {
      const [curves, setCurves] = useState(INITIAL_ADJUSTMENTS.curves);
      return <PointCurve curves={curves} onChange={setCurves} disabled={false} onInteraction={() => {}} />;
    }
    const { container } = render(<Harness />);
    const svg = stubCurvePointer(container);
    fireEvent.pointerDown(svg, { button: 0, clientX: 64, clientY: 191 });
    fireEvent.pointerMove(svg, { buttons: 1, clientX: 64, clientY: 211 });
    const cross = container.querySelector('.curve-crosshair')!;
    expect(cross).not.toBeNull();
    const [vertical, horizontal] = [...cross.querySelectorAll('line')];
    expect(vertical.getAttribute('x1')).toBe('64');
    expect(horizontal.getAttribute('y1')).toBe('211');
    fireEvent.pointerUp(svg);
    expect(container.querySelector('.curve-crosshair')).toBeNull();
  });
});

describe('region curve split handles under the curve (UXR1 D4)', () => {
  const region = {
    highlights: 0,
    lights: 0,
    darks: 0,
    shadows: 0,
    shadowSplit: 25,
    midtoneSplit: 50,
    highlightSplit: 75
  };
  const mount = () => {
    const onRegionChange = vi.fn();
    function Harness() {
      const [value, setValue] = useState(region);
      return (
        <PointCurve
          curves={INITIAL_ADJUSTMENTS.curves}
          region={value}
          onRegionChange={(next) => {
            onRegionChange(next);
            setValue(next);
          }}
          onChange={() => {}}
          disabled={false}
          onInteraction={() => {}}
        />
      );
    }
    const view = render(<Harness />);
    return { ...view, onRegionChange };
  };
  const handle = (name: string) => screen.getByRole('slider', { name });

  it('shows three handles with their values on the RGB curve only', () => {
    mount();
    expect(handle('Region curve shadow split').getAttribute('aria-valuenow')).toBe('25');
    expect(handle('Region curve midtone split').getAttribute('aria-valuenow')).toBe('50');
    expect(handle('Region curve highlight split').getAttribute('aria-valuenow')).toBe('75');
    // The number is on the handle (shown on hover/focus by the stylesheet).
    expect(handle('Region curve midtone split').textContent).toContain('50');
    fireEvent.click(screen.getByRole('button', { name: 'R' }));
    expect(screen.queryByRole('slider', { name: 'Region curve shadow split' })).toBeNull();
  });

  it('moves a handle with the arrow keys within its range', () => {
    const { onRegionChange } = mount();
    fireEvent.keyDown(handle('Region curve shadow split'), { key: 'ArrowRight' });
    expect(onRegionChange).toHaveBeenLastCalledWith({ ...region, shadowSplit: 26 });
    fireEvent.keyDown(handle('Region curve shadow split'), { key: 'ArrowRight', shiftKey: true });
    fireEvent.keyDown(handle('Region curve shadow split'), { key: 'ArrowRight', shiftKey: true });
    expect(onRegionChange).toHaveBeenLastCalledWith({ ...region, shadowSplit: 45 });
  });

  it("drags a handle along the curve's input axis", () => {
    const { container, onRegionChange } = mount();
    stubCurvePointer(container);
    const midtone = stubPointerCapture(handle('Region curve midtone split'));
    fireEvent.pointerDown(midtone, { button: 0, clientX: 127.5, clientY: 265 });
    // 40 % of the input axis.
    fireEvent.pointerMove(midtone, { buttons: 1, clientX: 102, clientY: 265 });
    fireEvent.pointerUp(midtone);
    expect(onRegionChange).toHaveBeenLastCalledWith({ ...region, midtoneSplit: 40 });
    // The press did not add a curve point.
    expect(screen.queryByRole('button', { name: /Point 3/ })).toBeNull();
  });

  describe('a drag against a committed value that lags', () => {
    const setup = () => {
      const onInteraction = vi.fn();
      const onRegionChange = vi.fn();
      // The parent never updates `region`: the 250 ms draft has not committed.
      const view = render(
        <PointCurve
          curves={INITIAL_ADJUSTMENTS.curves}
          region={region}
          onRegionChange={onRegionChange}
          onChange={() => {}}
          disabled={false}
          onInteraction={onInteraction}
        />
      );
      stubCurvePointer(view.container);
      const midtone = stubPointerCapture(handle('Region curve midtone split'));
      fireEvent.pointerDown(midtone, { button: 0, clientX: 127.5, clientY: 265 });
      fireEvent.pointerMove(midtone, { buttons: 1, clientX: 102, clientY: 265 });
      return { ...view, midtone, onInteraction, onRegionChange };
    };

    it('draws the handle at the pointer, not at the committed value', () => {
      const { midtone } = setup();
      expect(midtone.getAttribute('aria-valuenow')).toBe('40');
      expect(midtone.textContent).toContain('40');
    });

    it('sends the starting value again when the handle returns before the draft commits', () => {
      const { midtone, onRegionChange } = setup();
      fireEvent.pointerMove(midtone, { buttons: 1, clientX: 127.5, clientY: 265 });
      expect(midtone.getAttribute('aria-valuenow')).toBe('50');
      fireEvent.pointerUp(midtone);
      expect(onRegionChange.mock.calls).toEqual([[{ ...region, midtoneSplit: 40 }], [region]]);
    });

    it('gives the interaction back on pointercancel', () => {
      const { midtone, onInteraction } = setup();
      fireEvent.pointerCancel(midtone);
      expect(onInteraction).toHaveBeenLastCalledWith(false);
      expect(onInteraction).toHaveBeenCalledTimes(2);
      expect(midtone.getAttribute('aria-valuenow')).toBe('50');
    });

    it.each(['pointerup', 'pointercancel', 'lostpointercapture'])(
      'ends a split drag once on %s despite subsequent cleanup events',
      (event) => {
        const { midtone, onInteraction, unmount } = setup();
        fireEvent(midtone, new Event(event, { bubbles: true }));
        expect(onInteraction.mock.calls).toEqual([[true], [false]]);
        expect(midtone.getAttribute('aria-valuenow')).toBe('50');
        expect(midtone.classList.contains('is-dragging')).toBe(false);
        fireEvent.lostPointerCapture(midtone);
        fireEvent.pointerCancel(midtone);
        fireEvent.pointerUp(midtone);
        unmount();
        expect(onInteraction.mock.calls).toEqual([[true], [false]]);
      }
    );

    it('gives the interaction back when the curve unmounts mid-drag', () => {
      const { unmount, onInteraction } = setup();
      unmount();
      expect(onInteraction).toHaveBeenLastCalledWith(false);
      expect(onInteraction).toHaveBeenCalledTimes(2);
    });
  });

  it('takes an exact value after Enter and gives the keyboard back to the handle', async () => {
    const { onRegionChange } = mount();
    fireEvent.keyDown(handle('Region curve highlight split'), { key: 'Enter' });
    const field = screen.getByRole('spinbutton', { name: 'Region curve highlight split' });
    fireEvent.change(field, { target: { value: '80' } });
    fireEvent.keyDown(field, { key: 'Enter' });
    expect(onRegionChange).toHaveBeenLastCalledWith({ ...region, highlightSplit: 80 });
    expect(screen.queryByRole('spinbutton', { name: 'Region curve highlight split' })).toBeNull();
    // Accepted: the keyboard is back on the handle.
    await act(() => new Promise((r) => requestAnimationFrame(() => r(undefined))));
    expect(document.activeElement).toBe(handle('Region curve highlight split'));
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowLeft' });
    expect(onRegionChange).toHaveBeenLastCalledWith({ ...region, highlightSplit: 79 });
    // Escape leaves the value as it was.
    fireEvent.keyDown(handle('Region curve highlight split'), { key: 'Enter' });
    const again = screen.getByRole('spinbutton', { name: 'Region curve highlight split' });
    fireEvent.change(again, { target: { value: '60' } });
    fireEvent.keyDown(again, { key: 'Escape' });
    expect(onRegionChange).toHaveBeenCalledTimes(2);
    // The keyboard is back on the handle: the next arrow moves the split.
    await act(() => new Promise((r) => requestAnimationFrame(() => r(undefined))));
    expect(document.activeElement).toBe(handle('Region curve highlight split'));
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowRight' });
    expect(onRegionChange).toHaveBeenLastCalledWith({ ...region, highlightSplit: 80 });
  });

  it('resets a split to its default on a double-click, as a slider does', () => {
    const { onRegionChange } = mount();
    fireEvent.keyDown(handle('Region curve highlight split'), { key: 'ArrowRight', shiftKey: true });
    expect(onRegionChange).toHaveBeenLastCalledWith({ ...region, highlightSplit: 85 });
    fireEvent.doubleClick(handle('Region curve highlight split'));
    expect(onRegionChange).toHaveBeenLastCalledWith({ ...region, highlightSplit: 75 });
  });
});

it('Shift holds a dragged point to its input, so it moves up and down only', () => {
  const onChange = vi.fn();
  const curves = {
    ...INITIAL_ADJUSTMENTS.curves,
    luma: [
      { x: 0, y: 0 },
      { x: 100, y: 100 },
      { x: 255, y: 255 }
    ]
  };
  const { container } = render(
    <PointCurve curves={curves} onChange={onChange} disabled={false} onInteraction={vi.fn()} />
  );
  const svg = stubCurvePointer(container);
  fireEvent.pointerDown(svg, { button: 0, clientX: 103, clientY: 155 });
  fireEvent.pointerMove(svg, { buttons: 1, clientX: 153, clientY: 105, shiftKey: true });
  fireEvent.pointerUp(svg);
  expect(onChange.mock.lastCall?.[0].luma[1]).toEqual({ x: 100, y: 150 });
});
it('⌥ slows a point drag to one fifth, as ⇧ used to', () => {
  const onChange = vi.fn();
  const curves = {
    ...INITIAL_ADJUSTMENTS.curves,
    luma: [
      { x: 0, y: 0 },
      { x: 100, y: 100 },
      { x: 255, y: 255 }
    ]
  };
  const { container } = render(
    <PointCurve curves={curves} onChange={onChange} disabled={false} onInteraction={vi.fn()} />
  );
  const svg = stubCurvePointer(container);
  fireEvent.pointerDown(svg, { button: 0, clientX: 103, clientY: 155 });
  fireEvent.pointerMove(svg, { buttons: 1, clientX: 153, clientY: 105, altKey: true });
  fireEvent.pointerUp(svg);
  expect(onChange.mock.lastCall?.[0].luma[1]).toEqual({ x: 110, y: 110 });
});
it('⌥-click places a point on the curve at that input, not at the pointer', () => {
  const onChange = vi.fn();
  const { container } = render(
    <PointCurve curves={INITIAL_ADJUSTMENTS.curves} onChange={onChange} disabled={false} onInteraction={vi.fn()} />
  );
  const svg = stubCurvePointer(container);
  // 45 curve units below the neutral curve: the point lands on the curve at
  // input 60 (output 60) instead of at the pointer, so the line is unchanged.
  fireEvent.pointerDown(svg, { button: 0, clientX: 60, clientY: 150, altKey: true });
  expect(onChange.mock.lastCall?.[0].luma[1]).toEqual({ x: 60, y: 60 });
});
it('⌥-click lands on a bent curve too, not where the pointer is', () => {
  const onChange = vi.fn();
  // The S-curve of the review's counterexample: the point at input 120 sits
  // on the line (about 157), far below the pointer (output 225).
  const bent = [
    { x: 0, y: 0 },
    { x: 64, y: 36 },
    { x: 180, y: 215 },
    { x: 255, y: 255 }
  ];
  const { container } = render(
    <PointCurve
      curves={{ ...INITIAL_ADJUSTMENTS.curves, luma: bent }}
      onChange={onChange}
      disabled={false}
      onInteraction={vi.fn()}
    />
  );
  const svg = stubCurvePointer(container);
  fireEvent.pointerDown(svg, { button: 0, clientX: 120, clientY: 30, altKey: true });
  const added = onChange.mock.lastCall?.[0].luma[2];
  expect(added.x).toBe(120);
  expect(added.y).toBeCloseTo(pointCurveValue(bent, 120), 0.5);
  expect(added.y).not.toBeCloseTo(225, 1);
});
it('grabs the nearest point within 12 screen pixels, including the endpoint', () => {
  const curves = {
    ...INITIAL_ADJUSTMENTS.curves,
    luma: [
      { x: 0, y: 0 },
      { x: 100, y: 100 },
      { x: 110, y: 100 },
      { x: 255, y: 255 }
    ]
  };
  const onChange = vi.fn();
  const { container } = render(
    <PointCurve curves={curves} onChange={onChange} disabled={false} onInteraction={vi.fn()} />
  );
  const svg = stubCurvePointer(container);
  fireEvent.pointerDown(svg, { button: 0, clientX: 109, clientY: 155 });
  fireEvent.pointerMove(svg, { buttons: 1, clientX: 119, clientY: 145 });
  fireEvent.pointerUp(svg);
  expect(onChange.mock.lastCall?.[0].luma[2]).toEqual({ x: 120, y: 110 });
  onChange.mockClear();
  fireEvent.pointerDown(svg, { button: 0, clientX: 12, clientY: 255 });
  fireEvent.pointerMove(svg, { buttons: 1, clientX: 22, clientY: 245 });
  fireEvent.pointerUp(svg);
  expect(onChange.mock.lastCall?.[0].luma[0]).toEqual({ x: 0, y: 10 });
});

it('keeps the unclamped drag target when crossing a neighbour and returning', () => {
  const onChange = vi.fn();
  const curves = {
    ...INITIAL_ADJUSTMENTS.curves,
    luma: [
      { x: 0, y: 0 },
      { x: 100, y: 100 },
      { x: 110, y: 110 },
      { x: 255, y: 255 }
    ]
  };
  const { container } = render(
    <PointCurve curves={curves} onChange={onChange} disabled={false} onInteraction={vi.fn()} />
  );
  const svg = stubCurvePointer(container);
  fireEvent.pointerDown(svg, { button: 0, clientX: 100, clientY: 155 });
  fireEvent.pointerMove(svg, { buttons: 1, clientX: 130, clientY: 155 });
  fireEvent.pointerMove(svg, { buttons: 1, clientX: 100, clientY: 155 });
  fireEvent.pointerUp(svg);
  expect(onChange.mock.lastCall?.[0].luma[1]).toEqual({ x: 100, y: 100 });
});

describe("the curve's context menu (G53)", () => {
  const bent = [
    { x: 0, y: 0 },
    { x: 100, y: 140 },
    { x: 255, y: 255 }
  ];
  const mount = (channel: 'luma' | 'red' | 'luminance', onChange: (curves: Curves) => void, allowLongPaste = false) => {
    useEditorStore.setState({ curveChannel: channel });
    const curves = { ...INITIAL_ADJUSTMENTS.curves, luma: bent, red: bent };
    const view = render(
      <ContextMenuProvider>
        <PointCurve
          curves={curves}
          onChange={onChange}
          disabled={false}
          onInteraction={vi.fn()}
          allowLongPaste={allowLongPaste}
        />
      </ContextMenuProvider>
    );
    const svg = stubCurvePointer(view.container);
    fireEvent.contextMenu(svg, { clientX: 60, clientY: 60 });
    return { ...view, curves, svg };
  };
  // A chosen row closes the menu, whose exit animation keeps it in the DOM:
  // the newest one is the last (the rows are the same menu either way).
  const row = (name: string) => screen.getAllByRole('menuitem', { name }).at(-1)!;

  afterEach(() => copyCurve(null));

  it('resets the shown channel, or every channel, to neutral', () => {
    const onChange = vi.fn();
    const { svg } = mount('red', onChange);
    fireEvent.click(row('Reset Channel'));
    const one = onChange.mock.lastCall?.[0];
    expect(one.red).toEqual([
      { x: 0, y: 0 },
      { x: 255, y: 255 }
    ]);
    // The other channels are the edit's, untouched.
    expect(one.luma).toEqual(bent);
    // A chosen row closes the menu; the next one opens it again.
    fireEvent.contextMenu(svg, { clientX: 60, clientY: 60 });
    fireEvent.click(row('Reset All Channels'));
    const all = onChange.mock.lastCall?.[0];
    for (const channel of ['luma', 'red', 'green', 'blue'] as const)
      expect(all[channel], channel).toEqual([
        { x: 0, y: 0 },
        { x: 255, y: 255 }
      ]);
  });

  it('copies a curve and pastes it onto the channel shown', () => {
    const onChange = vi.fn();
    const { svg } = mount('red', onChange);
    fireEvent.click(row('Copy Curve'));
    expect(onChange).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'G' }));
    fireEvent.contextMenu(svg, { clientX: 60, clientY: 60 });
    fireEvent.click(row('Paste Curve'));
    const pasted = onChange.mock.lastCall?.[0];
    expect(pasted.green).toEqual(bent);
    expect(pasted.red).toEqual(bent);
  });

  it('offers no paste until a curve was copied', () => {
    mount('luma', vi.fn());
    expect((row('Paste Curve') as HTMLButtonElement).disabled).toBe(true);
  });

  it.each([
    { channel: 'luma', allowLongPaste: false, shouldPaste: false },
    { channel: 'luminance', allowLongPaste: true, shouldPaste: false },
    { channel: 'red', allowLongPaste: true, shouldPaste: true }
  ] as const)('handles an imported long curve on $channel (global: $allowLongPaste)', (test) => {
    const onChange = vi.fn();
    const long = Array.from({ length: 17 }, (_, i) => ({ x: i * 15, y: i * 14 }));
    copyCurve(long);
    mount(test.channel, onChange, test.allowLongPaste);

    const paste = row('Paste Curve') as HTMLButtonElement;
    expect(paste.disabled).toBe(!test.shouldPaste);
    fireEvent.click(paste);
    if (test.shouldPaste) expect(onChange.mock.lastCall?.[0][test.channel]).toEqual(long);
    else expect(onChange).not.toHaveBeenCalled();
  });

  it("opens on the keyboard's menu key too (⇧F10)", () => {
    useEditorStore.setState({ curveChannel: 'luma' });
    const { container } = render(
      <ContextMenuProvider>
        <PointCurve curves={INITIAL_ADJUSTMENTS.curves} onChange={vi.fn()} disabled={false} onInteraction={vi.fn()} />
      </ContextMenuProvider>
    );
    fireEvent.keyDown(stubCurvePointer(container), { key: 'F10', shiftKey: true });
    expect(row('Copy Curve')).toBeTruthy();
    // The menu's keys act on the row that has the focus (Enter picks it).
    expect(document.activeElement).toBe(row('Reset Channel'));
  });

  it('gives the focus back to the point when the menu closes', () => {
    useEditorStore.setState({ curveChannel: 'luma' });
    const { container } = render(
      <ContextMenuProvider>
        <PointCurve curves={INITIAL_ADJUSTMENTS.curves} onChange={vi.fn()} disabled={false} onInteraction={vi.fn()} />
      </ContextMenuProvider>
    );
    const point = screen.getByRole('button', { name: /Point 1,/ });
    act(() => point.focus());
    fireEvent.keyDown(stubCurvePointer(container), { key: 'F10', shiftKey: true });
    expect(document.activeElement).toBe(row('Reset Channel'));
    // Escape closes it: the arrows nudge the point again (an SVG element
    // takes the focus back, as an HTML one does).
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(document.activeElement).toBe(point);
  });

  it('changes nothing when the channels are neutral already', () => {
    // Writing the curves would advance their version, and a legacy edit's
    // long RGB curve would then render whole: the photo would change on a
    // command that changes nothing (the review's round-3 finding).
    useEditorStore.setState({ curveChannel: 'red' });
    const onChange = vi.fn();
    const { container } = render(
      <ContextMenuProvider>
        <PointCurve curves={INITIAL_ADJUSTMENTS.curves} onChange={onChange} disabled={false} onInteraction={vi.fn()} />
      </ContextMenuProvider>
    );
    const svg = stubCurvePointer(container);
    fireEvent.contextMenu(svg, { clientX: 60, clientY: 60 });
    fireEvent.click(row('Reset Channel'));
    expect(onChange).not.toHaveBeenCalled();
    fireEvent.contextMenu(svg, { clientX: 60, clientY: 60 });
    fireEvent.click(row('Reset All Channels'));
    expect(onChange).not.toHaveBeenCalled();
  });

  it('keeps the focus in the curve after a reset chosen from the keyboard', async () => {
    const four = [
      { x: 0, y: 0 },
      { x: 80, y: 60 },
      { x: 170, y: 200 },
      { x: 255, y: 255 }
    ];
    function Harness() {
      const [curves, setCurves] = useState<Curves>({ ...INITIAL_ADJUSTMENTS.curves, luma: four });
      return <PointCurve curves={curves} onChange={setCurves} disabled={false} onInteraction={() => {}} />;
    }
    useEditorStore.setState({ curveChannel: 'luma' });
    const { container } = render(
      <ContextMenuProvider>
        <Harness />
      </ContextMenuProvider>
    );
    const third = screen.getByRole('button', { name: /Point 3,/ });
    act(() => third.focus());
    fireEvent.keyDown(stubCurvePointer(container), { key: 'F10', shiftKey: true });
    // Enter picks Reset Channel, which takes the focused point away with it.
    fireEvent.keyDown(document.activeElement!, { key: 'Enter' });
    await act(() => new Promise((resolve) => requestAnimationFrame(() => resolve(undefined))));
    expect(screen.queryByRole('button', { name: /Point 3,/ })).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole('button', { name: /Point 1,/ }));
  });
});
