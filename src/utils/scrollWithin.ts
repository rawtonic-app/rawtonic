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
    if (rect.top < boxRect.top) box.scrollTop -= boxRect.top - rect.top;
    else if (rect.bottom > boxRect.bottom) box.scrollTop += rect.bottom - boxRect.bottom;
  }
}
