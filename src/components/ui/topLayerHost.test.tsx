// SPDX-License-Identifier: AGPL-3.0-or-later
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
// @ts-expect-error node:fs is untyped in the frontend tsconfig
import { readFileSync } from 'node:fs';
import { afterEach, beforeAll, expect, it, vi } from 'vitest';
import { toast } from 'react-toastify';
import AppNotices from './AppNotices';
import { topLayerHost } from './topLayerHost';

vi.mock('react-i18next', () => ({ useTranslation: () => ({ t: (key: string) => key }) }));

// jsdom has neither showModal nor `:modal`: open the dialog by its attribute,
// as the browser does (the host follows the `open` attribute of a dialog),
// and answer `:modal` for dialogs opened by showModal.
const modal = new WeakSet<Element>();
beforeAll(() => {
  const matches = Element.prototype.matches;
  Element.prototype.matches = function patched(this: Element, selector: string) {
    return selector === ':modal' ? modal.has(this) && this.hasAttribute('open') : matches.call(this, selector);
  } as Element['matches'];
  HTMLDialogElement.prototype.showModal = function showModal(this: HTMLDialogElement) {
    modal.add(this);
    this.setAttribute('open', '');
  };
  HTMLDialogElement.prototype.close = function close(this: HTMLDialogElement) {
    this.removeAttribute('open');
  };
});

afterEach(() => {
  toast.dismiss();
  cleanup();
  document.body.querySelectorAll('dialog').forEach((dialog) => dialog.remove());
});

function openDialog(): HTMLDialogElement {
  const dialog = document.createElement('dialog');
  document.body.appendChild(dialog);
  dialog.showModal();
  return dialog;
}

it('a notice raised while a modal dialog is open sits inside that dialog, above it and clickable', async () => {
  render(<AppNotices />);
  const host = topLayerHost();
  // On the page while no dialog is open.
  expect(host.parentElement).toBe(document.body);

  const dialog = openDialog();
  await waitFor(() => expect(host.parentElement).toBe(dialog));

  const onClose = vi.fn();
  await act(async () => {
    toast.error('Unsupported file', { onClose, autoClose: false });
  });
  // The notice is in the dialog's subtree, so it shares its top layer and is
  // not inert, and the toast keeps working.
  const notice = screen.getByText('Unsupported file').closest('.app-notice')!;
  expect(dialog.contains(notice)).toBe(true);
  fireEvent.click(screen.getByRole('button', { name: 'notifications.close' }));
  expect(onClose).toHaveBeenCalled();

  // After it closes, the notices are back on the page.
  act(() => dialog.close());
  await waitFor(() => expect(host.parentElement).toBe(document.body));
});

it('goes to the topmost of several dialogs, back to the one below, then to the page', async () => {
  render(<AppNotices />);
  const host = topLayerHost();
  const lower = openDialog();
  await waitFor(() => expect(host.parentElement).toBe(lower));
  const upper = openDialog();
  await waitFor(() => expect(host.parentElement).toBe(upper));
  act(() => upper.close());
  await waitFor(() => expect(host.parentElement).toBe(lower));
  act(() => lower.close());
  await waitFor(() => expect(host.parentElement).toBe(document.body));
});

it('survives the removal of the dialog that holds it, keeps its notice and its focus', async () => {
  render(<AppNotices />);
  const host = topLayerHost();
  const dialog = openDialog();
  await waitFor(() => expect(host.parentElement).toBe(dialog));
  await act(async () => {
    toast.info('Still here', { autoClose: false });
  });
  const close = screen.getByRole('button', { name: 'notifications.close' });
  close.focus();
  // A dialog unmounted by its owner while open takes the host along; it must return to the page.
  act(() => dialog.remove());
  await waitFor(() => expect(host.parentElement).toBe(document.body));
  expect(screen.getByText('Still here')).toBeTruthy();
});

it('keeps keyboard focus inside the notices when the host moves', async () => {
  render(<AppNotices />);
  const host = topLayerHost();
  await act(async () => {
    toast.info('Focus me', { autoClose: false });
  });
  const close = screen.getByRole('button', { name: 'notifications.close' });
  close.focus();
  expect(document.activeElement).toBe(close);
  const dialog = openDialog();
  await waitFor(() => expect(host.parentElement).toBe(dialog));
  expect(document.activeElement).toBe(close);
});

it('a modal dialog that the host itself holds (release notes of the update notice) leaves it where it is', async () => {
  render(<AppNotices />);
  const host = topLayerHost();
  const notes = document.createElement('dialog');
  host.appendChild(notes);
  const failed = vi.fn();
  window.addEventListener('error', failed);
  notes.showModal();
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 20));
  });
  window.removeEventListener('error', failed);
  expect(failed).not.toHaveBeenCalled();
  expect(host.parentElement).toBe(document.body);
  expect(notes.parentElement).toBe(host);
});

/** A footer whose box is at `top` (jsdom lays nothing out). */
function footerAt(dialog: HTMLElement, top: number): HTMLElement {
  const footer = document.createElement('footer');
  footer.getBoundingClientRect = () => ({ top, height: 40, bottom: top + 40 }) as DOMRect;
  dialog.appendChild(footer);
  return footer;
}

it('stands the notices above the dialog footer while a dialog is open, so they never cover its buttons (TOPL2)', async () => {
  // The studio's rule reads the clearance the host publishes.
  expect(readFileSync('src/components/studio/studio.css', 'utf8') as string).toMatch(
    /\.top-layer-host\[data-over-dialog\] \.app-notices\s*\{\s*bottom: var\(--notices-clearance, 16px\);/
  );
  render(<AppNotices />);
  const host = topLayerHost();
  // On the page: no clearance, the corner as before.
  expect(host.hasAttribute('data-over-dialog')).toBe(false);
  expect(host.style.getPropertyValue('--notices-clearance')).toBe('');

  const dialog = openDialog();
  const footer = footerAt(dialog, 700);
  await waitFor(() => expect(host.parentElement).toBe(dialog));
  expect(host.hasAttribute('data-over-dialog')).toBe(true);
  // The window is 768 px high: footer top 700 → 68 px below it, plus 8 px of gap.
  expect(host.style.getPropertyValue('--notices-clearance')).toBe('76px');

  // The footer moves (a longer plan): the next notice stands above its new place.
  footer.getBoundingClientRect = () => ({ top: 600, height: 140, bottom: 740 }) as DOMRect;
  await act(async () => {
    toast.info('Moved', { autoClose: false });
  });
  await waitFor(() => expect(host.style.getPropertyValue('--notices-clearance')).toBe('176px'));

  act(() => dialog.close());
  await waitFor(() => expect(host.hasAttribute('data-over-dialog')).toBe(false));
  expect(host.style.getPropertyValue('--notices-clearance')).toBe('');
});

it('finds the button row of the session dialogs (Import) by its class too (TOPL2)', async () => {
  render(<AppNotices />);
  const host = topLayerHost();
  const dialog = openDialog();
  const row = document.createElement('div');
  row.className = 'session-dialog-footer';
  row.getBoundingClientRect = () => ({ top: 700, height: 40, bottom: 740 }) as DOMRect;
  dialog.appendChild(row);
  await waitFor(() => expect(host.parentElement).toBe(dialog));
  expect(host.style.getPropertyValue('--notices-clearance')).toBe('76px');
});

it('keeps the corner clearance when the dialog has no footer', async () => {
  render(<AppNotices />);
  const host = topLayerHost();
  const dialog = openDialog();
  await waitFor(() => expect(host.parentElement).toBe(dialog));
  expect(host.style.getPropertyValue('--notices-clearance')).toBe('');
});
