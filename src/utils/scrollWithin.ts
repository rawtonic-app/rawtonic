/**
 * Scrolls `el` into view inside every scrolling (`overflow: auto|scroll`)
 * ancestor, innermost first, but never the `overflow: hidden` app shell.
 * `scrollIntoView` also scrolls that shell (SETSCR1): the whole window then
 * shifts up and the bottom bar ends mid-window. A list that follows its
 * active option (dropdown, command palette) may move its own list and the
 * pane around it (Preferences), nothing beyond.
 */
export function scrollWithin(el: HTMLElement | null) {
  if (!el) return;
  for (let box = el.parentElement; box; box = box.parentElement) {
    if (!/(auto|scroll)/.test(getComputedStyle(box).overflowY)) continue;
    const boxRect = box.getBoundingClientRect();
    const rect = el.getBoundingClientRect();
    // `scrollTop` counts layout pixels, while both rects are in viewport
    // pixels. A scaled ancestor (the Dropdown opens at `scale(0.95)`, and
    // `initial` applies before this runs) shrinks them, so a list measured as
    // it opens would fall short of the option's edge and leave it clipped once
    // the animation ends. The box's viewport height against its layout height
    // is that factor (1 when nothing around it is scaled).
    const scale = boxRect.height > 0 && box.offsetHeight > 0 ? boxRect.height / box.offsetHeight : 1;
    if (rect.top < boxRect.top) box.scrollTop -= (boxRect.top - rect.top) / scale;
    else if (rect.bottom > boxRect.bottom) box.scrollTop += (rect.bottom - boxRect.bottom) / scale;
  }
}
