import { afterEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { Invokes } from '../components/ui/AppProperties';
import { useSamplePointsStore } from './samplePoints';
import { referenceDisplayName, useScopeReferenceStore } from './scopeReference';
import type { ScopeSample } from './scopeSamples';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

const sample: ScopeSample = {
  rgb: [205, 160, 130],
  srgb: [205, 160, 130],
  luma: 170,
  vector: [115, 110],
  lab: [68, 14, 22]
};

afterEach(() => {
  vi.mocked(invoke).mockReset();
  useScopeReferenceStore.setState(useScopeReferenceStore.getInitialState());
  useSamplePointsStore.setState(useSamplePointsStore.getInitialState());
});

describe('scopeReference store', () => {
  it('pins a photo, clears on clear(), and ignores stale pin responses', async () => {
    let resolveFirst!: (v: unknown) => void;
    vi.mocked(invoke)
      .mockImplementationOnce(() => new Promise((r) => (resolveFirst = r)))
      .mockResolvedValueOnce({ path: '/photos/B.arw', revision: 2, ready: true });

    useScopeReferenceStore.getState().pin('/photos/A.arw');
    expect(useScopeReferenceStore.getState().path).toBe('/photos/A.arw');
    expect(useScopeReferenceStore.getState().name).toBe('A.arw');
    expect(useScopeReferenceStore.getState().ready).toBe(false);

    // Pinning B supersedes A before A resolves.
    useScopeReferenceStore.getState().pin('/photos/B.arw', { useShownFrame: true });
    await vi.waitFor(() => expect(useScopeReferenceStore.getState().ready).toBe(true));
    expect(useScopeReferenceStore.getState().path).toBe('/photos/B.arw');

    // Late answer from A does not overwrite B.
    resolveFirst({ path: '/photos/A.arw', revision: 1, ready: true });
    await Promise.resolve();
    expect(useScopeReferenceStore.getState().path).toBe('/photos/B.arw');
    expect(useScopeReferenceStore.getState().revision).toBe(2);

    vi.mocked(invoke).mockResolvedValueOnce({ path: null, revision: 3, ready: false });
    useScopeReferenceStore.getState().clear();
    expect(useScopeReferenceStore.getState().path).toBeNull();
    expect(invoke).toHaveBeenLastCalledWith(Invokes.SetScopeReference, {
      path: null,
      adjustments: null,
      useShownFrame: false
    });
  });

  it('places a reference point on the reference photo, resamples on recipe refresh, and clears with it', async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce({ path: '/a.arw', revision: 1, ready: true })
      .mockResolvedValueOnce(sample)
      .mockResolvedValueOnce({ ...sample, luma: 190 });

    useScopeReferenceStore.getState().pin('/a.arw', { useShownFrame: true });
    await vi.waitFor(() => expect(useScopeReferenceStore.getState().ready).toBe(true));

    useScopeReferenceStore.getState().placeReferencePoint('/a.arw', 0.4, 0.6);
    await vi.waitFor(() => expect(useScopeReferenceStore.getState().referencePoint?.sample).toEqual(sample));
    expect(invoke).toHaveBeenCalledWith(Invokes.SampleScopeReferencePoint, {
      path: '/a.arw',
      point: [0.4, 0.6],
      radius: 5
    });

    // Backend notifies a recipe refresh -> reference point re-samples automatically.
    useScopeReferenceStore.getState().handleReferenceUpdated({ path: '/a.arw', revision: 2, ready: true });
    await vi.waitFor(() => expect(useScopeReferenceStore.getState().referencePoint?.sample?.luma).toBe(190));

    // Clearing the reference photo removes an on-reference point.
    vi.mocked(invoke).mockResolvedValueOnce({ path: null, revision: 3, ready: false });
    useScopeReferenceStore.getState().clear();
    expect(useScopeReferenceStore.getState().referencePoint).toBeNull();
  });

  it('keeps a directly pinned sample from another photo even without a pinned reference photo', () => {
    useScopeReferenceStore.getState().pinSampleAsReference('/other.arw', 0.2, 0.3, sample);
    expect(useScopeReferenceStore.getState().referencePoint).toEqual({
      path: '/other.arw',
      x: 0.2,
      y: 0.3,
      onReference: false,
      sample
    });
    useScopeReferenceStore.getState().clearReferencePoint();
    expect(useScopeReferenceStore.getState().referencePoint).toBeNull();
  });

  it('keeps placingReference mutually exclusive with edit placing and respects blocked', () => {
    vi.mocked(invoke).mockResolvedValue({ path: '/a.arw', revision: 1, ready: true });
    useScopeReferenceStore.getState().pin('/a.arw');
    useSamplePointsStore.getState().setPlacing(true);
    expect(useSamplePointsStore.getState().placing).toBe(true);

    useScopeReferenceStore.getState().setPlacingReference(true);
    expect(useScopeReferenceStore.getState().placingReference).toBe(true);
    expect(useSamplePointsStore.getState().placing).toBe(false);

    useSamplePointsStore.getState().setPlacing(true);
    expect(useScopeReferenceStore.getState().placingReference).toBe(false);

    useScopeReferenceStore.getState().setPlacingReference(true);
    useScopeReferenceStore.getState().setBlocked(true);
    expect(useScopeReferenceStore.getState().placingReference).toBe(false);
    useScopeReferenceStore.getState().setPlacingReference(true);
    expect(useScopeReferenceStore.getState().placingReference).toBe(false);
  });

  it('formats display names including virtual copies', () => {
    expect(referenceDisplayName('/shoot/IMG_0042.ARW')).toBe('IMG_0042.ARW');
    expect(referenceDisplayName('/shoot/IMG_0042.ARW?vc=copy-1')).toBe('IMG_0042.ARW (copy-1)');
  });
});
