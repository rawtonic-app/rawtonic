// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * One element for everything that must stay readable and usable above a
 * modal dialog: the notices (toasts, update notice) and the activity panel.
 *
 * A native `<dialog>` opened with `showModal()` sits in the browser's top
 * layer, above every z-index, and the rest of the page is inert while it
 * is open. A notice on the page would hide behind it, and a popover moved
 * into the top layer after it would show but stay inert (it is not part of
 * the dialog). So the host moves into the topmost open modal dialog while
 * one is open (then it is in the dialog's top layer, above its content and
 * clickable), and back to the page's body when the last one closes. Its
 * children are fixed-positioned and keep their React state: only the host
 * element changes parent. Focus inside the host is kept across the move.
 *
 * While a dialog holds it, the host carries `data-over-dialog` and the
 * custom property `--notices-clearance`: the distance from the window's
 * bottom edge to the top of the dialog's footer (its primary buttons, in the
 * notices' own bottom-right corner), so that the notices stand above the
 * footer instead of covering it (studio.css). A notice then covers only the
 * dialog's content, for the 3 to 8 s it shows.
 */
/** A dialog's button row: a `<footer>` or any `*-footer` class (studio-, session-dialog-footer). */
const FOOTERS = 'footer, [class*="-footer"]';
const CLEARANCE = '--notices-clearance';
/** Gap kept between a notice and the footer or the window's edge, in px. */
const GAP = 8;
let watching: ResizeObserver | null = null;
let arrivals: MutationObserver | null = null;

/** The footer of the dialog, the last one that has a box. */
function footerOf(dialog: HTMLElement): HTMLElement | null {
  const footers = Array.from(dialog.querySelectorAll<HTMLElement>(FOOTERS));
  return footers.reverse().find((footer) => footer.getBoundingClientRect().height > 0) ?? null;
}

function clear(own: HTMLElement): void {
  const footer = own.parentElement && own.parentElement !== document.body ? footerOf(own.parentElement) : null;
  if (!footer) {
    own.style.removeProperty(CLEARANCE);
    return;
  }
  const top = footer.getBoundingClientRect().top;
  own.style.setProperty(CLEARANCE, `${Math.max(16, Math.round(window.innerHeight - top + GAP))}px`);
}

/** Keeps the clearance current while the dialog or its footer changes size
 * (maximized, a longer export plan). */
function watch(own: HTMLElement): void {
  watching?.disconnect();
  watching = null;
  // A notice arriving: the dialog may have drawn its footer since (no resize).
  arrivals ??= new MutationObserver(() => {
    clear(own);
    watch(own);
  });
  arrivals.disconnect();
  const dialog = own.parentElement;
  if (dialog && dialog !== document.body) arrivals.observe(own, { childList: true, subtree: true });
  if (!dialog || dialog === document.body || typeof ResizeObserver === 'undefined') return;
  watching = new ResizeObserver(() => clear(own));
  watching.observe(dialog);
  const footer = footerOf(dialog);
  if (footer) watching.observe(footer);
}

let host: HTMLElement | null = null;
/** Modal dialogs in the order they were opened, the last one is on top. */
let stack: HTMLDialogElement[] = [];

function isModal(element: Element): element is HTMLDialogElement {
  if (!(element instanceof HTMLDialogElement) || !element.open) return false;
  try {
    return element.matches(':modal');
  } catch {
    // An engine without `:modal` (jsdom): any open dialog counts.
    return true;
  }
}

function place(): void {
  const own = host;
  if (!own) return;
  // Not a dialog the host itself holds (the release notes of the update notice).
  const open = Array.from(document.querySelectorAll('dialog[open]')).filter(
    (dialog): dialog is HTMLDialogElement => isModal(dialog) && !own.contains(dialog)
  );
  stack = stack.filter((dialog) => open.includes(dialog));
  for (const dialog of open) if (!stack.includes(dialog)) stack.push(dialog);
  const target: HTMLElement = stack[stack.length - 1] ?? document.body;
  own.toggleAttribute('data-over-dialog', target !== document.body);
  if (own.parentElement !== target) {
    const focused = document.activeElement;
    const keep = focused instanceof HTMLElement && own.contains(focused) ? focused : null;
    target.appendChild(own);
    keep?.focus({ preventScroll: true });
  }
  clear(own);
  watch(own);
}

/** The shared host element, created on first use. */
export function topLayerHost(): HTMLElement {
  if (host) return host;
  host = document.createElement('div');
  host.className = 'top-layer-host';
  // No box of its own: its fixed-positioned children lay out as if it were
  // not there, also inside a flex dialog.
  host.style.display = 'contents';
  document.body.appendChild(host);
  window.addEventListener('resize', () => host && clear(host));
  new MutationObserver((records) => {
    // A dialog opened or closed, or the dialog that held the host was removed.
    if (records.some((record) => record.type === 'attributes') || !host?.isConnected) place();
  }).observe(document, { subtree: true, attributes: true, attributeFilter: ['open'], childList: true });
  place();
  return host;
}
