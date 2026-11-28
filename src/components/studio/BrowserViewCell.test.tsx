import { cleanup, render } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import BrowserViewCell from './BrowserViewCell';

const preview = vi.hoisted(() => ({ frame: { url: 'blob:cell', width: 600, height: 400 } }));
vi.mock('../../hooks/useBrowserViewPreview', () => ({ useBrowserViewPreview: () => preview }));
afterEach(cleanup);

// A cell's zoom is device px per photograph px; its levels are the zoom menu's.
it.each([
  { zoom: null, sharp: false },
  { zoom: 1, sharp: false },
  { zoom: 1.99, sharp: false },
  { zoom: 2, sharp: true },
  { zoom: 4, sharp: true },
  { zoom: 16, sharp: true }
])('draws a secondary cell zoomed to $zoom with sharp pixels: $sharp', ({ zoom, sharp }) => {
  const { container } = render(
    <BrowserViewCell
      path="/a.dng"
      width={300}
      height={200}
      revision="1"
      zoom={zoom === null ? null : { scale: zoom, center: [0.5, 0.5] }}
    />
  );
  expect(container.querySelector('img')!.style.imageRendering).toBe(sharp ? 'pixelated' : 'auto');
});
