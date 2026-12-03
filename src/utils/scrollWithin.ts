/**
 * Scrolls `el` into view inside its nearest scrolling ancestor only.
 * `scrollIntoView` also scrolls every further ancestor, including the
 * `overflow: hidden` app shell (SETSCR1): the whole window then shifts up
 * and the bottom bar ends mid-window. A list that follows its active option
 * (dropdown, command palette) must not move anything outside itself.
 */
export function scrollWithin(el: HTMLElement | null) {
  if (!el) return;
  let box: HTMLElement | null = el.parentElement;
  while (box && !/(auto|scroll)/.test(getComputedStyle(box).overflowY)) box = box.parentElement;
  if (!box) return;
  const boxRect = box.getBoundingClientRect();
  const rect = el.getBoundingClientRect();
  if (rect.top < boxRect.top) box.scrollTop -= boxRect.top - rect.top;
  else if (rect.bottom > boxRect.bottom) box.scrollTop += rect.bottom - boxRect.bottom;
}
