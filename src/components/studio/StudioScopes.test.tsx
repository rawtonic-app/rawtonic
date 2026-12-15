import '../../i18n';
import { afterEach, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import StudioScopes, {
  RIM_LIT_SHARE,
  rimSegments,
  scopeImage,
  scopeMode,
  skinRangePath,
  waveformY
} from './StudioScopes';
import { useEditorStore } from '../../store/useEditorStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useUIStore } from '../../store/useUIStore';
import { useScopePointerStore, vectorscopeView } from '../../utils/scopeSamples';
import { useScopeReferenceStore } from '../../utils/scopeReference';
import { Invokes, Panel, type AppSettings, type SelectedImage, type WaveformData } from '../ui/AppProperties';

const invoke = vi.hoisted(() => vi.fn<(...args: unknown[]) => Promise<unknown>>(() => Promise.resolve(null)));
vi.mock('@tauri-apps/api/core', () => ({
  convertFileSrc: (id: string, scheme: string) => `${scheme}://localhost/${id}`,
  invoke
}));

afterEach(() => {
  cleanup();
  useEditorStore.setState({
    waveform: null,
    activeWaveformChannel: 'luma',
    selectedImage: null,
    showOriginal: false,
    scopesGeneration: null
  });
  useScopePointerStore.setState({ pointer: null });
  useScopeReferenceStore.setState(useScopeReferenceStore.getInitialState());
  useSettingsStore.setState({ appSettings: null });
  invoke.mockClear();
});

const data: WaveformData = {
  width: 256,
  height: 256,
  luma: '0b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f',
  rgb: '',
  parade: '',
  vectorscope: '',
  vectorscopeTargets: [
    { name: 'R', percent: 100, x: 104.9, y: 28 },
    { name: 'R', percent: 75, x: 110.8, y: 53 }
  ],
  skinLineDegrees: 125.5
};

it('graticule lines sit on the codes they name: 100 % on code 255, 0 % on code 0', () => {
  // Row r holds code 255 - r; its centre is r + 0.5.
  expect(waveformY(100)).toBe(0.5);
  expect(waveformY(0)).toBe(255.5);
  expect(waveformY(50)).toBe(128);
});

it('shows a computed scope by its URL and nothing for a mode that was not computed', () => {
  // The image itself never comes through the event: only its id (scope_images.rs).
  expect(scopeImage(data, 'luma')).toBe('rawtonic-scope://localhost/0b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f');
  // Not an id (e.g. an image inline as before): never put into a URL.
  expect(scopeImage({ ...data, luma: 'iVBORw0KGgo=' }, 'luma')).toBeNull();
  expect(scopeImage({ ...data, luma: '../17' }, 'luma')).toBeNull();
  expect(scopeImage(data, 'rgb')).toBeNull();
  expect(scopeImage(null, 'luma')).toBeNull();
  // An image of another size is never drawn.
  expect(scopeImage({ ...data, width: 128 }, 'luma')).toBeNull();
  expect(scopeMode('parade')).toBe('parade');
  expect(scopeMode('bogus')).toBe('luma');
});

it("switches modes and draws the backend's vectorscope targets and skin line", () => {
  useEditorStore.setState({ waveform: data });
  const { container } = render(<StudioScopes />);
  expect(screen.getByRole('img', { name: 'Luma waveform of the shown photo' })).toBeTruthy();
  // The plot has two layers; the PNG goes into the one that is not on screen yet.
  const plotLayers = () => [...container.querySelectorAll('.studio-scope-plot > img')];
  expect(plotLayers().length).toBe(2);
  expect(plotLayers().map((layer) => layer.getAttribute('src'))).toContain(
    'rawtonic-scope://localhost/0b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f'
  );
  expect(container.querySelectorAll('[data-percent]').length).toBe(5);
  fireEvent.click(screen.getByRole('button', { name: 'Vector' }));
  expect(useEditorStore.getState().activeWaveformChannel).toBe('vectorscope');
  // Not computed yet: the plot says so instead of showing a stale mode.
  expect(screen.getByRole('img', { name: 'Scopes available after opening a photo' })).toBeTruthy();
  expect(plotLayers().length).toBe(0);
  const red = container.querySelector('[data-target="R100"]')!;
  expect(Number(red.getAttribute('x')) + Number(red.getAttribute('width')) / 2).toBeCloseTo(104.9);
  expect(container.querySelector('[data-target="R75"]')).not.toBeNull();
  const skin = container.querySelector('.studio-scope-skin')!;
  const angle = Math.atan2(128 - Number(skin.getAttribute('y2')), Number(skin.getAttribute('x2')) - 128);
  expect((angle * 180) / Math.PI).toBeCloseTo(125.5);
});

const vector: WaveformData = {
  ...data,
  luma: '',
  vectorscope: '1b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f',
  skinLineDegrees: 123,
  skinRange: { fromDegrees: 121, toDegrees: 133, radius: 42 },
  vectorscopeZoom: 1,
  rimClipping: Array.from({ length: 72 }, (_, bin) => (bin === 20 ? 0.003 : bin === 40 ? 5e-5 : 0))
};

it('lights the rim in the hues that clip, from one pixel in 10 000 on', () => {
  const segments = rimSegments(vector.rimClipping);
  // Bin 20 (100°–105°, where red lies) lights; bin 40 is below the share.
  expect(segments.map((s) => s.bin)).toEqual([20]);
  expect(segments[0].strength).toBeGreaterThan(0.4);
  expect(segments[0].strength).toBeLessThan(1);
  expect(rimSegments([RIM_LIT_SHARE])[0].strength).toBeCloseTo(0.4);
  expect(rimSegments([0.5])[0].strength).toBe(1);
  expect(rimSegments(undefined)).toEqual([]);
});

it('draws the skin range between its angles out to the radius of skin at full luma', () => {
  const d = skinRangePath({ fromDegrees: 121, toDegrees: 133, radius: 42 }, 1);
  const numbers = d.match(/-?\d+(\.\d+)?/g)!.map(Number);
  // M centre, L first edge, A radius radius 0 0 0 second edge.
  const [, , x1, y1, r] = numbers;
  expect(Math.hypot(x1 - 128, y1 - 128)).toBeCloseTo(42);
  expect((Math.atan2(128 - y1, x1 - 128) * 180) / Math.PI).toBeCloseTo(121);
  expect(r).toBe(42);
  // At 2× twice as far, never beyond the shown circle.
  expect(skinRangePath({ fromDegrees: 121, toDegrees: 133, radius: 42 }, 2)).toContain('A84 84');
  expect(skinRangePath({ fromDegrees: 121, toDegrees: 133, radius: 90 }, 2)).toContain('A127 127');
});

it('puts the ring where the pointer colour lies, and an edge arrow beyond the zoomed view', () => {
  expect(vectorscopeView([140, 100], 1)).toMatchObject({ x: 140, y: 100, inside: true });
  expect(vectorscopeView([140, 100], 2)).toMatchObject({ x: 152, y: 72, inside: true });
  const beyond = vectorscopeView([200, 128], 2);
  expect(beyond.inside).toBe(false);
  expect(beyond.y).toBeCloseTo(128);
  expect(beyond.x).toBeGreaterThan(230);
  expect(beyond.x).toBeLessThan(255);

  useEditorStore.setState({
    waveform: { ...vector, generation: 1 },
    activeWaveformChannel: 'vectorscope',
    scopesGeneration: 1
  });
  const { container } = render(<StudioScopes />);
  // The plot's two layers: the PNG goes into the one that is not on screen.
  const loading = () => [...container.querySelectorAll('img')].find((layer) => layer.style.visibility === 'hidden')!;
  fireEvent.load(loading());
  expect(container.querySelector('[data-pointer]')).toBeNull();
  act(() =>
    useScopePointerStore.setState({
      pointer: {
        generation: 1,
        sample: { rgb: [200, 150, 120], luma: 160, vector: [110, 100], srgb: [200, 150, 120], lab: [65, 12, 18] }
      }
    })
  );
  const ring = container.querySelector('[data-pointer="inside"] circle')!;
  expect([Number(ring.getAttribute('cx')), Number(ring.getAttribute('cy'))]).toEqual([110, 100]);
  // A colour beyond the 2× view: an arrow at the rim.
  act(() =>
    useEditorStore.setState({
      waveform: { ...vector, vectorscope: '2b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f', vectorscopeZoom: 2, generation: 1 }
    })
  );
  fireEvent.load(loading());
  act(() =>
    useScopePointerStore.setState({
      pointer: {
        generation: 1,
        sample: { rgb: [255, 0, 0], luma: 54, vector: [104, 28], srgb: [255, 0, 0], lab: [54.3, 80.8, 69.9] }
      }
    })
  );
  expect(container.querySelector('[data-pointer="edge"]')).not.toBeNull();
  // The rim gauge and, at 2×, only the targets inside the view.
  expect(container.querySelectorAll('[data-rim-bin]').length).toBe(1);
  expect(container.querySelector('[data-target="R100"]')).toBeNull();
});

it.each(['luma', 'rgb', 'parade'] as const)('shows the %s waveform PNG on the layer that is on screen', (mode) => {
  const ids = {
    luma: '0b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f',
    rgb: '1b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f',
    parade: '2b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f'
  };
  useEditorStore.setState({
    waveform: { ...data, ...ids, generation: 1 },
    activeWaveformChannel: mode,
    scopesGeneration: 1
  });
  const { container } = render(<StudioScopes />);
  const layers = () => [...container.querySelectorAll<HTMLImageElement>('.studio-scope-plot > img')];
  const onScreen = () => layers().find((layer) => layer.style.visibility !== 'hidden');
  const offScreen = () => layers().find((layer) => layer.style.visibility === 'hidden')!;
  // The PNG goes into the layer that is not on screen …
  expect(offScreen().getAttribute('src')).toBe(`rawtonic-scope://localhost/${ids[mode]}`);
  expect(onScreen()?.getAttribute('src') ?? null).toBeNull();
  // … and the decoded PNG is what the plot shows, in every mode, not only the vectorscope.
  fireEvent.load(offScreen());
  expect(onScreen()!.getAttribute('src')).toBe(`rawtonic-scope://localhost/${ids[mode]}`);
});

it.each(['luma', 'rgb', 'parade', 'vectorscope'] as const)(
  'shows the %s plot when its first PNG arrives after mount',
  (mode) => {
    useEditorStore.setState({ waveform: null, activeWaveformChannel: mode });
    const { container } = render(<StudioScopes />);
    const layers = () => [...container.querySelectorAll<HTMLImageElement>('.studio-scope-plot > img')];
    expect(layers()).toHaveLength(0);

    act(() => useEditorStore.setState({ waveform: { ...data, [mode]: data.luma } }));
    const loading = layers().find((layer) => layer.hasAttribute('src'))!;
    expect(loading.getAttribute('src')).toBe(scopeImage({ ...data, [mode]: data.luma }, mode));
    expect(loading.style.visibility).toBe('hidden');

    fireEvent.load(loading);
    expect(loading.style.visibility).toBe('visible');
  }
);

it.each(['luma', 'rgb', 'parade'] as const)('shows the %s waveform PNG on the layer that is on screen', (mode) => {
  const ids = {
    luma: '0b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f',
    rgb: '1b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f',
    parade: '2b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f'
  };
  useEditorStore.setState({
    waveform: { ...data, ...ids, generation: 1 },
    activeWaveformChannel: mode,
    scopesGeneration: 1
  });
  const { container } = render(<StudioScopes />);
  const layers = () => [...container.querySelectorAll<HTMLImageElement>('.studio-scope-plot > img')];
  const onScreen = () => layers().find((layer) => layer.style.visibility !== 'hidden');
  const offScreen = () => layers().find((layer) => layer.style.visibility === 'hidden')!;
  // The PNG goes into the layer that is not on screen …
  expect(offScreen().getAttribute('src')).toBe(`rawtonic-scope://localhost/${ids[mode]}`);
  expect(onScreen()?.getAttribute('src') ?? null).toBeNull();
  // … and the decoded PNG is what the plot shows, in every mode, not only the vectorscope.
  fireEvent.load(offScreen());
  expect(onScreen()!.getAttribute('src')).toBe(`rawtonic-scope://localhost/${ids[mode]}`);
});

it('switches the skin range and the 2× zoom, kept in the settings', async () => {
  useSettingsStore.setState({ appSettings: { lastRootPath: null } as AppSettings });
  useEditorStore.setState({ waveform: vector, activeWaveformChannel: 'vectorscope' });
  const { container } = render(<StudioScopes />);
  expect(container.querySelector('.studio-scope-skin-range')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Skin' }));
  expect(useSettingsStore.getState().appSettings?.vectorscopeSkinRange).toBe(true);
  expect(container.querySelector('.studio-scope-skin-range')).not.toBeNull();
  const zoom = screen.getByRole('button', { name: 'Vectorscope at twice the scale' });
  expect(zoom.getAttribute('aria-pressed')).toBe('false');
  fireEvent.click(zoom);
  expect(useSettingsStore.getState().appSettings?.vectorscopeZoom).toBe(2);
  // A double-click on the vectorscope goes back to 1×.
  fireEvent.doubleClick(container.querySelector('.studio-scope-plot')!);
  expect(useSettingsStore.getState().appSettings?.vectorscopeZoom).toBe(1);
});

it('keeps Space and Enter on a mode button away from the global shortcuts', () => {
  // useKeyboardShortcuts listens on window: Space there zooms the photo and
  // prevents the button's own activation.
  const reached: string[] = [];
  const shortcuts = (event: KeyboardEvent) => reached.push(event.key);
  window.addEventListener('keydown', shortcuts);
  try {
    render(<StudioScopes />);
    const vector = screen.getByRole('button', { name: 'Vector' });
    for (const key of [' ', 'Enter', 'j']) {
      expect(fireEvent.keyDown(vector, { key })).toBe(true);
    }
    expect(reached).toEqual(['j']);
  } finally {
    window.removeEventListener('keydown', shortcuts);
  }
});

it('pins and clears the scope reference photo and draws the reference sample marker (×)', async () => {
  invoke.mockResolvedValue({ path: '/shoot/hero.arw', revision: 1, ready: true });
  useEditorStore.setState({
    waveform: vector,
    activeWaveformChannel: 'vectorscope',
    selectedImage: { path: '/shoot/hero.arw', isReady: true } as SelectedImage
  });
  const { container } = render(<StudioScopes />);
  const useThis = screen.getByRole('button', { name: 'Use this photo' });
  fireEvent.click(useThis);
  await vi.waitFor(() => expect(useScopeReferenceStore.getState().ready).toBe(true));
  expect(invoke).toHaveBeenCalledWith(
    Invokes.SetScopeReference,
    expect.objectContaining({ path: '/shoot/hero.arw', useShownFrame: true })
  );
  expect(screen.getByText('Reference: hero.arw')).toBeTruthy();

  // Reference sample point draws as × inside 1× and an edge arrow beyond 2×.
  act(() => {
    useScopeReferenceStore.getState().pinSampleAsReference('/shoot/hero.arw', 0.5, 0.5, {
      rgb: [255, 0, 0],
      srgb: [255, 0, 0],
      luma: 54,
      vector: [104, 28],
      lab: [54.3, 80.8, 69.9]
    });
  });
  expect(container.querySelector('[data-reference-sample="inside"]')).not.toBeNull();
  act(() => useEditorStore.setState({ waveform: { ...vector, vectorscopeZoom: 2 } }));
  expect(container.querySelector('[data-reference-sample="edge"]')).not.toBeNull();

  // Clear removes the pinned reference.
  fireEvent.click(screen.getByRole('button', { name: 'Clear reference' }));
  expect(useScopeReferenceStore.getState().path).toBeNull();
  expect(screen.getByRole('button', { name: 'Use this photo' })).toBeTruthy();

  // While Crop is active, pinning must not reuse the uncropped Crop preview frame.
  invoke.mockClear();
  act(() => useUIStore.setState({ activePanel: Panel.Crop }));
  fireEvent.click(screen.getByRole('button', { name: 'Use this photo' }));
  expect(invoke).toHaveBeenCalledWith(
    Invokes.SetScopeReference,
    expect.objectContaining({ path: '/shoot/hero.arw', useShownFrame: false })
  );
  act(() => useUIStore.setState(useUIStore.getInitialState()));
});
