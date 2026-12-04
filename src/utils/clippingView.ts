/**
 * The clipping view (Lightroom's Option-drag on the tone sliders): while
 * Exposure, Highlights or Whites is dragged with Option (Alt on Windows and
 * Linux) held, the display turns black and shows the pixels that clip at
 * white, each channel in its colour and white where all three clip; Shadows
 * and Blacks turn it white and show the pixels that clip at black, black
 * where all three do. It uses the clipping warnings' own test per channel
 * (shader.wgsl `clipping_channels`), so it agrees with the J warnings and
 * the histogram's corner triangles. Pressing Option during the drag shows
 * it, letting go of Option or of the slider ends it, and the display goes
 * back to what it showed before (the J warnings too, when they were on).
 * View only, never in the recipe or an export: the renderer gets it as
 * `clippingView` (crates/engine `view_value`) and draws it with the
 * sharpening view's shader variant; until that variant is compiled the
 * frame shows that side's clipping warning.
 */
export type ClippingView = 'highlights' | 'shadows';

/** The side each tone slider shows; other sliders show none. */
const VIEWS: Record<string, ClippingView> = {
  exposure: 'highlights',
  highlights: 'highlights',
  whites: 'highlights',
  shadows: 'shadows',
  blacks: 'shadows'
};

export function clippingViewFor(key: string): ClippingView | null {
  return VIEWS[key] ?? null;
}
