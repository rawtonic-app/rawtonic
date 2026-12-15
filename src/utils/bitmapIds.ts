import type { Adjustments, AiPatch, MaskContainer } from './adjustments';
import type { SubMask } from '../components/panel/right/Masks';

const bitmapOf = (sub: SubMask): unknown => {
  const parameters = sub.parameters as Record<string, unknown> | undefined;
  return parameters?.maskDataBase64 ?? parameters?.mask_data_base64 ?? null;
};

/** The bitmaps of `adjustments` by component or patch id. */
function bitmapsById(adjustments: Adjustments | undefined): Map<string, unknown> {
  const bitmaps = new Map<string, unknown>();
  const subs = (list: SubMask[] | undefined) => list?.forEach((sub) => bitmaps.set(sub.id, bitmapOf(sub)));
  adjustments?.masks?.forEach((mask: MaskContainer) => subs(mask.subMasks));
  adjustments?.aiPatches?.forEach((patch: AiPatch) => {
    bitmaps.set(patch.id, patch.patchData ? JSON.stringify(patch.patchData) : null);
    subs(patch.subMasks);
  });
  return bitmaps;
}

/** `adjustments` with a new id for each AI bitmap (mask component, AI
 * patch): the native side keeps bitmaps by id and the preview leaves out
 * one it has sent (or is sending) under an id, so a bitmap computed again
 * since `adjustments` were made (a snapshot, a pasted recipe) would be shown
 * instead. Under ids of their own the restored bitmaps always arrive. One
 * that `shown` (the recipe on screen) holds as it is under its id keeps it:
 * that is the bitmap the native side has. */
export function withOwnBitmapIds(adjustments: Adjustments, shown?: Adjustments): Adjustments {
  const kept = bitmapsById(shown);
  const own = <T extends { id: string }>(item: T, bitmap: unknown): T =>
    bitmap && !(kept.has(item.id) && kept.get(item.id) === bitmap) ? { ...item, id: crypto.randomUUID() } : item;
  const subMasks = (list: SubMask[] | undefined) => list?.map((sub) => own(sub, bitmapOf(sub)));
  return {
    ...adjustments,
    masks: adjustments.masks?.map((mask: MaskContainer) => ({ ...mask, subMasks: subMasks(mask.subMasks) ?? [] })),
    aiPatches: adjustments.aiPatches?.map((patch: AiPatch) => ({
      ...own(patch, patch.patchData ? JSON.stringify(patch.patchData) : null),
      subMasks: subMasks(patch.subMasks) ?? patch.subMasks
    }))
  };
}

/** The start of what is sent in place of a mask bitmap the native side
 * already holds under the component's id: `cached:<key>`, the key naming
 * the bitmap's content (`CACHED_BITMAP` in
 * crates/engine/src/adjustment_utils.rs). Requests run independently (the
 * preview, queued exports carrying another bitmap under the same id), so
 * the reference names which bitmap it means. A null bitmap means the
 * component has none and renders nothing. */
export const CACHED_BITMAP = 'cached';
const MASK_DATA_KEYS = ['maskDataBase64', 'mask_data_base64'] as const;

/** The key of a bitmap's content, as the native side computes it
 * (`bitmap_key`): cyrb53 (public domain, by bryc) over the string's UTF-16
 * code units, in decimal. */
export function bitmapKey(bitmap: string): string {
  let h1 = 0xdeadbeef;
  let h2 = 0x41c6ce57;
  for (let i = 0; i < bitmap.length; i++) {
    const unit = bitmap.charCodeAt(i);
    h1 = Math.imul(h1 ^ unit, 2654435761);
    h2 = Math.imul(h2 ^ unit, 1597334677);
  }
  h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507);
  h1 ^= Math.imul(h2 ^ (h2 >>> 13), 3266489909);
  h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507);
  h2 ^= Math.imul(h1 ^ (h1 >>> 13), 3266489909);
  return String(4294967296 * (2097151 & h2) + (h1 >>> 0));
}

/** What is sent in place of `bitmap` once the native side holds it. */
export const cachedBitmapRef = (bitmap: string): string => `${CACHED_BITMAP}:${bitmapKey(bitmap)}`;

/** The bitmap last sent whole under each component id (by value; `sent`
 * says which arrived), with its reference once computed. A bitmap that
 * changed under its id since (an AI selection computed again, an undo or
 * redo across it) goes whole again. */
const lastSent = new Map<string, { bitmap: unknown; ref?: string }>();

/** In the request-owned `subMasks` array, replaces entries to refer to
 * each mask bitmap already `sent` under its component's id by its content
 * instead of sending it again, unless the bitmap changed under that id
 * since it was sent; returns the ids carrying their bitmap whole, to be
 * added to `sent` once the request went through. A component without a
 * bitmap (a People selection with its last part unticked) renders none and
 * is forgotten in `sent`: a bitmap computed under that id later goes out
 * whole instead of being referred to. */
export function referToSentMaskBitmaps(subMasks: SubMask[] | undefined, sent: Set<string>): string[] {
  const newlySent: string[] = [];
  if (!Array.isArray(subMasks)) return newlySent;
  if (lastSent.size > 2 * sent.size + 64) {
    for (const id of lastSent.keys()) if (!sent.has(id)) lastSent.delete(id);
  }
  for (const [index, sub] of subMasks.entries()) {
    const parameters = sub.parameters as Record<string, unknown> | undefined;
    if (!sub.id || !parameters) continue;
    const keys = MASK_DATA_KEYS.filter((key) => key in parameters);
    if (keys.length === 0) continue;
    const bitmap = bitmapOf(sub);
    const last = lastSent.get(sub.id);
    if (keys.every((key) => parameters[key] === null || parameters[key] === undefined)) {
      sent.delete(sub.id);
      lastSent.delete(sub.id);
    } else if (typeof bitmap === 'string' && sent.has(sub.id) && (!last || last.bitmap === bitmap)) {
      const ref = last?.ref ?? cachedBitmapRef(bitmap);
      if (last) last.ref = ref;
      const updated = { ...parameters };
      for (const key of keys) if (updated[key] != null) updated[key] = ref;
      subMasks[index] = { ...sub, parameters: updated as SubMask['parameters'] };
    } else {
      lastSent.set(sub.id, { bitmap });
      newlySent.push(sub.id);
    }
  }
  return newlySent;
}
