import '../i18n';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useRef } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { useScopePointer } from './useScopePointer';
import StudioHistogram from '../components/studio/StudioHistogram';
import { useEditorStore } from '../store/useEditorStore';
import { createScopeSampler, histogramX, useScopePointerStore, type ScopeSample } from '../utils/scopeSamples';
import { Invokes, type HistogramData } from '../components/ui/AppProperties';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

const sample: ScopeSample = { rgb: [200, 150, 120], luma: 160.4, vector: [110, 100] };

function Viewer({ enabled }: { enabled: boolean }) {
  const root = useRef<HTMLDivElement>(null);
  const image = useRef<HTMLDivElement>(null);
  useScopePointer(root, image, '/a.raw', enabled);
  return (
    <div ref={root} data-testid="root">
      <div ref={image} data-testid="image" />
    </div>
  );
}

const rect = (left: number, top: number, width: number, height: number) =>
  ({
    left,
    top,
    width,
    height,
    right: left + width,
    bottom: top + height,
    x: left,
    y: top,
    toJSON: () => ({})
  }) as DOMRect;

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockResolvedValue([sample]);
  useScopePointerStore.setState({ pointer: null });
});

afterEach(() => {
  cleanup();
  useEditorStore.setState(useEditorStore.getInitialState());
});

const setup = (enabled = true) => {
  render(<Viewer enabled={enabled} />);
  // The photograph shown 400 × 300 at (100, 50), as zoomed and panned.
  screen.getByTestId('image').getBoundingClientRect = () => rect(100, 50, 400, 300);
};

it('samples the 3 × 3 pixels under the pointer of the frame the scopes counted', async () => {
  setup();
  await act(async () => {
    fireEvent.pointerMove(screen.getByTestId('root'), { clientX: 300, clientY: 125, buttons: 0 });
  });
  expect(invoke).toHaveBeenCalledWith(Invokes.SampleScopePoints, { path: '/a.raw', points: [[0.5, 0.25]], radius: 1 });
  expect(useScopePointerStore.getState().pointer).toEqual(sample);
  // Off the photograph, a press (a stroke, a pan) and leaving hide it.
  await act(async () => {
    fireEvent.pointerMove(screen.getByTestId('root'), { clientX: 20, clientY: 20, buttons: 0 });
  });
  expect(useScopePointerStore.getState().pointer).toBeNull();
  await act(async () => {
    fireEvent.pointerMove(screen.getByTestId('root'), { clientX: 300, clientY: 125, buttons: 0 });
  });
  expect(useScopePointerStore.getState().pointer).toEqual(sample);
  await act(async () => {
    fireEvent.pointerDown(screen.getByTestId('root'), { clientX: 300, clientY: 125 });
  });
  expect(useScopePointerStore.getState().pointer).toBeNull();
  await act(async () => {
    fireEvent.pointerMove(screen.getByTestId('root'), { clientX: 300, clientY: 125, buttons: 1 });
  });
  expect(useScopePointerStore.getState().pointer).toBeNull();
});

it('samples again when new scopes arrive under a resting pointer', async () => {
  setup();
  await act(async () => {
    fireEvent.pointerMove(screen.getByTestId('root'), { clientX: 300, clientY: 125, buttons: 0 });
  });
  vi.mocked(invoke).mockClear();
  const later: ScopeSample = { ...sample, luma: 90 };
  vi.mocked(invoke).mockResolvedValue([later]);
  await act(async () => {
    useEditorStore.setState({ histogram: { red: [], green: [], blue: [], luma: [] } as HistogramData });
  });
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(useScopePointerStore.getState().pointer).toEqual(later);
});

it('does nothing while switched off', async () => {
  setup(false);
  await act(async () => {
    fireEvent.pointerMove(screen.getByTestId('root'), { clientX: 300, clientY: 125, buttons: 0 });
  });
  expect(invoke).not.toHaveBeenCalled();
});

it('marks the pointer luma on the histogram baseline', () => {
  const { container } = render(<StudioHistogram />);
  expect(container.querySelector('.studio-histogram-pointer')).toBeNull();
  act(() => useScopePointerStore.setState({ pointer: sample }));
  const tick = container.querySelector('.studio-histogram-pointer')!;
  expect(Number(tick.getAttribute('x1'))).toBeCloseTo(histogramX(160.4));
  expect(tick.getAttribute('data-luma')).toBe('160');
  expect(histogramX(255)).toBe(256);
  expect(histogramX(-3)).toBe(0);
});

it('keeps one request in flight and sends only the newest waiting one', async () => {
  const answers: Array<(value: (ScopeSample | null)[]) => void> = [];
  const fetch = vi.fn(() => new Promise<(ScopeSample | null)[]>((resolve) => answers.push(resolve)));
  const got: number[] = [];
  const sampler = createScopeSampler((samples) => got.push(samples?.[0]?.luma ?? -1), fetch);
  sampler.request({ path: 'a', points: [[0.1, 0.1]], radius: 1 });
  sampler.request({ path: 'a', points: [[0.2, 0.2]], radius: 1 });
  sampler.request({ path: 'a', points: [[0.3, 0.3]], radius: 1 });
  expect(fetch).toHaveBeenCalledTimes(1);
  await act(async () => answers[0]([{ ...sample, luma: 1 }]));
  expect(fetch).toHaveBeenCalledTimes(2);
  expect(fetch).toHaveBeenLastCalledWith('a', [[0.3, 0.3]], 1);
  // A cancelled answer is dropped.
  sampler.cancel();
  await act(async () => answers[1]([{ ...sample, luma: 3 }]));
  expect(got).toEqual([1]);
});
