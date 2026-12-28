import { act, cleanup, fireEvent, render } from '@testing-library/react';
import '../../i18n';
import { createRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import Editor, { type TransformWrapperHandle } from './Editor';
import { useEditorStore } from '../../store/useEditorStore';
import { useUIStore } from '../../store/useUIStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { ContextMenuProvider } from '../../context/ContextMenuContext';
import { Invokes, type AppSettings } from '../ui/AppProperties';
import { INITIAL_ADJUSTMENTS } from '../../utils/adjustments';
import { cropModeBox, cropModeMarginPx } from '../../utils/viewerDisplay';
import { pointsOf, useSamplePointsStore } from '../../utils/samplePoints';
// @ts-expect-error node:fs is untyped in the frontend tsconfig
import { readFileSync } from 'node:fs';

// Keep the real viewer and targeted pointer surface; replace the renderer.
// Zoom tests also check the preview size requested at animation start.
// The photo pane ImageCanvas last got (`photoHost`).
const canvasProps = vi.hoisted(() => ({ photoHost: undefined as HTMLElement | null | undefined }));
vi.mock('./editor/ImageCanvas', async () => {
  const { default: TargetedAdjustmentOverlay } = await import('./editor/TargetedAdjustmentOverlay');
  const { SamplePointLayer } = await import('./editor/SamplePointLayer');
  // The frame list the preview parks (`switchPreviewLayers`).
  return {
    default: ({ photoHost }: { photoHost?: HTMLElement | null }) => {
      canvasProps.photoHost = photoHost;
      if (useSamplePointsStore.getState().placing)
        return <SamplePointLayer path="/a.raw" box={{ left: 0, top: 0, width: 400, height: 300 }} scale={1} visible />;
      return useEditorStore.getState().tatTarget ? (
        <TargetedAdjustmentOverlay rect={{ left: 0, top: 0, width: 400, height: 300 }} />
      ) : null;
    }
  };
});

// The Darkest viewer grey, `--app-bg-primary: #rrggbb` in src/styles.css
// (jsdom has no cascade, so the token is set from it): Default's viewer colour.
const CANVAS = parseInt(
  readFileSync('src/styles.css', 'utf8').match(
    /:root\[data-interface-shade='darkest'\] \{\s*--app-bg-primary: #([0-9a-f]{2})/i
  )![1],
  16
);

// The viewer's fit; a test changes it as the viewer's size would change.
const fit = vi.hoisted(() => ({
  width: 400,
  height: 300,
  scale: 0.1,
  offsetX: 0,
  offsetY: 0,
  containerWidth: 400,
  containerHeight: 300,
  margin: 0
}));
vi.mock('../../hooks/useImageRenderSize', () => ({
  useImageRenderSize: () => ({ ...fit })
}));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve(null)) }));

describe('Editor zoom', () => {
  const platform = useSettingsStore.getState().osPlatform;
  beforeEach(() => {
    vi.useFakeTimers();
    // The animation's frames never run: what is reported comes from its start.
    vi.stubGlobal('requestAnimationFrame', () => 1);
    vi.stubGlobal('cancelAnimationFrame', () => {});
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      }
    );
    // jsdom has no pointer capture.
    Object.assign(HTMLElement.prototype, {
      setPointerCapture: () => {},
      releasePointerCapture: () => {},
      hasPointerCapture: () => false
    });
    vi.stubGlobal(
      'PointerEvent',
      class extends MouseEvent {
        pointerId = 1;
        pointerType = 'mouse';
      }
    );
    useEditorStore.setState({
      tatTarget: null,
      isWbPickerActive: false,
      colorPickerTarget: null,
      selectedImage: { path: '/a.raw', width: 4000, height: 3000, isReady: true } as never,
      displaySize: { width: 400, height: 300 },
      baseRenderSize: { width: 0, height: 0, offsetX: 0, offsetY: 0, containerWidth: 0, containerHeight: 0 },
      browserFullZoom: false,
      zoom: 1,
      splitView: false
    });
  });

  afterEach(() => {
    // Unmount while the stubs still stand, so no React work outlives the file's jsdom.
    cleanup();
    useSettingsStore.setState({ osPlatform: platform });
    document.documentElement.style.removeProperty('--app-bg-primary');
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it.each([
    { activeView: 'editor', libraryLoupe: false },
    { activeView: 'library', libraryLoupe: true }
  ] as const)('applies the saved color around the native photo in %j', async (view) => {
    vi.useRealTimers();
    vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => setTimeout(() => callback(0), 0));
    vi.stubGlobal('cancelAnimationFrame', (id: number) => clearTimeout(id));
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(10, 20, 500, 300));
    useUIStore.setState(view);
    useSettingsStore.setState({ osPlatform: 'macos', appSettings: { keybinds: {} } as AppSettings });
    // Default is the app's canvas colour (`--app-bg-primary`); jsdom has no
    // cascade, so the token is set here (and removed after).
    // Written as the stylesheet writes it (`#rrggbb`), which both the
    // backdrop (bgSecondary) and the second display's colour (bgPrimary) read.
    const hex = CANVAS.toString(16).padStart(2, '0');
    document.documentElement.style.setProperty('--app-bg-primary', `#${hex}${hex}${hex}`);
    useEditorStore.setState({ hasRenderedFirstFrame: true });
    vi.mocked(invoke).mockClear();
    const viewer = createRef<TransformWrapperHandle>();
    const { getByText, unmount } = render(
      <ContextMenuProvider>
        <Editor onContextMenu={() => {}} transformWrapperRef={viewer} />
      </ContextMenuProvider>
    );
    try {
      const transforms = () =>
        vi.mocked(invoke).mock.calls.filter(([command]) => command === Invokes.UpdateWgpuTransform);
      await vi.waitFor(() => expect(transforms().length).toBeGreaterThan(0));
      const initial = (transforms().at(-1)?.[1] as { payload: Record<string, unknown> }).payload;
      expect(initial.bgSecondary).toEqual([CANVAS / 255, CANVAS / 255, CANVAS / 255, 1]);
      expect(initial.bgPrimary).toEqual([CANVAS / 255, CANVAS / 255, CANVAS / 255, 1]);

      fireEvent.contextMenu(viewer.current!.instance.wrapperComponent!, { clientX: 460, clientY: 45 });
      fireEvent.click(getByText('White'));
      expect(invoke).toHaveBeenCalledWith(Invokes.SaveSettings, {
        settings: expect.objectContaining({ viewerBackground: 'white' })
      });
      await vi.waitFor(() => {
        expect(transforms().at(-1)?.[1]).toEqual({ payload: { ...initial, bgSecondary: [1, 1, 1, 1] } });
      });
      act(() => useUIStore.setState({ surroundings: 'black' }));
      await vi.waitFor(() => {
        expect(transforms().at(-1)?.[1]).toEqual({ payload: { ...initial, bgSecondary: [0, 0, 0, 1] } });
      });
    } finally {
      unmount();
      useEditorStore.setState({ hasRenderedFirstFrame: false });
      useUIStore.setState({ activeView: 'editor', libraryLoupe: false, surroundings: 'normal' });
      useSettingsStore.setState({ appSettings: null });
    }
  });

  it('names the photograph a held placement is for, so a late frame of the one left keeps its own (ASPF1)', async () => {
    vi.useRealTimers();
    vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => setTimeout(() => callback(0), 0));
    vi.stubGlobal('cancelAnimationFrame', (id: number) => clearTimeout(id));
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(10, 20, 500, 300));
    useSettingsStore.setState({ osPlatform: 'macos', appSettings: { keybinds: {} } as AppSettings });
    // Stepped to /a.raw: the previous photograph's frame is held until its first frame.
    useEditorStore.setState({ hasRenderedFirstFrame: false, holdingNativeFrame: true });
    vi.mocked(invoke).mockClear();
    const { unmount } = render(
      <ContextMenuProvider>
        <Editor onContextMenu={() => {}} transformWrapperRef={createRef<TransformWrapperHandle>()} />
      </ContextMenuProvider>
    );
    try {
      const payloads = () =>
        vi
          .mocked(invoke)
          .mock.calls.filter(([command]) => command === Invokes.UpdateWgpuTransform)
          .map(([, args]) => (args as { payload: Record<string, unknown> }).payload);
      await vi.waitFor(() => expect(payloads().some((p) => p.hold)).toBe(true));
      expect(payloads().find((p) => p.hold)?.path).toBe('/a.raw');
      // Its first frame is in: the placement applies at once, for no photograph in particular.
      act(() => useEditorStore.setState({ hasRenderedFirstFrame: true, holdingNativeFrame: false }));
      await vi.waitFor(() => expect(payloads().at(-1)?.hold).toBe(false));
      expect(payloads().at(-1)?.path).toBeNull();
    } finally {
      unmount();
      useEditorStore.setState({ hasRenderedFirstFrame: false, holdingNativeFrame: false });
      useSettingsStore.setState({ appSettings: null });
    }
  });

  it('draws the photograph beside the zoomed viewer on Linux, moved with it', () => {
    useSettingsStore.setState({ osPlatform: 'linux' });
    const ref = createRef<TransformWrapperHandle>();
    render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    const viewer = ref.current!.instance.contentComponent!;
    const pane = canvasProps.photoHost!;
    // Not inside the viewer (its canvases make WebKitGTK composite it), but
    // in the same box, below it.
    expect(pane).toBeInstanceOf(HTMLElement);
    expect(viewer.contains(pane)).toBe(false);
    expect(pane.parentElement).toBe(viewer.parentElement);
    expect(pane.compareDocumentPosition(viewer) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    act(() => ref.current!.setTransform(-120, -80, 4));
    expect(pane.style.transform).toBe(viewer.style.transform);
    expect(viewer.style.transform).toContain('scale(4)');
    // Composited while it moves, as the viewer, and painted at the zoom at rest.
    expect(pane.style.willChange).toBe('transform');
    act(() => vi.advanceTimersByTime(1000));
    expect(pane.style.willChange).toBe('');
  });

  it('keeps the photograph in the viewer on macOS and Windows', () => {
    useSettingsStore.setState({ osPlatform: 'macos' });
    const ref = createRef<TransformWrapperHandle>();
    render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    expect(canvasProps.photoHost).toBeNull();
  });

  it("asks for the frame of an animated zoom's end when the animation starts", () => {
    const ref = createRef<TransformWrapperHandle>();
    render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    act(() => ref.current!.zoomIn(Math.log(4), 200));
    // Still at the start of the animation…
    expect(ref.current!.instance.transformState.scale).toBe(1);
    expect(ref.current!.instance.targetTransformState.scale).toBeCloseTo(4);
    // …the preview already knows the size it ends at, without waiting for
    // the animation and the display size's settle (about 0.35 s).
    expect(useEditorStore.getState().displaySize).toEqual({ width: 1600, height: 1200 });
  });

  it("forgets the animation's end when another transform replaces it", () => {
    const ref = createRef<TransformWrapperHandle>();
    render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    act(() => ref.current!.zoomIn(Math.log(4), 200));
    act(() => ref.current!.setTransform(0, 0, 2));
    expect(ref.current!.instance.targetTransformState.scale).toBe(2);
    expect(ref.current!.instance.transformState.scale).toBe(2);
  });

  it("forgets the animation's end when a press stops it without moving", () => {
    const ref = createRef<TransformWrapperHandle>();
    render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    act(() => ref.current!.zoomIn(Math.log(4), 200));
    const wrapper = ref.current!.instance.wrapperComponent!;
    // A middle-button press stops the animation where it is; nothing moves.
    act(() => {
      fireEvent.pointerDown(wrapper, { pointerType: 'mouse', button: 1, pointerId: 1, clientX: 10, clientY: 10 });
      fireEvent.pointerUp(wrapper, { pointerType: 'mouse', button: 1, pointerId: 1, clientX: 10, clientY: 10 });
    });
    expect(ref.current!.instance.targetTransformState).toEqual(ref.current!.instance.transformState);
  });
  it.each(['curve', 'regionCurve', 'hue', 'saturation', 'luminance', 'grayMixer'] as const)(
    'gives %s the first drag without capturing, panning or click zooming',
    async (tatTarget) => {
      useEditorStore.setState({ tatTarget });
      const ref = createRef<TransformWrapperHandle>();
      const { container } = render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      const wrapper = ref.current!.instance.wrapperComponent!;
      const overlay = container.querySelector('[data-testid="targeted-adjustment"]')!;
      const viewerCapture = vi.spyOn(wrapper, 'setPointerCapture');
      const overlayCapture = vi.spyOn(overlay, 'setPointerCapture');
      const initial = { ...ref.current!.instance.transformState };
      await act(async () => {
        fireEvent.pointerDown(overlay, { button: 0, clientX: 100, clientY: 100 });
        fireEvent.pointerMove(overlay, { button: 0, clientX: 150, clientY: 80 });
        fireEvent.pointerUp(overlay, { button: 0, clientX: 150, clientY: 80 });
        fireEvent.click(overlay);
      });
      expect(overlayCapture).toHaveBeenCalled();
      expect(invoke).toHaveBeenCalledWith(
        tatTarget === 'curve' || tatTarget === 'regionCurve' ? 'sample_curve_input' : 'sample_preview_white_balance',
        expect.objectContaining({ path: '/a.raw' })
      );
      expect(viewerCapture).not.toHaveBeenCalled();
      expect(ref.current!.instance.transformState).toEqual(initial);
      expect(ref.current!.instance.targetTransformState).toEqual(initial);
      expect(wrapper.style.cursor).toBe('ns-resize');
    }
  );

  it('places and drags a sample point without panning or click zooming the viewer', async () => {
    useSamplePointsStore.getState().setPlacing(true);
    const ref = createRef<TransformWrapperHandle>();
    const { container } = render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    const wrapper = ref.current!.instance.wrapperComponent!;
    const layer = container.querySelector<HTMLElement>('[data-testid="sample-point-layer"]')!;
    expect(layer).not.toBeNull();
    vi.spyOn(layer, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 400, 300));
    const viewerCapture = vi.spyOn(wrapper, 'setPointerCapture');
    const initial = { ...ref.current!.instance.transformState };
    await act(async () => {
      fireEvent.pointerDown(layer, { button: 0, pointerId: 1, clientX: 100, clientY: 75 });
      fireEvent.pointerMove(layer, { button: 0, pointerId: 1, clientX: 200, clientY: 150 });
      fireEvent.pointerUp(layer, { button: 0, pointerId: 1, clientX: 200, clientY: 150 });
      fireEvent.click(layer, { button: 0, clientX: 200, clientY: 150 });
    });
    const placed = pointsOf(useSamplePointsStore.getState(), '/a.raw');
    expect(placed).toEqual([{ id: 1, x: 0.5, y: 0.5 }]);
    expect(viewerCapture).not.toHaveBeenCalled();
    expect(ref.current!.instance.transformState).toEqual(initial);
    expect(ref.current!.instance.targetTransformState).toEqual(initial);
    useSamplePointsStore.setState(useSamplePointsStore.getInitialState());
  });

  it('pans both side-by-side panes by a drag in the before pane, as in the after pane', () => {
    useUIStore.setState({ activeView: 'editor', activePanel: null });
    useEditorStore.setState({ splitView: true, splitOrientation: 'side-by-side' });
    // jsdom lays nothing out: each pane is the viewer's 400 x 300.
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(400);
    vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(300);
    const ref = createRef<TransformWrapperHandle>();
    const { container } = render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    const pane = container.querySelector('[data-testid="before-pane"]')!;
    expect(pane).toBeTruthy();
    act(() => ref.current!.setTransform(-400, -300, 4));
    // Separate acts: the viewer renders between the events, as it does
    // between real pointer events.
    act(() => {
      fireEvent.pointerDown(pane, { button: 0, clientX: 100, clientY: 100 });
    });
    act(() => {
      fireEvent.pointerMove(pane, { button: 0, clientX: 140, clientY: 80 });
    });
    act(() => {
      fireEvent.pointerUp(pane, { button: 0, clientX: 140, clientY: 80 });
    });
    // One transform for both panes: the drag moved it as in the after pane.
    expect(ref.current!.instance.transformState).toMatchObject({ positionX: -360, positionY: -320, scale: 4 });
    // Modifier drags belong to the edit's tools (straighten, crop pan): not
    // from the before pane.
    act(() => {
      fireEvent.pointerDown(pane, { button: 0, shiftKey: true, clientX: 100, clientY: 100 });
    });
    act(() => {
      fireEvent.pointerMove(pane, { button: 0, shiftKey: true, clientX: 160, clientY: 100 });
    });
    act(() => {
      fireEvent.pointerUp(pane, { button: 0, shiftKey: true, clientX: 160, clientY: 100 });
    });
    expect(ref.current!.instance.transformState).toMatchObject({ positionX: -360, positionY: -320 });
    expect(useEditorStore.getState().adjustments.rotation ?? 0).toBe(0);
  });

  it('zooms both side-by-side panes about the point clicked in the before pane', () => {
    useUIStore.setState({ activeView: 'editor', activePanel: null });
    // 100 % of this photograph is 2x its 400 px fit.
    useEditorStore.setState({
      splitView: true,
      splitOrientation: 'side-by-side',
      originalSize: { width: 800, height: 600 } as never
    });
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(400);
    vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(300);
    const ref = createRef<TransformWrapperHandle>();
    const { container } = render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    const pane = container.querySelector('[data-testid="before-pane"]')!;
    // The pane sits left of the after pane, each 400 px wide.
    vi.spyOn(pane, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 400, 300));
    act(() => {
      fireEvent.pointerDown(pane, { button: 0, clientX: 100, clientY: 75 });
    });
    act(() => {
      fireEvent.pointerUp(pane, { button: 0, clientX: 100, clientY: 75 });
      fireEvent.click(pane, { button: 0, clientX: 100, clientY: 75 });
    });
    // 2x about the clicked point of the pane: that point stays where it is.
    expect(ref.current!.instance.targetTransformState).toMatchObject({ scale: 2, positionX: -100, positionY: -75 });
  });

  it('zooms about the nearest point inside the photograph on a click on empty canvas (ZOOM1)', () => {
    // A 400 x 300 photograph centred in an 800 x 300 viewer: 200 px of empty
    // canvas sit on each side of it (fit.offsetX = 200). 100 % is 2x that fit.
    useEditorStore.setState({ originalSize: { width: 800, height: 600 } as never });
    Object.assign(fit, {
      width: 400,
      height: 300,
      offsetX: 200,
      offsetY: 0,
      containerWidth: 800,
      containerHeight: 300
    });
    const size = (dim: 'clientWidth' | 'clientHeight') =>
      Object.defineProperty(HTMLElement.prototype, dim, {
        configurable: true,
        get: () => (dim === 'clientWidth' ? fit.containerWidth : fit.containerHeight)
      });
    size('clientWidth');
    size('clientHeight');
    const ref = createRef<TransformWrapperHandle>();
    render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    const wrapper = ref.current!.instance.wrapperComponent!;
    vi.spyOn(wrapper, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 800, 300));
    const click = (x: number, y: number) => {
      act(() => {
        fireEvent.pointerDown(wrapper, { button: 0, clientX: x, clientY: y });
      });
      act(() => {
        fireEvent.pointerUp(wrapper, { button: 0, clientX: x, clientY: y });
        fireEvent.click(wrapper, { button: 0, clientX: x, clientY: y });
      });
    };
    // Click in the empty canvas left of the photograph (basis point (100,150)
    // sits outside it). The zoom keeps the photograph edge (basis x = 200)
    // under the pointer; at 2x the photograph is exactly the viewer's 800 px
    // wide, so the view shows the photograph's width with no canvas beside it.
    click(100, 150);
    expect(ref.current!.instance.targetTransformState).toMatchObject({
      scale: 2,
      positionX: -400,
      positionY: -150
    });
    // A click inside the photograph keeps its own point fixed, as before.
    // The zoom-in click's one-shot guard must expire before the second click.
    act(() => {
      vi.advanceTimersByTime(1000);
      ref.current!.setTransform(0, 0, 1);
    });
    click(400, 150);
    expect(ref.current!.instance.targetTransformState).toMatchObject({
      scale: 2,
      positionX: -400,
      positionY: -150
    });
    delete (HTMLElement.prototype as { clientWidth?: number }).clientWidth;
    delete (HTMLElement.prototype as { clientHeight?: number }).clientHeight;
  });

  it('never pans past the photograph more than the viewer requires (ZOOM1)', () => {
    // The 400 x 300 photograph centred in an 800 x 300 viewer.
    Object.assign(fit, {
      width: 400,
      height: 300,
      offsetX: 200,
      offsetY: 0,
      containerWidth: 800,
      containerHeight: 300
    });
    for (const dim of ['clientWidth', 'clientHeight'] as const)
      Object.defineProperty(HTMLElement.prototype, dim, {
        configurable: true,
        get: () => (dim === 'clientWidth' ? fit.containerWidth : fit.containerHeight)
      });
    const ref = createRef<TransformWrapperHandle>();
    render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    const state = () => ref.current!.instance.transformState;
    // 3x: the photograph is 1200 x 900 on screen, wider and taller than the
    // viewer. Its left edge sits at 600 + x: at most 0, so no canvas shows
    // left of it (the old viewer-wide bound allowed x = 0, 600 px of canvas).
    act(() => ref.current!.setTransform(0, 0, 3));
    expect(state()).toMatchObject({ positionX: -600, positionY: 0, scale: 3 });
    // Far right/down: the photograph's right/bottom edge stops at the viewer's
    // edge (1800 + x >= 800, 900 + y >= 300).
    act(() => ref.current!.setTransform(-5000, -5000, 3));
    expect(state()).toMatchObject({ positionX: -1000, positionY: -600, scale: 3 });
    // 1.5x: the photograph is 600 px wide, narrower than the 800 px viewer, so
    // it stays centred there (but fills the height 450 > 300 and pans).
    act(() => ref.current!.setTransform(300, -300, 1.5));
    expect(state()).toMatchObject({ positionX: -200, positionY: -150, scale: 1.5 });
    delete (HTMLElement.prototype as { clientWidth?: number }).clientWidth;
    delete (HTMLElement.prototype as { clientHeight?: number }).clientHeight;
  });

  describe('bounds follow the photograph (ZOOM1 review)', () => {
    // A 500 x 300 photograph centred in an 800 x 300 viewer (150 px of canvas each side).
    const setUp = () => {
      Object.assign(fit, {
        width: 500,
        height: 300,
        offsetX: 150,
        offsetY: 0,
        containerWidth: 800,
        containerHeight: 300
      });
      for (const dim of ['clientWidth', 'clientHeight'] as const)
        Object.defineProperty(HTMLElement.prototype, dim, {
          configurable: true,
          get: () => (dim === 'clientWidth' ? fit.containerWidth : fit.containerHeight)
        });
    };
    afterEach(() => {
      // The shared fit back to the file's default for the tests that follow.
      Object.assign(fit, {
        width: 400,
        height: 300,
        offsetX: 0,
        offsetY: 0,
        containerWidth: 400,
        containerHeight: 300
      });
      delete (HTMLElement.prototype as { clientWidth?: number }).clientWidth;
      delete (HTMLElement.prototype as { clientHeight?: number }).clientHeight;
    });

    it('moves an empty-canvas click zoom smoothly and monotonically to the photograph edge (ZOOM1, ZOOMSM1)', () => {
      setUp();
      // 100 % of this photograph is 2x its 500 px fit.
      useEditorStore.setState({ originalSize: { width: 1000, height: 600 } as never });
      const frames: FrameRequestCallback[] = [];
      vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => frames.push(cb));
      vi.spyOn(performance, 'now').mockReturnValue(1000);
      const ref = createRef<TransformWrapperHandle>();
      render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      const wrapper = ref.current!.instance.wrapperComponent!;
      vi.spyOn(wrapper, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 800, 300));
      act(() => {
        fireEvent.pointerDown(wrapper, { button: 0, clientX: 50, clientY: 150 });
      });
      act(() => {
        fireEvent.pointerUp(wrapper, { button: 0, clientX: 50, clientY: 150 });
        fireEvent.click(wrapper, { button: 0, clientX: 50, clientY: 150 });
      });
      // The destination: 2x, the photograph's left edge at the viewer's (x = -300).
      expect(ref.current!.instance.targetTransformState).toMatchObject({ scale: 2, positionX: -300 });
      const step = frames.at(-1)!;
      const leftEdge = (state = ref.current!.instance.transformState) => 150 * state.scale + state.positionX;
      const rightEdge = (state = ref.current!.instance.transformState) => 650 * state.scale + state.positionX;
      let prevLeft = 150;
      let progress = 0;
      for (const t of [0.05, 0.1, 0.2, 0.264, 0.4, 0.7, 1]) {
        act(() => step(1000 + 250 * t));
        const state = ref.current!.instance.transformState;
        const edge = leftEdge(state);
        // Smoothly shrinks the initial 150 px margin down to 0 without
        // overshooting, snapping, or reversing direction.
        expect(edge).toBeLessThanOrEqual(prevLeft + 1e-6);
        expect(edge).toBeGreaterThanOrEqual(-1e-6);
        expect(rightEdge(state)).toBeGreaterThanOrEqual(650 - 1e-6);
        prevLeft = edge;
        progress = state.scale;
      }
      expect(prevLeft).toBeCloseTo(0, 6);
      expect(progress).toBeCloseTo(2);
    });

    it('holds the view in place to the photograph again when the viewer widens', () => {
      setUp();
      const ref = createRef<TransformWrapperHandle>();
      const view = render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      // 3x panned to the photograph's left edge: 450 + x = 0 -> x = -450.
      act(() => ref.current!.setTransform(-450, 0, 3));
      expect(ref.current!.instance.transformState.positionX).toBe(-450);
      // The viewer widens to 1000 px: the photograph (fitted by height) moves
      // inward by 100 px, its left edge now at 3 * 250 + x.
      Object.assign(fit, { offsetX: 250, containerWidth: 1000 });
      act(() => view.rerender(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />));
      expect(ref.current!.instance.transformState).toMatchObject({ positionX: -750, scale: 3 });
    });

    it("bounds the view by the crop tool's whole frame while cropping, held in place when it opens", () => {
      setUp();
      useEditorStore.setState({ originalSize: { width: 4000, height: 3000 } as never });
      useUIStore.setState({ activeView: 'editor', activePanel: null });
      const ref = createRef<TransformWrapperHandle>();
      const view = render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      // Develop: the 500 px crop's left edge at the viewer's edge (3 * 150 + x = 0).
      act(() => ref.current!.setTransform(5000, 0, 3));
      expect(ref.current!.instance.transformState.positionX).toBe(-450);
      // The crop tool shows the whole 4:3 frame in its own box, centred in the
      // 800 x 300 viewer: narrower than the crop, so the view moves in place.
      useUIStore.setState({ activePanel: 'crop' as never });
      act(() => view.rerender(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />));
      const box = cropModeBox(800, 300, 4000, 3000, cropModeMarginPx(800, 300, 0));
      const left = (800 - box.width) / 2;
      expect(ref.current!.instance.transformState.positionX).toBeCloseTo(-3 * left);
      act(() => ref.current!.setTransform(-5000, 0, 3));
      expect(ref.current!.instance.transformState.positionX).toBeCloseTo(800 - 3 * (left + box.width));
      useUIStore.setState({ activePanel: null });
    });
  });

  describe('camera preview (Shift+\\)', () => {
    const rotated = { ...INITIAL_ADJUSTMENTS, rotation: 5 };

    beforeEach(() => {
      useEditorStore.setState({
        selectedImage: { path: '/a.raw', width: 4000, height: 3000, isReady: true, isRaw: true } as never,
        adjustments: rotated,
        cameraPreview: null
      });
      // Develop, where the camera preview can be on (its guard ends it elsewhere).
      useUIStore.setState({ activeView: 'editor', activePanel: null });
    });

    /** Cmd-double-click (resets crop and straighten), Shift-drag
     * (straightens), a drag (pans) and a click and pinch (zoom). */
    function editGestures(target: Element) {
      act(() => {
        for (let i = 0; i < 2; i++) {
          fireEvent.pointerDown(target, { button: 0, metaKey: true, clientX: 60, clientY: 60 });
          fireEvent.pointerUp(target, { button: 0, metaKey: true, clientX: 60, clientY: 60 });
        }
      });
      act(() => {
        fireEvent.pointerDown(target, { button: 0, shiftKey: true, clientX: 50, clientY: 50 });
        fireEvent.pointerMove(target, { button: 0, shiftKey: true, clientX: 250, clientY: 120 });
        fireEvent.pointerUp(target, { button: 0, shiftKey: true, clientX: 250, clientY: 120 });
      });
      act(() => {
        fireEvent.pointerDown(target, { button: 0, clientX: 50, clientY: 50 });
        fireEvent.pointerMove(target, { button: 0, clientX: 150, clientY: 120 });
        fireEvent.pointerUp(target, { button: 0, clientX: 150, clientY: 120 });
        fireEvent.click(target, { button: 0, clientX: 150, clientY: 120 });
        fireEvent.wheel(target, { deltaY: -100, clientX: 100, clientY: 100, ctrlKey: true });
      });
    }

    it('leaves the hidden edit inert: no Cmd-double-click reset, Shift-drag straighten, pan or zoom', () => {
      const ref = createRef<TransformWrapperHandle>();
      const { container } = render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      act(() => useEditorStore.getState().setEditor({ cameraPreview: { path: '/a.raw' } }));
      const blocker = container.querySelector('.studio-camera-preview-blocker')!;
      expect(blocker).toBeTruthy();
      expect(container.querySelector('[data-bench-id="camera-preview"]')?.textContent).toContain('Camera preview');
      const transform = { ...ref.current!.instance.transformState };
      editGestures(blocker);
      expect(useEditorStore.getState().adjustments).toBe(rotated);
      expect(ref.current!.instance.transformState).toEqual(transform);
      // The same gestures reach the edit once it is back (the test sees them).
      act(() => useEditorStore.getState().setEditor({ cameraPreview: null }));
      expect(container.querySelector('.studio-camera-preview-blocker')).toBeNull();
      editGestures(ref.current!.instance.wrapperComponent!);
      expect(useEditorStore.getState().adjustments.rotation).not.toBe(5);
    });

    it("places the camera JPEG natively in the viewer to fit, whatever the edit's zoom", async () => {
      vi.useRealTimers();
      vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => setTimeout(() => callback(0), 0));
      vi.stubGlobal('cancelAnimationFrame', (id: number) => clearTimeout(id));
      vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
        left: 10,
        top: 20,
        width: 400,
        height: 300,
        right: 410,
        bottom: 320,
        x: 10,
        y: 20
      } as DOMRect);
      useEditorStore.setState({ hasRenderedFirstFrame: true });
      const transforms = () =>
        vi
          .mocked(invoke)
          .mock.calls.filter(([command]) => command === 'update_wgpu_transform')
          .map(([, args]) => (args as { payload: { width: number; viewerArea: number[] } }).payload);
      const ref = createRef<TransformWrapperHandle>();
      const { unmount } = render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      await vi.waitFor(() => expect(transforms().length).toBeGreaterThan(0));
      const dpr = window.devicePixelRatio || 1;
      const area = [10 * dpr, 20 * dpr, 400 * dpr, 300 * dpr];
      expect(transforms().at(-1)!.viewerArea).toEqual(area);
      // Zoomed in, the edit's frame is larger than the viewer; the camera
      // preview's area (where the native display fits it) stays the viewer.
      act(() => ref.current!.setTransform(0, 0, 3));
      await vi.waitFor(() => expect(transforms().at(-1)!.width).toBeCloseTo(1200 * dpr));
      act(() => useEditorStore.getState().setEditor({ cameraPreview: { path: '/a.raw' } }));
      await new Promise((resolve) => setTimeout(resolve, 20));
      expect(transforms().at(-1)!.viewerArea).toEqual(area);
      // No frame or sync left running after the test (real timers).
      unmount();
      await new Promise((resolve) => setTimeout(resolve, 50));
    });
  });

  it('keeps middle-button pan available while targeting', () => {
    useEditorStore.setState({ tatTarget: 'curve' });
    const ref = createRef<TransformWrapperHandle>();
    const { container } = render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    const wrapper = ref.current!.instance.wrapperComponent!;
    const overlay = container.querySelector('[data-testid="targeted-adjustment"]')!;
    const capture = vi.spyOn(wrapper, 'setPointerCapture');
    fireEvent.pointerDown(overlay, { button: 1, clientX: 100, clientY: 100 });
    expect(capture).toHaveBeenCalled();
    expect(wrapper.style.cursor).toBe('grabbing');
    fireEvent.pointerUp(overlay, { button: 1, clientX: 100, clientY: 100 });
    expect(wrapper.style.cursor).toBe('ns-resize');
  });

  it.each([false, true])('keeps wheel zoom available while targeting (trackpad pinch: %s)', (ctrlKey) => {
    useEditorStore.setState({ tatTarget: 'curve' });
    const ref = createRef<TransformWrapperHandle>();
    render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    const wrapper = ref.current!.instance.wrapperComponent!;
    fireEvent.wheel(wrapper, { deltaY: -100, clientX: 100, clientY: 100, ctrlKey });
    expect(ref.current!.instance.transformState.scale).toBeGreaterThan(1);
  });

  it('keeps the magnification and the centred detail when the before pane halves the viewer', () => {
    // 4000 × 3000 photo shown in an 800 × 300 viewer: fitted by height, 400 × 300 centred.
    Object.assign(fit, {
      width: 400,
      height: 300,
      offsetX: 200,
      offsetY: 0,
      containerWidth: 800,
      containerHeight: 300
    });
    const size = (dim: 'clientWidth' | 'clientHeight') =>
      Object.defineProperty(HTMLElement.prototype, dim, {
        configurable: true,
        get: () => (dim === 'clientWidth' ? fit.containerWidth : fit.containerHeight)
      });
    size('clientWidth');
    size('clientHeight');
    const ref = createRef<TransformWrapperHandle>();
    const view = render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
    // Zoom to 3x with the photo point (0.4, 0.3) at the viewer's centre.
    // (The detail is one the zoomed photograph can centre: at 3x the 800 px
    // viewer shows only 267 photo px, so it stays inside the photograph.)
    const [a, b] = [0.4, 0.3];
    act(() => ref.current!.setTransform(400 - 3 * (200 + a * 400), 150 - 3 * (0 + b * 300), 3));
    expect(ref.current!.instance.transformState.scale).toBe(3);
    // The before pane opens: the layout flips first, the viewer's new size arrives after it.
    act(() => useEditorStore.setState({ splitView: true, splitOrientation: 'side-by-side' } as never));
    Object.assign(fit, { width: 400, height: 150, offsetX: 0, offsetY: 0, containerWidth: 400, containerHeight: 150 });
    act(() => view.rerender(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />));
    const { scale, positionX, positionY } = ref.current!.instance.transformState;
    // CSS pixels per photo pixel stay: 400 px wide before, 400 px wide now (the fit's width is unchanged).
    expect(scale).toBeCloseTo(3);
    // The same photo point still sits at the new viewer's centre.
    expect((fit.containerWidth / 2 - positionX) / scale / fit.width).toBeCloseTo(a);
    expect((fit.containerHeight / 2 - positionY) / scale / fit.height).toBeCloseTo(b);
    // The pane closes again: back to the first framing.
    act(() => useEditorStore.setState({ splitView: false } as never));
    Object.assign(fit, {
      width: 400,
      height: 300,
      offsetX: 200,
      offsetY: 0,
      containerWidth: 800,
      containerHeight: 300
    });
    act(() => view.rerender(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />));
    const back = ref.current!.instance.transformState;
    expect(back.scale).toBeCloseTo(3);
    expect((400 - back.positionX) / back.scale - 200).toBeCloseTo(a * 400);
    expect((150 - back.positionY) / back.scale).toBeCloseTo(b * 300);
    delete (HTMLElement.prototype as { clientWidth?: number }).clientWidth;
    delete (HTMLElement.prototype as { clientHeight?: number }).clientHeight;
  });

  describe('pan clamp (ZOOM1R)', () => {
    const setUp = () => {
      // 400 x 300 photo centred in an 800 x 300 viewer (200 px canvas on each side).
      Object.assign(fit, {
        width: 400,
        height: 300,
        offsetX: 200,
        offsetY: 0,
        containerWidth: 800,
        containerHeight: 300
      });
      for (const dim of ['clientWidth', 'clientHeight'] as const)
        Object.defineProperty(HTMLElement.prototype, dim, {
          configurable: true,
          get: () => (dim === 'clientWidth' ? fit.containerWidth : fit.containerHeight)
        });
    };

    afterEach(() => {
      Object.assign(fit, {
        width: 400,
        height: 300,
        offsetX: 0,
        offsetY: 0,
        containerWidth: 400,
        containerHeight: 300
      });
      delete (HTMLElement.prototype as { clientWidth?: number }).clientWidth;
      delete (HTMLElement.prototype as { clientHeight?: number }).clientHeight;
      useSettingsStore.setState({ appSettings: null });
    });

    it('stops trackpad scroll hard at each edge without spring-back or moving a locked axis', () => {
      setUp();
      const rafCalls: FrameRequestCallback[] = [];
      vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
        rafCalls.push(cb);
        return rafCalls.length;
      });
      useSettingsStore.setState({ appSettings: { canvasInputMode: 'trackpad', keybinds: {} } as AppSettings });
      const ref = createRef<TransformWrapperHandle>();
      render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      const wrapper = ref.current!.instance.wrapperComponent!;
      const state = () => ref.current!.instance.transformState;

      // At 3x: photo is 1200 x 900. Bounds: x in [-1000, -600], y in [-600, 0].
      act(() => ref.current!.setTransform(-800, -300, 3));
      rafCalls.length = 0;

      // Scroll past right edge (negative deltaX moves positionX positive toward maxX = -600).
      act(() => {
        fireEvent.wheel(wrapper, { deltaX: -500, deltaY: 0 });
      });
      expect(state()).toMatchObject({ positionX: -600, positionY: -300, scale: 3 });

      // Scroll past left edge (minX = -1000).
      act(() => {
        fireEvent.wheel(wrapper, { deltaX: 900, deltaY: 0 });
      });
      expect(state()).toMatchObject({ positionX: -1000, positionY: -300, scale: 3 });

      // Scroll past top edge (maxY = 0) and bottom edge (minY = -600).
      act(() => {
        fireEvent.wheel(wrapper, { deltaX: 0, deltaY: -500 });
      });
      expect(state()).toMatchObject({ positionX: -1000, positionY: 0, scale: 3 });
      act(() => {
        fireEvent.wheel(wrapper, { deltaX: 0, deltaY: 900 });
      });
      expect(state()).toMatchObject({ positionX: -1000, positionY: -600, scale: 3 });

      // No spring-back timer or physics loop scheduled.
      expect(rafCalls.length).toBe(0);
      act(() => vi.advanceTimersByTime(500));
      expect(rafCalls.length).toBe(0);
      expect(state()).toMatchObject({ positionX: -1000, positionY: -600, scale: 3 });

      // At 1.5x: photo is 600 x 450 in 800 x 300 viewer -> X is locked at -200, Y in [-150, 0].
      act(() => ref.current!.setTransform(-200, -75, 1.5));
      rafCalls.length = 0;
      act(() => {
        fireEvent.wheel(wrapper, { deltaX: -200, deltaY: -200 });
      });
      expect(state()).toMatchObject({ positionX: -200, positionY: 0, scale: 1.5 });
      expect(rafCalls.length).toBe(0);
    });

    it('stops mouse drag and momentum hard at each edge without spring-back or moving a locked axis', () => {
      setUp();
      const rafCalls: FrameRequestCallback[] = [];
      vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
        rafCalls.push(cb);
        return rafCalls.length;
      });
      let now = 1000;
      vi.spyOn(performance, 'now').mockImplementation(() => now);
      const ref = createRef<TransformWrapperHandle>();
      render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      const wrapper = ref.current!.instance.wrapperComponent!;
      const state = () => ref.current!.instance.transformState;

      // At 3x: bounds x in [-1000, -600], y in [-600, 0].
      act(() => ref.current!.setTransform(-800, -300, 3));
      rafCalls.length = 0;

      // Drag past maxX (-600) and maxY (0).
      act(() => {
        fireEvent.pointerDown(wrapper, { button: 0, pointerId: 1, clientX: 100, clientY: 100 });
      });
      now += 16;
      act(() => {
        fireEvent.pointerMove(wrapper, { button: 0, pointerId: 1, clientX: 600, clientY: 600 });
      });
      expect(state()).toMatchObject({ positionX: -600, positionY: 0, scale: 3 });

      // Drag past minX (-1000) and minY (-600).
      now += 16;
      act(() => {
        fireEvent.pointerMove(wrapper, { button: 0, pointerId: 1, clientX: -400, clientY: -400 });
      });
      expect(state()).toMatchObject({ positionX: -1000, positionY: -600, scale: 3 });

      // Release from inside bounds with diagonal velocity toward minX (-1000) and minY (-600):
      // coast hits minX during physics, stops X at -1000 while Y keeps moving until rest.
      act(() => ref.current!.setTransform(-960, -300, 3));
      rafCalls.length = 0;
      act(() => {
        fireEvent.pointerDown(wrapper, { button: 0, pointerId: 1, clientX: 200, clientY: 200 });
      });
      now += 16;
      act(() => {
        fireEvent.pointerMove(wrapper, { button: 0, pointerId: 1, clientX: 180, clientY: 192 });
      });
      now += 16;
      act(() => {
        fireEvent.pointerMove(wrapper, { button: 0, pointerId: 1, clientX: 170, clientY: 184 });
      });
      expect(state()).toMatchObject({ positionX: -990, positionY: -316, scale: 3 });
      act(() => {
        fireEvent.pointerUp(wrapper, { button: 0, pointerId: 1, clientX: 170, clientY: 184 });
      });
      expect(rafCalls.length).toBeGreaterThan(0);

      // Step through the X edge hit and all the way to rest.
      let yAfterHit = state().positionY;
      let hitXEdge = false;
      for (let i = 0; i < 600 && rafCalls.length > 0; i++) {
        const step = rafCalls.at(-1)!;
        rafCalls.length = 0;
        now += 16;
        act(() => step(now));
        if (!hitXEdge && state().positionX === -1000) {
          hitXEdge = true;
          yAfterHit = state().positionY;
          expect(yAfterHit).toBeGreaterThan(-600);
        }
      }
      expect(hitXEdge).toBe(true);
      expect(rafCalls.length).toBe(0);
      expect(state().positionX).toBe(-1000);
      expect(state().positionY).toBeLessThan(yAfterHit);
      expect(state().positionY).toBeGreaterThanOrEqual(-600);

      // Drag against minX (-1000), pull back slightly, and release: momentum must not pull back toward the edge.
      act(() => ref.current!.setTransform(-960, -300, 3));
      rafCalls.length = 0;
      act(() => {
        fireEvent.pointerDown(wrapper, { button: 0, pointerId: 1, clientX: 200, clientY: 200 });
      });
      now += 16;
      act(() => {
        fireEvent.pointerMove(wrapper, { button: 0, pointerId: 1, clientX: 50, clientY: 200 });
      });
      expect(state()).toMatchObject({ positionX: -1000, positionY: -300, scale: 3 });
      now += 16;
      act(() => {
        fireEvent.pointerMove(wrapper, { button: 0, pointerId: 1, clientX: 60, clientY: 200 });
      });
      expect(state()).toMatchObject({ positionX: -990, positionY: -300, scale: 3 });
      act(() => {
        fireEvent.pointerUp(wrapper, { button: 0, pointerId: 1, clientX: 60, clientY: 200 });
      });
      for (let i = 0; i < 600 && rafCalls.length > 0; i++) {
        const step = rafCalls.at(-1)!;
        rafCalls.length = 0;
        now += 16;
        act(() => step(now));
      }
      expect(state().positionX).toBeGreaterThanOrEqual(-990);

      // At 1.5x: X is locked at -200, Y in [-150, 0]. Dragging horizontally must not move X.
      act(() => ref.current!.setTransform(-200, -75, 1.5));
      rafCalls.length = 0;
      act(() => {
        fireEvent.pointerDown(wrapper, { button: 0, pointerId: 1, clientX: 100, clientY: 100 });
      });
      now += 16;
      act(() => {
        fireEvent.pointerMove(wrapper, { button: 0, pointerId: 1, clientX: 300, clientY: -100 });
      });
      expect(state()).toMatchObject({ positionX: -200, positionY: -150, scale: 1.5 });
      act(() => {
        fireEvent.pointerUp(wrapper, { button: 0, pointerId: 1, clientX: 300, clientY: -100 });
      });
      expect(state()).toMatchObject({ positionX: -200, positionY: -150, scale: 1.5 });
    });

    it('clamps an off-center locked axis back to center on wheel scroll (e.g. after viewer widens)', () => {
      setUp();
      useSettingsStore.setState({ appSettings: { canvasInputMode: 'trackpad', keybinds: {} } as AppSettings });
      const ref = createRef<TransformWrapperHandle>();
      render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      const wrapper = ref.current!.instance.wrapperComponent!;
      // At 1.5x in 800 x 300 viewer: X is locked at -200, Y in [-150, 0].
      // Simulate an off-center X left over from a narrower viewer before widening.
      act(() => {
        ref.current!.instance.transformState.scale = 1.5;
        ref.current!.instance.transformState.positionX = -120;
        ref.current!.instance.transformState.positionY = -75;
      });
      act(() => {
        fireEvent.wheel(wrapper, { deltaX: 0, deltaY: 20 });
      });
      expect(ref.current!.instance.transformState).toMatchObject({ positionX: -200, positionY: -95, scale: 1.5 });
    });
  });

  describe('smooth anchor-preserving zoom (ZOOMSM1)', () => {
    const withMargins = (photo: {
      width: number;
      height: number;
      offsetX: number;
      offsetY: number;
      containerWidth: number;
      containerHeight: number;
    }) => {
      Object.assign(fit, { ...photo, scale: photo.width / 4000 });
      for (const dim of ['clientWidth', 'clientHeight'] as const)
        Object.defineProperty(HTMLElement.prototype, dim, {
          configurable: true,
          get: () => (dim === 'clientWidth' ? fit.containerWidth : fit.containerHeight)
        });
    };

    afterEach(() => {
      Object.assign(fit, {
        width: 400,
        height: 300,
        scale: 0.1,
        offsetX: 0,
        offsetY: 0,
        containerWidth: 400,
        containerHeight: 300
      });
      delete (HTMLElement.prototype as { clientWidth?: number }).clientWidth;
      delete (HTMLElement.prototype as { clientHeight?: number }).clientHeight;
      useSettingsStore.setState({ appSettings: null });
    });

    it('keeps the cursor point fixed within 1 device px on every wheel and pinch step (portrait & proof margin)', () => {
      // Portrait 524 x 787 photo in 1100 x 787 viewer (288 px side margins, Retina 2x).
      withMargins({ width: 524, height: 787, offsetX: 288, offsetY: 0, containerWidth: 1100, containerHeight: 787 });
      useSettingsStore.setState({ appSettings: { canvasInputMode: 'mouse', keybinds: {} } as AppSettings });
      const ref = createRef<TransformWrapperHandle>();
      render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      const wrapper = ref.current!.instance.wrapperComponent!;
      vi.spyOn(wrapper, 'getBoundingClientRect').mockReturnValue(new DOMRect(340, 80, 1100, 787));

      const anchorLocal = { x: 288 + 0.28 * 524, y: 0.32 * 787 };
      const clientX = 340 + anchorLocal.x;
      const clientY = 80 + anchorLocal.y;

      // Wheel zoom IN across the portrait-width boundary and back OUT to Fit.
      for (let i = 0; i < 12; i++) {
        act(() => {
          fireEvent.wheel(wrapper, { deltaY: -80, clientX, clientY });
        });
        const s = ref.current!.instance.transformState;
        const landedX = s.positionX + anchorLocal.x * s.scale;
        const landedY = s.positionY + anchorLocal.y * s.scale;
        expect(Math.abs(landedX - anchorLocal.x) * 2).toBeLessThan(1);
        expect(Math.abs(landedY - anchorLocal.y) * 2).toBeLessThan(1);
      }
      expect(ref.current!.instance.transformState.scale).toBeGreaterThan(2.5);

      for (let i = 0; i < 12; i++) {
        act(() => {
          fireEvent.wheel(wrapper, { deltaY: 80, clientX, clientY });
        });
        const s = ref.current!.instance.transformState;
        const landedX = s.positionX + anchorLocal.x * s.scale;
        const landedY = s.positionY + anchorLocal.y * s.scale;
        expect(Math.abs(landedX - anchorLocal.x) * 2).toBeLessThan(1);
        expect(Math.abs(landedY - anchorLocal.y) * 2).toBeLessThan(1);
      }
      expect(ref.current!.instance.transformState.scale).toBeCloseTo(1, 5);
      expect(ref.current!.instance.transformState.positionX).toBeCloseTo(0, 5);
      expect(ref.current!.instance.transformState.positionY).toBeCloseTo(0, 5);

      // WebKit trackpad pinch about the same off-centre point.
      const gesture = (type: string, scale: number) => {
        const ev = new Event(type, { cancelable: true }) as Event & { scale: number; clientX: number; clientY: number };
        Object.assign(ev, { scale, clientX, clientY });
        return ev;
      };
      act(() => {
        wrapper.dispatchEvent(gesture('gesturestart', 1));
      });
      for (const sc of [1.2, 1.5, 2.0, 2.8, 2.0, 1.4, 1.0]) {
        act(() => {
          wrapper.dispatchEvent(gesture('gesturechange', sc));
        });
        const s = ref.current!.instance.transformState;
        const landedX = s.positionX + anchorLocal.x * s.scale;
        const landedY = s.positionY + anchorLocal.y * s.scale;
        expect(Math.abs(landedX - anchorLocal.x) * 2).toBeLessThan(1);
        expect(Math.abs(landedY - anchorLocal.y) * 2).toBeLessThan(1);
      }
    });

    it('keeps the clicked anchor fixed every frame on off-centre click zoom and moves monotonically back to Fit', () => {
      // Landscape photo with proof margins (1006 x 670 in 1100 x 787 viewer).
      withMargins({ width: 1006, height: 670, offsetX: 47, offsetY: 58.5, containerWidth: 1100, containerHeight: 787 });
      const frames: FrameRequestCallback[] = [];
      vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => frames.push(cb));
      let now = 1000;
      vi.spyOn(performance, 'now').mockImplementation(() => now);
      const ref = createRef<TransformWrapperHandle>();
      render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      const wrapper = ref.current!.instance.wrapperComponent!;
      vi.spyOn(wrapper, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 1100, 787));

      const anchor = { x: 47 + 0.12 * 1006, y: 58.5 + 0.15 * 670 };
      act(() => {
        fireEvent.pointerDown(wrapper, { button: 0, clientX: anchor.x, clientY: anchor.y });
        fireEvent.pointerUp(wrapper, { button: 0, clientX: anchor.x, clientY: anchor.y });
        fireEvent.click(wrapper, { button: 0, clientX: anchor.x, clientY: anchor.y });
      });
      const stepIn = frames.at(-1)!;
      for (const frac of [0.05, 0.15, 0.3, 0.5, 0.75, 1]) {
        act(() => stepIn(now + 250 * frac));
        const s = ref.current!.instance.transformState;
        expect(Math.abs(s.positionX + anchor.x * s.scale - anchor.x) * 2).toBeLessThan(1);
        expect(Math.abs(s.positionY + anchor.y * s.scale - anchor.y) * 2).toBeLessThan(1);
      }

      // Return from off-centre 2x to Fit: left & top edges move monotonically without overshooting Fit.
      now = 2000;
      act(() => ref.current!.resetTransform(200));
      const stepOut = frames.at(-1)!;
      const startState = ref.current!.instance.transformState;
      let prevLeft = startState.positionX + 47 * startState.scale;
      let prevTop = startState.positionY + 58.5 * startState.scale;
      for (const frac of [0.05, 0.15, 0.3, 0.5, 0.75, 0.9, 1]) {
        act(() => stepOut(now + 200 * frac));
        const s = ref.current!.instance.transformState;
        const left = s.positionX + 47 * s.scale;
        const top = s.positionY + 58.5 * s.scale;
        expect(left).toBeGreaterThanOrEqual(prevLeft - 1e-6);
        expect(left).toBeLessThanOrEqual(47 + 1e-6);
        expect(top).toBeGreaterThanOrEqual(prevTop - 1e-6);
        expect(top).toBeLessThanOrEqual(58.5 + 1e-6);
        prevLeft = left;
        prevTop = top;
      }
      expect(prevLeft).toBeCloseTo(47, 5);
      expect(prevTop).toBeCloseTo(58.5, 5);
    });

    it('does not let the 100 ms zoom settle debounce yank an active off-centre wheel zoom back to centre', () => {
      withMargins({ width: 1006, height: 670, offsetX: 47, offsetY: 58.5, containerWidth: 1100, containerHeight: 787 });
      useSettingsStore.setState({ appSettings: { canvasInputMode: 'mouse', keybinds: {} } as AppSettings });
      const ref = createRef<TransformWrapperHandle>();
      render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      const wrapper = ref.current!.instance.wrapperComponent!;
      vi.spyOn(wrapper, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 1100, 787));

      const anchor = { x: 320, y: 260 };
      act(() => {
        fireEvent.wheel(wrapper, { deltaY: -120, clientX: anchor.x, clientY: anchor.y });
      });
      // Advance past the 100 ms debounce so handleZoomed echoes scale back to editor.zoom.
      act(() => vi.advanceTimersByTime(110));
      // Immediately scroll further: the echo must not trigger a zoomToCenter animation.
      act(() => {
        fireEvent.wheel(wrapper, { deltaY: -120, clientX: anchor.x, clientY: anchor.y });
      });
      const s = ref.current!.instance.transformState;
      expect(ref.current!.instance.targetTransformState).toEqual(s);
      expect(Math.abs(s.positionX + anchor.x * s.scale - anchor.x) * 2).toBeLessThan(1);
      expect(Math.abs(s.positionY + anchor.y * s.scale - anchor.y) * 2).toBeLessThan(1);

      // Explicit Fit request (zoomRequests++) works even when editor.zoom is still 1 (<100 ms after wheel).
      act(() => {
        useEditorStore.setState((e) => ({ zoom: 1, zoomRequests: e.zoomRequests + 1 }));
      });
      expect(ref.current!.instance.targetTransformState).toMatchObject({ scale: 1, positionX: 0, positionY: 0 });
    });

    it('sends UpdateWgpuTransform in the same tick as applyTransform without waiting for an extra rAF', async () => {
      withMargins({ width: 400, height: 300, offsetX: 0, offsetY: 0, containerWidth: 400, containerHeight: 300 });
      vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(10, 20, 400, 300));
      useSettingsStore.setState({ osPlatform: 'macos', appSettings: { keybinds: {} } as AppSettings });
      useEditorStore.setState({ hasRenderedFirstFrame: true });
      const ref = createRef<TransformWrapperHandle>();
      render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      // Let the mount sync's resolved invoke finish before checking the transform call.
      await act(async () => {
        await Promise.resolve();
      });
      vi.mocked(invoke).mockClear();

      // Stub rAF never runs — UpdateWgpuTransform must still fire synchronously on applyTransform.
      act(() => ref.current!.setTransform(-100, -50, 2));
      const wgpuCalls = vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === Invokes.UpdateWgpuTransform);
      expect(wgpuCalls.length).toBe(1);
      expect((wgpuCalls[0][1] as { payload: { width: number; height: number } }).payload).toMatchObject({
        width: 800,
        height: 600
      });
      useEditorStore.setState({ hasRenderedFirstFrame: false });
    });

    it('hands a click zoom to the native display once and stops it where a press does (ZOOMEND1)', async () => {
      withMargins({ width: 400, height: 300, offsetX: 0, offsetY: 0, containerWidth: 400, containerHeight: 300 });
      vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 400, 300));
      const frames: FrameRequestCallback[] = [];
      vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => frames.push(cb));
      const now = 1000;
      vi.spyOn(performance, 'now').mockImplementation(() => now);
      useSettingsStore.setState({ osPlatform: 'macos', appSettings: { keybinds: {} } as AppSettings });
      useEditorStore.setState({ hasRenderedFirstFrame: true });
      const settle = () => act(async () => void (await Promise.resolve()));
      const sent = () =>
        vi
          .mocked(invoke)
          .mock.calls.filter(([command]) => command === Invokes.UpdateWgpuTransform)
          .map(([, args]) => (args as { payload: { width: number; zoom: { durationMs: number } | null } }).payload);
      const ref = createRef<TransformWrapperHandle>();
      render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
      const wrapper = ref.current!.instance.wrapperComponent!;
      try {
        await settle();
        vi.mocked(invoke).mockClear();
        const at = { button: 0, clientX: 100, clientY: 80 };
        act(() => {
          fireEvent.pointerDown(wrapper, at);
          fireEvent.pointerUp(wrapper, at);
          fireEvent.click(wrapper, at);
        });
        const target = ref.current!.instance.targetTransformState.scale;
        expect(target).toBeGreaterThan(1);
        const step = frames.at(-1)!;
        await settle();
        const zooms = () => sent().filter((payload) => payload.zoom);
        expect(zooms()).toHaveLength(1);
        expect(zooms()[0].width).toBeCloseTo(400 * target, 3);
        expect(zooms()[0].zoom!.durationMs).toBeGreaterThan(0);

        // The viewer's own frames send nothing that would stop it.
        const count = sent().length;
        for (const elapsed of [20, 60]) {
          act(() => step(now + elapsed));
          await settle();
        }
        expect(sent()).toHaveLength(count);

        // A press stops both at the viewer's place.
        act(() => {
          fireEvent.pointerDown(wrapper, at);
        });
        for (const frame of frames.splice(0)) act(() => frame(now + 70));
        await settle();
        const { scale } = ref.current!.instance.transformState;
        expect(scale).toBeLessThan(target);
        expect(sent().at(-1)).toMatchObject({ zoom: null });
        expect(sent().at(-1)!.width).toBeCloseTo(400 * scale, 3);
      } finally {
        useEditorStore.setState({ hasRenderedFirstFrame: false });
      }
    });
  });
});
