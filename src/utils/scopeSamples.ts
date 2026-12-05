import { invoke } from '@tauri-apps/api/core';
import { create } from 'zustand';
import { Invokes } from '../components/ui/AppProperties';
import { useEditorStore } from '../store/useEditorStore';

/** A sample of the frame the scopes counted last (`sample_scope_points`,
 * src-tauri/src/scope_view.rs; `ScopeSample` in crates/engine/src/scopes.rs):
 * the mean of a block of its pixels, in the scopes' own space, so the ring
 * and the markers land where the trace of those pixels is. */
export interface ScopeSample {
  /** Mean R, G and B (0–255) in the space the scopes show. */
  rgb: [number, number, number];
  /** Luma (0–255) with that space's weights, as the histogram counts it. */
  luma: number;
  /** Position in the vectorscope image at 1× (256 × 256, neutral at 128, 128). */
  vector: [number, number];
  /** The mean in sRGB (0–255, clipped): what the pointer readout shows. */
  srgb: [number, number, number];
  /** CIE L*a*b* (D50) of the mean colour. */
  lab: [number, number, number];
}

/** Centre and shown radius of the vectorscope image (`SCOPE_SIZE` / 2; the
 * trace is clamped to radius 127 at 1×, `vector_bin` in scopes.rs). */
export const VECTOR_CENTER = 128;
export const VECTOR_RADIUS = 127;

/** Half-size of the block the pointer ring averages: 3 × 3 pixels of the
 * frame the scopes count. */
export const POINTER_RADIUS = 1;

/** Where a vectorscope point at 1× lies in the image drawn at `zoom`: inside
 * the shown circle, or (outside it) the place of its edge arrow, just inside
 * the rim in the point's direction. `angle` is the direction from the centre
 * in image coordinates (y down). */
export function vectorscopeView(
  [x, y]: readonly [number, number],
  zoom: number
): { x: number; y: number; inside: boolean; angle: number } {
  const dx = (x - VECTOR_CENTER) * zoom;
  const dy = (y - VECTOR_CENTER) * zoom;
  const radius = Math.hypot(dx, dy);
  const angle = Math.atan2(dy, dx);
  if (radius <= VECTOR_RADIUS) return { x: VECTOR_CENTER + dx, y: VECTOR_CENTER + dy, inside: true, angle };
  const edge = VECTOR_RADIUS - 7;
  return {
    x: VECTOR_CENTER + Math.cos(angle) * edge,
    y: VECTOR_CENTER + Math.sin(angle) * edge,
    inside: false,
    angle
  };
}

/** The histogram plot's x (0–256) of a luma code: bin i is drawn at
 * i × 256 / 255 (`histogramPaths`). */
export function histogramX(luma: number): number {
  return (Math.min(255, Math.max(0, luma)) * 256) / 255;
}

/** The scopes' own view options for the native side (`set_scope_view`):
 * it counts the vectorscope at this zoom, and the last frame again on a
 * change. */
export function sendScopeView(view: { vectorscopeZoom: number; maskLayer: string | null }) {
  try {
    void Promise.resolve(invoke(Invokes.SetScopeView, { view })).catch(() => {});
  } catch {
    // No native side (tests, UI shots).
  }
}

/** A point on the photograph as shown: 0–1 across and down. */
export type ShownPoint = readonly [number, number];

/** The samples of a frame and that frame's analytics generation (the one
 * its `analytics-update` carries, `scopesGeneration`). */
export interface ScopeSamples {
  generation: number;
  samples: (ScopeSample | null)[];
}

export type ScopeFetch = (path: string, points: ShownPoint[], radius: number) => Promise<ScopeSamples | null>;

const fetchScopeSamples: ScopeFetch = (path, points, radius) =>
  invoke<ScopeSamples | null>(Invokes.SampleScopePoints, { path, points, radius });

interface Request {
  path: string;
  points: ShownPoint[];
  radius: number;
  /** The sample points the points belong to (StudioSamplePoints). */
  ids?: number[];
}

/** Whether samples of the frame of `generation` belong to the scopes shown
 * now: the native side keeps a frame just before its scopes go out, and an
 * answer can come back after newer scopes arrived. A mismatch is dropped;
 * the new scopes ask again (`useScopePointer`). */
function shown(generation: number): boolean {
  const current = useEditorStore.getState().scopesGeneration;
  return current === null || current === generation;
}

/** Sample requests, coalesced: at most one in flight; requests arriving
 * meanwhile are dropped but the newest, which is sent when the answer
 * comes. `cancel` drops what is queued and any answer on its way; so is an
 * answer of a frame whose scopes are not the shown ones. */
export function createScopeSampler(
  onSamples: (samples: (ScopeSample | null)[] | null, request: Request, generation: number | null) => void,
  fetch: ScopeFetch = fetchScopeSamples
) {
  let pending: Request | null = null;
  let busy = false;
  let generation = 0;
  const pump = () => {
    if (busy || !pending) return;
    const request = pending;
    pending = null;
    busy = true;
    const asked = generation;
    let answer: Promise<ScopeSamples | null>;
    try {
      answer = Promise.resolve(fetch(request.path, request.points, request.radius));
    } catch {
      answer = Promise.resolve(null);
    }
    answer
      .catch(() => null)
      .then((answered) => {
        busy = false;
        if (asked === generation && (!answered || shown(answered.generation)))
          onSamples(answered?.samples ?? null, request, answered?.generation ?? null);
        pump();
      });
  };
  return {
    request(next: Request) {
      pending = next;
      pump();
    },
    cancel() {
      pending = null;
      generation += 1;
    }
  };
}

interface ScopePointer {
  sample: ScopeSample;
  generation: number;
}

interface ScopePointerState {
  /** The sample under the pointer on the photograph; null off it. */
  pointer: ScopePointer | null;
  set(pointer: ScopePointer | null): void;
}

/** The pointer's sample, which the vectorscope's ring and the histogram's
 * dot show. */
export const useScopePointerStore = create<ScopePointerState>((set) => ({
  pointer: null,
  set: (pointer) => set({ pointer })
}));
