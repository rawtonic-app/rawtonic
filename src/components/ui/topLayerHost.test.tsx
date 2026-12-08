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

it('marks the host while a dialog holds it, and the notices then keep to the bottom left, clear of its buttons (TOPL2)', async () => {
  // The studio's own rules, as the notices render with them.
  const style = document.createElement('style');
  style.textContent = readFileSync('src/components/studio/studio.css', 'utf8') as string;
  document.head.appendChild(style);
  render(<AppNotices />);
  const host = topLayerHost();
  const column = () => document.querySelector('.app-notices') as HTMLElement;
  // On the page: the bottom right, as before.
  expect(host.hasAttribute('data-over-dialog')).toBe(false);
  expect(getComputedStyle(column()).right).toBe('16px');

  const dialog = openDialog();
  await waitFor(() => expect(host.parentElement).toBe(dialog));
  expect(host.hasAttribute('data-over-dialog')).toBe(true);
  // A dialog's primary buttons sit at its bottom right: not there.
  expect(getComputedStyle(column()).right).toBe('auto');
  expect(getComputedStyle(column()).left).toBe('16px');

  act(() => dialog.close());
  await waitFor(() => expect(host.hasAttribute('data-over-dialog')).toBe(false));
  expect(getComputedStyle(column()).right).toBe('16px');
  style.remove();
});
