import { create } from 'zustand';
import type { ScopeSample } from './scopeSamples';

/** Sample points (VSC1): numbered points on the photo whose colour the list,
 * the vectorscope and the histogram follow live. View state of the session,
 * per photo; never in the recipe, its XMP or an export. */

/** Capture One's count; Lightroom offers nine. */
export const MAX_SAMPLE_POINTS = 20;
/** Half-size of the block a point averages: 11 × 11 pixels of the frame the
 * scopes count, the colour pickers' and the pointer readout's block. */
export const SAMPLE_RADIUS = 5;

/** A point on the photograph as shown (0–1 across and down its frame). */
export interface SamplePoint {
  id: number;
  x: number;
  y: number;
}

export type SampleFormat = 'rgb' | 'lab' | 'hsl';
export const SAMPLE_FORMATS: SampleFormat[] = ['rgb', 'lab', 'hsl'];

export function sampleFormat(value: unknown): SampleFormat {
  return SAMPLE_FORMATS.includes(value as SampleFormat) ? (value as SampleFormat) : 'rgb';
}

interface SamplePointsState {
  /** Per photo (path), its points in the order they were placed. */
  points: Record<string, SamplePoint[]>;
  /** The newest samples of the shown photo's points, by id (null: the
   * frame does not hold the point yet). */
  samples: Record<number, ScopeSample | null>;
  /** The tool that places, moves and removes points on the photo. */
  placing: boolean;
  /** The point Delete removes (the last one placed or touched). */
  selected: number | null;
  /** Places a point; its id (the lowest free number), or null at the limit. */
  add(path: string, x: number, y: number): number | null;
  move(path: string, id: number, x: number, y: number): void;
  remove(path: string, id: number): void;
  clear(path: string): void;
  setPlacing(placing: boolean): void;
  select(id: number | null): void;
  setSamples(samples: Record<number, ScopeSample | null>): void;
}

const clamp01 = (v: number) => Math.min(1, Math.max(0, v));

export const useSamplePointsStore = create<SamplePointsState>((set, get) => ({
  points: {},
  samples: {},
  placing: false,
  selected: null,
  add(path, x, y) {
    const current = get().points[path] ?? [];
    if (current.length >= MAX_SAMPLE_POINTS) return null;
    const used = new Set(current.map((p) => p.id));
    let id = 1;
    while (used.has(id)) id += 1;
    set({
      points: { ...get().points, [path]: [...current, { id, x: clamp01(x), y: clamp01(y) }] },
      selected: id
    });
    return id;
  },
  move(path, id, x, y) {
    const current = get().points[path];
    if (!current?.some((p) => p.id === id)) return;
    set({
      points: {
        ...get().points,
        [path]: current.map((p) => (p.id === id ? { id, x: clamp01(x), y: clamp01(y) } : p))
      },
      selected: id
    });
  },
  remove(path, id) {
    const current = get().points[path];
    if (!current) return;
    const { [id]: _gone, ...samples } = get().samples;
    set({
      points: { ...get().points, [path]: current.filter((p) => p.id !== id) },
      samples,
      selected: get().selected === id ? null : get().selected
    });
  },
  clear(path) {
    const { [path]: _gone, ...points } = get().points;
    set({ points, samples: {}, selected: null });
  },
  setPlacing: (placing) => set({ placing }),
  select: (selected) => set({ selected }),
  setSamples: (samples) => set({ samples })
}));

const NO_POINTS: SamplePoint[] = [];

/** The points of `path` (a stable empty list when it has none). */
export function pointsOf(state: Pick<SamplePointsState, 'points'>, path: string | undefined): SamplePoint[] {
  return (path && state.points[path]) || NO_POINTS;
}

/** Hue (degrees), saturation and lightness (percent) of sRGB 0–255. */
export function hsl([r, g, b]: readonly number[]): [number, number, number] {
  const [rn, gn, bn] = [r, g, b].map((v) => Math.min(1, Math.max(0, v / 255)));
  const max = Math.max(rn, gn, bn);
  const min = Math.min(rn, gn, bn);
  const lightness = (max + min) / 2;
  const chroma = max - min;
  if (chroma < 1e-9) return [0, 0, lightness * 100];
  const saturation = chroma / (1 - Math.abs(2 * lightness - 1));
  let hue: number;
  if (max === rn) hue = ((gn - bn) / chroma) % 6;
  else if (max === gn) hue = (bn - rn) / chroma + 2;
  else hue = (rn - gn) / chroma + 4;
  return [(hue * 60 + 360) % 360, saturation * 100, lightness * 100];
}
