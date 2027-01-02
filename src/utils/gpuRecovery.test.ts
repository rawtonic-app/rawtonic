import { describe, expect, it, vi } from 'vitest';

const listeners = vi.hoisted(() => new Map<string, (event: { payload: unknown }) => void>());
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn((event: string, handler: (event: { payload: unknown }) => void) => {
    listeners.set(event, handler);
    return Promise.resolve(() => listeners.delete(event));
  })
}));

vi.mock('../activity/notify', () => ({ notify: { error: vi.fn(), info: vi.fn() } }));
vi.mock('i18next', () => ({ default: { t: (key: string) => key } }));

import { notify } from '../activity/notify';
import {
  GPU_DEVICE_LOST,
  GPU_DEVICE_RECOVERED,
  noteGpuGaveUp,
  noteGpuRecovered,
  notePreviewLost,
  onGpuRecovered
} from './gpuRecovery';

describe('onGpuRecovered', () => {
  it('hears each recovery until stopped', async () => {
    const heard = vi.fn();
    const stop = onGpuRecovered(heard);
    await Promise.resolve();
    listeners.get(GPU_DEVICE_RECOVERED)?.({ payload: { lost: 1, reason: 'lost', tookMs: 800 } });
    expect(heard).toHaveBeenCalledWith({ lost: 1, reason: 'lost', tookMs: 800 });
    stop();
    await Promise.resolve();
    await Promise.resolve();
    expect(listeners.has(GPU_DEVICE_RECOVERED)).toBe(false);
  });
});

describe('the notice of a loss', () => {
  const said = () => vi.mocked(notify.error).mock.calls.map(([text]) => text);

  it('says "several times" only after several losses', () => {
    vi.mocked(notify.error).mockClear();
    noteGpuGaveUp({ repeated: false, details: 'no device' });
    noteGpuGaveUp({ repeated: true, details: 'lost' });
    expect(said()).toEqual(['errors.gpuDeviceLost', 'errors.gpuDeviceLostRepeatedly']);
    expect(notify.error).toHaveBeenLastCalledWith(expect.any(String), { toastId: GPU_DEVICE_LOST });
  });

  it('leaves a lost preview to the recovery, and repeats the advice once that gave up', () => {
    noteGpuRecovered();
    vi.mocked(notify.error).mockClear();
    notePreviewLost();
    expect(said()).toEqual([]);
    noteGpuGaveUp({ repeated: false, details: 'no device' });
    notePreviewLost();
    expect(said()).toEqual(['errors.gpuDeviceLost', 'errors.gpuDeviceLost']);
    noteGpuRecovered();
    notePreviewLost();
    expect(said()).toHaveLength(2);
  });
});
