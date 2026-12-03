import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Invokes } from '../components/ui/AppProperties';
import { loadProbeFrame } from './edaRgbaProbe';
import { previewFrameType } from '../utils/previewFrameType';

export interface BrowserViewFrame {
  /** The photograph, recipe and codec it shows (`hardKey`). */
  contentKey: string;
  url: string;
  rgba?: ImageData;
  width: number;
  height: number;
  /** The width in pixels of the whole frame as developed (of a region
   * frame: the whole frame it was cut from). */
  pixelWidth: number;
  /** The part of the photograph the frame shows (normalised); null: all. */
  region: ViewRegion | null;
  /** The backend's name for exactly this frame (`browser_view_token`). */
  token: string;
  /** The framing it was developed with (crop, orientation, flips,
   * straightening, warp; `browser_geometry_key`): a region is drawn over
   * a whole frame only of the same. */
  geometry: string;
  /** The `generation` it was developed in. */
  generation: string;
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
 * (u32), for a cell's region followed by the region's x, y, width and
 * height in the shown photograph's px (f32), as a normalised region, then
 * the frame's geometry key and token (u64). An empty answer: the frame asked for is the one
 * already held (`have`). */
export function parseBrowserView(buffer: ArrayBuffer, cell: boolean) {
  const headerBytes = cell ? 40 : 24;
  if (buffer.byteLength <= headerBytes) throw new Error('Empty browser view');
  const header = new DataView(buffer);
  const width = header.getUint32(0, true);
  const height = header.getUint32(4, true);
  const geometry = header.getBigUint64(headerBytes - 16, true).toString();
  const token = header.getBigUint64(headerBytes - 8, true).toString();
  if (!cell || width <= 0 || height <= 0) return { headerBytes, width, height, region: null, geometry, token };
  const [x, y, w, h] = [8, 12, 16, 20].map((at) => header.getFloat32(at, true));
  const region: ViewRegion = [x / width, y / height, w / width, h / height];
  return { headerBytes, width, height, region, geometry, token };
}

/** Whether a whole frame may be drawn beneath a region frame (a pan uncovers it): the same
 * framing (geometry key) and shown size. */
export function sameFraming(whole: BrowserViewFrame, region: BrowserViewFrame): boolean {
  return whole.geometry === region.geometry && whole.width === region.width && whole.height === region.height;
}

/** How long a new request waits before it is sent: a pan, zoom or new
 * photograph gathers for a moment; a new revision of the same request
 * (an edit) goes as soon as asked. */
const GATHER_MS = 100;

interface Wanted {
  /** Path, recipe and codec: a frame of other content is never shown. */
  hard: string;
  /** All that is asked but the revision. */
  request: string;
  key: string;
  generation: string;
  args: {
    path: string;
    jsAdjustments: unknown;
    targetResolution: number;
    lossless: boolean | null;
    region: ViewRegion | null;
    cell: BrowserCellRequest | null;
    marks?: boolean;
  };
  due: boolean;
  started: boolean;
  /** Asked again without the held frame's token (`have`). */
  fresh?: boolean;
}

/** An isolated developed frame. A frame of another photograph, recipe or
 * codec is never shown; while a newer revision (an edit) or another size
 * or region of the same is developed, the last frame stays. At most one
 * request of the same content is sent at a time, the newest asked going
 * next (a slider drag shows each frame that is ready, none is thrown
 * away); the token of the frame held goes with it, so an unchanged frame
 * is not developed again. A new `generation` (a new GPU device or monitor
 * transform) develops it anew. Every object URL is released when
 * superseded or unmounted. */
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
  cell: BrowserCellRequest | null = null,
  /** `marks`: with the view's clipping marks of the recipe (`showClipping`),
   * as the editor's own frames beside it; else without, as cells. */
  options: { generation?: string; marks?: boolean } = {}
) {
  const generation = options.generation ?? '';
  const marks = options.marks === true;
  const regionKey = region ? region.join(',') : null;
  const cellKey = cell ? JSON.stringify(cell) : null;
  const hard = JSON.stringify([path, recipe, lossless, marks]);
  const request = JSON.stringify([hard, resolution, regionKey, cellKey]);
  const key = JSON.stringify([request, revision, generation]);
  const [frame, setFrame] = useState<BrowserViewFrame | null>(null);
  const [error, setError] = useState<{ key: string; message: string } | null>(null);
  const urlRef = useRef<string | null>(null);
  const frameRef = useRef<BrowserViewFrame | null>(null);
  const wantedRef = useRef<Wanted | null>(null);
  const latestKey = useRef(key);
  latestKey.current = key;
  const inflightRef = useRef<Wanted | null>(null);
  const mountedRef = useRef(true);
  const pumpRef = useRef<() => void>(() => {});
  pumpRef.current = () => {
    const wanted = wantedRef.current;
    if (!wanted || !wanted.due || wanted.started) return;
    // The same request is being developed: the newest revision goes once
    // it is in (the backend develops one browser view at a time anyway).
    const inflight = inflightRef.current;
    const probeEnabled = import.meta.env.VITE_RAWTONIC_EDA_RGBA === '1' && !!wanted.args.cell;
    if (inflight && (probeEnabled || inflight.request === wanted.request)) return;
    wanted.started = true;
    inflightRef.current = wanted;
    const held = frameRef.current;
    const have =
      !wanted.fresh && held && held.contentKey === wanted.hard && held.generation === wanted.generation
        ? held.token
        : null;
    reportAsked(wanted.args.path, wanted.args.cell ? 'region' : 'whole');
    const settle = () => {
      if (inflightRef.current === wanted) inflightRef.current = null;
      if (mountedRef.current) pumpRef.current();
    };
    void invoke<ArrayBuffer>(Invokes.RenderBrowserView, { ...wanted.args, have })
      .then(async (buffer) => {
        // Another photograph, recipe or codec is asked for now: not shown.
        if (!mountedRef.current || wantedRef.current?.hard !== wanted.hard) return;
        if (wantedRef.current === wanted) setError(null);
        if (buffer.byteLength === 0) {
          // The frame held is this one, unless another arrived meanwhile
          // (a quick zoom out and back): then it is asked for in full.
          if (frameRef.current?.token !== have) {
            wanted.started = false;
            wanted.fresh = true;
          }
          return;
        }
        const parsed = parseBrowserView(buffer, !!wanted.args.cell);
        const bytes = buffer.slice(parsed.headerBytes);
        const rgba =
          probeEnabled && bytes.byteLength >= 4 && new DataView(bytes).getUint32(0) === 0x52474241
            ? await loadProbeFrame(bytes)
            : null;
        // A fetched token belongs to one request, including its render
        // generation. A newer edit, pan, monitor or device can supersede it.
        if (rgba && (!mountedRef.current || wantedRef.current !== wanted || latestKey.current !== wanted.key)) return;
        const url = rgba ? '' : URL.createObjectURL(new Blob([bytes], { type: previewFrameType(bytes) }));
        if (urlRef.current) URL.revokeObjectURL(urlRef.current);
        urlRef.current = url;
        const part = parsed.region ?? wanted.args.region;
        const next: BrowserViewFrame = {
          contentKey: wanted.hard,
          url,
          ...(rgba ? { rgba } : {}),
          width: parsed.width,
          height: parsed.height,
          pixelWidth: (rgba?.width ?? frameWidth(new Uint8Array(bytes))) / (part ? part[2] : 1),
          region: part,
          token: parsed.token,
          geometry: parsed.geometry,
          generation: wanted.generation
        };
        frameRef.current = next;
        setFrame(next);
      })
      .catch((err: unknown) => {
        if (mountedRef.current && wantedRef.current === wanted) setError({ key: wanted.key, message: String(err) });
      })
      .finally(settle);
  };
  useEffect(() => {
    if (!path) {
      wantedRef.current = null;
      return;
    }
    const previous = wantedRef.current;
    const wanted: Wanted = {
      hard,
      request,
      key,
      generation,
      args: {
        path,
        jsAdjustments: recipe ? JSON.parse(recipe) : null,
        targetResolution: resolution,
        lossless,
        region: regionKey ? (regionKey.split(',').map(Number) as unknown as ViewRegion) : null,
        cell: cellKey ? (JSON.parse(cellKey) as BrowserCellRequest) : null,
        ...(marks ? { marks: true } : {})
      },
      due: false,
      started: false
    };
    wantedRef.current = wanted;
    const delay = previous?.request === request ? 0 : GATHER_MS;
    const timer = setTimeout(() => {
      wanted.due = true;
      pumpRef.current();
    }, delay);
    return () => clearTimeout(timer);
    // Keyed by value (`key` holds every input).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (urlRef.current) URL.revokeObjectURL(urlRef.current);
    };
  }, []);
  return {
    frame: path && frame?.contentKey === hard && (!frame.rgba || frame.generation === generation) ? frame : null,
    error: error?.key === key ? error.message : null
  };
}
