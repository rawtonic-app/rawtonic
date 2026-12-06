// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { watchDevicePixelRatio } from './useDevicePixelRatio';

/** A matchMedia whose queries can be fired by hand, one per `(resolution: Ndppx)`. */
function fakeMatchMedia() {
  const listeners = new Map<string, Set<() => void>>();
  const matchMedia = vi.fn((query: string) => ({
    media: query,
    matches: true,
    addEventListener: (_: string, listener: () => void) => {
      if (!listeners.has(query)) listeners.set(query, new Set());
      listeners.get(query)!.add(listener);
    },
    removeEventListener: (_: string, listener: () => void) => listeners.get(query)?.delete(listener)
  }));
  const fire = (query: string) => [...(listeners.get(query) ?? [])].forEach((listener) => listener());
  const watching = () => [...listeners].filter(([, set]) => set.size > 0).map(([query]) => query);
  return { matchMedia, fire, watching };
}

const originalRatio = window.devicePixelRatio;
const originalMatchMedia = window.matchMedia;

afterEach(() => {
  Object.defineProperty(window, 'devicePixelRatio', { value: originalRatio, configurable: true });
  window.matchMedia = originalMatchMedia;
});

describe('watchDevicePixelRatio', () => {
  it('reports a new display scale and goes on watching at it (DSHOTG4)', () => {
    const media = fakeMatchMedia();
    window.matchMedia = media.matchMedia as unknown as typeof window.matchMedia;
    Object.defineProperty(window, 'devicePixelRatio', { value: 1, configurable: true });
    const onChange = vi.fn();
    const stop = watchDevicePixelRatio(onChange);
    expect(media.watching()).toEqual(['(resolution: 1dppx)']);

    // A window made hidden at scale 1, shown on a Retina display.
    Object.defineProperty(window, 'devicePixelRatio', { value: 2, configurable: true });
    media.fire('(resolution: 1dppx)');
    expect(onChange).toHaveBeenLastCalledWith(2);
    expect(media.watching()).toEqual(['(resolution: 2dppx)']);

    // Back to a 1× display.
    Object.defineProperty(window, 'devicePixelRatio', { value: 1, configurable: true });
    media.fire('(resolution: 2dppx)');
    expect(onChange).toHaveBeenLastCalledWith(1);
    expect(onChange).toHaveBeenCalledTimes(2);

    stop();
    expect(media.watching()).toEqual([]);
  });
});
