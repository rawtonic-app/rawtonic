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
 * Before has its own backdrop) and drawn beneath instead; nothing until it
 * arrives. A frame without a known placement (the thumbnail) counts as
 * another. Vignetting is brightness, not placement (`placementSignature`):
 * like an exposure edit it keeps the whole frame beneath.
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
  adjustments: Adjustments;
  /** The shown region's placement; undefined: no region shown. */
  regionFraming: string | undefined;
  /** The shown whole frame's placement; undefined: unknown. */
  baseFraming: string | undefined;
  /** The fit's size in device px. */
  resolution: number;
  generation: string;
}) {
  const baseBeneath = regionFraming === undefined || baseFraming === regionFraming;
  const current = useMemo(() => placementSignature(adjustments), [adjustments]);
  // The recipe and size of the region's placement, taken once per
  // placement: later tone edits do not develop the backdrop again (it lags
  // in tone, as the last whole frame does at 100 %), nor does the fit's new
  // size after the next turn, before that turn's region arrives.
  const [latched, setLatched] = useState<{ framing: string; recipe: string; resolution: number } | null>(null);
  if (baseBeneath) {
    if (latched) setLatched(null);
  } else if (regionFraming === current && latched?.framing !== regionFraming) {
    setLatched({ framing: regionFraming, recipe: JSON.stringify(withViewStates(adjustments)), resolution });
  }
  const wanted = !baseBeneath && latched?.framing === regionFraming ? latched : null;
  const backdrop = useBrowserViewPreview(
    wanted ? path : null,
    wanted?.recipe ?? null,
    wanted?.resolution ?? resolution,
    '',
    null,
    null,
    null,
    { generation }
  );
  return { baseBeneath, backdrop: wanted ? backdrop.frame : null };
}
