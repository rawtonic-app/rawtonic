import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Invokes } from '../components/ui/AppProperties';
import { previewFrameType } from '../utils/previewFrameType';

export interface BrowserViewFrame {
  key: string;
  contentKey: string;
  url: string;
  width: number;
  height: number;
  /** The width in pixels of the whole frame as developed (of a region
   * frame: the whole frame it was cut from). */
  pixelWidth: number;
  /** The part of the photograph the frame shows (normalised); null: all. */
  region: ViewRegion | null;
}

/** Normalised x, y, width and height of a region of the photograph. */
export type ViewRegion = readonly [number, number, number, number];

/** A multi-view cell's size (device px) and zoom: from 100 % the backend
 * develops the region of the photograph the cell shows at full resolution
 * (as native cells), and says which region that is. */
export interface BrowserCellRequest {
  zoom: { scale: number; center: readonly [number, number] };
  width: number;
  height: number;
}

/** The width in a PNG's header or a baseline or progressive JPEG's frame
 * header; 0 if none. */
export function frameWidth(bytes: Uint8Array): number {
  if (bytes.length >= 24 && bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47) {
    return ((bytes[16] << 24) | (bytes[17] << 16) | (bytes[18] << 8) | bytes[19]) >>> 0;
  }
  let at = 2;
  while (at + 9 < bytes.length && bytes[at] === 0xff) {
    const marker = bytes[at + 1];
    const length = (bytes[at + 2] << 8) | bytes[at + 3];
    if (marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc) {
      return (bytes[at + 7] << 8) | bytes[at + 8];
    }
    if (marker === 0xda) return 0;
    at += 2 + length;
  }
  return 0;
}

/** Profiling builds log each browser view asked for (`[PERF]` in the app
 * log), the start of a multi-view cell's settle. */
function reportAsked(path: string, layer: 'whole' | 'region') {
  if (import.meta.env.VITE_RAWTONIC_PERF !== '1') return;
  const record = { stage: 'browser_view_asked', layer, path, epoch_ms: Date.now() };
  void invoke(Invokes.FrontendLog, { level: 'info', message: `[PERF] ${JSON.stringify(record)}` }).catch(() => {});
}

/** The header of a browser view: the shown photograph's width and height
 * (u32), for a cell's region (`cell`) followed by the region's x, y, width
 * and height in the shown photograph's px (f32), as a normalised region. */
export function parseBrowserView(buffer: ArrayBuffer, cell: boolean) {
  const headerBytes = cell ? 24 : 8;
  if (buffer.byteLength <= headerBytes) throw new Error('Empty browser view');
  const header = new DataView(buffer);
  const width = header.getUint32(0, true);
  const height = header.getUint32(4, true);
  if (!cell || width <= 0 || height <= 0) return { headerBytes, width, height, region: null };
  const [x, y, w, h] = [8, 12, 16, 20].map((at) => header.getFloat32(at, true));
  const region: ViewRegion = [x / width, y / height, w / width, h / height];
  return { headerBytes, width, height, region };
}

/** An isolated developed frame. Stale completions cannot replace a newer
 * photo/recipe, and every object URL is released when superseded/unmounted. */
export function useBrowserViewPreview(
  path: string | null,
  recipe: string | null,
  resolution: number,
  revision = '',
  /** Encode as the frame compared with (lossless or not); else the
   * backend's own choice for the frame's scale. */
  lossless: boolean | null = null,
  /** Only this part of the frame (the editor's region frame at 100 %). */
  region: ViewRegion | null = null,
  /** A zoomed cell's region at full resolution instead of a frame. */
  cell: BrowserCellRequest | null = null
) {
  const regionKey = region ? region.join(',') : null;
  const cellKey = cell ? JSON.stringify(cell) : null;
  const key = JSON.stringify([path, recipe, resolution, revision, lossless, regionKey, cellKey]);
  // A region frame of the same content stays (at its own place) while the
  // region it is asked for changes: a pan shows it until the new one arrives.
  const contentKey = JSON.stringify([path, recipe, revision, lossless]);
  const [frame, setFrame] = useState<BrowserViewFrame | null>(null);
  const [error, setError] = useState<{ key: string; message: string } | null>(null);
  const urlRef = useRef<string | null>(null);
  useEffect(() => {
    if (!path) return;
    let cancelled = false;
    const shown: ViewRegion | null = regionKey ? (regionKey.split(',').map(Number) as unknown as ViewRegion) : null;
    const asked: BrowserCellRequest | null = cellKey ? (JSON.parse(cellKey) as BrowserCellRequest) : null;
    const timer = setTimeout(() => {
      reportAsked(path, asked ? 'region' : 'whole');
      void invoke<ArrayBuffer>(Invokes.RenderBrowserView, {
        path,
        jsAdjustments: recipe ? JSON.parse(recipe) : null,
        targetResolution: resolution,
        lossless,
        region: shown,
        cell: asked
      })
        .then((buffer) => {
          if (cancelled) return;
          const parsed = parseBrowserView(buffer, !!asked);
          const frame = buffer.slice(parsed.headerBytes);
          const url = URL.createObjectURL(new Blob([frame], { type: previewFrameType(frame) }));
          if (urlRef.current) URL.revokeObjectURL(urlRef.current);
          urlRef.current = url;
          // A retry that succeeds clears the earlier failure of this request.
          setError(null);
          const part = parsed.region ?? shown;
          setFrame({
            key,
            contentKey,
            url,
            width: parsed.width,
            height: parsed.height,
            pixelWidth: frameWidth(new Uint8Array(frame)) / (part ? part[2] : 1),
            region: part
          });
        })
        .catch((err: unknown) => {
          if (!cancelled) setError({ key, message: String(err) });
        });
    }, 100);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [path, recipe, resolution, lossless, regionKey, cellKey, key, contentKey]);
  useEffect(
    () => () => {
      if (urlRef.current) URL.revokeObjectURL(urlRef.current);
    },
    []
  );
  return {
    frame: path && frame?.contentKey === contentKey ? frame : null,
    error: error?.key === key ? error.message : null
  };
}
