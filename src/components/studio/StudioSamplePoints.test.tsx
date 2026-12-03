import '../../i18n';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import StudioSamplePoints, { sampleValues } from './StudioSamplePoints';
import { useEditorStore } from '../../store/useEditorStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useSamplePointsStore } from '../../utils/samplePoints';
import { useScopeReferenceStore } from '../../utils/scopeReference';
import type { ScopeSample } from '../../utils/scopeSamples';
import { Invokes, type AppSettings, type HistogramData, type SelectedImage } from '../ui/AppProperties';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

const skin: ScopeSample = {
  rgb: [214, 160, 128],
  luma: 172.4,
  vector: [114, 104],
  srgb: [214, 160, 128],
  lab: [69.53, 15.62, 22.94]
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command !== Invokes.SampleScopePoints) return null;
    const { points } = args as { points: unknown[] };
    return { generation: 4, samples: points.map(() => skin) };
  });
  useEditorStore.setState({ selectedImage: { path: '/a.raw', isReady: true } as SelectedImage, scopesGeneration: 4 });
  useSettingsStore.setState({
    appSettings: { pointerReadoutUnit: 'rgb255' } as AppSettings,
    handleSettingsChange: vi.fn(async (next: AppSettings) => {
      useSettingsStore.setState({ appSettings: next });
    })
  } as never);
});

afterEach(() => {
  cleanup();
  useEditorStore.setState(useEditorStore.getInitialState());
  useSamplePointsStore.setState(useSamplePointsStore.getInitialState());
  useScopeReferenceStore.setState(useScopeReferenceStore.getInitialState());
});

it('reads RGB, Lab and HSL and the luma of a sample', () => {
  expect(sampleValues(skin, 'rgb', 'rgb255')).toEqual([
    ['R', '214'],
    ['G', '160'],
    ['B', '128']
  ]);
  expect(sampleValues(skin, 'rgb', 'percent')[0]).toEqual(['R', '83.9']);
  expect(sampleValues(skin, 'lab', 'rgb255')).toEqual([
    ['L', '69.5'],
    ['a', '15.6'],
    ['b', '22.9']
  ]);
  expect(sampleValues(skin, 'hsl', 'rgb255')).toEqual([
    ['H', '22°'],
    ['S', '51'],
    ['L', '67']
  ]);
});

it('lists the points with their live values, one request for all of them', async () => {
  useSamplePointsStore.getState().add('/a.raw', 0.25, 0.5);
  useSamplePointsStore.getState().add('/a.raw', 0.75, 0.5);
  await act(async () => {
    render(<StudioSamplePoints />);
  });
  expect(invoke).toHaveBeenCalledWith(Invokes.SampleScopePoints, {
    path: '/a.raw',
    points: [
      [0.25, 0.5],
      [0.75, 0.5]
    ],
    radius: 5
  });
  const rows = document.querySelectorAll('.studio-sample-list li');
  expect(rows).toHaveLength(2);
  expect(rows[0].textContent).toContain('R214');
  expect(rows[0].textContent).toContain('Y68');
  // Lab one click away; the format is kept in the settings.
  await act(async () => {
    fireEvent.click(screen.getByRole('button', { name: 'Lab' }));
  });
  expect(useSettingsStore.getState().appSettings?.samplePointFormat).toBe('lab');
  expect(document.querySelector('.studio-sample-list li')?.textContent).toContain('L69.5');
  // New scopes (an edit) read the points again.
  vi.mocked(invoke).mockClear();
  await act(async () => {
    useEditorStore.setState({ histogram: { red: [], green: [], blue: [], luma: [] } as HistogramData });
  });
  expect(invoke).toHaveBeenCalledTimes(1);
  // Remove one, then clear.
  await act(async () => {
    fireEvent.click(screen.getByRole('button', { name: 'Remove point 1' }));
  });
  expect(document.querySelectorAll('.studio-sample-list li')).toHaveLength(1);
  await act(async () => {
    fireEvent.click(screen.getByRole('button', { name: 'Clear' }));
  });
  expect(document.querySelector('.studio-sample-list')).toBeNull();
});

it('switches the placing tool', async () => {
  await act(async () => {
    render(<StudioSamplePoints />);
  });
  const place = screen.getByRole('button', { name: /Place/ });
  expect(place.getAttribute('aria-pressed')).toBe('false');
  fireEvent.click(place);
  expect(useSamplePointsStore.getState().placing).toBe(true);
  expect(screen.getByText('0 of 20')).toBeTruthy();
});

it('ends placing when the list goes (the scopes hidden)', async () => {
  const view = await act(async () => render(<StudioSamplePoints />));
  act(() => useSamplePointsStore.getState().setPlacing(true));
  view.unmount();
  expect(useSamplePointsStore.getState().placing).toBe(false);
});

it('disables Place while another canvas tool has the photo', async () => {
  useSamplePointsStore.getState().setBlocked(true);
  await act(async () => {
    render(<StudioSamplePoints />);
  });
  const place = screen.getByRole('button', { name: /Place/ }) as HTMLButtonElement;
  expect(place.disabled).toBe(true);
  fireEvent.click(place);
  expect(useSamplePointsStore.getState().placing).toBe(false);
});

it('shows signed difference against a reference point (×) and skin-line distance without one', async () => {
  // Single skin-like edit point without reference -> shows distance from skin line within 45°.
  const warmSkin: ScopeSample = {
    rgb: [216, 172, 128],
    luma: 178,
    // ~131° counter-clockwise from +Cb (8° past the 123° skin line -> toward orange)
    vector: [128 + 25 * Math.cos((131 * Math.PI) / 180), 128 - 25 * Math.sin((131 * Math.PI) / 180)],
    srgb: [216, 172, 128],
    lab: [72, 11, 27]
  };
  const refSkin: ScopeSample = {
    rgb: [200, 155, 130],
    luma: 152.5,
    // 123° exact skin line
    vector: [128 + 25 * Math.cos((123 * Math.PI) / 180), 128 - 25 * Math.sin((123 * Math.PI) / 180)],
    srgb: [200, 155, 130],
    lab: [66, 14, 19]
  };
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command !== Invokes.SampleScopePoints) return null;
    const { points } = args as { points: unknown[] };
    return { generation: 4, samples: points.map(() => warmSkin) };
  });
  useSamplePointsStore.getState().add('/a.raw', 0.4, 0.4);
  await act(async () => {
    render(<StudioSamplePoints />);
  });
  const skinRow = screen.getByTestId('skin-line-diff');
  expect(skinRow.textContent).toContain('Skin');
  expect(skinRow.textContent).toContain('+8° toward orange');
  expect(screen.queryByTestId('sample-diff')).toBeNull();

  // Adding a reference sample point (×) switches to the signed difference readout.
  act(() => {
    useScopeReferenceStore.getState().pinSampleAsReference('/ref.raw', 0.5, 0.5, refSkin);
  });
  expect(screen.queryByTestId('skin-line-diff')).toBeNull();
  expect(document.querySelector('[data-reference-point="true"]')).not.toBeNull();
  const diffRow = screen.getByTestId('sample-diff');
  expect(diffRow.textContent).toContain('1 − ×');
  expect(diffRow.textContent).toContain('+10');
  expect(diffRow.textContent).toContain('+8° toward orange');

  // Clearing the reference point restores the single-point skin-line distance.
  fireEvent.click(screen.getByRole('button', { name: 'Remove reference sample point' }));
  expect(screen.queryByTestId('sample-diff')).toBeNull();
  expect(screen.getByTestId('skin-line-diff')).toBeTruthy();

  // A second edit point hides the single-point skin-line distance.
  await act(async () => {
    useSamplePointsStore.getState().add('/a.raw', 0.6, 0.6);
  });
  expect(screen.queryByTestId('skin-line-diff')).toBeNull();
});

it('offers reference-point placement while viewing the pinned reference photo and pins any sample as ×', async () => {
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command === Invokes.SetScopeReference) return { path: '/a.raw', revision: 1, ready: true };
    if (command === Invokes.SampleScopePoints) {
      const { points } = args as { points: unknown[] };
      return { generation: 4, samples: points.map(() => skin) };
    }
    return skin;
  });
  useScopeReferenceStore.getState().pin('/a.raw');
  useSamplePointsStore.getState().add('/a.raw', 0.5, 0.5);
  await act(async () => {
    render(<StudioSamplePoints />);
  });
  const placeRef = screen.getByRole('button', { name: /Reference/ });
  fireEvent.click(placeRef);
  expect(useScopeReferenceStore.getState().placingReference).toBe(true);
  // Pin button on point 1 pins it as reference sample ×.
  fireEvent.click(screen.getByRole('button', { name: 'Use point 1 as reference sample' }));
  expect(useScopeReferenceStore.getState().referencePoint?.onReference).toBe(true);
});

it('resamples × when returning to the reference photo after a Soft Proof change, but never on another photo drag or Before view', async () => {
  const fullResSample: ScopeSample = { ...skin, luma: 180 };
  const proxySample: ScopeSample = { ...skin, luma: 175 };
  let refSampleResponse = proxySample;
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command === Invokes.SampleScopeReferencePoint) return refSampleResponse;
    if (command === Invokes.SampleScopePoints) {
      const { points } = args as { points: unknown[] };
      return { generation: useEditorStore.getState().scopesGeneration, samples: points.map(() => fullResSample) };
    }
    return null;
  });
  useScopeReferenceStore.setState({
    path: '/a.raw',
    name: 'a.raw',
    revision: 2,
    ready: true,
    referencePoint: { path: '/a.raw', x: 0.5, y: 0.5, onReference: true, sample: proxySample }
  });
  // Currently viewing another photo B.
  useEditorStore.setState({ selectedImage: { path: '/b.raw', isReady: true } as SelectedImage, scopesGeneration: 5 });
  await act(async () => {
    render(<StudioSamplePoints />);
  });
  vi.mocked(invoke).mockClear();

  // Dragging sliders on B advances scopesGeneration -> must NOT resample ×.
  await act(async () => {
    useEditorStore.setState({ scopesGeneration: 6 });
  });
  expect(invoke).not.toHaveBeenCalledWith(Invokes.SampleScopeReferencePoint, expect.anything());

  // Toggling Soft Proof gamut warning on B resamples ×.
  await act(async () => {
    useEditorStore.setState({ softProof: true, softProofWarning: true });
  });
  expect(invoke).toHaveBeenCalledWith(Invokes.SampleScopeReferencePoint, {
    path: '/a.raw',
    point: [0.5, 0.5],
    radius: 5
  });
  vi.mocked(invoke).mockClear();

  // Returning to reference photo A in Before view does NOT resample × from Before pixels.
  await act(async () => {
    useEditorStore.setState({
      selectedImage: { path: '/a.raw', isReady: true } as SelectedImage,
      showOriginal: true,
      scopesGeneration: 7
    });
  });
  expect(invoke).not.toHaveBeenCalledWith(Invokes.SampleScopeReferencePoint, expect.anything());

  // Leaving Before view (A's full-size Develop frame arrives) resamples × to full-res parity.
  refSampleResponse = fullResSample;
  await act(async () => {
    useEditorStore.setState({ showOriginal: false, scopesGeneration: 8 });
  });
  expect(invoke).toHaveBeenCalledWith(Invokes.SampleScopeReferencePoint, {
    path: '/a.raw',
    point: [0.5, 0.5],
    radius: 5
  });
  expect(useScopeReferenceStore.getState().referencePoint?.sample?.luma).toBe(180);
  vi.mocked(invoke).mockClear();

  // Holding a slider label to preview its default (previewOverride) must NOT resample ×.
  await act(async () => {
    useEditorStore.setState({ previewOverride: {} as never, scopesGeneration: 9 });
  });
  expect(invoke).not.toHaveBeenCalledWith(Invokes.SampleScopeReferencePoint, expect.anything());
});
