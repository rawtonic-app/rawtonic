// @vitest-environment jsdom
import '../../i18n';
import { useState } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render } from '@testing-library/react';
import StudioBrowser from './StudioBrowser';
import { photoAt } from './useGridPinch';
import type { ImageFile } from '../ui/AppProperties';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(), convertFileSrc: (path: string) => `asset://${path}` }));

const files = Array.from({ length: 200 }, (_, i): ImageFile => ({
  path: `/s/${i}.NEF`,
  is_edited: false,
  modified: 0,
  rating: 0,
  tags: null,
  exif: null,
  is_virtual_copy: false,
  is_cloud_placeholder: false,
  is_raw: true,
  group_id: null
}));
const TOP = 40; // the grid's place in the window
const extentOf = (columns: number) => Math.round((800 / columns) * 0.72) + 62;

let size = 0;
function Grid({ film = false, start = 200 }: { film?: boolean; start?: number }) {
  const [value, setValue] = useState(start);
  size = value;
  return (
    <StudioBrowser
      files={files}
      film={film}
      size={value}
      onSize={setValue}
      onSelect={vi.fn()}
      onOpen={vi.fn()}
      onRate={vi.fn()}
      onContextMenu={vi.fn()}
      requestThumbnails={vi.fn()}
    />
  );
}

function grid(props: { film?: boolean; start?: number } = {}) {
  const view = render(<Grid {...props} />);
  const browser = view.container.querySelector<HTMLElement>('.studio-browser')!;
  browser.firstElementChild!.getBoundingClientRect = () =>
    ({ left: 0, top: TOP - browser.scrollTop, width: 800 }) as DOMRect;
  return { ...view, browser };
}

function gesture(target: Element, type: string, scale = 1, x = 0, y = 0) {
  const event = Object.assign(new Event(type, { bubbles: true, cancelable: true }), { scale, clientX: x, clientY: y });
  fireEvent(target, event);
  return event;
}
function wheel(target: Element, init: WheelEventInit) {
  const event = new WheelEvent('wheel', { bubbles: true, cancelable: true, clientX: 10, clientY: 60, ...init });
  fireEvent(target, event);
  return event;
}

beforeEach(() => {
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      disconnect() {}
    }
  );
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it('follows a trackpad pinch and stops at the limits of the slider', () => {
  const { browser } = grid();
  expect(gesture(browser, 'gesturestart').defaultPrevented).toBe(true);
  gesture(browser, 'gesturechange', 1.2, 10, 60);
  expect(size).toBe(240);
  gesture(browser, 'gesturechange', 4, 10, 60);
  expect(size).toBe(320);
  gesture(browser, 'gesturechange', 0.1, 10, 60);
  expect(size).toBe(150);
});

it('adds up the small steps of a slow pinch', () => {
  const { browser } = grid();
  gesture(browser, 'gesturestart');
  for (let i = 1; i <= 100; i++) gesture(browser, 'gesturechange', 1 + i / 1000, 10, 60);
  expect(size).toBe(220);
});

it('keeps the photograph under the pointer at its height while the columns change', () => {
  const { browser } = grid();
  browser.scrollTop = 2000;
  fireEvent.scroll(browser);
  const y = 300;
  const from = photoAt(500, y - TOP + 2000, 800, 4, extentOf(4), files.length);
  gesture(browser, 'gesturestart');
  // Two changes of the columns in one gesture: 4 to 3 to 2.
  for (const [scale, columns] of [
    [1.2, 3],
    [1.6, 2]
  ]) {
    gesture(browser, 'gesturechange', scale, 500, y);
    const extent = extentOf(columns);
    const row = Math.floor(from.index / columns);
    expect((row + from.fraction) * extent + TOP - browser.scrollTop).toBeCloseTo(y);
    expect(browser.querySelector(`[title*="${from.index}.NEF"]`)).not.toBeNull();
  }
});

it('keeps the photograph through a pause in the middle of a pinch', () => {
  const now = vi.spyOn(performance, 'now').mockReturnValue(1000);
  const { browser } = grid();
  browser.scrollTop = 2000;
  const from = photoAt(700, 300 - TOP + 2000, 800, 4, extentOf(4), files.length);
  gesture(browser, 'gesturestart');
  gesture(browser, 'gesturechange', 1.2, 700, 300);
  now.mockReturnValue(5000);
  gesture(browser, 'gesturechange', 1.6, 700, 300);
  const place = (Math.floor(from.index / 2) + from.fraction) * extentOf(2) + TOP - browser.scrollTop;
  expect(place).toBeCloseTo(300);
});

it('takes a new photograph for the next gesture', () => {
  const now = vi.spyOn(performance, 'now').mockReturnValue(1000);
  const { browser } = grid();
  browser.scrollTop = 2000;
  gesture(browser, 'gesturestart');
  gesture(browser, 'gesturechange', 1.2, 500, 300);
  gesture(browser, 'gestureend', 1.2, 500, 300);
  const top = browser.scrollTop;
  now.mockReturnValue(1100);
  const from = photoAt(100, 100 - TOP + top, 800, 3, extentOf(3), files.length);
  gesture(browser, 'gesturestart');
  gesture(browser, 'gesturechange', 1.6, 100, 100);
  const place = (Math.floor(from.index / 2) + from.fraction) * extentOf(2) + TOP - browser.scrollTop;
  expect(place).toBeCloseTo(100);
});

it.each([{ ctrlKey: true }, { metaKey: true }])('resizes with the wheel and %j', (keys) => {
  const { browser } = grid();
  expect(wheel(browser, { deltaY: -40, ...keys }).defaultPrevented).toBe(true);
  expect(size).toBeGreaterThan(200);
  wheel(browser, { deltaY: 100, ...keys });
  expect(size).toBeLessThan(200);
});

it('leaves scrolling and the filmstrip alone', () => {
  const { browser, unmount } = grid();
  expect(wheel(browser, { deltaY: 40 }).defaultPrevented).toBe(false);
  expect(size).toBe(200);
  unmount();
  const strip = grid({ film: true });
  expect(gesture(strip.browser, 'gesturechange', 1.5, 10, 60).defaultPrevented).toBe(false);
  expect(size).toBe(200);
});

it('finds the nearest photograph beside and below the last one', () => {
  expect(photoAt(500, 250, 800, 4, 200, 10)).toEqual({ index: 6, fraction: 0.25 });
  expect(photoAt(790, 5000, 800, 4, 200, 10).index).toBe(9);
  expect(photoAt(-5, -5, 800, 4, 200, 10)).toEqual({ index: 0, fraction: 0 });
});
