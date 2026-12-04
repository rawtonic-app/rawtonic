import '../i18n';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useRef } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { useScopePointer } from './useScopePointer';
import StudioScopes from '../components/studio/StudioScopes';
import StudioHistogram from '../components/studio/StudioHistogram';
import { useEditorStore } from '../store/useEditorStore';
import {
  createScopeSampler,
  histogramX,
  useScopePointerStore,
  type ScopeSample,
  type ScopeSamples
} from '../utils/scopeSamples';
import { Invokes, type HistogramData } from '../components/ui/AppProperties';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  convertFileSrc: (id: string, scheme: string) => `${scheme}://localhost/${id}`
}));

const sample: ScopeSample = {
  rgb: [200, 150, 120],
  luma: 160.4,
  vector: [110, 100],
  srgb: [200, 150, 120],
  lab: [65, 12, 18]
};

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
  vi.mocked(invoke).mockResolvedValue({ generation: 1, samples: [sample] });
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
  expect(useScopePointerStore.getState().pointer?.sample).toEqual(sample);
  // Off the photograph, a press (a stroke, a pan) and leaving hide it.
  await act(async () => {
    fireEvent.pointerMove(screen.getByTestId('root'), { clientX: 20, clientY: 20, buttons: 0 });
  });
  expect(useScopePointerStore.getState().pointer).toBeNull();
  await act(async () => {
    fireEvent.pointerMove(screen.getByTestId('root'), { clientX: 300, clientY: 125, buttons: 0 });
  });
  expect(useScopePointerStore.getState().pointer?.sample).toEqual(sample);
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
  vi.mocked(invoke).mockResolvedValue({ generation: 2, samples: [later] });
  await act(async () => {
    useEditorStore.setState({
      histogram: { red: [], green: [], blue: [], luma: [] } as HistogramData,
      scopesGeneration: 2
    });
  });
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(useScopePointerStore.getState().pointer?.sample).toEqual(later);
});

it('draws the resting pointer on the matching histogram and decoded vectorscope', async () => {
  const waveform = {
    width: 256,
    height: 256,
    luma: '',
    rgb: '',
    parade: '',
    vectorscope: '1b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f',
    vectorscopeZoom: 1,
    generation: 1
  };
  const histogram = { red: [], green: [], blue: [], luma: [], generation: 1 };
  useEditorStore.setState({ waveform, histogram, activeWaveformChannel: 'vectorscope', scopesGeneration: 1 });
  setup();
  const { container } = render(
    <>
      <StudioScopes />
      <StudioHistogram />
    </>
  );
  const img = container.querySelector('img')!;
  const ring = () => container.querySelector('[data-pointer] circle');
  const tick = () => container.querySelector('.studio-histogram-pointer');
  const load = (src: string) => {
    Object.defineProperty(img, 'currentSrc', { configurable: true, value: src });
    fireEvent.load(img);
  };
  load(img.src);
  await act(async () => {
    fireEvent.pointerMove(screen.getByTestId('root'), { clientX: 300, clientY: 125, buttons: 0 });
  });
  expect(ring()?.getAttribute('cx')).toBe('110');
  expect(tick()?.getAttribute('data-luma')).toBe('160');

  let reply!: (response: ScopeSamples) => void;
  vi.mocked(invoke).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        reply = resolve;
      })
  );
  act(() =>
    useEditorStore.setState({
      histogram: { ...histogram, generation: 2 },
      waveform: { ...waveform, vectorscope: '2b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f', vectorscopeZoom: 2, generation: 2 },
      scopesGeneration: 2
    })
  );
  expect(tick()).toBeNull();
  // While the replacement loads, the old plot still uses the old zoom.
  expect(ring()?.getAttribute('cx')).toBe('110');
  const previousSrc = img.currentSrc;
  await act(async () => reply({ generation: 2, samples: [{ ...sample, vector: [140, 100], luma: 90 }] }));
  expect(tick()?.getAttribute('data-luma')).toBe('90');
  // The 2× replacement is still loading, so the ring keeps the sample and
  // zoom of the PNG still on screen.
  expect(ring()?.getAttribute('cx')).toBe('110');
  load(previousSrc);
  expect(ring()?.getAttribute('cx')).toBe('110');
  let finishDecode!: () => void;
  Object.defineProperty(img, 'decode', {
    configurable: true,
    value: () =>
      new Promise<void>((resolve) => {
        finishDecode = resolve;
      })
  });
  load(img.src);
  // The 2× PNG has arrived, its decode() is still running: the browser may show it
  // in the very next frame, so the ring of the plot before it is not drawn any more
  // (measured in Chromium at 60 Hz: 11 of 1231 painted frames over 200 plot swaps;
  // notes: benchmark-results/vscf3-2026-12-04/REPORT.md).
  expect(ring()).toBeNull();
  await act(async () => finishDecode());
  expect(ring()?.getAttribute('cx')).toBe('152');

  vi.mocked(invoke).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        reply = resolve;
      })
  );
  act(() =>
    useEditorStore.setState({
      histogram: { ...histogram, generation: 3 },
      waveform: { ...waveform, vectorscope: '3b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f', generation: 3 },
      scopesGeneration: 3
    })
  );
  // The decoded (2×) frame is still on screen while gen3's PNG loads, so the ring
  // keeps its place on it; once that PNG has arrived the ring goes, until gen3 has
  // decoded and the pointer's own sample has caught up.
  expect(ring()?.getAttribute('cx')).toBe('152');
  load(img.src);
  expect(ring()).toBeNull();
  expect(tick()).toBeNull();
  await act(async () => finishDecode());
  expect(ring()).toBeNull();
  await act(async () => reply({ generation: 3, samples: [sample] }));
  expect(ring()?.getAttribute('cx')).toBe('110');
  expect(tick()?.getAttribute('data-luma')).toBe('160');

  // Reopening the plot after a histogram-only frame retains the PNG's generation.
  vi.mocked(invoke).mockResolvedValue({ generation: 4, samples: [{ ...sample, luma: 90 }] });
  await act(async () =>
    useEditorStore.setState({
      histogram: { ...histogram, generation: 4 },
      scopesGeneration: 4,
      activeWaveformChannel: 'luma'
    })
  );
  act(() => useEditorStore.setState({ activeWaveformChannel: 'vectorscope' }));
  const reopened = container.querySelector('img')!;
  Object.defineProperty(reopened, 'currentSrc', { value: reopened.src });
  fireEvent.load(reopened);
  expect(ring()).toBeNull();
  expect(tick()?.getAttribute('data-luma')).toBe('90');

  fireEvent.pointerDown(screen.getByTestId('root'), { clientX: 300, clientY: 125 });
  vi.mocked(invoke).mockClear();
  act(() => useEditorStore.setState({ histogram: { ...histogram, generation: 5 }, scopesGeneration: 5 }));
  expect(invoke).not.toHaveBeenCalled();
  expect(ring()).toBeNull();
  expect(tick()).toBeNull();
});

it('keeps the pointer ring at the on-screen zoom and sample while a zoomed replacement loads, and hides it until that replacement is decoded', async () => {
  const waveform = {
    width: 256,
    height: 256,
    luma: '',
    rgb: '',
    parade: '',
    vectorscope: '1b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f',
    vectorscopeZoom: 1,
    generation: 1
  };
  const histogram = { red: [], green: [], blue: [], luma: [], generation: 1 };
  useEditorStore.setState({ waveform, histogram, activeWaveformChannel: 'vectorscope', scopesGeneration: 1 });
  setup();
  const { container } = render(<StudioScopes />);
  const img = container.querySelector('img')!;
  const ring = () => container.querySelector('[data-pointer] circle');
  const load = (src: string) => {
    Object.defineProperty(img, 'currentSrc', { configurable: true, value: src });
    fireEvent.load(img);
  };
  Object.defineProperty(img, 'decode', { configurable: true, value: () => Promise.resolve() });
  load(img.src);
  await act(async () => {});
  act(() => useScopePointerStore.setState({ pointer: { generation: 1, sample } }));
  expect(ring()?.getAttribute('cx')).toBe('110');
  // The zoomed 2× PNG is still loading, so the ring must stay at the 1× zoom
  // of the PNG still on screen until the replacement is actually decoded.
  vi.mocked(invoke).mockImplementationOnce(() => new Promise(() => {}));
  let runDecode!: () => void;
  Object.defineProperty(img, 'decode', {
    configurable: true,
    value: () =>
      new Promise<void>((resolve) => {
        runDecode = resolve;
      })
  });
  act(() =>
    useEditorStore.setState({
      histogram: { ...histogram, generation: 2 },
      waveform: { ...waveform, vectorscope: '2b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f', vectorscopeZoom: 2, generation: 2 },
      scopesGeneration: 2
    })
  );
  act(() =>
    useScopePointerStore.setState({
      pointer: { generation: 2, sample: { ...sample, vector: [140, 100], luma: 90 } }
    })
  );
  expect(ring()?.getAttribute('cx')).toBe('110');
  // The new PNG has arrived but its decode() is still running: the browser may put
  // it on screen in the very next frame, so the ring of the plot before it must not
  // be drawn any more (measured in Chromium at 60 Hz: 11 of 1231 painted frames over
  // 200 plot swaps; notes: benchmark-results/vscf3-2026-12-04/REPORT.md).
  load(img.src);
  expect(ring()).toBeNull();
  await act(async () => runDecode());
  expect(ring()?.getAttribute('cx')).toBe('152');
});

it('takes the ring off the screen in the load event’s own task, before React renders', async () => {
  const waveform = {
    width: 256,
    height: 256,
    luma: '',
    rgb: '',
    parade: '',
    vectorscope: '1b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f',
    vectorscopeZoom: 1,
    generation: 1
  };
  const histogram = { red: [], green: [], blue: [], luma: [], generation: 1 };
  useEditorStore.setState({ waveform, histogram, activeWaveformChannel: 'vectorscope', scopesGeneration: 1 });
  setup();
  const { container } = render(<StudioScopes />);
  const img = container.querySelector('img')!;
  const ring = () => container.querySelector('[data-pointer] circle');
  Object.defineProperty(img, 'decode', { configurable: true, value: () => Promise.resolve() });
  Object.defineProperty(img, 'currentSrc', { configurable: true, value: img.src });
  fireEvent.load(img);
  await act(async () => {});
  act(() => useScopePointerStore.setState({ pointer: { generation: 1, sample } }));
  expect(ring()?.getAttribute('cx')).toBe('110');
  Object.defineProperty(img, 'decode', { configurable: true, value: () => new Promise<void>(() => {}) });
  act(() =>
    useEditorStore.setState({
      histogram: { ...histogram, generation: 2 },
      waveform: { ...waveform, vectorscope: '2b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f', vectorscopeZoom: 2, generation: 2 },
      scopesGeneration: 2
    })
  );
  // The replacement's load is no React event, so React's render for it is only queued:
  // inside this task the ring must already be off the screen, or a frame between here
  // and that render would paint it over the new plot.
  let hiddenInTheLoadTask = false;
  act(() => {
    Object.defineProperty(img, 'currentSrc', { configurable: true, value: img.src });
    img.dispatchEvent(new Event('load'));
    hiddenInTheLoadTask = (container.querySelector('[data-pointer]') as SVGElement | null)?.style.display === 'none';
  });
  expect(hiddenInTheLoadTask).toBe(true);
  expect(ring()).toBeNull();
});

it('does not build the ring back from the old frame while the replacement decodes', async () => {
  // A recount of the same generation (a zoom change) asks for the pointer's sample
  // again; that answer can arrive while the new PNG is still decoding. It belongs to
  // the frame that is leaving the screen, so it must not draw the ring at its zoom.
  const waveform = {
    width: 256,
    height: 256,
    luma: '',
    rgb: '',
    parade: '',
    vectorscope: '1b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f',
    vectorscopeZoom: 1,
    generation: 1
  };
  const histogram = { red: [], green: [], blue: [], luma: [], generation: 1 };
  useEditorStore.setState({ waveform, histogram, activeWaveformChannel: 'vectorscope', scopesGeneration: 1 });
  setup();
  const { container } = render(<StudioScopes />);
  const img = container.querySelector('img')!;
  const ring = () => container.querySelector('[data-pointer] circle');
  Object.defineProperty(img, 'decode', { configurable: true, value: () => Promise.resolve() });
  Object.defineProperty(img, 'currentSrc', { configurable: true, value: img.src });
  fireEvent.load(img);
  await act(async () => {});
  act(() => useScopePointerStore.setState({ pointer: { generation: 1, sample } }));
  expect(ring()?.getAttribute('cx')).toBe('110');
  vi.mocked(invoke).mockImplementationOnce(() => new Promise(() => {}));
  let runDecode!: () => void;
  Object.defineProperty(img, 'decode', {
    configurable: true,
    value: () =>
      new Promise<void>((resolve) => {
        runDecode = resolve;
      })
  });
  act(() =>
    useEditorStore.setState({
      waveform: { ...waveform, vectorscope: '2b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f', vectorscopeZoom: 2 },
      scopesGeneration: 2
    })
  );
  Object.defineProperty(img, 'currentSrc', { configurable: true, value: img.src });
  fireEvent.load(img);
  expect(ring()).toBeNull();
  act(() =>
    useScopePointerStore.setState({
      pointer: { generation: 1, sample: { ...sample, vector: [140, 100], luma: 90 } }
    })
  );
  expect(ring()).toBeNull();
  await act(async () => runDecode());
  expect(ring()?.getAttribute('cx')).toBe('152');
});

it.each(['decode rejection', 'image error'])('restores the vectorscope ring after %s', async (failure) => {
  const waveform = {
    width: 256,
    height: 256,
    luma: '',
    rgb: '',
    parade: '',
    vectorscope: '1b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f',
    vectorscopeZoom: 1,
    generation: 1
  };
  const histogram = { red: [], green: [], blue: [], luma: [], generation: 1 };
  useEditorStore.setState({ waveform, histogram, activeWaveformChannel: 'vectorscope', scopesGeneration: 1 });
  setup();
  const { container } = render(<StudioScopes />);
  const img = container.querySelector('img')!;
  const ring = () => container.querySelector('[data-pointer] circle');
  const load = (src: string) => {
    Object.defineProperty(img, 'currentSrc', { configurable: true, value: src });
    fireEvent.load(img);
  };
  Object.defineProperty(img, 'decode', { configurable: true, value: () => Promise.resolve() });
  load(img.src);
  await act(async () => {});
  act(() => useScopePointerStore.setState({ pointer: { generation: 1, sample } }));
  expect(ring()?.getAttribute('cx')).toBe('110');
  // An image failure hides the ring until a successful load.
  vi.mocked(invoke).mockImplementationOnce(() => new Promise(() => {}));
  let resolveDecode!: () => void;
  let rejectDecode!: () => void;
  Object.defineProperty(img, 'decode', {
    configurable: true,
    value: () =>
      new Promise<void>((resolve, reject) => {
        resolveDecode = resolve;
        rejectDecode = reject;
      })
  });
  act(() =>
    useEditorStore.setState({
      histogram: { ...histogram, generation: 2 },
      waveform: { ...waveform, vectorscope: '2b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f', vectorscopeZoom: 2, generation: 2 },
      scopesGeneration: 2
    })
  );
  load(img.src);
  act(() =>
    useScopePointerStore.setState({
      pointer: { generation: 2, sample: { ...sample, vector: [140, 100], luma: 90 } }
    })
  );
  if (failure === 'decode rejection') {
    await act(async () => rejectDecode());
  } else {
    fireEvent.error(img);
    expect(ring()).toBeNull();
    await act(async () => resolveDecode());
  }
  expect(ring()).toBeNull();
  // A later successful load recovers the ring on the fresh decoded frame.
  Object.defineProperty(img, 'decode', { configurable: true, value: () => Promise.resolve() });
  load(img.src);
  await act(async () => {});
  expect(ring()?.getAttribute('cx')).toBe('152');
});

it('drops a sample of a frame whose scopes are not the shown ones', async () => {
  // The native side keeps frame 3 before its scopes reach the webview,
  // which still shows frame 2's: the ring waits for frame 3's scopes.
  useEditorStore.setState({ scopesGeneration: 2 });
  vi.mocked(invoke).mockResolvedValue({ generation: 3, samples: [{ ...sample, luma: 30 }] });
  setup();
  await act(async () => {
    fireEvent.pointerMove(screen.getByTestId('root'), { clientX: 300, clientY: 125, buttons: 0 });
  });
  expect(useScopePointerStore.getState().pointer).toBeNull();
  await act(async () => {
    useEditorStore.setState({
      scopesGeneration: 3,
      histogram: { red: [], green: [], blue: [], luma: [] } as HistogramData
    });
  });
  expect(useScopePointerStore.getState().pointer?.sample.luma).toBe(30);
});

it('does nothing while switched off', async () => {
  setup(false);
  await act(async () => {
    fireEvent.pointerMove(screen.getByTestId('root'), { clientX: 300, clientY: 125, buttons: 0 });
  });
  expect(invoke).not.toHaveBeenCalled();
});

it('marks the pointer luma on the histogram baseline', () => {
  useEditorStore.setState({
    histogram: { red: [], green: [], blue: [], luma: [], generation: 1 },
    scopesGeneration: 1
  });
  const { container } = render(<StudioHistogram />);
  expect(container.querySelector('.studio-histogram-pointer')).toBeNull();
  act(() => useScopePointerStore.setState({ pointer: { sample, generation: 1 } }));
  const tick = container.querySelector('.studio-histogram-pointer')!;
  expect(Number(tick.getAttribute('x1'))).toBeCloseTo(histogramX(160.4));
  expect(tick.getAttribute('data-luma')).toBe('160');
  expect(histogramX(255)).toBe(256);
  expect(histogramX(-3)).toBe(0);
});

it('keeps one request in flight and sends only the newest waiting one', async () => {
  const answers: Array<(value: ScopeSamples) => void> = [];
  const fetch = vi.fn(() => new Promise<ScopeSamples>((resolve) => answers.push(resolve)));
  const got: number[] = [];
  const sampler = createScopeSampler((samples) => got.push(samples?.[0]?.luma ?? -1), fetch);
  sampler.request({ path: 'a', points: [[0.1, 0.1]], radius: 1 });
  sampler.request({ path: 'a', points: [[0.2, 0.2]], radius: 1 });
  sampler.request({ path: 'a', points: [[0.3, 0.3]], radius: 1 });
  expect(fetch).toHaveBeenCalledTimes(1);
  await act(async () => answers[0]({ generation: 1, samples: [{ ...sample, luma: 1 }] }));
  expect(fetch).toHaveBeenCalledTimes(2);
  expect(fetch).toHaveBeenLastCalledWith('a', [[0.3, 0.3]], 1);
  // A cancelled answer is dropped.
  sampler.cancel();
  await act(async () => answers[1]({ generation: 1, samples: [{ ...sample, luma: 3 }] }));
  expect(got).toEqual([1]);
});
