import { describe, expect, it, vi } from 'vitest';
import { listen } from '@tauri-apps/api/event';
import { onSettledFrameReady } from './settledFrameReady';

vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }));

describe('settled frame ready', () => {
  it("asks for the photo's frame again when its correction or its tone measures are in", async () => {
    const fire = new Map<string, (path: string) => void>();
    const stop = vi.fn();
    vi.mocked(listen).mockImplementation(async (event, handler) => {
      fire.set(event, (path) => handler({ event, id: 0, payload: { path } } as never));
      return stop;
    });
    const render = vi.fn();
    const unlisten = onSettledFrameReady(render);
    await Promise.resolve();
    fire.get('color-noise-view-ready')?.('/photos/a.ARW');
    fire.get('settled-frame-measures-ready')?.('/photos/b.ARW');
    expect(render.mock.calls).toEqual([['/photos/a.ARW'], ['/photos/b.ARW']]);
    unlisten();
    await new Promise((resolve) => setTimeout(resolve));
    expect(stop).toHaveBeenCalledTimes(2);
  });
});
