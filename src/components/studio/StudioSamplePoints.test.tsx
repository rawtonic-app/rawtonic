import '../../i18n';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import StudioSamplePoints, { sampleValues } from './StudioSamplePoints';
import { useEditorStore } from '../../store/useEditorStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useSamplePointsStore } from '../../utils/samplePoints';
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
