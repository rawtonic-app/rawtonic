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
  /** Another canvas tool (a picker, a targeted adjustment, crop, spots,
   * masks, split view) has the photo: no placing meanwhile. */
  blocked: boolean;
  /** The point Delete removes (the last one placed or touched), and its photo. */
  selected: { path: string; id: number } | null;
  /** Places a point; its id (the lowest free number), or null at the limit. */
  add(path: string, x: number, y: number): number | null;
  move(path: string, id: number, x: number, y: number): void;
  remove(path: string, id: number): void;
  clear(path: string): void;
  setPlacing(placing: boolean): void;
  setBlocked(blocked: boolean): void;
  select(path: string, id: number | null): void;
  setSamples(samples: Record<number, ScopeSample | null>): void;
}

const clamp01 = (v: number) => Math.min(1, Math.max(0, v));

export const useSamplePointsStore = create<SamplePointsState>((set, get) => ({
  points: {},
  samples: {},
  placing: false,
  blocked: false,
  selected: null,
  add(path, x, y) {
    const current = get().points[path] ?? [];
    if (current.length >= MAX_SAMPLE_POINTS) return null;
    const used = new Set(current.map((p) => p.id));
    let id = 1;
    while (used.has(id)) id += 1;
    set({
      points: { ...get().points, [path]: [...current, { id, x: clamp01(x), y: clamp01(y) }] },
      selected: { path, id }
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
      selected: { path, id }
    });
  },
  remove(path, id) {
    const current = get().points[path];
    if (!current) return;
    const { [id]: _gone, ...samples } = get().samples;
    set({
      points: { ...get().points, [path]: current.filter((p) => p.id !== id) },
      samples,
      selected: get().selected?.path === path && get().selected?.id === id ? null : get().selected
    });
  },
  clear(path) {
    const { [path]: _gone, ...points } = get().points;
    set({ points, samples: {}, selected: get().selected?.path === path ? null : get().selected });
  },
  setPlacing: (placing) => set({ placing: placing && !get().blocked }),
  setBlocked: (blocked) => set({ blocked, placing: blocked ? false : get().placing }),
  select: (path, id) => set({ selected: id === null ? null : { path, id } }),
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
/** Points within this many scope pixels share one label. */
const SAMPLE_LABEL_GAP = 6;

/** Numbered marks at `marks`' places with their labels: marks that land on
 * (nearly) the same place, as grey patches of different brightness do,
 * share one label naming all their numbers ("1·3"), so none hides another. */
export function sampleLabels<T extends { id: number; x: number; y: number }>(
  marks: readonly T[]
): { ids: number[]; x: number; y: number }[] {
  const labels: { ids: number[]; x: number; y: number }[] = [];
  for (const mark of marks) {
    const near = labels.find((l) => Math.hypot(l.x - mark.x, l.y - mark.y) < SAMPLE_LABEL_GAP);
    if (near) near.ids.push(mark.id);
    else labels.push({ ids: [mark.id], x: mark.x, y: mark.y });
  }
  return labels;
}

/** A label's text box, in the plot's units across and its own units down:
 * its numbers, the lines they are drawn in, and its left, top, width and
 * height. */
export interface LabelBox {
  ids: number[];
  lines: string[];
  left: number;
  top: number;
  width: number;
  height: number;
}

interface LabelLayout {
  /** The plot's width and height (the height in the unit of `lineHeight`). */
  width?: number;
  height?: number;
  charWidth?: number;
  lineHeight?: number;
}

/** `ids` as lines of at most `maxChars` characters ("1·2·3"). */
function wrapIds(ids: readonly number[], maxChars: number): string[] {
  const lines: string[] = [];
  for (const id of ids) {
    const last = lines[lines.length - 1];
    if (last !== undefined && last.length + 1 + String(id).length <= maxChars)
      lines[lines.length - 1] = `${last}·${id}`;
    else lines.push(String(id));
  }
  return lines;
}

/** Where the labels of `marks` go in a plot: each one's text box beside its
 * mark (right and above, or left where it would leave the plot), wrapped to
 * at most 40 % of the plot's width, moved up or down a line at a time until
 * it overlaps no box placed before it, and always inside the plot. Where
 * no free place is left, its numbers join the label it would overlap, so
 * no label ever covers another. The marks themselves stay at their
 * measured places. */
export function placeLabels<T extends { id: number; x: number; y: number }>(
  marks: readonly T[],
  { width = 256, height = 256, charWidth = 5.5, lineHeight = 10 }: LabelLayout = {}
): LabelBox[] {
  const maxChars = Math.max(2, Math.floor((width * 0.4) / charWidth));
  const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
  const placed: (LabelBox & { x: number; y: number })[] = [];
  const box = (ids: number[], x: number, y: number) => {
    const lines = wrapIds(ids, maxChars);
    const w = Math.max(...lines.map((l) => l.length)) * charWidth;
    const h = Math.min(height, lines.length * lineHeight);
    const right = x + 5;
    const left = clamp(right + w <= width - 1 ? right : x - 5 - w, 0, Math.max(0, width - w));
    const top = clamp(y - 6 - lineHeight / 2, 0, Math.max(0, height - h));
    return { ids, lines, left, top, width: w, height: h, x, y };
  };
  const hits = (a: LabelBox, b: LabelBox) =>
    a.left < b.left + b.width && b.left < a.left + a.width && a.top < b.top + b.height && b.top < a.top + a.height;
  // Places a label at the nearest free place (a line up, down, two up, two
  // down, …); where none is left, it joins the label it would cover, which
  // leaves its place and is placed again with both numbers, until it fits.
  // Each join removes a placed label, so this ends; the last one alone fits.
  const place = (ids: number[], x: number, y: number) => {
    for (;;) {
      const start = box(ids, x, y);
      for (let step = 0; step <= 2 * Math.ceil(height / lineHeight); step += 1) {
        const offset = Math.ceil(step / 2) * lineHeight * (step % 2 === 1 ? -1 : 1);
        const top = start.top + offset;
        if (top < 0 || top > height - start.height) continue;
        const candidate = { ...start, top };
        if (!placed.some((b) => hits(candidate, b))) {
          placed.push(candidate);
          return;
        }
      }
      const at = placed.findIndex((b) => hits(start, b));
      if (at < 0) {
        // Taller than the plot: drawn from its top, alone in its rows.
        placed.push(start);
        return;
      }
      const [target] = placed.splice(at, 1);
      ids = [...target.ids, ...ids];
      x = target.x;
      y = target.y;
    }
  };
  for (const label of sampleLabels(marks)) place(label.ids, label.x, label.y);
  return placed.map(({ ids, lines, left, top, width: w, height: h }) => ({
    ids,
    lines,
    left,
    top,
    width: w,
    height: h
  }));
}
