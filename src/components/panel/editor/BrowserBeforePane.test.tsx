import { cleanup, render } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import BrowserBeforePane from './BrowserBeforePane';
import BrowserSplitImage from './BrowserSplitImage';
import { useEditorStore } from '../../../store/useEditorStore';
import { useSettingsStore } from '../../../store/useSettingsStore';
import { INITIAL_ADJUSTMENTS } from '../../../utils/adjustments';
import { drawsSharpPixels } from '../../../utils/viewerDisplay';

const preview = vi.hoisted(() => vi.fn((..._args: unknown[]) => ({ frame: { url: 'blob:before' } })));
vi.mock('../../../hooks/useBrowserViewPreview', async (actual) => ({
  ...(await actual<typeof import('../../../hooks/useBrowserViewPreview')>()),
  useBrowserViewPreview: preview
}));
afterEach(cleanup);

const size = {
  scale: 0.25,
  width: 600,
  height: 400,
  containerWidth: 800,
  containerHeight: 600,
  offsetX: 100,
  offsetY: 100
};

/** The transform scales of the zoom menu's levels over a fit at 25 % of the photograph. */
const LEVELS = [
  { level: '100 %', scale: 4 },
  { level: '199 %', scale: 7.96 },
  { level: '200 %', scale: 8 },
  { level: '400 %', scale: 16 }
];

it.each(LEVELS)('draws the before pane pixels sharp exactly from 200 % ($level), as the after pane', ({ scale }) => {
  useSettingsStore.setState({ osPlatform: 'linux' });
  const pixelatedScale = 8;
  const sharp = drawsSharpPixels(scale, pixelatedScale);
  const { getByTestId } = render(
    <BrowserBeforePane
      path="/a.dng"
      adjustments={INITIAL_ADJUSTMENTS}
      size={size}
      transform={{ scale, positionX: 0, positionY: 0 }}
      enabled
      sharp={sharp}
    />
  );
  const image = getByTestId('browser-before-pane').querySelector('image')!;
  expect(sharp).toBe(scale >= 8);
  expect(image.style.imageRendering).toBe(sharp ? 'pixelated' : 'auto');
});

it('draws the split before frame sharp when told to', () => {
  useSettingsStore.setState({ osPlatform: 'linux' });
  useEditorStore.setState({ splitView: true, showOriginal: false, splitOrientation: 'left-right' });
  for (const sharp of [false, true]) {
    const { container, unmount } = render(
      <svg>
        <BrowserSplitImage
          path="/a.dng"
          adjustments={INITIAL_ADJUSTMENTS}
          size={size}
          transform={{ scale: 2, positionX: 0, positionY: 0 }}
          enabled
          sharp={sharp}
        />
      </svg>
    );
    expect(container.querySelector('image')!.style.imageRendering).toBe(sharp ? 'pixelated' : 'auto');
    unmount();
  }
});

it('draws the whole-photograph backdrop under a region sharp as the region (a pan uncovers it)', () => {
  useSettingsStore.setState({ osPlatform: 'linux' });
  useEditorStore.setState({ splitView: true, showOriginal: false, splitOrientation: 'left-right' });
  preview.mockImplementation(() => ({ frame: { url: 'blob:before', region: [0, 0, 0.5, 0.5] } }) as never);
  try {
    for (const sharp of [false, true]) {
      const pane = render(
        <BrowserBeforePane
          path="/a.dng"
          adjustments={INITIAL_ADJUSTMENTS}
          size={size}
          transform={{ scale: 16, positionX: 0, positionY: 0 }}
          enabled
          sharp={sharp}
        />
      );
      expect(pane.getByTestId('browser-before-backdrop').style.imageRendering).toBe(sharp ? 'pixelated' : 'auto');
      pane.unmount();
      const split = render(
        <svg>
          <BrowserSplitImage
            path="/a.dng"
            adjustments={INITIAL_ADJUSTMENTS}
            size={size}
            transform={{ scale: 16, positionX: 0, positionY: 0 }}
            enabled
            sharp={sharp}
          />
        </svg>
      );
      expect(split.getByTestId('browser-before-backdrop').style.imageRendering).toBe(sharp ? 'pixelated' : 'auto');
      split.unmount();
    }
  } finally {
    preview.mockImplementation(() => ({ frame: { url: 'blob:before' } }));
  }
});
