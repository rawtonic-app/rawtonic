import { act, render } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import SecondViewFrames from './SecondViewFrames';

vi.mock('@tauri-apps/api/core', () => ({ convertFileSrc: (id: string) => `preview://${id}`, invoke: vi.fn() }));

// 6000 x 4000 px photograph, a window of 1200 x 800 device px. At 200 % it
// shows 600 x 400 photograph px, developed one frame px per photograph px.
const region = {
  id: 'region',
  width: 600,
  height: 400,
  shown: [6000, 4000] as [number, number],
  region: [2700, 1800, 600, 400] as [number, number, number, number]
};

async function rendering(scale: number) {
  const { container } = render(
    <SecondViewFrames whole={null} region={region} area={[1200, 800]} zoom={{ scale, center: [0.5, 0.5] }} dpr={1} />
  );
  await act(async () => {});
  const image = container.querySelector('img');
  expect(image).not.toBeNull();
  return (image?.parentElement as HTMLElement).style.imageRendering;
}

describe('the second window drawn by its page', () => {
  const decode = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, 'decode');
  beforeEach(() => {
    Object.defineProperty(HTMLImageElement.prototype, 'decode', { configurable: true, value: () => Promise.resolve() });
  });
  afterEach(() => {
    if (decode) Object.defineProperty(HTMLImageElement.prototype, 'decode', decode);
    else Reflect.deleteProperty(HTMLImageElement.prototype, 'decode');
  });

  it.each([1, 2, 4])('draws sharp pixels at %s times', async (scale) => {
    expect(await rendering(scale)).toBe('pixelated');
  });

  it.each([0.5, 1.5])('filters at %s times', async (scale) => {
    expect(await rendering(scale)).not.toBe('pixelated');
  });
});
