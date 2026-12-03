import '../../../i18n';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';
import { SamplePointLayer } from './SamplePointLayer';
import { pointsOf, useSamplePointsStore } from '../../../utils/samplePoints';
import { useScopeReferenceStore } from '../../../utils/scopeReference';

afterEach(() => {
  cleanup();
  useSamplePointsStore.setState(useSamplePointsStore.getInitialState());
  useScopeReferenceStore.setState(useScopeReferenceStore.getInitialState());
});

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

const setup = (visible = true) => {
  render(
    <SamplePointLayer path="/a.raw" box={{ left: 0, top: 0, width: 400, height: 300 }} scale={2} visible={visible} />
  );
  // The photo's box on screen, zoomed in twice.
  const layer = screen.queryByTestId('sample-point-layer');
  if (layer) layer.getBoundingClientRect = () => rect(100, 50, 800, 600);
  return layer;
};
const points = () => pointsOf(useSamplePointsStore.getState(), '/a.raw');

it('places a point where the photo is clicked and drags it until the release', () => {
  useSamplePointsStore.getState().setPlacing(true);
  const layer = setup()!;
  fireEvent.pointerDown(layer, { clientX: 300, clientY: 200, button: 0, pointerId: 1 });
  expect(points()).toEqual([{ id: 1, x: 0.25, y: 0.25 }]);
  fireEvent.pointerMove(layer, { clientX: 500, clientY: 350, pointerId: 1 });
  expect(points()).toEqual([{ id: 1, x: 0.5, y: 0.5 }]);
  fireEvent.pointerUp(layer, { pointerId: 1 });
  fireEvent.pointerMove(layer, { clientX: 700, clientY: 350, pointerId: 1 });
  expect(points()[0].x).toBe(0.5);
  // The marker sits at its place and keeps its size on screen.
  const marker = document.querySelector<HTMLElement>('[data-point="1"]')!;
  expect(marker.style.left).toBe('50%');
  expect(marker.style.transform).toContain('scale(0.5)');
});

it('removes a point with Alt and a press, or the selected one with Delete; Escape ends the tool', () => {
  useSamplePointsStore.getState().setPlacing(true);
  const layer = setup()!;
  fireEvent.pointerDown(layer, { clientX: 300, clientY: 200, button: 0, pointerId: 1 });
  fireEvent.pointerUp(layer, { pointerId: 1 });
  fireEvent.pointerDown(layer, { clientX: 500, clientY: 200, button: 0, pointerId: 2 });
  fireEvent.pointerUp(layer, { pointerId: 2 });
  expect(points().map((p) => p.id)).toEqual([1, 2]);
  fireEvent.pointerDown(document.querySelector('[data-point="1"]')!, { altKey: true, button: 0, pointerId: 3 });
  expect(points().map((p) => p.id)).toEqual([2]);
  act(() => {
    fireEvent.keyDown(window, { key: 'Delete' });
  });
  expect(points()).toEqual([]);
  act(() => {
    fireEvent.keyDown(window, { key: 'Escape' });
  });
  expect(useSamplePointsStore.getState().placing).toBe(false);
});

it("never deletes another photo's point: the selection is the photo's", () => {
  const store = useSamplePointsStore.getState();
  store.add('/a.raw', 0.2, 0.2);
  store.add('/b.raw', 0.7, 0.7);
  // Point 1 selected on b, then the photo is a again (this layer's).
  store.select('/b.raw', 1);
  store.setPlacing(true);
  setup();
  act(() => {
    fireEvent.keyDown(window, { key: 'Delete' });
  });
  expect(points()).toEqual([{ id: 1, x: 0.2, y: 0.2 }]);
  expect(pointsOf(useSamplePointsStore.getState(), '/b.raw')).toHaveLength(1);
});

it('catches no press while another canvas tool takes the photo', () => {
  useSamplePointsStore.getState().setPlacing(true);
  render(
    <SamplePointLayer
      path="/a.raw"
      box={{ left: 0, top: 0, width: 400, height: 300 }}
      scale={1}
      visible
      interactive={false}
    />
  );
  const layer = screen.getByTestId('sample-point-layer');
  expect(layer.style.pointerEvents).toBe('none');
  fireEvent.pointerDown(layer, { clientX: 300, clientY: 200, button: 0, pointerId: 1 });
  expect(points()).toEqual([]);
});

it('shows the markers without catching the pointer while the tool is off', () => {
  useSamplePointsStore.getState().add('/a.raw', 0.5, 0.5);
  const layer = setup()!;
  expect(layer.style.pointerEvents).toBe('none');
  expect(document.querySelector('[data-point="1"]')).not.toBeNull();
  cleanup();
  expect(setup(false)).toBeNull();
});

it('places, drags, and removes the reference sample point (×) on the reference photo', () => {
  useScopeReferenceStore.setState({ path: '/a.raw', name: 'a.raw', ready: false });
  useScopeReferenceStore.getState().setPlacingReference(true);
  const layer = setup()!;
  fireEvent.pointerDown(layer, { clientX: 300, clientY: 250, button: 0, pointerId: 1 });
  expect(useScopeReferenceStore.getState().referencePoint).toMatchObject({
    path: '/a.raw',
    x: 0.25,
    y: 0.3333333333333333,
    onReference: true
  });
  expect(document.querySelector('[data-reference-marker="true"]')).not.toBeNull();
  // Drag moves ×.
  fireEvent.pointerMove(layer, { clientX: 500, clientY: 350, pointerId: 1 });
  fireEvent.pointerUp(layer, { pointerId: 1 });
  expect(useScopeReferenceStore.getState().referencePoint).toMatchObject({ x: 0.5, y: 0.5 });
  // Alt-click removes ×.
  fireEvent.pointerDown(document.querySelector('[data-reference-marker="true"]')!, {
    button: 0,
    altKey: true,
    pointerId: 2
  });
  expect(useScopeReferenceStore.getState().referencePoint).toBeNull();
});
