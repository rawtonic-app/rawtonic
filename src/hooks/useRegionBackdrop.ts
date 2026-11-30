import { useState } from 'react';
import type { Adjustments } from '../utils/adjustments';
import { showClippingValue } from '../utils/clippingWarnings';
import { useEditorStore } from '../store/useEditorStore';
import { useBrowserViewPreview } from './useBrowserViewPreview';
import { withViewStates } from './useImageProcessing';

/**
 * What a pan uncovers around Linux's settled region frame at 100 % and
 * closer (Editor's photo pane): the last whole frame (`base`) when it places
 * the photograph as the region does. At 100 % no whole frame follows an
 * edit, so after a turn, flip, crop or warp made there the last whole frame
 * shows the old placement: then a whole frame of the region's placement is
 * developed apart at the fit's size (`render_browser_view`, as the split's
 * Before has its own backdrop, with the view's clipping marks) and drawn
 * beneath instead; nothing until it arrives. Zoomed out again (no region),
 * that frame stays in place of the old whole frame until a whole frame of
 * its placement is decoded. A frame without a known placement (the
 * thumbnail) counts as another. Vignetting is brightness, not placement
 * (`placementSignature`): like an exposure edit it keeps the whole frame
 * beneath.
 */
export function useRegionBackdrop({
  path,
  region,
  baseFraming,
  resolution,
  generation
}: {
  path: string;
  /** The shown region frame: its placement and the recipe its request sent
   * (a preview shown instead of the edit included); null: none shown. */
  region: { framing?: string; recipe?: Adjustments } | null;
  /** The shown whole frame's placement; undefined: unknown. */
  baseFraming: string | undefined;
  /** The fit's size in device px. */
  resolution: number;
  generation: string;
}) {
  // The view's clipping marks, drawn on the backdrop as on the region.
  const marks = useEditorStore((s) => showClippingValue(s.clipHighlights, s.clipShadows));
  // The recipe and size of the region's placement, taken once per
  // placement (and clipping marks): later tone edits do not develop the
  // backdrop again (it lags in tone, as the last whole frame does at
  // 100 %), nor does the fit's new size after the next turn, before that
  // turn's region arrives.
  const [latched, setLatched] = useState<{
    path: string;
    framing: string;
    marks: number;
    recipe: string;
    resolution: number;
  } | null>(null);
  const own = latched?.path === path ? latched : null;
  const regionFraming = region?.framing;
  const shownRegion = regionFraming !== undefined;
  // Done once a whole frame of its placement is the base, the base fits the
  // region shown (turned back), or another photograph is shown.
  if (latched && (!own || baseFraming === own.framing || (shownRegion && baseFraming === regionFraming))) {
    setLatched(null);
  } else if (
    shownRegion &&
    region?.recipe &&
    baseFraming !== regionFraming &&
    (own?.framing !== regionFraming || own.marks !== marks)
  ) {
    setLatched({
      path,
      framing: regionFraming,
      marks,
      recipe: JSON.stringify(withViewStates(region.recipe)),
      resolution
    });
  }
  // Beneath a region: of its placement only. Without one (zoomed out): the
  // newer placement's frame until the base has it, never the old one.
  const wanted = own && baseFraming !== own.framing && (!shownRegion || own.framing === regionFraming) ? own : null;
  const backdrop = useBrowserViewPreview(
    wanted ? path : null,
    wanted?.recipe ?? null,
    wanted?.resolution ?? resolution,
    '',
    null,
    null,
    null,
    { generation, marks: true }
  );
  const shown = wanted ? backdrop.frame : null;
  const baseBeneath = shownRegion ? baseFraming === regionFraming : !wanted;
  return { baseBeneath, backdrop: shown };
}
