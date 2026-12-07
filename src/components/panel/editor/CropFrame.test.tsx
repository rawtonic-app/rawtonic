import '../../../i18n';
import i18n from 'i18next';
import { act, cleanup, fireEvent, render } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import CropFrame from './CropFrame';
import { createCropSelection } from './cropSelection';

afterEach(cleanup);

it('follows the crop selection and translates all handles', async () => {
  await i18n.changeLanguage('de');
  const selection = createCropSelection();
  selection.setState({ crop: { unit: '%', x: 10, y: 10, width: 50, height: 50 } });
  const noop = () => {};
  const { container } = render(
    <CropFrame
      cropSelection={selection}
      aspect={undefined}
      onChange={noop}
      onComplete={noop}
      onApply={noop}
      onDragStart={noop}
      onDragEnd={noop}
      shade={0.5}
      boxWidth={400}
      boxHeight={300}
      photoWidth={6000}
      photoHeight={4000}
      overlayMode="none"
      overlayRotation={0}
      denseGrid={false}
      dragging
    >
      <img alt="" />
    </CropFrame>
  );
  const frame = () => container.querySelector<HTMLElement>('.ReactCrop__crop-selection')!;
  expect(container.querySelectorAll('[aria-label*=Pfeiltasten]')).toHaveLength(9);
  expect(frame().getAttribute('aria-label')).toBe('Zuschnitt mit den Pfeiltasten verschieben');
  expect(frame().style.left).toBe('10%');
  expect(container.querySelector('.crop-size-label')?.textContent).toBe('3000 × 2000 px');
  act(() => selection.setState({ crop: { unit: '%', x: 20, y: 5, width: 40, height: 50 } }));
  expect(frame().style.left).toBe('20%');
  expect(container.querySelector('.crop-size-label')?.textContent).toBe('2400 × 2000 px');
  await i18n.changeLanguage('en');
});

it('a double click inside the frame applies the crop, one in the shaded part does nothing', () => {
  const selection = createCropSelection();
  selection.setState({ crop: { unit: '%', x: 10, y: 10, width: 50, height: 50 } });
  const noop = () => {};
  const onApply = vi.fn();
  const { container } = render(
    <CropFrame
      cropSelection={selection}
      aspect={undefined}
      onChange={noop}
      onComplete={noop}
      onApply={onApply}
      onDragStart={noop}
      onDragEnd={noop}
      shade={0.5}
      boxWidth={400}
      boxHeight={300}
      photoWidth={6000}
      photoHeight={4000}
      overlayMode="none"
      overlayRotation={0}
      denseGrid={false}
      dragging={false}
    >
      <img alt="photo" />
    </CropFrame>
  );
  fireEvent.doubleClick(container.querySelector('img')!);
  expect(onApply).not.toHaveBeenCalled();
  fireEvent.doubleClick(container.querySelector('.ReactCrop__crop-selection')!);
  expect(onApply).toHaveBeenCalledTimes(1);

  // Cmd/Ctrl-double-click resets the frame instead.
  const selectionEl = container.querySelector<HTMLElement>('.ReactCrop__crop-selection')!;
  fireEvent.doubleClick(selectionEl, { ctrlKey: true });
  fireEvent.doubleClick(selectionEl, { metaKey: true });
  // A resize hit area reaches past the frame: a point outside its box does nothing.
  selectionEl.getBoundingClientRect = () => new DOMRect(100, 100, 50, 50);
  fireEvent.doubleClick(selectionEl, { clientX: 120, clientY: 90 });
  expect(onApply).toHaveBeenCalledTimes(1);
  fireEvent.doubleClick(selectionEl, { clientX: 120, clientY: 120 });
  expect(onApply).toHaveBeenCalledTimes(2);
});
