import '../../../i18n';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

const { invoke, listeners } = vi.hoisted(() => ({
  invoke: vi.fn(),
  listeners: new Map<string, (event: { payload: unknown }) => void>()
}));
vi.mock('@tauri-apps/api/core', () => ({ invoke }));
const { toastWarn, toastInfo, toastError } = vi.hoisted(() => ({
  toastWarn: vi.fn(),
  toastInfo: vi.fn(),
  toastError: vi.fn()
}));
vi.mock('../../../activity/notify', () => ({
  notify: Object.assign(vi.fn(), { warn: toastWarn, info: toastInfo, error: toastError })
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: (name: string, handler: (event: { payload: unknown }) => void) => {
    listeners.set(name, handler);
    return Promise.resolve(() => listeners.delete(name));
  }
}));

import SpotOverlay, { pathToBox } from './SpotOverlay';
import { useEditorStore } from '../../../store/useEditorStore';
import { INITIAL_ADJUSTMENTS } from '../../../utils/adjustments';
import { useSettingsStore } from '../../../store/useSettingsStore';
import { useUIStore } from '../../../store/useUIStore';
import { resetTurnedDownForPhoto } from '../../../utils/spotSource';

beforeAll(() => {
  Element.prototype.setPointerCapture = () => {};
  Element.prototype.hasPointerCapture = () => false;
  Element.prototype.releasePointerCapture = () => {};
});

beforeEach(() => {
  useEditorStore.setState({
    selectedImage: { path: '/s/a.NEF', isReady: true, isRaw: true } as never,
    adjustments: structuredClone(INITIAL_ADJUSTMENTS),
    isSpotToolActive: true,
    activeSpotId: null,
    spotSettings: { mode: 'heal', size: 20, feather: 50, opacity: 100 },
    spotVisualize: { on: false, sensitivity: 50 }
  });
  invoke.mockReset();
  resetTurnedDownForPhoto('/s/a.NEF');
});
afterEach(cleanup);

// The box shows mask pixels 100…500 × 50…350 at half size (crop at 100, 50).
const overlay = () => {
  render(
    <SpotOverlay rect={{ left: 0, top: 0, width: 200, height: 150 }} cropX={100} cropY={50} scale={0.5} zoom={1} />
  );
  const el = screen.getByTestId('spot-overlay');
  el.getBoundingClientRect = () => ({ left: 0, top: 0, width: 200, height: 150 }) as DOMRect;
  return el;
};

describe('Find Dust preview', () => {
  it('draws the found spots dashed where the photo shows them, until Apply or Cancel', () => {
    useEditorStore.setState({
      dustPreview: {
        spots: [
          { x: 200, y: 100, radius: 20 },
          { x: 300, y: 200, radius: 10 }
        ],
        facesChecked: true,
        busy: false
      }
    });
    overlay();
    const shown = screen.getAllByTestId('dust-preview');
    expect(shown).toHaveLength(2);
    const ring = shown[0].querySelectorAll('circle')[1];
    // Mask (200, 100) at half size from the crop at (100, 50).
    expect([ring.getAttribute('cx'), ring.getAttribute('cy'), ring.getAttribute('r')]).toEqual(['50', '25', '10']);
    expect(ring.getAttribute('stroke-dasharray')).toBeTruthy();
    act(() => useEditorStore.setState({ dustPreview: null }));
    expect(screen.queryAllByTestId('dust-preview')).toHaveLength(0);
  });
});

// Spots imported from a Lightroom catalog have no id and no place until
// their photo is open and they are placed in it.
describe('Lightroom spots not yet placed', () => {
  const unplaced = (x: number) => ({
    mode: 'heal',
    opacity: 100,
    feather: 0,
    visible: true,
    lrNormalized: { x, y: 0.5, radius: 0.01, sourceX: x, sourceY: 0.6, points: [] }
  });
  const spot = { id: 's1', mode: 'clone' as const, x: 200, y: 150, radius: 20, sourceX: 260, sourceY: 150 };
  const placed = { ...spot, feather: 50, opacity: 100, visible: true };
  const openPhoto = (path: string, spots: unknown[], extra: object = {}) =>
    act(() =>
      useEditorStore.setState({
        selectedImage: { path, isReady: true, isRaw: true, width: 1000, height: 800 } as never,
        adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), ...extra, spots: spots as never },
        activeSpotId: null
      })
    );
  const drawn = () => [...document.querySelectorAll('[data-spot]')].map((g) => g.getAttribute('data-spot'));
  const spots = () => useEditorStore.getState().adjustments.spots;

  it.each([
    ['one', [unplaced(0.2)], []],
    ['several', [unplaced(0.2), unplaced(0.4), unplaced(0.7)], []],
    ['mixed with placed ones', [unplaced(0.2), placed, unplaced(0.7)], ['s1']]
  ])('switches with the tool open to a photo with unplaced spots: %s', async (_name, list, ids) => {
    const errors = vi.spyOn(console, 'error');
    try {
      openPhoto('/s/a.NEF', [placed]);
      const el = overlay();
      openPhoto('/s/b.NEF', list);
      expect(drawn()).toEqual(ids);
      // Nothing to take: a press where none is drawn moves nothing.
      fireEvent.pointerMove(el, { clientX: 150, clientY: 100 });
      expect(spots()).toEqual(list);
      // Duplicate or missing React keys are reported here.
      expect(errors).not.toHaveBeenCalled();
    } finally {
      errors.mockRestore();
    }
  });

  it('switches to unplaced spots under a warp that needs the backend for handles', async () => {
    invoke.mockImplementation((_command: string, args: { params: unknown[] }) => Promise.resolve(args.params));
    overlay();
    await act(async () => {
      openPhoto('/s/b.NEF', [unplaced(0.2), placed], { transformVertical: 10 });
    });
    expect(drawn()).toEqual(['s1']);
    expect(invoke).toHaveBeenCalledWith('warp_drawn_shape', expect.objectContaining({ params: [placed] }));
  });

  it('shows them as soon as they are placed', () => {
    openPhoto('/s/b.NEF', [unplaced(0.2), unplaced(0.4)]);
    overlay();
    expect(drawn()).toEqual([]);
    act(() =>
      useEditorStore.setState((s) => ({
        adjustments: { ...s.adjustments, spots: [placed, { ...placed, id: 's2', x: 300 }] }
      }))
    );
    expect(drawn()).toEqual(['s1', 's2']);
  });

  it('keeps them in the recipe while another spot is resized, moved and deleted', () => {
    const list = [unplaced(0.2), placed, unplaced(0.7)];
    openPhoto('/s/b.NEF', list);
    act(() => useEditorStore.setState({ activeSpotId: 's1' }));
    const el = overlay();
    fireEvent.keyDown(window, { key: ']' });
    expect(spots()[1].radius).toBeCloseTo(23);
    fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
    fireEvent.pointerMove(el, { clientX: 50, clientY: 60, pointerId: 1 });
    fireEvent.pointerUp(el, { clientX: 50, clientY: 60, pointerId: 1 });
    expect(spots()[1].y).toBe(170);
    expect([spots()[0], spots()[2]]).toEqual([list[0], list[2]]);
    fireEvent.keyDown(window, { key: 'Delete' });
    expect(spots()).toEqual([list[0], list[2]]);
  });

  it('keeps them in the recipe when an Alt-drag deletes what its box reaches', () => {
    openPhoto('/s/b.NEF', [unplaced(0.2), placed]);
    const el = overlay();
    fireEvent.pointerDown(el, { button: 0, altKey: true, clientX: 0, clientY: 0, pointerId: 1 });
    fireEvent.pointerMove(el, { clientX: 200, clientY: 150, pointerId: 1 });
    fireEvent.pointerUp(el, { clientX: 200, clientY: 150, pointerId: 1 });
    expect(spots()).toEqual([unplaced(0.2)]);
  });
});

describe('spot removal overlay', () => {
  it("places nothing on macOS's Ctrl+click, which opens the settings like a right-click", async () => {
    useSettingsStore.setState({ osPlatform: 'macos' });
    try {
      const el = overlay();
      await act(async () => {
        fireEvent.pointerDown(el, { button: 0, ctrlKey: true, clientX: 50, clientY: 50, pointerId: 1 });
        fireEvent.pointerUp(el, { button: 0, ctrlKey: true, clientX: 50, clientY: 50, pointerId: 1 });
      });
      expect(invoke).not.toHaveBeenCalled();
      expect(useEditorStore.getState().adjustments.spots ?? []).toHaveLength(0);
    } finally {
      useSettingsStore.setState({ osPlatform: '' });
    }
  });

  it("places a spot with the backend's automatic source", async () => {
    invoke.mockResolvedValue({ source: [260, 150], fill: false });
    const el = overlay();
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 50, clientY: 50, pointerId: 1 });
    });
    expect(invoke).toHaveBeenCalledWith(
      'find_spot_source',
      expect.objectContaining({ x: 200, y: 150, radius: 20, points: null, fillAcrossEdges: true })
    );
    const { adjustments, activeSpotId } = useEditorStore.getState();
    expect(adjustments.spots).toHaveLength(1);
    expect(adjustments.spots[0]).toMatchObject({
      mode: 'heal',
      x: 200,
      y: 150,
      radius: 20,
      sourceX: 260,
      sourceY: 150,
      feather: 50,
      opacity: 100,
      visible: true
    });
    expect(activeSpotId).toBe(adjustments.spots[0].id);
  });

  it("moves the selected spot's source on release and deletes the spot with Delete", async () => {
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        spots: [
          {
            id: 's1',
            mode: 'clone',
            x: 200,
            y: 150,
            radius: 20,
            sourceX: 260,
            sourceY: 150,
            feather: 50,
            opacity: 100,
            visible: true
          }
        ]
      },
      activeSpotId: 's1'
    });
    const el = overlay();
    // Press inside the source circle (box 80, 50) and drag 10 box px down.
    fireEvent.pointerDown(el, { button: 0, clientX: 80, clientY: 50, pointerId: 1 });
    fireEvent.pointerMove(el, { clientX: 80, clientY: 60, pointerId: 1 });
    // Not committed while dragging.
    expect(useEditorStore.getState().adjustments.spots[0].sourceY).toBe(150);
    fireEvent.pointerUp(el, { clientX: 80, clientY: 60, pointerId: 1 });
    expect(useEditorStore.getState().adjustments.spots[0]).toMatchObject({ sourceX: 260, sourceY: 170 });
    expect(invoke).not.toHaveBeenCalled();
    // The rim resizes.
    // The rim's top (mask 200, 130) is at box (50, 40); 5 box px up = 10 px.
    fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 40, pointerId: 1 });
    fireEvent.pointerMove(el, { clientX: 50, clientY: 35, pointerId: 1 });
    fireEvent.pointerUp(el, { clientX: 50, clientY: 35, pointerId: 1 });
    expect(useEditorStore.getState().adjustments.spots[0].radius).toBeCloseTo(30);
    fireEvent.keyDown(window, { key: 'Delete' });
    expect(useEditorStore.getState().adjustments.spots).toHaveLength(0);
    expect(useEditorStore.getState().activeSpotId).toBeNull();
  });

  it('paints a heal stroke when dragged, with one automatic source offset', async () => {
    invoke.mockResolvedValue({ source: [200, 210], fill: false });
    const el = overlay();
    // Box (50, 50) → (90, 50): mask (200, 150) → (280, 150), a point every 4 px.
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      for (let x = 52; x <= 90; x += 2) fireEvent.pointerMove(el, { clientX: x, clientY: 50, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 90, clientY: 50, pointerId: 1 });
    });
    const call = invoke.mock.calls.find(([name]) => name === 'find_spot_source')!;
    const points = (call[1] as { points: { x: number; y: number }[] }).points;
    expect(points[0]).toEqual({ x: 200, y: 150 });
    expect(points.at(-1)).toEqual({ x: 280, y: 150 });
    const [spot] = useEditorStore.getState().adjustments.spots;
    expect(spot).toMatchObject({ x: 200, y: 150, radius: 20, sourceX: 200, sourceY: 210 });
    expect(spot.points).toEqual(points);
  });

  it("fills a heal stroke that crosses strong edges with Remove, marked as the heal tool's fill", async () => {
    const patchData = { color: 'c', mask: 'm', offsetX: 0, offsetY: 0, width: 4, height: 4, isSrgbEncoded: true };
    let finishFill: (json: string) => void = () => {};
    let asked = 0;
    // The stroke crosses edges; the circle placed next does not.
    invoke.mockImplementation((command: string) =>
      command === 'find_spot_source'
        ? Promise.resolve(asked++ ? { source: [460, 250], fill: false } : { source: null, fill: true })
        : new Promise((resolve) => {
            finishFill = resolve;
          })
    );
    useEditorStore.setState({ spotSettings: { mode: 'heal', size: 20, feather: 50, opacity: 60 } });
    const el = overlay();
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      for (let x = 52; x <= 90; x += 2) fireEvent.pointerMove(el, { clientX: x, clientY: 50, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 90, clientY: 50, pointerId: 1 });
    });
    const fill = invoke.mock.calls.find(([name]) => name === 'invoke_generative_replace_with_mask_def')!;
    const definition = (fill[1] as { patchDefinition: { name: string; fromHeal?: boolean } }).patchDefinition;
    expect(definition).toMatchObject({ name: 'Remove', fromHeal: true });
    // The stroke shows as pending while it fills, and the brush paints on.
    expect(document.querySelectorAll('.spot-pending').length).toBeGreaterThan(0);
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 150, clientY: 100, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 150, clientY: 100, pointerId: 1 });
    });
    expect(invoke.mock.calls.filter(([name]) => name === 'find_spot_source')).toHaveLength(2);
    await act(async () => finishFill(JSON.stringify(patchData)));
    const [patch] = useEditorStore.getState().adjustments.aiPatches;
    expect(patch).toMatchObject({ name: 'Remove', fromHeal: true, patchData });
    expect(patch.subMasks[0].parameters.lines?.[0].points.at(-1)).toEqual({ x: 280, y: 150 });
    // The fill keeps the heal's opacity and feather.
    expect(patch.subMasks[0].opacity).toBe(60);
    expect(patch.subMasks[0].parameters.lines?.[0]).toMatchObject({ feather: 0.5 });
    // The circle placed meanwhile is a heal spot.
    expect(useEditorStore.getState().adjustments.spots).toMatchObject([{ mode: 'heal', x: 400, y: 250 }]);
  });

  it("gives a heal fill at least Remove's soft edge, and asks for none at opacity 0", async () => {
    invoke.mockImplementation((command: string) =>
      command === 'find_spot_source' ? Promise.resolve({ source: null, fill: true }) : new Promise(() => {})
    );
    useEditorStore.setState({ spotSettings: { mode: 'heal', size: 20, feather: 0, opacity: 100 } });
    const el = overlay();
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 50, clientY: 50, pointerId: 1 });
    });
    const fill = invoke.mock.calls.find(([name]) => name === 'invoke_generative_replace_with_mask_def')!;
    const definition = (
      fill[1] as { patchDefinition: { subMasks: { parameters: { lines: { feather: number }[] } }[] } }
    ).patchDefinition;
    expect(definition.subMasks[0].parameters.lines[0].feather).toBe(0.2);
    act(() => useEditorStore.setState({ spotSettings: { mode: 'heal', size: 20, feather: 0, opacity: 0 } }));
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 150, clientY: 100, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 150, clientY: 100, pointerId: 1 });
    });
    const asks = invoke.mock.calls.filter(([name]) => name === 'find_spot_source');
    expect((asks[1][1] as { fillAcrossEdges: boolean }).fillAcrossEdges).toBe(false);
  });

  it('asks for no fill when Fill across edges is off or the tool is Clone', async () => {
    invoke.mockResolvedValue({ source: [260, 150], fill: false });
    useEditorStore.setState({
      spotSettings: { mode: 'heal', size: 20, feather: 50, opacity: 100, fillAcrossEdges: false }
    });
    const el = overlay();
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 50, clientY: 50, pointerId: 1 });
    });
    act(() => useEditorStore.setState({ spotSettings: { mode: 'clone', size: 20, feather: 50, opacity: 100 } }));
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 150, clientY: 100, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 150, clientY: 100, pointerId: 1 });
    });
    const asks = invoke.mock.calls.filter(([name]) => name === 'find_spot_source');
    expect(asks.map(([, args]) => (args as { fillAcrossEdges: boolean }).fillAcrossEdges)).toEqual([false, false]);
    expect(useEditorStore.getState().adjustments.spots.map((s) => s.mode)).toEqual(['heal', 'clone']);
  });

  it('moves a stroke with its source and hit-tests along its path', () => {
    const points = [
      { x: 200, y: 150 },
      { x: 300, y: 150 }
    ];
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        spots: [
          {
            id: 's1',
            mode: 'heal',
            x: 200,
            y: 150,
            radius: 10,
            sourceX: 200,
            sourceY: 200,
            feather: 0,
            opacity: 100,
            visible: true,
            points
          }
        ]
      },
      activeSpotId: null
    });
    const el = overlay();
    // Mask (260, 150) is on the stroke, box (80, 50); drag 10 box px right.
    fireEvent.pointerDown(el, { button: 0, clientX: 80, clientY: 50, pointerId: 1 });
    fireEvent.pointerMove(el, { clientX: 90, clientY: 50, pointerId: 1 });
    fireEvent.pointerUp(el, { clientX: 90, clientY: 50, pointerId: 1 });
    expect(useEditorStore.getState().adjustments.spots[0]).toMatchObject({
      x: 220,
      sourceX: 220,
      sourceY: 200,
      points: [
        { x: 220, y: 150 },
        { x: 320, y: 150 }
      ]
    });
    expect(invoke).not.toHaveBeenCalled();
  });

  // A heal circle of radius 20 at mask (x, y): box ((x − 100) / 2, (y − 50) / 2).
  const circle = (id: string, x: number, y: number, visible = true) => ({
    id,
    mode: 'heal' as const,
    x,
    y,
    radius: 20,
    sourceX: x + 60,
    sourceY: y,
    feather: 50,
    opacity: 100,
    visible
  });
  const lensOverlay = async () => {
    const spot = {
      ...circle('lens', 200, 150),
      frame: { orientationSteps: 0, rotation: 0, flipHorizontal: false, flipVertical: false, warp: {} }
    };
    const replies: Array<(v: unknown) => void> = [];
    invoke.mockImplementation(() => new Promise((resolve) => replies.push(resolve)));
    useEditorStore.setState((s) => ({
      selectedImage: { ...s.selectedImage!, width: 600, height: 400 },
      adjustments: {
        ...s.adjustments,
        lensDistortionEnabled: true,
        lensDistortionParams: {
          model: 0,
          k1: -0.15,
          k2: 0,
          k3: 0,
          tca_vr: 0,
          tca_vb: 0,
          vig_k1: 0,
          vig_k2: 0,
          vig_k3: 0
        },
        spots: [spot]
      }
    }));
    const el = overlay();
    await act(async () => replies[0]([spot]));
    const drag = (x: number) => {
      fireEvent.pointerDown(el, { button: 0, clientX: x, clientY: 50, pointerId: 1 });
      fireEvent.pointerMove(el, { clientX: x + 20, clientY: 50, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: x + 20, clientY: 50, pointerId: 1 });
    };
    return { drag, replies, cx: () => el.querySelector('.spot-target circle')?.getAttribute('cx') };
  };

  it('keeps a just-dragged target at release while its lens projection is pending', async () => {
    const { drag, cx } = await lensOverlay();
    drag(50);
    expect(cx()).toBe('70');
    expect(useEditorStore.getState().adjustments.spots[0].sourceX).toBe(260);
  });

  it('accepts a second drag in the same frame before the projection arrives', async () => {
    const { drag } = await lensOverlay();
    drag(50);
    drag(70);
    expect(useEditorStore.getState().adjustments.spots[0].x).toBe(280);
  });

  it('still accepts a same-frame drag after a rejected request', async () => {
    const { drag } = await lensOverlay();
    const log = vi.spyOn(console, 'error').mockImplementation(() => {});
    try {
      invoke.mockRejectedValueOnce(new Error('projection unavailable'));
      drag(50);
      await act(async () => {});
      expect(log).toHaveBeenCalled();
      drag(70);
      expect(useEditorStore.getState().adjustments.spots[0].x).toBe(280);
    } finally {
      log.mockRestore();
    }
  });

  it('keeps the last handle on a null projection but refuses to write it in another frame', async () => {
    const { drag, replies, cx } = await lensOverlay();
    act(() => useEditorStore.setState((s) => ({ adjustments: { ...s.adjustments, transformVertical: 80 } })));
    await act(async () => replies[1]([null]));
    expect(cx()).toBe('50');
    const before = useEditorStore.getState().adjustments;
    drag(50);
    expect(useEditorStore.getState().adjustments).toBe(before);
  });

  it('uses only the newest projection for display and source hit testing, never to rewrite the spot', async () => {
    const spot = {
      ...circle('s1', 200, 150),
      frame: { orientationSteps: 0, rotation: 0, flipHorizontal: false, flipVertical: false, warp: {} },
      points: [
        { x: 200, y: 150 },
        { x: 270, y: 150 }
      ]
    };
    const replies: Array<(v: unknown) => void> = [];
    invoke.mockImplementation(() => new Promise((resolve) => replies.push(resolve)));
    useEditorStore.setState((s) => ({
      selectedImage: { ...s.selectedImage!, width: 600, height: 400 },
      activeSpotId: 's1',
      adjustments: { ...s.adjustments, transformVertical: 10, spots: [spot] }
    }));
    const el = overlay();
    act(() => useEditorStore.setState((s) => ({ adjustments: { ...s.adjustments, transformVertical: 40 } })));
    const placed = {
      ...spot,
      x: 210,
      points: [
        { x: 210, y: 150 },
        { x: 280, y: 150 }
      ],
      sourceX: 300,
      sourceY: 210,
      sourcePoints: [
        { x: 300, y: 210 },
        { x: 380, y: 290 }
      ],
      sourceRadius: 16
    };
    await act(async () => replies[1]([placed]));
    await act(async () => replies[0]([spot]));
    expect(useEditorStore.getState().adjustments.spots[0]).toBe(spot);
    fireEvent.pointerDown(el, { button: 0, clientX: 140, clientY: 120, pointerId: 1 });
    fireEvent.pointerMove(el, { clientX: 150, clientY: 120, pointerId: 1 });
    fireEvent.pointerUp(el, { clientX: 150, clientY: 120, pointerId: 1 });
    const saved = useEditorStore.getState().adjustments.spots[0];
    expect(saved).toMatchObject({
      x: 210,
      points: placed.points,
      sourceX: 320,
      frame: { warp: { transformVertical: 40 } }
    });
    expect(saved).not.toHaveProperty('sourcePoints');
  });
  // A removal painted as a circle of radius 20 at mask (x, y).
  const removal = (id: string, x: number, y: number) => ({
    id,
    name: 'Remove',
    isLoading: false,
    invert: false,
    visible: true,
    prompt: '',
    patchData: null,
    subMasks: [
      {
        id: `${id}-m`,
        type: 'brush',
        mode: 'additive',
        invert: false,
        opacity: 100,
        visible: true,
        parameters: { lines: [{ points: [{ x, y }], brushSize: 40, feather: 0.2, tool: 'brush' }] }
      }
    ]
  });

  it('deletes the spot or removal under an Alt-click (Lightroom) and places nothing', () => {
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        spots: [circle('s1', 200, 150), circle('s2', 400, 250)],
        aiPatches: [removal('r1', 300, 300)] as never
      },
      activeSpotId: 's1'
    });
    const el = overlay();
    fireEvent.pointerDown(el, { button: 0, altKey: true, clientX: 50, clientY: 50, pointerId: 1 });
    fireEvent.pointerUp(el, { clientX: 50, clientY: 50, pointerId: 1 });
    expect(useEditorStore.getState().adjustments.spots.map((s) => s.id)).toEqual(['s2']);
    expect(useEditorStore.getState().activeSpotId).toBeNull();
    // The removal at mask (300, 300) is at box (100, 125).
    fireEvent.pointerDown(el, { button: 0, altKey: true, clientX: 100, clientY: 125, pointerId: 1 });
    fireEvent.pointerUp(el, { clientX: 100, clientY: 125, pointerId: 1 });
    expect(useEditorStore.getState().adjustments.aiPatches).toHaveLength(0);
    // An Alt-click on the empty photo neither places nor deletes.
    fireEvent.pointerDown(el, { button: 0, altKey: true, clientX: 10, clientY: 140, pointerId: 1 });
    fireEvent.pointerUp(el, { clientX: 10, clientY: 140, pointerId: 1 });
    expect(useEditorStore.getState().adjustments.spots.map((s) => s.id)).toEqual(['s2']);
    expect(invoke).not.toHaveBeenCalled();
  });

  it('deletes every spot and removal an Alt-drag box reaches, in one change', () => {
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        spots: [circle('s1', 200, 150), circle('s2', 400, 250), circle('s3', 480, 330)],
        aiPatches: [removal('r1', 300, 200)] as never
      }
    });
    const el = overlay();
    const changes = vi.fn();
    const stop = useEditorStore.subscribe((s, before) => s.adjustments !== before.adjustments && changes());
    // From box (30, 30) to (160, 110): mask 160…420 × 110…270.
    fireEvent.pointerDown(el, { button: 0, altKey: true, clientX: 30, clientY: 30, pointerId: 1 });
    fireEvent.pointerMove(el, { clientX: 160, clientY: 110, pointerId: 1 });
    expect(screen.getByTestId('spot-erase-box')).toBeTruthy();
    fireEvent.pointerUp(el, { clientX: 160, clientY: 110, pointerId: 1 });
    stop();
    expect(useEditorStore.getState().adjustments.spots.map((s) => s.id)).toEqual(['s3']);
    expect(useEditorStore.getState().adjustments.aiPatches).toHaveLength(0);
    expect(changes).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('spot-erase-box')).toBeNull();
  });

  it('deletes by an Alt-drag that starts on a spot, and strokes crossing the box between their points', () => {
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        spots: [
          circle('s1', 200, 150),
          circle('s2', 400, 150),
          // A stroke with two points only, crossing the box between them.
          {
            ...circle('st', 150, 300),
            points: [
              { x: 150, y: 300 },
              { x: 480, y: 300 }
            ]
          },
          circle('far', 480, 120)
        ],
        aiPatches: [{ ...removal('r1', 120, 250), subMasks: [] }] as never
      }
    });
    const el = overlay();
    // From s1's centre (box 50, 50) to box (150, 140): mask 200…400 × 150…330.
    fireEvent.pointerDown(el, { button: 0, altKey: true, clientX: 50, clientY: 50, pointerId: 1 });
    fireEvent.pointerMove(el, { clientX: 150, clientY: 140, pointerId: 1 });
    fireEvent.pointerUp(el, { clientX: 150, clientY: 140, pointerId: 1 });
    expect(useEditorStore.getState().adjustments.spots.map((s) => s.id)).toEqual(['far']);
  });

  it('deletes nothing when an Alt-click or Alt-drag is cancelled', () => {
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        spots: [circle('s1', 200, 150), circle('s2', 400, 250)]
      }
    });
    const el = overlay();
    fireEvent.pointerDown(el, { button: 0, altKey: true, clientX: 50, clientY: 50, pointerId: 1 });
    fireEvent.pointerCancel(el, { clientX: 50, clientY: 50, pointerId: 1 });
    fireEvent.pointerDown(el, { button: 0, altKey: true, clientX: 30, clientY: 30, pointerId: 1 });
    fireEvent.pointerMove(el, { clientX: 160, clientY: 110, pointerId: 1 });
    fireEvent.pointerCancel(el, { clientX: 160, clientY: 110, pointerId: 1 });
    expect(useEditorStore.getState().adjustments.spots.map((s) => s.id)).toEqual(['s1', 's2']);
    expect(screen.queryByTestId('spot-erase-box')).toBeNull();
  });

  it("measures a path's distance to a box, zero where a segment crosses it", () => {
    const lo = { x: 250, y: 150 };
    const hi = { x: 350, y: 250 };
    expect(
      pathToBox(
        [
          { x: 100, y: 200 },
          { x: 500, y: 200 }
        ],
        lo,
        hi
      )
    ).toBe(0);
    expect(pathToBox([{ x: 300, y: 200 }], lo, hi)).toBe(0);
    expect(
      pathToBox(
        [
          { x: 100, y: 300 },
          { x: 500, y: 300 }
        ],
        lo,
        hi
      )
    ).toBeCloseTo(50);
    expect(pathToBox([{ x: 360, y: 100 }], lo, hi)).toBeCloseTo(Math.hypot(10, 50));
    // A segment passing a corner diagonally.
    expect(
      pathToBox(
        [
          { x: 340, y: 270 },
          { x: 370, y: 240 }
        ],
        lo,
        hi
      )
    ).toBeCloseTo(10 / Math.SQRT2);
  });

  it('selects the spot under a right-click for the settings popover, placing nothing', () => {
    useEditorStore.setState({
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), spots: [circle('s1', 200, 150)] }
    });
    const el = overlay();
    fireEvent.pointerDown(el, { button: 2, clientX: 50, clientY: 50, pointerId: 1 });
    fireEvent.pointerUp(el, { button: 2, clientX: 50, clientY: 50, pointerId: 1 });
    expect(useEditorStore.getState().activeSpotId).toBe('s1');
    expect(useEditorStore.getState().adjustments.spots).toHaveLength(1);
    expect(invoke).not.toHaveBeenCalled();
  });

  it('draws a hidden spot faintly, still there to select', () => {
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        spots: [circle('s1', 200, 150, false), circle('s2', 400, 250)]
      }
    });
    const el = overlay();
    const groups = [...el.querySelectorAll('svg > g')];
    expect(groups.map((g) => g.getAttribute('opacity'))).toEqual(['0.4', null]);
    fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
    fireEvent.pointerUp(el, { clientX: 50, clientY: 50, pointerId: 1 });
    expect(useEditorStore.getState().activeSpotId).toBe('s1');
  });

  it('marks the spot under the pointer and shows its source before a click (Lightroom)', () => {
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        spots: [circle('s1', 200, 150), circle('s2', 400, 250)]
      }
    });
    const el = overlay();
    const group = (id: string) => el.querySelector(`[data-spot="${id}"]`)!;
    expect(group('s1').getAttribute('data-hovered')).toBeNull();
    expect(group('s1').querySelector('.spot-source')).toBeNull();
    // Over s1 (mask 200, 150 = box 50, 50), no button pressed.
    fireEvent.pointerMove(el, { clientX: 52, clientY: 50, pointerId: 1 });
    expect(group('s1').getAttribute('data-hovered')).toBe('true');
    expect(group('s1').querySelector('.spot-source')).not.toBeNull();
    expect(group('s2').getAttribute('data-hovered')).toBeNull();
    // Away from both, then out of the photo: nothing is marked.
    fireEvent.pointerMove(el, { clientX: 150, clientY: 20, pointerId: 1 });
    expect(group('s1').getAttribute('data-hovered')).toBeNull();
    // Over s2 (mask 400, 250 = box 150, 100).
    fireEvent.pointerMove(el, { clientX: 150, clientY: 100, pointerId: 1 });
    expect(group('s2').getAttribute('data-hovered')).toBe('true');
    fireEvent.pointerLeave(el, { pointerId: 1 });
    expect(group('s2').getAttribute('data-hovered')).toBeNull();
    // Hovering changes nothing in the recipe or the selection.
    expect(useEditorStore.getState().activeSpotId).toBeNull();
  });

  it('removes an area with the local inpainting model as an AI patch, and deletes it again', async () => {
    const patchData = { color: 'c', mask: 'm', offsetX: 0, offsetY: 0, width: 4, height: 4, isSrgbEncoded: true };
    invoke.mockResolvedValue(JSON.stringify(patchData));
    useEditorStore.setState({ spotSettings: { mode: 'remove', size: 20, feather: 0, opacity: 100 } });
    const el = overlay();
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 50, clientY: 50, pointerId: 1 });
    });
    expect(invoke).toHaveBeenCalledWith(
      'invoke_generative_replace_with_mask_def',
      expect.objectContaining({ patchDefinition: expect.anything() })
    );
    // Inpainting is always local: no backend choice reaches the command.
    expect(
      invoke.mock.calls.find(([name]) => name === 'invoke_generative_replace_with_mask_def')![1]
    ).not.toHaveProperty('useFastInpaint');
    const [patch] = useEditorStore.getState().adjustments.aiPatches;
    expect(patch).toMatchObject({ name: 'Remove', isLoading: false, patchData });
    expect(patch.subMasks[0].parameters.lines).toEqual([
      expect.objectContaining({ points: [{ x: 200, y: 150 }], brushSize: 40 })
    ]);
    // No heal or clone spot is made.
    expect(useEditorStore.getState().adjustments.spots).toHaveLength(0);
    expect(useEditorStore.getState().activeSpotId).toBe(patch.id);
    fireEvent.keyDown(window, { key: 'Delete' });
    expect(useEditorStore.getState().adjustments.aiPatches).toHaveLength(0);
  });

  it("shows a slow removal's download and steps, and Cancel stops it", async () => {
    let failFill: (error: unknown) => void = () => {};
    invoke.mockImplementation((command: string) =>
      command === 'invoke_generative_replace_with_mask_def'
        ? new Promise((_, reject) => {
            failFill = reject;
          })
        : Promise.resolve()
    );
    useEditorStore.setState({ spotSettings: { mode: 'remove', size: 20, feather: 0, opacity: 100 } });
    const el = overlay();
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 50, clientY: 50, pointerId: 1 });
    });
    const fill = invoke.mock.calls.find(([name]) => name === 'invoke_generative_replace_with_mask_def')!;
    const { taskId } = fill[1] as { taskId: string };
    expect(screen.queryByTestId('remove-progress')).toBeNull();
    act(() => listeners.get('ai-fill-progress')!({ payload: { taskId, phase: 'preparing', done: 0, total: 0 } }));
    expect(screen.getByTestId('remove-progress').textContent).toContain('Preparing large-area removal');
    act(() => listeners.get('ai-model-download-progress')!({ payload: { received: 50, total: 200 } }));
    expect(screen.getByTestId('remove-progress').textContent).toContain('25');
    // Even a task queued behind the loader returns to preparation at 100%.
    act(() => listeners.get('ai-model-download-progress')!({ payload: { received: 200, total: 200 } }));
    expect(screen.getByTestId('remove-progress').textContent).toContain('Preparing large-area removal');
    // The GPU check follows the last download.
    act(() => listeners.get('ai-fill-progress')!({ payload: { taskId, phase: 'preparing', done: 0, total: 0 } }));
    expect(screen.getByTestId('remove-progress').textContent).toContain('Preparing large-area removal');
    // Another task's steps are not shown.
    act(() => listeners.get('ai-fill-progress')!({ payload: { taskId: 'other', done: 1, total: 9 } }));
    expect(screen.getByTestId('remove-progress').textContent).toContain('Preparing large-area removal');
    act(() => listeners.get('ai-fill-progress')!({ payload: { taskId, done: 3, total: 9 } }));
    expect(screen.getByTestId('remove-progress').textContent).toMatch(/3\D+9/);
    fireEvent.click(screen.getByRole('button'));
    expect(invoke).toHaveBeenCalledWith('cancel_ai_task', { taskId });
    await act(async () => failFill({ code: 'cancelled', message: 'Task cancelled' }));
    expect(screen.queryByTestId('remove-progress')).toBeNull();
    expect(useEditorStore.getState().adjustments.aiPatches ?? []).toHaveLength(0);
  });

  it('shows one percent over a model of several files and says when the smaller model filled', async () => {
    invoke.mockImplementation((command: string) =>
      command === 'invoke_generative_replace_with_mask_def' ? new Promise(() => {}) : Promise.resolve()
    );
    useEditorStore.setState({ spotSettings: { mode: 'remove', size: 20, feather: 0, opacity: 100 } });
    const el = overlay();
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 50, clientY: 50, pointerId: 1 });
    });
    const fill = invoke.mock.calls.find(([name]) => name === 'invoke_generative_replace_with_mask_def')!;
    const { taskId } = fill[1] as { taskId: string };
    // The second file's first half: 60 % of the whole, not 50 % of the file.
    act(() =>
      listeners.get('ai-model-download-progress')!({
        payload: { received: 100, total: 200, batchReceived: 600, batchTotal: 1000 }
      })
    );
    expect(screen.getByTestId('remove-progress').textContent).toContain('60');
    toastWarn.mockClear();
    act(() => listeners.get('ai-fill-notice')!({ payload: { taskId: 'other', reason: 'download' } }));
    expect(toastWarn).not.toHaveBeenCalled();
    act(() => listeners.get('ai-fill-notice')!({ payload: { taskId, reason: 'download' } }));
    expect(toastWarn).toHaveBeenCalledWith(expect.stringContaining('MI-GAN'), expect.anything());
    // Moebius too slow on this GPU: said once for the session, whatever the task.
    toastInfo.mockClear();
    act(() => listeners.get('ai-fill-notice')!({ payload: { taskId: null, reason: 'tooSlow' } }));
    expect(toastInfo).toHaveBeenCalledTimes(1);
  });

  it('cancels while preparing the GPU without adding a patch', async () => {
    let failFill: (error: unknown) => void = () => {};
    invoke.mockImplementation((command: string) =>
      command === 'invoke_generative_replace_with_mask_def'
        ? new Promise((_, reject) => {
            failFill = reject;
          })
        : Promise.resolve()
    );
    useEditorStore.setState({ spotSettings: { mode: 'remove', size: 20, feather: 0, opacity: 100 } });
    const el = overlay();
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 50, clientY: 50, pointerId: 1 });
    });
    const fill = invoke.mock.calls.find(([name]) => name === 'invoke_generative_replace_with_mask_def')!;
    const { taskId } = fill[1] as { taskId: string };
    expect(screen.queryByTestId('remove-progress')).toBeNull();
    act(() => listeners.get('ai-fill-progress')!({ payload: { taskId, phase: 'preparing', done: 0, total: 0 } }));
    expect(screen.getByTestId('remove-progress').textContent).toContain('Preparing large-area removal');
    fireEvent.click(screen.getByRole('button'));
    expect(invoke).toHaveBeenCalledWith('cancel_ai_task', { taskId });
    await act(async () => failFill({ code: 'cancelled', message: 'Task cancelled' }));
    expect(screen.queryByTestId('remove-progress')).toBeNull();
    expect(useEditorStore.getState().adjustments.aiPatches ?? []).toHaveLength(0);
  });

  it("keeps a slow removal's progress and Cancel when a quicker one finishes meanwhile", async () => {
    const patchData = { color: 'c', mask: 'm', offsetX: 0, offsetY: 0, width: 4, height: 4, isSrgbEncoded: true };
    let fills = 0;
    invoke.mockImplementation((command: string) => {
      if (command !== 'invoke_generative_replace_with_mask_def') return Promise.resolve();
      fills += 1;
      // The first fill is slow (pending), the second finishes at once.
      return fills === 1 ? new Promise(() => {}) : Promise.resolve(JSON.stringify(patchData));
    });
    useEditorStore.setState({ spotSettings: { mode: 'remove', size: 20, feather: 0, opacity: 100 } });
    const el = overlay();
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 50, clientY: 50, pointerId: 1 });
    });
    const slow = (
      invoke.mock.calls.find(([name]) => name === 'invoke_generative_replace_with_mask_def')![1] as {
        taskId: string;
      }
    ).taskId;
    act(() => listeners.get('ai-fill-progress')!({ payload: { taskId: slow, done: 2, total: 9 } }));
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 150, clientY: 100, pointerId: 2 });
      fireEvent.pointerUp(el, { clientX: 150, clientY: 100, pointerId: 2 });
    });
    expect(useEditorStore.getState().adjustments.aiPatches).toHaveLength(1);
    expect(screen.getByTestId('remove-progress').textContent).toMatch(/2\D+9/);
    act(() => listeners.get('ai-fill-progress')!({ payload: { taskId: slow, done: 3, total: 9 } }));
    expect(screen.getByTestId('remove-progress').textContent).toMatch(/3\D+9/);
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(invoke).toHaveBeenCalledWith('cancel_ai_task', { taskId: slow });
  });

  it('shows the newest of two running removals and keeps it when the older one finishes', async () => {
    const patchData = { color: 'c', mask: 'm', offsetX: 0, offsetY: 0, width: 4, height: 4, isSrgbEncoded: true };
    const finish: Array<(value: unknown) => void> = [];
    invoke.mockImplementation((command: string) =>
      command === 'invoke_generative_replace_with_mask_def'
        ? new Promise((resolve) => finish.push(resolve))
        : Promise.resolve()
    );
    useEditorStore.setState({ spotSettings: { mode: 'remove', size: 20, feather: 0, opacity: 100 } });
    const el = overlay();
    for (const [x, id] of [
      [50, 1],
      [150, 2]
    ]) {
      await act(async () => {
        fireEvent.pointerDown(el, { button: 0, clientX: x, clientY: 50, pointerId: id });
        fireEvent.pointerUp(el, { clientX: x, clientY: 50, pointerId: id });
      });
    }
    const [a, b] = invoke.mock.calls
      .filter(([name]) => name === 'invoke_generative_replace_with_mask_def')
      .map(([, args]) => (args as { taskId: string }).taskId);
    act(() => listeners.get('ai-fill-progress')!({ payload: { taskId: a, done: 2, total: 9 } }));
    act(() => listeners.get('ai-fill-progress')!({ payload: { taskId: b, done: 4, total: 9 } }));
    expect(screen.getByTestId('remove-progress').textContent).toMatch(/4\D+9/);
    // The older one reports its last step and finishes: the newer one stays shown.
    act(() => listeners.get('ai-fill-progress')!({ payload: { taskId: a, done: 9, total: 9 } }));
    expect(screen.getByTestId('remove-progress').textContent).toMatch(/4\D+9/);
    await act(async () => finish[0](JSON.stringify(patchData)));
    expect(screen.getByTestId('remove-progress').textContent).toMatch(/4\D+9/);
    fireEvent.click(screen.getByRole('button'));
    expect(invoke).toHaveBeenCalledWith('cancel_ai_task', { taskId: b });
    await act(async () => finish[1](JSON.stringify(patchData)));
    expect(screen.queryByTestId('remove-progress')).toBeNull();
  });

  it('removes an object selected by a click: object mask, then fill, as one AI patch', async () => {
    const patchData = { color: 'c', mask: 'm', offsetX: 0, offsetY: 0, width: 4, height: 4, isSrgbEncoded: true };
    let releaseMask: (value: unknown) => void = () => {};
    invoke.mockImplementation((command: string) => {
      if (command === 'generate_ai_subject_mask')
        return new Promise((resolve) => {
          releaseMask = resolve;
        });
      return Promise.resolve(JSON.stringify(patchData));
    });
    useEditorStore.setState({
      spotSettings: { mode: 'remove', size: 20, feather: 0, opacity: 100, detectObjects: true }
    });
    const el = overlay();
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      fireEvent.pointerMove(el, { clientX: 51, clientY: 51, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 51, clientY: 51, pointerId: 1 });
    });
    // A press that barely moves is a click: a point prompt at mask (200, 150).
    expect(invoke).toHaveBeenCalledWith(
      'generate_ai_subject_mask',
      expect.objectContaining({ path: '/s/a.NEF', startPoint: [200, 150], endPoint: [200, 150] })
    );
    // Nothing reaches the recipe while the object is selected and filled.
    expect(useEditorStore.getState().adjustments.aiPatches).toHaveLength(0);
    expect(screen.getByTestId('remove-object-pending')).toBeTruthy();
    await act(async () => {
      releaseMask({ maskDataBase64: 'data:image/png;base64,AA', rotation: 0, orientationSteps: 0 });
    });
    const fill = invoke.mock.calls.find(([name]) => name === 'invoke_generative_replace_with_mask_def')!;
    const definition = (fill[1] as { patchDefinition: { subMasks: { type: string; parameters: object }[] } })
      .patchDefinition;
    expect(definition.subMasks).toHaveLength(1);
    expect(definition.subMasks[0].type).toBe('quick-eraser');
    // The selection is grown and feathered, so the fill takes the object's edge along.
    expect(definition.subMasks[0].parameters).toMatchObject({
      maskDataBase64: 'data:image/png;base64,AA',
      startX: 200,
      startY: 150,
      endX: 200,
      endY: 150,
      grow: 50,
      feather: 50
    });
    const [patch] = useEditorStore.getState().adjustments.aiPatches;
    expect(patch).toMatchObject({ name: 'Remove', isLoading: false, patchData, visible: true });
    expect(useEditorStore.getState().adjustments.spots).toHaveLength(0);
    expect(useEditorStore.getState().activeSpotId).toBe(patch.id);
    expect(screen.getByTestId('remove-object')).toBeTruthy();
    expect(screen.queryByTestId('remove-object-pending')).toBeNull();
    // Escape deselects; a click on its pin selects it again, Delete removes it.
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(useEditorStore.getState().activeSpotId).toBeNull();
    fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
    fireEvent.pointerUp(el, { clientX: 50, clientY: 50, pointerId: 1 });
    expect(useEditorStore.getState().activeSpotId).toBe(patch.id);
    expect(invoke.mock.calls.filter(([name]) => name === 'generate_ai_subject_mask')).toHaveLength(1);
    fireEvent.keyDown(window, { key: 'Delete' });
    expect(useEditorStore.getState().adjustments.aiPatches).toHaveLength(0);
  });

  it('removes an object inside a box dragged in any direction', async () => {
    invoke.mockImplementation((command: string) =>
      Promise.resolve(command === 'generate_ai_subject_mask' ? { maskDataBase64: 'm' } : JSON.stringify({ color: 'c' }))
    );
    useEditorStore.setState({
      spotSettings: { mode: 'remove', size: 20, feather: 0, opacity: 100, detectObjects: true, objectSelect: 'box' }
    });
    const el = overlay();
    // Box (90, 70) → (50, 40): mask (280, 190) → (200, 130).
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 90, clientY: 70, pointerId: 1 });
      fireEvent.pointerMove(el, { clientX: 70, clientY: 55, pointerId: 1 });
      fireEvent.pointerMove(el, { clientX: 50, clientY: 40, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 50, clientY: 40, pointerId: 1 });
    });
    expect(invoke).toHaveBeenCalledWith(
      'generate_ai_subject_mask',
      expect.objectContaining({ startPoint: [200, 130], endPoint: [280, 190] })
    );
    const [patch] = useEditorStore.getState().adjustments.aiPatches;
    expect(patch.subMasks[0].parameters).toMatchObject({ startX: 200, startY: 130, endX: 280, endY: 190 });
  });

  it('drops an object removal without a failure when another photo opened while its selection waited', async () => {
    // G74 OBJW1: the selection waits for memory and the photographer steps
    // on; the backend answers PHOTO_CHANGED, which is no failure.
    invoke.mockImplementation((command: string) =>
      command === 'generate_ai_subject_mask'
        ? Promise.reject({ code: 'stale', message: 'The photo changed while its mask was asked for' })
        : Promise.resolve(JSON.stringify({ color: 'c' }))
    );
    useEditorStore.setState({
      spotSettings: { mode: 'remove', size: 20, feather: 0, opacity: 100, detectObjects: true, objectSelect: 'box' }
    });
    toastError.mockClear();
    const el = overlay();
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 40, pointerId: 1 });
      fireEvent.pointerMove(el, { clientX: 90, clientY: 70, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 90, clientY: 70, pointerId: 1 });
    });
    expect(invoke).toHaveBeenCalledWith('generate_ai_subject_mask', expect.anything());
    expect(useEditorStore.getState().adjustments.aiPatches ?? []).toHaveLength(0);
    expect(toastError).not.toHaveBeenCalled();
  });

  it('selects an object brushed over loosely by the box around the stroke', async () => {
    invoke.mockImplementation((command: string) =>
      Promise.resolve(command === 'generate_ai_subject_mask' ? { maskDataBase64: 'm' } : JSON.stringify({ color: 'c' }))
    );
    useEditorStore.setState({
      spotSettings: { mode: 'remove', size: 20, feather: 0, opacity: 100, detectObjects: true }
    });
    const el = overlay();
    // Box (50, 50) → (90, 70): mask (200, 150) → (280, 190), brush radius 20.
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      for (let i = 1; i <= 20; i++) fireEvent.pointerMove(el, { clientX: 50 + 2 * i, clientY: 50 + i, pointerId: 1 });
    });
    expect(screen.getByTestId('remove-object-stroke')).toBeTruthy();
    await act(async () => {
      fireEvent.pointerUp(el, { clientX: 90, clientY: 70, pointerId: 1 });
    });
    expect(invoke).toHaveBeenCalledWith(
      'generate_ai_subject_mask',
      expect.objectContaining({ startPoint: [180, 130], endPoint: [300, 210] })
    );
    const [patch] = useEditorStore.getState().adjustments.aiPatches;
    expect(patch.subMasks).toHaveLength(1);
    expect(patch.subMasks[0]).toMatchObject({ type: 'quick-eraser', mode: 'additive' });
    expect(screen.queryByTestId('remove-object-stroke')).toBeNull();
  });

  it('adds to the selected object removal with Shift and subtracts with Alt, refilling it in one step', async () => {
    let n = 0;
    invoke.mockImplementation((command: string) =>
      Promise.resolve(
        command === 'generate_ai_subject_mask' ? { maskDataBase64: `m${n++}` } : JSON.stringify({ color: `c${n}` })
      )
    );
    useEditorStore.setState({
      spotSettings: { mode: 'remove', size: 20, feather: 0, opacity: 100, detectObjects: true }
    });
    const el = overlay();
    const click = async (x: number, y: number, mods: { shiftKey?: boolean; altKey?: boolean } = {}) => {
      await act(async () => {
        fireEvent.pointerDown(el, { button: 0, clientX: x, clientY: y, pointerId: 1, ...mods });
        fireEvent.pointerUp(el, { clientX: x, clientY: y, pointerId: 1, ...mods });
      });
    };
    await click(50, 50);
    const [first] = useEditorStore.getState().adjustments.aiPatches;
    expect(useEditorStore.getState().activeSpotId).toBe(first.id);
    // Shift-click elsewhere (even on the pin): the same removal, one more component.
    await click(80, 60, { shiftKey: true });
    let patches = useEditorStore.getState().adjustments.aiPatches;
    expect(patches).toHaveLength(1);
    // A new id in the old one's place (the preview sends pixels once per id).
    expect(patches[0].id).not.toBe(first.id);
    expect(useEditorStore.getState().activeSpotId).toBe(patches[0].id);
    expect(patches[0].subMasks.map((m: { mode: string }) => m.mode)).toEqual(['additive', 'additive']);
    expect(patches[0].patchData).toEqual({ color: 'c2' });
    // The refill gets the whole selection and the photo without the old removal.
    const fills = invoke.mock.calls.filter(([name]) => name === 'invoke_generative_replace_with_mask_def');
    const refill = fills[1][1] as {
      patchDefinition: { subMasks: unknown[] };
      currentAdjustments: { aiPatches: unknown[] };
    };
    expect(refill.patchDefinition.subMasks).toHaveLength(2);
    expect(refill.currentAdjustments.aiPatches).toHaveLength(0);
    await click(50, 50, { altKey: true });
    patches = useEditorStore.getState().adjustments.aiPatches;
    expect(patches).toHaveLength(1);
    expect(patches[0].subMasks.map((m: { mode: string }) => m.mode)).toEqual(['additive', 'additive', 'subtractive']);
    expect(patches[0].subMasks[2].parameters).toMatchObject({ maskDataBase64: 'm2', startX: 200, startY: 150 });
    // Without a selected removal, Shift starts a new one.
    act(() => useEditorStore.setState({ activeSpotId: null }));
    await click(60, 60, { shiftKey: true });
    expect(useEditorStore.getState().adjustments.aiPatches).toHaveLength(2);
  });

  it('leaves the recipe unchanged when the object cannot be selected', async () => {
    invoke.mockRejectedValue('AI model not installed');
    useEditorStore.setState({
      spotSettings: { mode: 'remove', size: 20, feather: 0, opacity: 100, detectObjects: true }
    });
    const el = overlay();
    await act(async () => {
      fireEvent.pointerDown(el, { button: 0, clientX: 50, clientY: 50, pointerId: 1 });
      fireEvent.pointerUp(el, { clientX: 50, clientY: 50, pointerId: 1 });
    });
    expect(invoke).not.toHaveBeenCalledWith('invoke_generative_replace_with_mask_def', expect.anything());
    expect(useEditorStore.getState().adjustments.aiPatches).toHaveLength(0);
    expect(screen.queryByTestId('remove-object-pending')).toBeNull();
  });

  it("shows the backend's Visualize Spots view when it is switched on", async () => {
    vi.useFakeTimers();
    URL.createObjectURL = vi.fn(() => 'blob:view');
    URL.revokeObjectURL = vi.fn();
    invoke.mockResolvedValue(new ArrayBuffer(4));
    useEditorStore.setState((s) => ({
      selectedImage: { ...s.selectedImage!, width: 600, height: 400 },
      spotVisualize: { on: true, sensitivity: 70 }
    }));
    overlay();
    await act(async () => {
      vi.advanceTimersByTime(200);
    });
    vi.useRealTimers();
    expect(invoke).toHaveBeenCalledWith('visualize_spots', expect.objectContaining({ sensitivity: 70, maxEdge: 2400 }));
    expect(screen.getByTestId('spot-overlay').querySelector('img')?.getAttribute('src')).toBe('blob:view');
  });

  it('refreshes the Visualize Spots view when a fill is added or hidden', async () => {
    vi.useFakeTimers();
    URL.createObjectURL = vi.fn(() => 'blob:view');
    URL.revokeObjectURL = vi.fn();
    invoke.mockResolvedValue(new ArrayBuffer(4));
    useEditorStore.setState((s) => ({
      selectedImage: { ...s.selectedImage!, width: 600, height: 400 },
      spotVisualize: { on: true, sensitivity: 70 }
    }));
    overlay();
    const views = () => invoke.mock.calls.filter(([name]) => name === 'visualize_spots').length;
    await act(async () => {
      vi.advanceTimersByTime(200);
    });
    expect(views()).toBe(1);
    const fill = {
      id: 'f1',
      name: 'Remove',
      fromHeal: true,
      isLoading: false,
      invert: false,
      visible: true,
      prompt: '',
      patchData: null,
      subMasks: []
    };
    await act(async () => {
      useEditorStore.setState({ adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), aiPatches: [fill] } });
    });
    await act(async () => {
      vi.advanceTimersByTime(200);
    });
    expect(views()).toBe(2);
    await act(async () => {
      useEditorStore.setState({
        adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), aiPatches: [{ ...fill, visible: false }] }
      });
    });
    await act(async () => {
      vi.advanceTimersByTime(200);
    });
    expect(views()).toBe(3);
    act(() => useEditorStore.setState((s) => ({ adjustments: { ...s.adjustments, transformVertical: 40 } })));
    await act(async () => {
      vi.advanceTimersByTime(200);
    });
    expect(views()).toBe(4);
    vi.useRealTimers();
  });
});

describe('Find another source key', () => {
  const spot = {
    id: 's1',
    mode: 'heal' as const,
    x: 200,
    y: 150,
    radius: 20,
    sourceX: 260,
    sourceY: 150,
    feather: 0,
    opacity: 100,
    visible: true
  };
  const asks = () => invoke.mock.calls.filter(([name]) => name === 'find_another_spot_source');
  beforeEach(() => {
    invoke.mockResolvedValue({ x: 300, y: 150 });
    useEditorStore.setState({
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), spots: [spot] },
      activeSpotId: 's1'
    });
    useSettingsStore.setState({ appSettings: null });
  });
  afterEach(() => useSettingsStore.setState({ appSettings: null }));

  it.each([
    ['US /', { key: '/', code: 'Slash' }],
    ['German Shift+7', { key: '/', code: 'Digit7', shiftKey: true }]
  ])('finds one on the default key (%s)', async (_name, init) => {
    overlay();
    await act(async () => void fireEvent.keyDown(window, init));
    expect(asks()).toHaveLength(1);
  });

  it('follows the key set in Preferences, with or without modifiers', async () => {
    useSettingsStore.setState({
      appSettings: { keybinds: { spot_new_source: ['F8'] } } as never
    });
    overlay();
    await act(async () => void fireEvent.keyDown(window, { key: '/', code: 'Slash' }));
    expect(asks()).toHaveLength(0);
    await act(async () => void fireEvent.keyDown(window, { key: 'F8', code: 'F8' }));
    expect(asks()).toHaveLength(1);
    useSettingsStore.setState({
      appSettings: { keybinds: { spot_new_source: ['ctrl', 'Slash'] } } as never
    });
    await act(async () => void fireEvent.keyDown(window, { key: '/', code: 'Slash', ctrlKey: true }));
    expect(asks()).toHaveLength(2);
  });

  it('does nothing behind Preferences: a shortcut being recorded still gets the key', async () => {
    useUIStore.setState({ isSettingsOpen: true });
    // The recorder in Preferences listens on window in the capture phase,
    // after the overlay did.
    const recorded = vi.fn();
    window.addEventListener('keydown', recorded, true);
    try {
      overlay();
      await act(async () => void fireEvent.keyDown(window, { key: '/', code: 'Slash' }));
      await act(async () => void fireEvent.keyDown(window, { key: 'Delete', code: 'Delete' }));
      await act(async () => void fireEvent.keyDown(window, { key: 'Escape', code: 'Escape' }));
      expect(recorded).toHaveBeenCalledTimes(3);
      expect(asks()).toHaveLength(0);
      expect(useEditorStore.getState().adjustments.spots).toHaveLength(1);
      expect(useEditorStore.getState().activeSpotId).toBe('s1');
    } finally {
      window.removeEventListener('keydown', recorded, true);
      useUIStore.setState({ isSettingsOpen: false });
    }
  });

  it('does nothing behind a dialog either', async () => {
    const dialog = document.createElement('div');
    dialog.setAttribute('aria-modal', 'true');
    document.body.appendChild(dialog);
    try {
      overlay();
      await act(async () => void fireEvent.keyDown(window, { key: '/', code: 'Slash' }));
      await act(async () => void fireEvent.keyDown(window, { key: 'Delete', code: 'Delete' }));
      expect(asks()).toHaveLength(0);
      expect(useEditorStore.getState().adjustments.spots).toHaveLength(1);
    } finally {
      dialog.remove();
    }
  });
});

describe('brush cursor', () => {
  it('uses the real radius, updates without pointer movement, and leaves cleanly', () => {
    const el = overlay();
    fireEvent.pointerMove(el, { clientX: 40, clientY: 30 });
    const ring = () => screen.getByTestId('spot-brush-cursor').querySelector('circle')!;
    expect(ring().getAttribute('r')).toBe('10');
    expect(el.style.cursor).toBe('none');
    fireEvent.keyDown(window, { key: ']' });
    expect(ring().getAttribute('r')).toBe('11.5');
    act(() => useEditorStore.setState({ spotSettings: { mode: 'clone', size: 40, feather: 25, opacity: 100 } }));
    expect(ring().getAttribute('r')).toBe('20');
    expect(screen.getByTestId('spot-brush-cursor').querySelectorAll('circle')[2].getAttribute('r')).toBe('15');
    fireEvent.pointerLeave(el);
    expect(screen.queryByTestId('spot-brush-cursor')).toBeNull();
    expect(el.style.cursor).toBe('crosshair');
  });

  it('stays at the right-click while its settings are open and leaves when they close', () => {
    const el = overlay();
    fireEvent.pointerMove(el, { clientX: 40, clientY: 30 });
    act(() => useEditorStore.setState({ toolPopoverOpen: true }));
    // The pointer moves onto the settings: the ring shows their size there.
    fireEvent.pointerLeave(el);
    const ring = () => screen.getByTestId('spot-brush-cursor').querySelector('circle')!;
    act(() => useEditorStore.setState({ spotSettings: { mode: 'heal', size: 50, feather: 0, opacity: 100 } }));
    expect(ring().getAttribute('r')).toBe('25');
    act(() => useEditorStore.setState({ toolPopoverOpen: false }));
    expect(screen.queryByTestId('spot-brush-cursor')).toBeNull();
  });

  it('falls back below four screen pixels and accounts for zoom', () => {
    useEditorStore.setState({ spotSettings: { mode: 'heal', size: 3, feather: 50, opacity: 100 } });
    const { rerender } = render(
      <SpotOverlay rect={{ left: 0, top: 0, width: 200, height: 150 }} cropX={0} cropY={0} scale={0.5} zoom={1} />
    );
    const el = screen.getByTestId('spot-overlay');
    el.getBoundingClientRect = () => ({ left: 0, top: 0, width: 200, height: 150 }) as DOMRect;
    fireEvent.pointerMove(el, { clientX: 40, clientY: 30 });
    expect(el.style.cursor).toBe('crosshair');
    rerender(
      <SpotOverlay rect={{ left: 0, top: 0, width: 200, height: 150 }} cropX={0} cropY={0} scale={0.5} zoom={2} />
    );
    expect(el.style.cursor).toBe('none');
    expect(screen.getByTestId('spot-brush-cursor').querySelector('circle')?.getAttribute('r')).toBe('1.5');
  });

  it('yields to an existing spot and its resize rim', () => {
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        spots: [
          {
            id: 'a',
            visible: true,
            mode: 'clone',
            x: 200,
            y: 150,
            radius: 20,
            sourceX: 300,
            sourceY: 150,
            opacity: 1,
            feather: 0.5
          }
        ]
      }
    });
    const el = overlay();
    fireEvent.pointerMove(el, { clientX: 50, clientY: 50 });
    expect(el.style.cursor).toBe('move');
    expect(screen.queryByTestId('spot-brush-cursor')).toBeNull();
    fireEvent.pointerMove(el, { clientX: 60, clientY: 50 });
    expect(el.style.cursor).toBe('nwse-resize');
    fireEvent.pointerDown(el, { clientX: 60, clientY: 50, button: 0, pointerId: 1 });
    fireEvent.pointerMove(el, { clientX: 80, clientY: 50, pointerId: 1 });
    expect(el.style.cursor).toBe('nwse-resize');
    expect(screen.queryByTestId('spot-brush-cursor')).toBeNull();
    fireEvent.pointerUp(el, { clientX: 80, clientY: 50, pointerId: 1 });
  });

  it('leaves every wheel modifier available to native viewer navigation', () => {
    const el = overlay();
    const navigate = vi.fn();
    el.parentElement!.addEventListener('wheel', navigate);
    for (const modifiers of [{}, { altKey: true }, { altKey: true, shiftKey: true }]) {
      fireEvent.wheel(el, { deltaY: -1, ...modifiers });
    }
    expect(navigate).toHaveBeenCalledTimes(3);
    expect(useEditorStore.getState().spotSettings.size).toBe(20);
    act(() => useEditorStore.setState({ spotSettings: { mode: 'heal', size: 2, feather: 0, opacity: 100 } }));
    fireEvent.keyDown(window, { key: ']' });
    expect(useEditorStore.getState().spotSettings.size).toBe(3);
    act(() => useEditorStore.setState({ spotSettings: { mode: 'heal', size: 1000, feather: 0, opacity: 100 } }));
    fireEvent.keyDown(window, { key: ']' });
    expect(useEditorStore.getState().spotSettings.size).toBe(1000);
  });

  it.each([
    ['target', 50],
    ['source', 100]
  ])('keeps the move cursor during a %s drag', (_, startX) => {
    useEditorStore.setState({
      activeSpotId: 'a',
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        spots: [
          {
            id: 'a',
            visible: true,
            mode: 'clone',
            x: 200,
            y: 150,
            radius: 20,
            sourceX: 300,
            sourceY: 150,
            opacity: 1,
            feather: 0.5
          }
        ]
      }
    });
    const el = overlay();
    fireEvent.pointerMove(el, { clientX: startX, clientY: 50 });
    fireEvent.pointerDown(el, { clientX: startX, clientY: 50, button: 0, pointerId: 1 });
    fireEvent.pointerMove(el, { clientX: startX + 20, clientY: 60, pointerId: 1 });
    expect(el.style.cursor).toBe('move');
    expect(screen.queryByTestId('spot-brush-cursor')).toBeNull();
    fireEvent.pointerUp(el, { clientX: startX + 20, clientY: 60, pointerId: 1 });
  });

  it('shows the Remove object brush without a feather ring', () => {
    useEditorStore.setState({
      spotSettings: { mode: 'remove', size: 20, feather: 50, opacity: 100, detectObjects: true, objectSelect: 'brush' }
    });
    const el = overlay();
    fireEvent.pointerMove(el, { clientX: 40, clientY: 30 });
    expect(screen.getByTestId('spot-brush-cursor').querySelectorAll('circle')).toHaveLength(3);
  });
});
