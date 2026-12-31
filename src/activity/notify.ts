// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * The app's one way to tell the user something, shaped like the toast API
 * it replaces so every call site keeps its words:
 *
 * - `error` and `warn` go to the activity centre's Needs attention, where
 *   they stay until resolved or dismissed: a failure is never only a toast
 *   that vanishes, and a background failure never opens a dialog.
 * - An `error` of something the user just did (the default) also shows as a
 *   toast of about 8 s, so it is seen without opening the activity centre
 *   (UIFIX1: a failed rename, move or save was visible only as a dot). Work
 *   that runs on its own (camera events, a search typed ahead) passes
 *   `background: true` and stays in the centre alone; a warning never
 *   toasts. An entry has at most one failure toast, which the same failure
 *   again renews instead of stacking and which goes with the entry
 *   (dismissed, resolved, evicted).
 *   One that would otherwise sit unseen says `announce: true` and toasts.
 * - `success` and `info` confirm the user's own action: a short toast
 *   (about 3 s), also logged under Done.
 *
 * `toastId` is the entry's id, so a later notice under it replaces the
 * earlier one and `dismiss` settles it.
 */
import { isValidElement, type ReactNode } from 'react';
import i18n from 'i18next';
import { toast, type Id, type ToastOptions } from 'react-toastify';
import {
  useActivityStore,
  type ActivityAction,
  type ActivityBody,
  type ActivitySource
} from '../store/useActivityStore';

/** A confirmation's time on screen. */
export const CONFIRMATION_MS = 3000;
/** A failure's toast stays longer: there is something to read and act on. */
export const FAILURE_MS = 8000;

export interface NotifyOptions extends Pick<ToastOptions, 'toastId' | 'autoClose' | 'closeOnClick'> {
  source?: ActivitySource;
  /** The failure comes from work that runs on its own, not from the user's action: no toast. */
  background?: boolean;
  /** The plain text of rich content (else read from its elements). */
  title?: string;
  detail?: string;
  actions?: ActivityAction[];
  paths?: string[];
  /** A warning that also shows as a toast (what a start has to say). */
  announce?: boolean;
}

/** The words of a notice: its text, without the labels of its buttons. */
export function plainText(node: unknown): string {
  if (node == null || typeof node === 'boolean') return '';
  if (typeof node === 'string' || typeof node === 'number') return String(node);
  if (Array.isArray(node)) return node.map(plainText).join('');
  if (isValidElement(node)) {
    if (node.type === 'button') return '';
    const props = node.props as { children?: unknown };
    const text = plainText(props.children);
    // Block elements read as separate lines.
    return typeof node.type === 'string' && ['p', 'div', 'li'].includes(node.type) ? `${text}\n` : text;
  }
  return '';
}

function textOf(content: ActivityBody): string {
  if (typeof content === 'function') {
    try {
      return plainText(content({ closeToast: () => {} })).trim();
    } catch {
      return '';
    }
  }
  return plainText(content).replace(/\n+/g, ' ').trim();
}

/** The entry's one line: the caller's, the content's words, else a
 * generic one (never "[object Object]"). */
function titleOf(content: ActivityBody, options?: NotifyOptions): string {
  if (options?.title) return options.title;
  if (typeof content === 'string' || typeof content === 'number') return String(content);
  return textOf(content) || i18n.t('activity.notice');
}

function attention(status: 'failure' | 'warning', content: ActivityBody, options?: NotifyOptions): Id {
  const plain = typeof content === 'string' || typeof content === 'number';
  const title = titleOf(content, options);
  const source = options?.source ?? 'app';
  // The same failure again (an autosave retried) is one entry, renewed.
  const same = useActivityStore
    .getState()
    .entries.find((entry) => entry.status === status && entry.source === source && entry.title === title);
  const id = useActivityStore.getState().report(status, {
    id: options?.toastId != null ? String(options.toastId) : same?.id,
    source,
    title,
    detail: options?.detail,
    body: plain ? undefined : content,
    actions: options?.actions,
    paths: options?.paths
  });
  // Rich content (with buttons) is read in the activity centre; the toast says the one line.
  if (status === 'failure') {
    if (options?.background) quietFailures.add(id);
    else {
      quietFailures.delete(id);
      failureClose.set(id, options?.autoClose ?? FAILURE_MS);
      toastFailure(id, title);
    }
  } else if (options?.announce) {
    toast.warn(title, { toastId: `${id}#announce`, autoClose: FAILURE_MS });
  }
  return id;
}

/** Entries of background work: their failures never toast, also when updated. */
const quietFailures = new Set<string>();
/** How long each failure's toast stays (`false`: until closed). */
const failureClose = new Map<string, ToastOptions['autoClose']>();
/** The toast now showing each failure. Every new toast gets a new id: one that just faded out
 * still blocks its own id for a moment, and a retry failing then must be seen. */
const failureToast = new Map<string, string>();
let toastSerial = 0;

/** Shows the failure's one line as a toast. One still on screen is replaced (a new toast restarts
 * the timer; react-toastify's own update runs after a delay and could revive a toast the entry
 * just took away), one the user closed or that expired comes back: it happened again. */
function toastFailure(id: string, title: string) {
  const autoClose = failureClose.get(id) ?? FAILURE_MS;
  const shown = failureToast.get(id);
  if (shown && toast.isActive(shown)) toast.dismiss(shown);
  const toastId = `${id}#${++toastSerial}`;
  failureToast.set(id, toastId);
  toast.error(title, { toastId, autoClose });
}

/** Forgets a failure's toast state; its toast goes too when `close`. */
function settleFailure(id: string, close: boolean) {
  const shown = failureToast.get(id);
  if (close && shown) toast.dismiss(shown);
  failureToast.delete(id);
  failureClose.delete(id);
  quietFailures.delete(id);
}

// A toast never outlives its activity entry: dismissed, resolved ("Skip failed"), evicted or
// turned into something else, the entry takes its toast and its bookkeeping with it.
useActivityStore.subscribe((state) => {
  if (!failureClose.size && !quietFailures.size) return;
  const failing = new Set(state.entries.filter((entry) => entry.status === 'failure').map((entry) => entry.id));
  for (const id of new Set([...failureClose.keys(), ...quietFailures])) if (!failing.has(id)) settleFailure(id, true);
});

function confirmation(kind: 'success' | 'info', content: ActivityBody, options?: NotifyOptions): Id {
  const plain = typeof content === 'string' || typeof content === 'number';
  const id = useActivityStore.getState().report('done', {
    id: options?.toastId != null ? String(options.toastId) : undefined,
    source: options?.source ?? 'app',
    title: titleOf(content, options),
    detail: options?.detail,
    body: plain ? undefined : content,
    actions: options?.actions,
    paths: options?.paths
  });
  const autoClose = typeof options?.autoClose === 'number' ? options.autoClose : CONFIRMATION_MS;
  toast[kind](content as ReactNode, { closeOnClick: options?.closeOnClick, toastId: id, autoClose });
  return id;
}

export const notify = {
  error: (content: ActivityBody, options?: NotifyOptions) => attention('failure', content, options),
  warn: (content: ActivityBody, options?: NotifyOptions) => attention('warning', content, options),
  warning: (content: ActivityBody, options?: NotifyOptions) => attention('warning', content, options),
  success: (content: ActivityBody, options?: NotifyOptions) => confirmation('success', content, options),
  info: (content: ActivityBody, options?: NotifyOptions) => confirmation('info', content, options),
  /** Settles a notice: its toast and its entry go. */
  dismiss(id?: Id) {
    if (id == null) return;
    toast.dismiss(id);
    settleFailure(String(id), true);
    useActivityStore.getState().resolve(String(id));
  },
  isActive: (id: Id) => useActivityStore.getState().entries.some((entry) => entry.id === String(id)),
  /** Changes a notice's content in place. */
  update(id: Id, { render }: { render: ActivityBody }) {
    const plain = typeof render === 'string' || typeof render === 'number';
    const title = titleOf(render);
    useActivityStore.getState().update(String(id), { title, body: plain ? undefined : render });
    // A failure that happens again (a retried undo still failing) shows again.
    const entry = useActivityStore.getState().entries.find((item) => item.id === String(id));
    if (entry?.status === 'failure' && !quietFailures.has(entry.id)) toastFailure(entry.id, title);
  }
};
