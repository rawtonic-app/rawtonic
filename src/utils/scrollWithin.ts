/**
 * Scrolls `el` into view inside every scrolling (`overflow: auto|scroll`)
 * ancestor, innermost first, but never the `overflow: hidden` app shell.
 * `scrollIntoView` also scrolls that shell (SETSCR1): the whole window then
 * shifts up and the bottom bar ends mid-window. A list that follows its
 * active option (dropdown, command palette) may move its own list and the
 * pane around it (Preferences), nothing beyond.
 *
 * `scrollTop` counts layout pixels, while the rects are in viewport pixels,
 * scaled by an animated ancestor: the Dropdown's list opens at `scale(0.95)`
 * (framer-motion's `initial`, in place before this runs) and grows to 1. A
 * list measured as it opens would fall short of the option's edge, and the
 * pane around it would align to that short edge, so the option ends up clipped
 * once the animation is over. Every box is therefore asked for the scroll that
 * puts the element where it will sit with the animation over: the distances
 * are read from the box's own top edge, which a scale about that edge leaves
 * unchanged (the Dropdown scales about the top of its card, 8 px above the
 * list, so the list's top edge moves 0.4 px while it opens), and divided by
 * the box's viewport-to-layout factor.
 */
export function scrollWithin(el: HTMLElement | null) {
  if (!el) return;
  const rect = el.getBoundingClientRect();
  // The element's edges where they end up once every animation is over; each
  // box below moves them by the scroll it takes.
  let top = rect.top;
  let bottom = rect.bottom;
  for (let box = el.parentElement; box; box = box.parentElement) {
    if (!/(auto|scroll)/.test(getComputedStyle(box).overflowY)) continue;
    const boxRect = box.getBoundingClientRect();
    // The box's drawn rect against its layout box: 1 while nothing around it
    // is scaled, 0.95 while a dropdown list is still opening.
    const scale = boxRect.height > 0 && box.offsetHeight > 0 ? boxRect.height / box.offsetHeight : 1;
    // The height the element may occupy: the box's visible content, without a
    // horizontal scrollbar; in a test without a layout, the height it draws.
    const height = box.clientHeight || box.offsetHeight || boxRect.height / scale;
    const offsetTop = (top - boxRect.top) / scale;
    const offsetBottom = (bottom - boxRect.top) / scale;
    const moved = offsetTop < 0 ? offsetTop : offsetBottom > height ? offsetBottom - height : 0;
    let actualMoved = 0;
    if (moved) {
      const before = box.scrollTop;
      box.scrollTop += moved;
      actualMoved = box.scrollTop - before;
    }
    // On to the next box: the element's edges at the size they have with the
    // animation over, and after the scroll this box actually took (rounding or
    // clamping on `scrollTop` can leave part of `moved` for an outer box).
    top = boxRect.top + offsetTop - actualMoved;
    bottom = boxRect.top + offsetBottom - actualMoved;
  }
}
