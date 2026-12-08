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
 * While a dialog holds it, the host carries `data-over-dialog`: a dialog's
 * primary buttons sit in its bottom-right corner (the notices' own corner on
 * the page), so the notices move to the bottom-left (studio.css).
 */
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
  // The notices' CSS keeps clear of a dialog's buttons while one is open.
  own.toggleAttribute('data-over-dialog', target !== document.body);
  if (own.parentElement === target) return;
  const focused = document.activeElement;
  const keep = focused instanceof HTMLElement && own.contains(focused) ? focused : null;
  target.appendChild(own);
  keep?.focus({ preventScroll: true });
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
  new MutationObserver((records) => {
    // A dialog opened or closed, or the dialog that held the host was removed.
    if (records.some((record) => record.type === 'attributes') || !host?.isConnected) place();
  }).observe(document, { subtree: true, attributes: true, attributeFilter: ['open'], childList: true });
  place();
  return host;
}
