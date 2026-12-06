import { act, cleanup, render } from '@testing-library/react';
import '../../i18n';
import { createRef } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import Editor, { type TransformWrapperHandle } from './Editor';
import { useEditorStore } from '../../store/useEditorStore';
import { useUIStore } from '../../store/useUIStore';
import { Panel } from '../ui/AppProperties';
import { INITIAL_ADJUSTMENTS } from '../../utils/adjustments';
import type { Crop, PercentCrop } from 'react-image-crop';
import type { CropSelection } from './editor/cropSelection';

// The canvas is replaced; the test plays ReactCrop, which reports the crop
// it is first given as complete (componentDidUpdate).
type CanvasProps = {
  cropSelection: CropSelection;
  handleCropComplete(c: Crop, pc: PercentCrop): void;
  setCrop(c: Crop, pc: PercentCrop): void;
};
const canvas = vi.hoisted(() => ({ props: null as null | CanvasProps, renders: 0 }));
vi.mock('./editor/ImageCanvas', () => ({
  default: (props: CanvasProps) => {
    canvas.props = props;
    canvas.renders++;
    return null;
  }
}));
vi.mock('../../hooks/useImageRenderSize', () => ({
  useImageRenderSize: () => ({
    width: 400,
    height: 300,
    scale: 0.1,
    offsetX: 0,
    offsetY: 0,
    containerWidth: 400,
    containerHeight: 300,
    margin: 0
  })
}));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve(null)) }));

beforeEach(() => {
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
  useUIStore.setState({ activePanel: Panel.Adjustments });
  useEditorStore.setState({
    selectedImage: { path: '/a.raw', width: 4000, height: 3000, isReady: true } as never,
    adjustments: INITIAL_ADJUSTMENTS,
    history: [INITIAL_ADJUSTMENTS],
    historyIndex: 0,
    displaySize: { width: 400, height: 300 }
  });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it('opening the Crop tab on an uncropped photo is no edit (UXR4M-18)', () => {
  // Lightroom and Capture One change nothing until the frame is moved: no
  // History step, no edited badge, no sidecar write.
  render(<Editor onContextMenu={() => {}} transformWrapperRef={createRef<TransformWrapperHandle>()} />);
  act(() => useUIStore.setState({ activePanel: Panel.Crop }));
  // The whole frame is shown, and ReactCrop reports it as complete.
  const shown = canvas.props!.cropSelection.getState().crop as PercentCrop;
  expect([shown.x, shown.y, shown.width, shown.height]).toEqual([0, 0, 100, 100]);
  act(() => canvas.props!.handleCropComplete({ unit: 'px', x: 0, y: 0, width: 400, height: 300 }, shown));
  act(() => useUIStore.setState({ activePanel: Panel.Adjustments }));
  const state = useEditorStore.getState();
  expect(state.adjustments.crop).toBeNull();
  expect(state.history).toHaveLength(1);
  expect(state.historyIndex).toBe(0);
});

it('a ratio chosen in the Crop tab still writes its crop', () => {
  render(<Editor onContextMenu={() => {}} transformWrapperRef={createRef<TransformWrapperHandle>()} />);
  act(() => useUIStore.setState({ activePanel: Panel.Crop }));
  act(() => useEditorStore.getState().setEditor((s) => ({ ...s, adjustments: { ...s.adjustments, aspectRatio: 1 } })));
  const crop = useEditorStore.getState().adjustments.crop;
  expect(crop).not.toBeNull();
  expect(Math.round(crop!.width)).toBe(Math.round(crop!.height));
});

it('a frame moved in the Crop tab is an edit', () => {
  render(<Editor onContextMenu={() => {}} transformWrapperRef={createRef<TransformWrapperHandle>()} />);
  act(() => useUIStore.setState({ activePanel: Panel.Crop }));
  const moved: PercentCrop = { unit: '%', x: 10, y: 10, width: 80, height: 80 };
  act(() => canvas.props!.handleCropComplete({ unit: 'px', x: 40, y: 30, width: 320, height: 240 }, moved));
  expect(useEditorStore.getState().adjustments.crop).toMatchObject({ x: 400, y: 300, width: 3200, height: 2400 });
});

it('a drag step moves the frame without rendering the editor again (CRP1)', () => {
  render(<Editor onContextMenu={() => {}} transformWrapperRef={createRef<TransformWrapperHandle>()} />);
  act(() => useUIStore.setState({ activePanel: Panel.Crop }));
  const renders = canvas.renders;
  const step: PercentCrop = { unit: '%', x: 5, y: 5, width: 60, height: 60 };
  act(() => canvas.props!.setCrop({ unit: 'px', x: 20, y: 15, width: 240, height: 180 }, step));
  // The frame the crop tool shows follows the step; the recipe waits for
  // the release, and neither the editor nor the canvas rendered for it.
  expect(canvas.props!.cropSelection.getState().crop).toEqual(step);
  expect(useEditorStore.getState().adjustments.crop).toBeNull();
  expect(canvas.renders).toBe(renders);
});

it('switching photo with the Crop tool open keeps the next photo its own ratio and frame', () => {
  // A square crop on photo A must not be carried onto B (Lightroom browsing).
  const squareA = { unit: 'px' as const, x: 500, y: 0, width: 3000, height: 3000 };
  useEditorStore.setState({
    adjustments: { ...INITIAL_ADJUSTMENTS, aspectRatio: 1, crop: squareA },
    history: [{ ...INITIAL_ADJUSTMENTS, aspectRatio: 1, crop: squareA }]
  });
  render(<Editor onContextMenu={() => {}} transformWrapperRef={createRef<TransformWrapperHandle>()} />);
  act(() => useUIStore.setState({ activePanel: Panel.Crop }));
  const shownA = canvas.props!.cropSelection.getState().crop as PercentCrop;
  expect(Math.round(shownA.width)).toBe(75);

  // B: 3:2 frame with its own crop; then C: no crop and no ratio at all.
  const cropB = { unit: 'px' as const, x: 400, y: 300, width: 3000, height: 2000 };
  const adjustmentsB = { ...INITIAL_ADJUSTMENTS, aspectRatio: 1.5, crop: cropB };
  act(() =>
    useEditorStore.setState({
      selectedImage: { path: '/b.raw', width: 4000, height: 3000, isReady: true } as never,
      adjustments: adjustmentsB,
      history: [adjustmentsB],
      historyIndex: 0
    })
  );
  const shownB = canvas.props!.cropSelection.getState().crop as PercentCrop;
  expect([shownB.x, shownB.y, shownB.width, shownB.height].map(Math.round)).toEqual([10, 10, 75, 67]);
  expect(useEditorStore.getState().adjustments.aspectRatio).toBe(1.5);
  expect(useEditorStore.getState().adjustments.crop).toEqual(cropB);

  act(() =>
    useEditorStore.setState({
      selectedImage: { path: '/c.raw', width: 4000, height: 3000, isReady: true } as never,
      adjustments: INITIAL_ADJUSTMENTS,
      history: [INITIAL_ADJUSTMENTS],
      historyIndex: 0
    })
  );
  const shownC = canvas.props!.cropSelection.getState().crop as PercentCrop;
  expect([shownC.x, shownC.y, shownC.width, shownC.height].map(Math.round)).toEqual([0, 0, 100, 100]);
  expect(useEditorStore.getState().adjustments.aspectRatio).toBeNull();
  expect(useEditorStore.getState().adjustments.crop).toBeNull();
});
