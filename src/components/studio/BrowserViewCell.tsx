import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { Loader2, TriangleAlert } from 'lucide-react';
import { Invokes } from '../ui/AppProperties';
import { sameFraming, useBrowserViewPreview, type ViewRegion } from '../../hooks/useBrowserViewPreview';
import { useMultiViewStore } from '../../store/useMultiViewStore';
import { fitScaleOf, type SharedZoom } from '../../utils/multiView';
import { drawsSharpPixels, SHARP_PIXELS_FROM_ZOOM } from '../../utils/viewerDisplay';

/** Profiling builds log each frame a cell's image loads (`[PERF]` in the
 * app log): the multi view's settle measurement. */
function reportLoaded(
  path: string,
  layer: 'whole' | 'region',
  probe?: { transport: 'rgba' | 'image'; width: number; height: number }
) {
  if (import.meta.env.VITE_RAWTONIC_PERF !== '1') return;
  const report = (stage: string) => {
    const record = { stage, layer, path, ...probe, epoch_ms: Date.now() };
    void invoke(Invokes.FrontendLog, { level: 'info', message: `[PERF] ${JSON.stringify(record)}` }).catch(() => {});
  };
  report('browser_cell_frame');
  if (import.meta.env.VITE_RAWTONIC_EDA_RGBA === '1' && layer === 'region') {
    // A common post-update webview boundary for both transports.
    requestAnimationFrame(() => requestAnimationFrame(() => report('eda_cell_raf')));
  }
}

function ProbeCanvas({ rgba, path, style }: { rgba: ImageData; path: string; style: CSSProperties }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    const context = canvas.current?.getContext('2d');
    if (!context) return;
    context.putImageData(rgba, 0, 0);
    reportLoaded(path, 'region', { transport: 'rgba', width: rgba.width, height: rgba.height });
  }, [rgba, path]);
  return (
    <canvas
      ref={canvas}
      width={rgba.width}
      height={rgba.height}
      data-region="full-resolution"
      style={{ ...style, position: 'absolute', pointerEvents: 'none' }}
    />
  );
}

/** From this zoom (device px per photograph px) a cell shows the region it
 * shows developed from the photograph's own pixels, as native cells and the
 * editor's viewer do; 100 % within the webview's rounding (the backend's
 * `snapped_scale`). */
export const CELL_REGION_FROM_ZOOM = 1 - 5e-4;

/** What a secondary cell is drawn from at `zoom`: the visible region at
 * full resolution from 100 %, else a reduced frame of the whole photograph
 * (at fit and below 100 % it is as sharp as shown). */
export function cellFrameSource(zoom: SharedZoom | null): 'region' | 'reduced' {
  return zoom && zoom.scale >= CELL_REGION_FROM_ZOOM ? 'region' : 'reduced';
}

/** The part of a photograph of `shown` size (px) a cell of `area` (CSS px)
 * shows at `zoom`, normalised (as the backend's `zoomed_region` without a
 * margin). */
export function visibleRegion(
  zoom: SharedZoom,
  area: { width: number; height: number },
  shown: { width: number; height: number },
  dpr: number
): ViewRegion {
  const w = (area.width * dpr) / zoom.scale / shown.width;
  const h = (area.height * dpr) / zoom.scale / shown.height;
  const x1 = Math.max(0, zoom.center[0] - w / 2);
  const y1 = Math.max(0, zoom.center[1] - h / 2);
  const x2 = Math.min(1, zoom.center[0] + w / 2);
  const y2 = Math.min(1, zoom.center[1] + h / 2);
  return [x1, y1, Math.max(0, x2 - x1), Math.max(0, y2 - y1)];
}

function covers(outer: ViewRegion, inner: ViewRegion): boolean {
  const e = 1e-4;
  return (
    outer[0] <= inner[0] + e &&
    outer[1] <= inner[1] + e &&
    outer[0] + outer[2] >= inner[0] + inner[2] - e &&
    outer[1] + outer[3] >= inner[1] + inner[3] - e
  );
}

/** The zoom a cell's region is asked at: the last one (`asked`) while the
 * region shown (`shown`) still covers the `visible` part at the same
 * magnification (a short pan inside its margin), else `zoom` (null: no
 * region, below 100 %). */
export function cellRegionAsk(
  asked: SharedZoom | null,
  zoom: SharedZoom | null,
  shown: ViewRegion | null,
  visible: ViewRegion | null
): SharedZoom | null {
  if (cellFrameSource(zoom) !== 'region' || !zoom) return null;
  if (asked && asked.scale === zoom.scale && shown && visible && covers(shown, visible)) return asked;
  return zoom;
}

/** Browser equivalent of a secondary native cell (Linux). The GPU develops
 * its stored recipe: from 100 % the region the cell shows at full
 * resolution, through the native cells' region path, over a fit-size frame
 * of the whole photograph; below, a frame of the whole photograph as large
 * as shown. Pan/zoom changes only CSS while the sharper frame loads. */
export default function BrowserViewCell({
  path,
  width,
  height,
  revision,
  settledRevision = revision,
  generation = '',
  zoom
}: {
  path: string;
  width: number;
  height: number;
  /** A new one when the recipe may have changed: asked again, developed
   * only if the frame did change. */
  revision: string;
  /** As `revision`, but not for the edits Edit all selected shows before
   * they are written: the whole frame under a region (seen only during a
   * pan) follows them once written, leaving the GPU to the regions. */
  settledRevision?: string;
  /** A new one develops the cell anew (a new display). */
  generation?: string;
  zoom: SharedZoom | null;
}) {
  const sizes = useMultiViewStore((s) => s.cellSizes[path]);
  const dpr = window.devicePixelRatio || 1;
  const source = cellFrameSource(zoom);
  const [asked, setAsked] = useState<SharedZoom | null>(null);
  // Asked first: after an edit the region the cell shows comes before the
  // whole frame beneath it (one browser view renders at a time, in order).
  const region = useBrowserViewPreview(
    asked ? path : null,
    null,
    64,
    revision,
    null,
    null,
    asked ? { zoom: asked, width: width * dpr, height: height * dpr } : null,
    { generation }
  );
  // Without a full-resolution source (no 1:1 preview, the original offline)
  // the region cannot be developed: the cell shows its reduced frame as
  // large as shown, as below 100 %.
  const drawn = region.error ? 'reduced' : source;
  const edge =
    drawn === 'reduced' && sizes && zoom
      ? Math.max(sizes.width, sizes.height) * zoom.scale
      : Math.max(width, height) * dpr;
  const resolution = Math.min(4096, Math.max(64, Math.ceil(edge / 64) * 64));
  // Under a region the whole frame shows only during a pan: it follows an
  // edit once the edit is written, not each live step of it.
  const under = asked && drawn === 'region';
  const { frame, error } = useBrowserViewPreview(
    path,
    null,
    resolution,
    under ? settledRevision : revision,
    null,
    null,
    null,
    { generation }
  );
  useEffect(() => {
    if (frame) useMultiViewStore.getState().setCellSizes([{ path, width: frame.width, height: frame.height }]);
  }, [frame, path]);
  // A region placed by its own frame's size: a live edit that flips,
  // turns or crops the photograph reaches the region before the whole
  // frame beneath, which is hidden until it has the same framing again
  // (geometry key; a flip keeps the size).
  const regionSize = drawn === 'region' && region.frame ? region.frame : null;
  const size = regionSize ?? frame ?? sizes;
  const backdrop = frame && (!regionSize || sameFraming(frame, regionSize)) ? frame : null;
  // Profiling builds log a whole frame held back for its framing alone
  // (same size: the frame the size check of before would have drawn).
  const staleFraming =
    !!frame && !!regionSize && !backdrop && frame.width === regionSize.width && frame.height === regionSize.height;
  useEffect(() => {
    if (!staleFraming || import.meta.env.VITE_RAWTONIC_PERF !== '1') return;
    const record = { stage: 'browser_cell_backdrop_refused', reason: 'geometry', path, epoch_ms: Date.now() };
    void invoke(Invokes.FrontendLog, { level: 'info', message: `[PERF] ${JSON.stringify(record)}` }).catch(() => {});
  }, [staleFraming, path]);
  const shownRegion = region.frame?.region ?? null;
  const visible = zoom && size ? visibleRegion(zoom, { width, height }, size, dpr) : null;
  const visibleKey = visible?.join(',') ?? '';
  const shownKey = shownRegion?.join(',') ?? '';
  useEffect(() => {
    setAsked((last) => cellRegionAsk(last, zoom, shownRegion, visible));
    // Keyed by value: the region and visible arrays are new each render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [zoom?.scale, zoom?.center[0], zoom?.center[1], visibleKey, shownKey]);
  // The kept full-resolution base is released when the cell leaves 100 %+,
  // the kept GPU source of its live frames also when it closes at any zoom.
  const regionOn = asked !== null;
  useEffect(() => {
    if (!regionOn) return;
    return () => {
      void invoke(Invokes.ReleaseBrowserCellRegion, { path }).catch(() => {});
    };
  }, [regionOn, path]);
  const regionOnRef = useRef(regionOn);
  regionOnRef.current = regionOn;
  useEffect(
    () => () => {
      // With a region the effect above releases both.
      if (!regionOnRef.current) void invoke(Invokes.ReleaseBrowserCellRegion, { path }).catch(() => {});
    },
    [path]
  );
  const fit = size ? fitScaleOf({ width, height }, size, dpr) : 1;
  const scale = size && zoom ? zoom.scale / fit : 1;
  const photoW = size ? (size.width * fit) / dpr : width;
  const photoH = size ? (size.height * fit) / dpr : height;
  const left = width / 2 - (zoom?.center[0] ?? 0.5) * photoW * scale;
  const top = height / 2 - (zoom?.center[1] ?? 0.5) * photoH * scale;
  // Sharp pixels from 200 %, as the primary's cell (a cell at fit has no zoom).
  const imageRendering = zoom && drawsSharpPixels(zoom.scale, SHARP_PIXELS_FROM_ZOOM) ? 'pixelated' : 'auto';
  const part = drawn === 'region' && region.frame && shownRegion ? shownRegion : null;
  const regionStyle: CSSProperties | undefined = part
    ? {
        width: part[2] * photoW * scale,
        height: part[3] * photoH * scale,
        // Align to device pixels so WebKit can copy at 100 % (LNX1).
        left: Math.round((left + part[0] * photoW * scale) * dpr) / dpr,
        top: Math.round((top + part[1] * photoH * scale) * dpr) / dpr,
        imageRendering
      }
    : undefined;
  return (
    <div className="studio-mv-browser" style={{ height }} aria-busy={!frame && !error}>
      {backdrop ? (
        <img
          src={backdrop.url}
          alt=""
          draggable={false}
          onLoad={() => reportLoaded(path, 'whole')}
          style={{ width: photoW * scale, height: photoH * scale, left, top, imageRendering }}
        />
      ) : frame ? null : error ? (
        <TriangleAlert size={18} role="img" aria-label={error} />
      ) : (
        <Loader2 size={18} className="animate-spin" />
      )}
      {part &&
        region.frame &&
        (region.frame.rgba && regionStyle ? (
          <ProbeCanvas rgba={region.frame.rgba} path={path} style={regionStyle} />
        ) : (
          <img
            src={region.frame.url}
            alt=""
            draggable={false}
            data-region="full-resolution"
            onLoad={({ currentTarget: image }) =>
              reportLoaded(
                path,
                'region',
                import.meta.env.VITE_RAWTONIC_EDA_RGBA === '1'
                  ? { transport: 'image', width: image.naturalWidth, height: image.naturalHeight }
                  : undefined
              )
            }
            style={regionStyle}
          />
        ))}
    </div>
  );
}
