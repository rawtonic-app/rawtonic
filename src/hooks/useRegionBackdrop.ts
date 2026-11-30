import { useMemo, useState } from 'react';
import type { Adjustments } from '../utils/adjustments';
import { placementSignature } from '../utils/beforeAfter';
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
  adjustments,
  regionFraming,
  baseFraming,
  resolution,
  generation
}: {
  path: string;
  /** The recipe the shown frames follow (a preview shown instead of the
   * edit included). */
  adjustments: Adjustments;
  /** The shown region's placement; undefined: no region shown. */
  regionFraming: string | undefined;
  /** The shown whole frame's placement; undefined: unknown. */
  baseFraming: string | undefined;
  /** The fit's size in device px. */
  resolution: number;
  generation: string;
}) {
  const current = useMemo(() => placementSignature(adjustments), [adjustments]);
  // The recipe and size of the region's placement, taken once per
  // placement: later tone edits do not develop the backdrop again (it lags
  // in tone, as the last whole frame does at 100 %), nor does the fit's new
  // size after the next turn, before that turn's region arrives.
  const [latched, setLatched] = useState<{
    path: string;
    framing: string;
    recipe: string;
    resolution: number;
  } | null>(null);
  const own = latched?.path === path ? latched : null;
  const region = regionFraming !== undefined;
  // Done once a whole frame of its placement is the base, the base fits the
  // region shown (turned back), or another photograph is shown.
  if (latched && (!own || baseFraming === own.framing || (region && baseFraming === regionFraming))) setLatched(null);
  else if (region && baseFraming !== regionFraming && regionFraming === current && own?.framing !== regionFraming) {
    setLatched({ path, framing: regionFraming, recipe: JSON.stringify(withViewStates(adjustments)), resolution });
  }
  // Beneath a region: of its placement only. Without one: the newer
  // placement's frame until the base has it.
  const wanted = own && baseFraming !== own.framing && (!region || own.framing === regionFraming) ? own : null;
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
  const baseBeneath = region ? baseFraming === regionFraming : !shown;
  return { baseBeneath, backdrop: shown };
}
