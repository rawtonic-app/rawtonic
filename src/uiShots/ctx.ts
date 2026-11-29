// What a state's setup can do: put stores into a state and drive the page like a person would.
import { useLibraryStore } from '../store/useLibraryStore';
import { useUIStore } from '../store/useUIStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { useEditorStore } from '../store/useEditorStore';
import i18n from 'i18next';
import { runAppCommand } from '../utils/appCommands';
import { INITIAL_ADJUSTMENTS } from '../utils/adjustments';
import { Panel, type SelectedImage } from '../components/ui/AppProperties';
import { fakeImages } from './mockData';
import { handlers } from './mockIpc';

export const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * Polls `find` until it answers. `timeout` is the time without progress (a changed DOM size or a
 * new mocked backend call), not a fixed total: a busy host that still moves the page forward is
 * not cut off, a stuck page fails after `timeout`; `hard` caps the whole wait.
 */
export async function waitFor<T>(
  find: () => T | null | undefined | false,
  what: string,
  timeout = 4000,
  hard = 60000
): Promise<T> {
  const start = Date.now();
  let last = '';
  let lastChange = start;
  for (;;) {
    const found = find();
    if (found) return found;
    const now = Date.now();
    const sign = `${document.getElementsByTagName('*').length}/${(window as { __uiShots?: { calls?: unknown[] } }).__uiShots?.calls?.length ?? 0}`;
    if (sign !== last) {
      last = sign;
      lastChange = now;
    }
    if (now - lastChange > timeout || now - start > hard) throw new Error(`UI shots: timed out waiting for ${what}`);
    await wait(40);
  }
}

export const stores = { library: useLibraryStore, ui: useUIStore, settings: useSettingsStore, editor: useEditorStore };
export { handlers };

/** The first element matching `selector` (or button whose text/aria-label contains `text`). */
export function find(selector: string, text?: string): HTMLElement | null {
  const all = [...document.querySelectorAll<HTMLElement>(selector)];
  if (text === undefined) return all[0] ?? null;
  const want = text.toLowerCase();
  return (
    all.find((e) => (e.getAttribute('aria-label') ?? '').toLowerCase().includes(want)) ??
    all.find((e) => (e.textContent ?? '').trim().toLowerCase().includes(want)) ??
    null
  );
}

export async function click(selector: string, text?: string): Promise<void> {
  const el = await waitFor(() => find(selector, text), `${selector}${text ? ` "${text}"` : ''}`);
  el.click();
  await wait(120);
}

export async function press(key: string, init: KeyboardEventInit = {}): Promise<void> {
  const target = (document.activeElement as HTMLElement | null) ?? document.body;
  target.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init }));
  await wait(120);
}

export async function openPreferences(category?: string): Promise<void> {
  stores.ui.getState().setUI({ isSettingsOpen: true, settingsCategory: category ?? null });
  await wait(900);
}

/** The interface text of `key` in the language the page runs in. */
export const tr = (key: string, options?: Record<string, unknown>): string =>
  String(i18n.t(key as never, options as never));

/** Clicks the first `selector` element whose label or text is the text of the i18n `key`. */
export async function clickKey(selector: string, key: string, options?: Record<string, unknown>): Promise<void> {
  await click(selector, tr(key, options));
}

/** Runs an app command (menu bar, shortcuts) and says when it is not available. */
export async function command(name: string): Promise<void> {
  const ran = runAppCommand(name);
  if (!ran) throw new Error(`UI shots: command ${name} is not available`);
  await wait(400);
}

/** Selects the first `count` photographs of the open folder (the first is the active one). */
export async function selectPhotos(count = 1): Promise<void> {
  const paths = fakeImages(48)
    .slice(0, count)
    .map((i) => i.path);
  stores.library.getState().setLibrary({
    libraryActivePath: paths[0],
    multiSelectedPaths: paths,
    selectionAnchorPath: paths[0]
  });
  await wait(300);
}

export async function rightClick(el: Element): Promise<void> {
  const r = el.getBoundingClientRect();
  el.dispatchEvent(
    new MouseEvent('contextmenu', {
      bubbles: true,
      cancelable: true,
      clientX: r.left + r.width / 2,
      clientY: r.top + r.height / 2,
      button: 2
    })
  );
  await wait(300);
}

export async function typeInto(input: HTMLInputElement | HTMLTextAreaElement, text: string): Promise<void> {
  const proto = input instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, 'value')!.set!.call(input, text);
  input.dispatchEvent(new Event('input', { bubbles: true }));
  await wait(300);
}

/** Develop open on the first photograph (the native display under the page is not part of the shot). */
export async function openDevelop(panel: Panel = Panel.Adjustments, decoded = true): Promise<void> {
  const photo = fakeImages(48)[0];
  stores.editor.setState({
    ...stores.editor.getInitialState(),
    adjustments: structuredClone(INITIAL_ADJUSTMENTS),
    selectedImage: {
      path: photo.path,
      width: 6000,
      height: 4000,
      isRaw: true,
      isReady: true,
      isDecoded: decoded,
      exif: photo.exif
    } as unknown as SelectedImage
  });
  stores.ui.getState().setUI({ activeView: 'editor', activePanel: panel, renderedPanel: panel });
  await wait(900);
}
