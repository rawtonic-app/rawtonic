import { act, cleanup, fireEvent, render } from '@testing-library/react';
import '../../i18n';
import { createRef } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import Editor, { type TransformWrapperHandle } from './Editor';
import { useEditorStore } from '../../store/useEditorStore';
import { useSettingsStore } from '../../store/useSettingsStore';

// CLICKZOOM1: a click on the photograph does what Z does, at the clicked
// point: from fit to the level chosen last (100 % before any), else back.

/** The viewer and the photograph fitted into it, in CSS px. */
const layout = vi.hoisted(() => ({ width: 1200, height: 800, offsetX: 0, offsetY: 0, cw: 1200, ch: 800 }));
vi.mock('./editor/ImageCanvas', () => ({ default: () => null }));
vi.mock('../../hooks/useImageRenderSize', () => ({
  useImageRenderSize: () => ({
    width: layout.width,
    height: layout.height,
    scale: layout.width / 9504,
    offsetX: layout.offsetX,
    offsetY: layout.offsetY,
    containerWidth: layout.cw,
    containerHeight: layout.ch,
    margin: 0
  })
}));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve(null)) }));

const PHOTO = { width: 9504, height: 6336 };
let frames: FrameRequestCallback[] = [];

beforeEach(() => {
  Object.assign(layout, { width: 1200, height: 800, offsetX: 0, offsetY: 0, cw: 1200, ch: 800 });
  frames = [];
  vi.useFakeTimers();
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => frames.push(callback));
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
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockImplementation(() => layout.cw);
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockImplementation(() => layout.ch);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function open({
  dpr = 1,
  level,
  photo = PHOTO,
  settings = {}
}: { dpr?: number; level?: number; photo?: typeof PHOTO; settings?: object } = {}) {
  vi.stubGlobal('devicePixelRatio', dpr);
  useSettingsStore.setState({ appSettings: { viewerZoomLevel: level, ...settings } as never });
  useEditorStore.setState({
    selectedImage: { path: '/a.raw', ...photo, isReady: true } as never,
    originalSize: photo,
    displaySize: { width: layout.width, height: layout.height },
    zoom: 1
  });
  const ref = createRef<TransformWrapperHandle>();
  render(<Editor onContextMenu={() => {}} transformWrapperRef={ref} />);
  const viewer = ref.current!.instance.wrapperComponent!;
  return { viewer, at: () => ref.current!.instance.transformState };
}

/** Ends the animation under way and lets the viewer report its zoom. */
function settle() {
  act(() => {
    while (frames.length) frames.shift()!(performance.now() + 10_000);
  });
  act(() => {
    vi.advanceTimersByTime(500);
  });
}

function click(element: Element, x: number, y: number, init: object = {}) {
  fireEvent.click(element, { clientX: x, clientY: y, button: 0, ...init });
}

/** Screen pixels per photograph pixel. */
const magnification = (scale: number, dpr: number, imageWidth = PHOTO.width) =>
  (scale * layout.width * dpr) / imageWidth;

it.each([1, 2])('a click at fit shows one photo pixel per screen pixel (device pixel ratio %i)', (dpr) => {
  const { viewer, at } = open({ dpr });
  click(viewer, 300, 200);
  settle();
  const { scale, positionX, positionY } = at();
  expect(magnification(scale, dpr)).toBeCloseTo(1, 6);
  // The clicked point stays under the pointer.
  expect(positionX + 300 * scale).toBeCloseTo(300, 6);
  expect(positionY + 200 * scale).toBeCloseTo(200, 6);
});

it('ignores the old "zoom to 100 %" preference saved as off', () => {
  const { viewer, at } = open({ dpr: 2, settings: { zoomPhotoToPixelClick: false } });
  click(viewer, 600, 400);
  settle();
  expect(magnification(at().scale, 2)).toBeCloseTo(1, 6);
});

it.each([0.5, 2])('goes to the level chosen last (%f) and back to fit', (level) => {
  const { viewer, at } = open({ dpr: 2, level });
  click(viewer, 600, 400);
  settle();
  expect(magnification(at().scale, 2)).toBeCloseTo(level, 6);
  click(viewer, 100, 100);
  settle();
  expect(at()).toEqual({ scale: 1, positionX: 0, positionY: 0 });
  // Again the chosen level, at the point clicked now, not the view left.
  click(viewer, 900, 300);
  settle();
  const { scale, positionX } = at();
  expect(magnification(scale, 2)).toBeCloseTo(level, 6);
  expect(positionX + 900 * scale).toBeCloseTo(900, 6);
});

it('a photo smaller than the viewer: the level below fit, as Z, and back', () => {
  const photo = { width: 600, height: 400 };
  const { viewer, at } = open({ photo });
  click(viewer, 300, 200);
  settle();
  expect(magnification(at().scale, 1, photo.width)).toBeCloseTo(1, 6);
  expect(at().positionX).toBeCloseTo(300, 6); // centred
  expect(useEditorStore.getState().zoom).toBeCloseTo(0.5, 6);
  click(viewer, 600, 400);
  settle();
  expect(at().scale).toBe(1);
});

it('a press that barely moves is still a click', () => {
  const { viewer, at } = open({ dpr: 2 });
  fireEvent.pointerDown(viewer, { clientX: 100, clientY: 100, button: 0, pointerId: 1 });
  fireEvent.pointerUp(viewer, { clientX: 102, clientY: 101, button: 0, pointerId: 1 });
  click(viewer, 102, 101);
  settle();
  expect(magnification(at().scale, 2)).toBeCloseTo(1, 6);
});

it('counts the pixels of the crop', () => {
  const crop = { x: 0, y: 0, width: 4752, height: 3168 };
  useEditorStore.setState((s) => ({ adjustments: { ...s.adjustments, crop: crop as never } }));
  const { viewer, at } = open({ dpr: 2 });
  click(viewer, 600, 400);
  settle();
  expect(magnification(at().scale, 2, crop.width)).toBeCloseTo(1, 6);
  useEditorStore.setState((s) => ({ adjustments: { ...s.adjustments, crop: null } }));
});

it('a second click during the animation goes back to fit', () => {
  const { viewer, at } = open({ dpr: 2 });
  click(viewer, 300, 200);
  click(viewer, 300, 200);
  settle();
  expect(at()).toEqual({ scale: 1, positionX: 0, positionY: 0 });
});

it('a click beside the photograph keeps its nearest edge in view', () => {
  Object.assign(layout, { width: 1000, offsetX: 100, height: 667, offsetY: 66.5 });
  const { viewer, at } = open({ dpr: 2 });
  click(viewer, 20, 400);
  settle();
  const { scale, positionX } = at();
  expect(magnification(scale, 2)).toBeCloseTo(1, 6);
  // The photograph's left edge is at the viewer's left edge.
  expect(positionX + 100 * scale).toBeCloseTo(0, 6);
});

it('a drag is no click, and clicks with modifier keys do nothing', () => {
  const { viewer, at } = open({ dpr: 2 });
  fireEvent.pointerDown(viewer, { clientX: 100, clientY: 100, button: 0, pointerId: 1 });
  fireEvent.mouseDown(viewer, { clientX: 100, clientY: 100, button: 0 });
  fireEvent.pointerUp(viewer, { clientX: 140, clientY: 100, button: 0, pointerId: 1 });
  click(viewer, 140, 100);
  for (const key of ['shiftKey', 'ctrlKey', 'metaKey']) click(viewer, 140, 100, { [key]: true });
  settle();
  expect(at().scale).toBe(1);
});
