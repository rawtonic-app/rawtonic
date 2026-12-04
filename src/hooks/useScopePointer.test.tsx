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
  // The plot has two layers: the one off screen takes the next PNG.
  const layers = () => [...container.querySelectorAll('img')];
  const loading = () => layers().find((layer) => layer.style.visibility === 'hidden')!;
  const onScreen = () => layers().find((layer) => layer.style.visibility !== 'hidden');
  const ring = () => container.querySelector('[data-pointer] circle');
  const tick = () => container.querySelector('.studio-histogram-pointer');
  const load = () => fireEvent.load(loading());
  load();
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
  const firstSrc = onScreen()!.getAttribute('src');
  await act(async () => reply({ generation: 2, samples: [{ ...sample, vector: [140, 100], luma: 90 }] }));
  expect(tick()?.getAttribute('data-luma')).toBe('90');
  // The 2× replacement is still loading, so the ring keeps the sample and
  // zoom of the PNG still on screen.
  expect(ring()?.getAttribute('cx')).toBe('110');
  // A load of the layer on screen (its src did not change) says nothing about the plot.
  fireEvent.load(onScreen()!);
  expect(ring()?.getAttribute('cx')).toBe('110');
  let finishDecode!: () => void;
  Object.defineProperty(loading(), 'decode', {
    configurable: true,
    value: () =>
      new Promise<void>((resolve) => {
        finishDecode = resolve;
      })
  });
  load();
  // The 2× PNG has arrived, its decode() is still running: the layer on screen keeps the
  // plot the ring is drawn for, and the ring stays on it. The browser cannot show the new
  // plot before the render that commits it, whatever it does with the image and its load
  // event (measured: a PNG put into the visible element is on screen before the overlays
  // follow it in 11 of 1231 painted frames over 200 plot swaps;
  // notes: benchmark-results/vscf3-2026-12-04/REPORT.md).
  expect(ring()?.getAttribute('cx')).toBe('110');
  expect(onScreen()!.getAttribute('src')).toBe(firstSrc);
  await act(async () => finishDecode());
  expect(ring()?.getAttribute('cx')).toBe('152');
  expect(onScreen()!.getAttribute('src')).not.toBe(firstSrc);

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
  // The decoded (2×) frame is still on screen while gen3's PNG loads and decodes, so the
  // ring keeps its place on it; it goes only once gen3's own sample catches up.
  expect(ring()?.getAttribute('cx')).toBe('152');
  Object.defineProperty(loading(), 'decode', {
    configurable: true,
    value: () => new Promise<void>((resolve) => (finishDecode = resolve))
  });
  load();
  expect(ring()?.getAttribute('cx')).toBe('152');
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
  load();
  expect(ring()).toBeNull();
  expect(tick()?.getAttribute('data-luma')).toBe('90');

  fireEvent.pointerDown(screen.getByTestId('root'), { clientX: 300, clientY: 125 });
  vi.mocked(invoke).mockClear();
  act(() => useEditorStore.setState({ histogram: { ...histogram, generation: 5 }, scopesGeneration: 5 }));
  expect(invoke).not.toHaveBeenCalled();
  expect(ring()).toBeNull();
  expect(tick()).toBeNull();
});

it('keeps the pointer ring at the on-screen zoom and sample while a zoomed replacement loads and decodes', async () => {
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
  const layers = () => [...container.querySelectorAll('img')];
  const loading = () => layers().find((layer) => layer.style.visibility === 'hidden')!;
  const onScreen = () => layers().find((layer) => layer.style.visibility !== 'hidden');
  const ring = () => container.querySelector('[data-pointer] circle');
  Object.defineProperty(loading(), 'decode', { configurable: true, value: () => Promise.resolve() });
  fireEvent.load(loading());
  await act(async () => {});
  act(() => useScopePointerStore.setState({ pointer: { generation: 1, sample } }));
  expect(ring()?.getAttribute('cx')).toBe('110');
  // The zoomed 2× PNG is still loading, so the ring must stay at the 1× zoom of the PNG
  // still on screen until the replacement is actually decoded.
  vi.mocked(invoke).mockImplementationOnce(() => new Promise(() => {}));
  let runDecode!: () => void;
  Object.defineProperty(loading(), 'decode', {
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
  const firstSrc = onScreen()!.getAttribute('src');
  fireEvent.load(loading());
  // The 2× PNG has arrived, its decode() is still running: the layer on screen keeps the
  // plot the ring is drawn for, so the ring stays on it, and the browser cannot show the
  // new plot before the render that commits it (before this change a PNG put into the
  // visible element was on screen before the overlays followed it in 11 of 1231 painted
  // frames over 200 plot swaps; notes: benchmark-results/vscf3-2026-12-04/REPORT.md).
  expect(ring()?.getAttribute('cx')).toBe('110');
  expect(onScreen()!.getAttribute('src')).toBe(firstSrc);
  await act(async () => runDecode());
  expect(ring()?.getAttribute('cx')).toBe('152');
  expect(onScreen()!.getAttribute('src')).not.toBe(firstSrc);
});

it('never writes the next PNG into the layer that is still on screen', async () => {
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
  const layers = () => [...container.querySelectorAll('img')];
  const onScreen = () => layers().find((layer) => layer.style.visibility !== 'hidden')!;
  const offScreen = () => layers().find((layer) => layer.style.visibility === 'hidden')!;
  const ring = () => container.querySelector('[data-pointer] circle');
  Object.defineProperty(offScreen(), 'decode', { configurable: true, value: () => Promise.resolve() });
  fireEvent.load(offScreen());
  await act(async () => {});
  act(() => useScopePointerStore.setState({ pointer: { generation: 1, sample } }));
  expect(ring()?.getAttribute('cx')).toBe('110');
  // The 2× PNG arrives and its decode() resolves; the render that puts it on screen is
  // queued, not committed (no act around it).
  vi.mocked(invoke).mockImplementationOnce(() => new Promise(() => {}));
  let runDecode!: () => void;
  Object.defineProperty(offScreen(), 'decode', {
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
  fireEvent.load(offScreen());
  act(() =>
    useScopePointerStore.setState({
      pointer: { generation: 2, sample: { ...sample, vector: [140, 100], luma: 90 } }
    })
  );
  const zoomedSrc = offScreen().getAttribute('src');
  runDecode();
  // Let the decode's own callback run: it schedules the render, it does not commit it.
  await Promise.resolve();
  await Promise.resolve();
  // A newer PNG arrives before that render commits: it belongs to the layer that is off
  // screen once the render is through, never to the one it is about to put on screen.
  act(() =>
    useEditorStore.setState({
      histogram: { ...histogram, generation: 3 },
      waveform: { ...waveform, vectorscope: '3b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f', generation: 3 },
      scopesGeneration: 3
    })
  );
  expect(onScreen().getAttribute('src')).toBe(zoomedSrc);
  expect(offScreen().getAttribute('src')).toBe('rawtonic-scope://localhost/3b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f');
  expect(ring()?.getAttribute('cx')).toBe('152');
});

it('keeps the ring at the zoom of the plot on screen when a sample of the same generation arrives', async () => {
  // A recount of the same generation (a zoom change) asks for the pointer's sample
  // again; that answer can arrive while the new PNG is still decoding. The plot on
  // screen is still the old one, so the ring keeps its place on it.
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
  const loading = () => [...container.querySelectorAll('img')].find((layer) => layer.style.visibility === 'hidden')!;
  const ring = () => container.querySelector('[data-pointer] circle');
  Object.defineProperty(loading(), 'decode', { configurable: true, value: () => Promise.resolve() });
  fireEvent.load(loading());
  await act(async () => {});
  act(() => useScopePointerStore.setState({ pointer: { generation: 1, sample } }));
  expect(ring()?.getAttribute('cx')).toBe('110');
  vi.mocked(invoke).mockImplementationOnce(() => new Promise(() => {}));
  let runDecode!: () => void;
  Object.defineProperty(loading(), 'decode', {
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
  fireEvent.load(loading());
  act(() =>
    useScopePointerStore.setState({
      pointer: { generation: 1, sample: { ...sample, vector: [140, 100], luma: 90 } }
    })
  );
  // The sample belongs to the frame still on screen, so it moves the ring there, at that
  // frame's own zoom; the new plot's zoom comes with the new plot.
  expect(ring()?.getAttribute('cx')).toBe('140');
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
  const loading = () => [...container.querySelectorAll('img')].find((layer) => layer.style.visibility === 'hidden')!;
  const onScreen = () => [...container.querySelectorAll('img')].find((layer) => layer.style.visibility !== 'hidden');
  const ring = () => container.querySelector('[data-pointer] circle');
  Object.defineProperty(loading(), 'decode', { configurable: true, value: () => Promise.resolve() });
  fireEvent.load(loading());
  await act(async () => {});
  act(() => useScopePointerStore.setState({ pointer: { generation: 1, sample } }));
  expect(ring()?.getAttribute('cx')).toBe('110');
  const firstSrc = onScreen()!.getAttribute('src');
  // An image failure hides the ring until a successful load; the plot the ring was drawn
  // for stays on screen meanwhile.
  vi.mocked(invoke).mockImplementationOnce(() => new Promise(() => {}));
  let resolveDecode!: () => void;
  let rejectDecode!: () => void;
  Object.defineProperty(loading(), 'decode', {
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
  fireEvent.load(loading());
  act(() =>
    useScopePointerStore.setState({
      pointer: { generation: 2, sample: { ...sample, vector: [140, 100], luma: 90 } }
    })
  );
  if (failure === 'decode rejection') {
    await act(async () => rejectDecode());
  } else {
    fireEvent.error(loading());
    expect(ring()).toBeNull();
    await act(async () => resolveDecode());
  }
  expect(ring()).toBeNull();
  expect(onScreen()!.getAttribute('src')).toBe(firstSrc);
  // A later successful load recovers the ring on the fresh decoded frame.
  Object.defineProperty(loading(), 'decode', { configurable: true, value: () => Promise.resolve() });
  fireEvent.load(loading());
  await act(async () => {});
  expect(ring()?.getAttribute('cx')).toBe('152');
  expect(onScreen()!.getAttribute('src')).not.toBe(firstSrc);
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
