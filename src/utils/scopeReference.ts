import { invoke } from '@tauri-apps/api/core';
import { create } from 'zustand';
import { Invokes } from '../components/ui/AppProperties';
import { copyOf, sourceFileName } from '../entities/photo/photoRef';
import { SAMPLE_RADIUS, useSamplePointsStore } from './samplePoints';
import type { ScopeSample } from './scopeSamples';

/** Pinned scope reference photo and optional reference sample point (`×`,
 * VSC2). View state of the session only: never stored in a recipe, XMP or
 * export. */

export interface ScopeReferenceStatus {
  path: string | null;
  revision: number;
  ready: boolean;
  error?: string | null;
}

export interface ReferenceSamplePoint {
  /** Photo path the point belongs to. */
  path: string;
  /** Normalised coordinates (0–1) on that photo. */
  x: number;
  y: number;
  /** True when placed on the pinned reference photo: re-sampled automatically
   * whenever the reference photo's recipe or the scope colour space changes. */
  onReference: boolean;
  /** Latest measured sample (`null` while waiting for the reference frame). */
  sample: ScopeSample | null;
}

export interface PinReferenceOptions {
  /** Current in-memory recipe when pinning the open Develop photo. */
  adjustments?: Record<string, unknown>;
  /** Reuse the analytics worker's shown frame immediately when not in Before view. */
  useShownFrame?: boolean;
}

interface ScopeReferenceState {
  /** Path of the pinned reference photo; `null` when none is pinned. */
  path: string | null;
  /** Display name of the pinned reference photo. */
  name: string | null;
  /** Latest backend revision for this reference. */
  revision: number;
  /** True once the backend holds a scope-sized render of the reference photo. */
  ready: boolean;
  /** Last render error, if any. */
  error: string | null;
  /** Optional reference sample point (`×`). */
  referencePoint: ReferenceSamplePoint | null;
  /** Placing/dragging `×` on the reference photo canvas. */
  placingReference: boolean;
  /** Another canvas tool has the photo: no placing meanwhile. */
  blocked: boolean;
  pin(path: string, options?: PinReferenceOptions): void;
  clear(): void;
  setPlacingReference(placing: boolean): void;
  setBlocked(blocked: boolean): void;
  placeReferencePoint(path: string, x: number, y: number): void;
  pinSampleAsReference(path: string, x: number, y: number, sample: ScopeSample): void;
  refreshReferenceSample(): void;
  clearReferencePoint(): void;
  followMoves(remap: (path: string) => string, moves: readonly [string, string][]): void;
  handleReferenceUpdated(status: ScopeReferenceStatus): void;
}

const clamp01 = (v: number) => Math.min(1, Math.max(0, v));

/** Human-readable display label of a photo path (including a virtual copy's
 * suffix when present). */
export function referenceDisplayName(path: string): string {
  const file = sourceFileName(path) || path;
  const copy = copyOf(path);
  return copy ? `${file} (${copy})` : file;
}

/** True when the Develop canvas is showing a temporary comparison/overlay
 * frame instead of the photo's actual edited rendition (Before view, slider
 * label hold / per-tool Before, camera JPEG preview, colour range mask, layer
 * solo, Option-drag sharpening or clipping view, or Visualize Spots). */
export function hasTemporaryDevelopPreview(state: {
  showOriginal: boolean;
  previewOverride: unknown | null;
  cameraPreview: unknown | null;
  colorRangeShow: string | null;
  layerSolo: unknown | null;
  sharpenView: unknown | null;
  clippingView: unknown | null;
  spotVisualize: { on: boolean };
}): boolean {
  return (
    state.showOriginal ||
    state.previewOverride !== null ||
    state.cameraPreview !== null ||
    state.colorRangeShow !== null ||
    state.layerSolo !== null ||
    state.sharpenView !== null ||
    state.clippingView !== null ||
    state.spotVisualize.on
  );
}

let pinSeq = 0;
let sampleSeq = 0;

function invokeSetReference(path: string | null, options?: PinReferenceOptions): Promise<ScopeReferenceStatus | null> {
  try {
    return Promise.resolve(
      invoke<ScopeReferenceStatus>(Invokes.SetScopeReference, {
        path,
        adjustments: options?.adjustments ?? null,
        useShownFrame: options?.useShownFrame ?? false
      })
    ).catch(() => null);
  } catch {
    return Promise.resolve(null);
  }
}

function invokeSampleReference(path: string, point: [number, number]): Promise<ScopeSample | null> {
  try {
    return Promise.resolve(
      invoke<ScopeSample | null>(Invokes.SampleScopeReferencePoint, {
        path,
        point,
        radius: SAMPLE_RADIUS
      })
    ).catch(() => null);
  } catch {
    return Promise.resolve(null);
  }
}

function invokeFollowReferenceMoves(moves: readonly [string, string][]): void {
  try {
    void Promise.resolve(invoke(Invokes.FollowScopeReferenceMoves, { moves })).catch(() => {});
  } catch {
    // No native side (tests).
  }
}

export const useScopeReferenceStore = create<ScopeReferenceState>((set, get) => ({
  path: null,
  name: null,
  revision: 0,
  ready: false,
  error: null,
  referencePoint: null,
  placingReference: false,
  blocked: false,
  pin(path, options) {
    const ticket = ++pinSeq;
    const prevPoint = get().referencePoint;
    const keepPoint = prevPoint && (!prevPoint.onReference || prevPoint.path === path) ? prevPoint : null;
    set({
      path,
      name: referenceDisplayName(path),
      ready: false,
      error: null,
      referencePoint: keepPoint,
      placingReference: prevPoint?.path === path ? get().placingReference : false
    });
    void invokeSetReference(path, options).then((status) => {
      if (ticket !== pinSeq || !status || get().path === null) return;
      const current = get();
      // A fast background render can emit scope-reference-updated (ready or
      // error) before set_scope_reference's invoke reply arrives: never
      // regress ready, clear an already-reported error, or overwrite a newer
      // revision.
      if (current.revision > status.revision) return;
      const alreadySettled = current.revision === status.revision && (current.ready || current.error !== null);
      if (alreadySettled) return;
      set({
        revision: status.revision,
        ready: status.ready,
        error: status.error ?? null
      });
      if (status.ready) get().refreshReferenceSample();
    });
  },
  clear() {
    pinSeq += 1;
    sampleSeq += 1;
    const prevPoint = get().referencePoint;
    set({
      path: null,
      name: null,
      ready: false,
      error: null,
      placingReference: false,
      referencePoint: prevPoint?.onReference ? null : prevPoint
    });
    void invokeSetReference(null);
  },
  setPlacingReference(placing) {
    const active = placing && !get().blocked && get().path !== null;
    if (active) useSamplePointsStore.getState().setPlacing(false);
    set({ placingReference: active });
  },
  setBlocked(blocked) {
    set({ blocked, placingReference: blocked ? false : get().placingReference });
  },
  placeReferencePoint(path, x, y) {
    if (get().path !== path) return;
    const cx = clamp01(x);
    const cy = clamp01(y);
    const prev = get().referencePoint;
    const prevSample = prev && prev.onReference && prev.path === path ? prev.sample : null;
    set({
      referencePoint: { path, x: cx, y: cy, onReference: true, sample: prevSample }
    });
    if (get().ready) get().refreshReferenceSample();
  },
  pinSampleAsReference(path, x, y, sample) {
    const onReference = get().path === path;
    // Keep the live sample just read from Develop directly so pinning a point
    // on the open reference photo never jumps to a different-resolution reading
    // against itself; later recipe or Soft Proof changes still re-sample it.
    set({
      referencePoint: { path, x: clamp01(x), y: clamp01(y), onReference, sample }
    });
  },
  refreshReferenceSample() {
    const point = get().referencePoint;
    if (!point?.onReference || !get().ready || get().path !== point.path) return;
    const ticket = ++sampleSeq;
    const { path, x, y } = point;
    void invokeSampleReference(path, [x, y]).then((sample) => {
      if (ticket !== sampleSeq) return;
      const current = get().referencePoint;
      if (!current?.onReference || current.path !== path) return;
      set({ referencePoint: { ...current, sample } });
    });
  },
  clearReferencePoint() {
    sampleSeq += 1;
    set({ referencePoint: null, placingReference: false });
  },
  followMoves(remap, moves) {
    const state = get();
    const nextPath = state.path ? remap(state.path) : null;
    const nextPoint = state.referencePoint ? { ...state.referencePoint, path: remap(state.referencePoint.path) } : null;
    const pathMoved = nextPath !== state.path;
    const pointMoved = nextPoint !== null && nextPoint.path !== state.referencePoint?.path;
    if (!pathMoved && !pointMoved) return;
    set({
      ...(pathMoved && nextPath ? { path: nextPath, name: referenceDisplayName(nextPath) } : {}),
      ...(pointMoved ? { referencePoint: nextPoint } : {})
    });
    if (pathMoved && moves.length) invokeFollowReferenceMoves(moves);
  },
  handleReferenceUpdated(status) {
    const state = get();
    if (!status.path || state.path !== status.path) return;
    if (status.revision < state.revision) return;
    set({
      revision: status.revision,
      ready: status.ready,
      error: status.error ?? null
    });
    if (status.ready) get().refreshReferenceSample();
  }
}));

// Placing numbered edit points and placing the reference point × are mutually exclusive.
useSamplePointsStore.subscribe((state, previous) => {
  if (state.placing && !previous.placing && useScopeReferenceStore.getState().placingReference) {
    useScopeReferenceStore.getState().setPlacingReference(false);
  }
});
