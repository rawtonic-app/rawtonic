import { expect, it, vi } from 'vitest';
import { scrollWithin } from './scrollWithin';

const rect = (top: number, bottom: number, height = bottom - top) => ({ top, bottom, height }) as DOMRect;

it('scrolls the nearest scrolling list only, never the shell around it (SETSCR1)', () => {
  const shell = document.createElement('div');
  shell.style.overflowY = 'hidden';
  const list = document.createElement('div');
  list.style.overflowY = 'auto';
  const option = document.createElement('button');
  list.appendChild(option);
  shell.appendChild(list);
  document.body.appendChild(shell);
  const intoView = vi.fn();
  option.scrollIntoView = intoView;
  list.getBoundingClientRect = () => rect(100, 200);

  option.getBoundingClientRect = () => rect(190, 230);
  scrollWithin(option);
  expect(list.scrollTop).toBe(30);

  option.getBoundingClientRect = () => rect(80, 110);
  scrollWithin(option);
  expect(list.scrollTop).toBe(10);

  expect(shell.scrollTop).toBe(0);
  expect(intoView).not.toHaveBeenCalled();
  shell.remove();
});

// The Dropdown opens its list at scale(0.95) (framer-motion's `initial`, which
// applies before the effect that calls this) and the list animates to scale 1
// over 100 ms: while it opens, the list and its options are measured in
// viewport pixels although `scrollTop` counts layout pixels. The model here is
// a 320 px window over 24 rows of 40 px.
const SCALE = 0.95;
const WINDOW = 320;
const ROW = 40;
const ROWS = 24;
const LIST_TOP = 200;

/** A fresh dropdown list, as opening it mounts: empty scroll, still scaled. */
function dropdownList() {
  const shell = document.createElement('div');
  shell.style.overflowY = 'hidden';
  const list = document.createElement('div');
  list.style.overflowY = 'auto';
  const option = document.createElement('button');
  list.appendChild(option);
  shell.appendChild(list);
  document.body.appendChild(shell);
  // The scrolling window itself stays where it is; its content moves.
  Object.defineProperty(list, 'offsetHeight', { value: WINDOW });
  list.getBoundingClientRect = () => rect(LIST_TOP, LIST_TOP + SCALE * WINDOW, SCALE * WINDOW);
  const edge = (contentY: number) => LIST_TOP + SCALE * (contentY - list.scrollTop);
  option.getBoundingClientRect = () => rect(edge((ROWS - 1) * ROW), edge(ROWS * ROW), SCALE * ROW);
  return { shell, list, option, edge };
}

it('reveals the option at the end of a long list that is still scaling open, and on every reopening (SETSCR1)', () => {
  const first = dropdownList();
  scrollWithin(first.option);
  // The option's bottom edge ends on the list's bottom edge: 640 layout px of
  // content have to pass a 320 px window, not the 608 viewport pixels the
  // scaled measurement asks for.
  expect(first.list.scrollTop).toBeCloseTo(ROWS * ROW - WINDOW, 6);
  expect(first.edge(ROWS * ROW)).toBeLessThanOrEqual(LIST_TOP + SCALE * WINDOW + 1e-9);
  expect(first.shell.scrollTop).toBe(0);
  first.shell.remove();

  // Reopening mounts a new list that starts at the top again.
  const again = dropdownList();
  scrollWithin(again.option);
  expect(again.list.scrollTop).toBeCloseTo(ROWS * ROW - WINDOW, 6);
  expect(again.edge(ROWS * ROW)).toBeLessThanOrEqual(LIST_TOP + SCALE * WINDOW + 1e-9);
  expect(again.shell.scrollTop).toBe(0);
  again.shell.remove();
});

it('reveals the option with the animation over, in the list and in the pane clipping it (SETSCR1)', () => {
  const shell = document.createElement('div');
  shell.style.overflowY = 'hidden';
  const pane = document.createElement('div');
  pane.style.overflowY = 'auto';
  const list = document.createElement('div');
  list.style.overflowY = 'auto';
  const option = document.createElement('button');
  list.appendChild(option);
  pane.appendChild(list);
  shell.appendChild(pane);
  document.body.appendChild(shell);
  // A 300 px pane clips the lower part of the list hanging in it from 100:
  // the same 320 px window over 24 rows of 40 px, its top edge staying where
  // it is through the scale.
  const LIST_TOP_IN_PANE = 100;
  const PANE_BOTTOM = 300;
  Object.defineProperty(list, 'offsetHeight', { value: WINDOW });
  pane.getBoundingClientRect = () => rect(0, PANE_BOTTOM);
  list.getBoundingClientRect = () =>
    rect(LIST_TOP_IN_PANE - pane.scrollTop, LIST_TOP_IN_PANE + SCALE * WINDOW - pane.scrollTop, SCALE * WINDOW);
  const edge = (contentY: number) => LIST_TOP_IN_PANE + SCALE * (contentY - list.scrollTop) - pane.scrollTop;
  // Where the same edge sits with the opening animation over.
  const over = (contentY: number) => LIST_TOP_IN_PANE + (contentY - list.scrollTop) - pane.scrollTop;
  option.getBoundingClientRect = () => rect(edge((ROWS - 1) * ROW), edge(ROWS * ROW), SCALE * ROW);

  scrollWithin(option);

  // The list shows its last row at its own edge, and the pane then brings the
  // list's lower edge up by 120 px; the scaled measurement alone would leave
  // the pane 16 px short (the row still clipped when the list has grown).
  expect(list.scrollTop).toBeCloseTo(ROWS * ROW - WINDOW, 6);
  expect(pane.scrollTop).toBe(120);
  expect(over(ROWS * ROW)).toBeLessThanOrEqual(PANE_BOTTOM);
  // While the list is still scaled it has to be inside the list and the pane.
  expect(edge(ROWS * ROW)).toBeLessThanOrEqual(LIST_TOP_IN_PANE + SCALE * WINDOW - pane.scrollTop);
  expect(edge(ROWS * ROW)).toBeLessThanOrEqual(PANE_BOTTOM);
  expect(edge((ROWS - 1) * ROW)).toBeGreaterThanOrEqual(LIST_TOP_IN_PANE - pane.scrollTop);
  expect(shell.scrollTop).toBe(0);
  shell.remove();
});

it('moves a list and the pane around it, each by the scroll it got, not the hidden shell (SETSCR1)', () => {
  const shell = document.createElement('div');
  shell.style.overflowY = 'hidden';
  const pane = document.createElement('div');
  pane.style.overflowY = 'auto';
  const list = document.createElement('div');
  list.style.overflowY = 'auto';
  const option = document.createElement('button');
  list.appendChild(option);
  pane.appendChild(list);
  shell.appendChild(pane);
  document.body.appendChild(shell);
  // A 300 px pane holds a 200 px list from 250 to 450: the pane clips the
  // list's lower part, and the list clips its last row (430 to 470). Both
  // windows stay put and carry their content along when they scroll.
  pane.getBoundingClientRect = () => rect(0, 300);
  list.getBoundingClientRect = () => rect(250 - pane.scrollTop, 450 - pane.scrollTop);
  const edge = (contentY: number) => contentY - list.scrollTop - pane.scrollTop;
  option.getBoundingClientRect = () => rect(edge(430), edge(470));

  scrollWithin(option);

  // The option leaves the list by its own 20 px, and with it the list's lower
  // 150 px leave the pane.
  expect(list.scrollTop).toBe(20);
  expect(pane.scrollTop).toBe(150);
  expect(shell.scrollTop).toBe(0);
  // The option ends up inside the list, and the list inside the pane.
  expect(edge(430)).toBeGreaterThanOrEqual(250 - pane.scrollTop);
  expect(edge(470)).toBeLessThanOrEqual(450 - pane.scrollTop);
  expect(250 - pane.scrollTop).toBeGreaterThanOrEqual(0);
  expect(450 - pane.scrollTop).toBeLessThanOrEqual(300);
  shell.remove();
});

it('also reveals the option inside a scrolling pane around the list, not the hidden shell', () => {
  const shell = document.createElement('div');
  shell.style.overflowY = 'hidden';
  const pane = document.createElement('div');
  pane.style.overflowY = 'auto';
  const option = document.createElement('button');
  pane.appendChild(option);
  shell.appendChild(pane);
  document.body.appendChild(shell);
  pane.getBoundingClientRect = () => rect(0, 300);
  option.getBoundingClientRect = () => rect(280 - pane.scrollTop, 340 - pane.scrollTop);
  scrollWithin(option);
  expect(pane.scrollTop).toBe(40);
  expect(shell.scrollTop).toBe(0);
  shell.remove();
});

it('compensates in the outer pane when the inner list rounds scrollTop (SETSCR1)', () => {
  const shell = document.createElement('div');
  shell.style.overflowY = 'hidden';
  const pane = document.createElement('div');
  pane.style.overflowY = 'auto';
  const list = document.createElement('div');
  list.style.overflowY = 'auto';
  const option = document.createElement('button');
  list.appendChild(option);
  pane.appendChild(list);
  shell.appendChild(pane);
  document.body.appendChild(shell);

  let listScroll = 0;
  Object.defineProperty(list, 'scrollTop', {
    get: () => listScroll,
    set: (v: number) => {
      listScroll = Math.floor(v);
    }
  });
  const LIST_TOP_IN_PANE = 100;
  const PANE_BOTTOM = 300;
  Object.defineProperty(list, 'offsetHeight', { value: WINDOW });
  pane.getBoundingClientRect = () => rect(0, PANE_BOTTOM);
  list.getBoundingClientRect = () =>
    rect(LIST_TOP_IN_PANE - pane.scrollTop, LIST_TOP_IN_PANE + SCALE * WINDOW - pane.scrollTop, SCALE * WINDOW);
  const optionTop = (ROWS - 1) * ROW + 0.6;
  const optionBottom = ROWS * ROW + 0.6;
  const edge = (contentY: number) => LIST_TOP_IN_PANE + SCALE * (contentY - list.scrollTop) - pane.scrollTop;
  const over = (contentY: number) => LIST_TOP_IN_PANE + (contentY - list.scrollTop) - pane.scrollTop;
  option.getBoundingClientRect = () => rect(edge(optionTop), edge(optionBottom), SCALE * ROW);

  scrollWithin(option);

  // Inner list was asked for 640.6 px but floored to 640 px, leaving 0.6 px
  // past the list's clip edge; the outer pane must take that 0.6 px (120.6)
  // so it clears its own clip edge instead of compounding the shortfall.
  expect(list.scrollTop).toBe(ROWS * ROW - WINDOW);
  expect(pane.scrollTop).toBeCloseTo(120.6, 6);
  expect(over(optionBottom)).toBeLessThanOrEqual(PANE_BOTTOM + 1e-9);
  expect(over(optionBottom) - (LIST_TOP_IN_PANE + WINDOW - pane.scrollTop)).toBeCloseTo(0.6, 6);
  expect(shell.scrollTop).toBe(0);
  shell.remove();
});

it('compensates in the outer pane when the inner list clamps scrollTop (SETSCR1)', () => {
  const shell = document.createElement('div');
  shell.style.overflowY = 'hidden';
  const pane = document.createElement('div');
  pane.style.overflowY = 'auto';
  const list = document.createElement('div');
  list.style.overflowY = 'auto';
  const option = document.createElement('button');
  list.appendChild(option);
  pane.appendChild(list);
  shell.appendChild(pane);
  document.body.appendChild(shell);

  let listScroll = 0;
  Object.defineProperty(list, 'scrollTop', {
    get: () => listScroll,
    set: (v: number) => {
      listScroll = Math.max(0, Math.min(15, v));
    }
  });
  pane.getBoundingClientRect = () => rect(0, 300);
  list.getBoundingClientRect = () => rect(250 - pane.scrollTop, 450 - pane.scrollTop);
  const edge = (contentY: number) => contentY - list.scrollTop - pane.scrollTop;
  option.getBoundingClientRect = () => rect(edge(430), edge(470));

  scrollWithin(option);

  // Inner list clamped at 15 instead of 20 (leaving 5 px past the list's
  // clip edge); the pane must scroll 155, not 150, to clear its own clip edge.
  expect(list.scrollTop).toBe(15);
  expect(pane.scrollTop).toBe(155);
  expect(edge(470)).toBeLessThanOrEqual(300);
  expect(edge(470) - (450 - pane.scrollTop)).toBe(5);
  expect(shell.scrollTop).toBe(0);

  // Scrolling up when the inner list clamps at 0 also passes the remainder to the pane.
  listScroll = 5;
  pane.scrollTop = 250;
  option.getBoundingClientRect = () => rect(edge(245), edge(285));

  scrollWithin(option);

  expect(list.scrollTop).toBe(0);
  expect(pane.scrollTop).toBe(245);
  expect(edge(245)).toBeGreaterThanOrEqual(0);
  expect(shell.scrollTop).toBe(0);
  shell.remove();
});
