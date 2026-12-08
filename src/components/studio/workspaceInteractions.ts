import { useLibraryStore } from '../../store/useLibraryStore';

/** Whether Tab belongs to the panel shortcut rather than to focus traversal:
 * with nothing focused, or on the photograph viewer and the browser tiles
 * (`data-panel-shortcut`), never on a field, button, disclosure or separator. */
export function ownsPanelShortcut(target: EventTarget | null) {
  if (target === null || target === document.body || target === document.documentElement) return true;
  return target instanceof HTMLElement && target.dataset.panelShortcut === 'true';
}

/** The library column's tool group with `title`, when it is on screen. */
export function libraryTool(title: string) {
  return document.querySelector<HTMLDetailsElement>(`.studio-navigation details[data-tool-title="${title}"]`);
}

/** Opens a library tool (Metadata, Folders), scrolls it into view and focuses
 * the requested control or its header; false when the library tools are not shown. */
export function revealLibraryTool(title: string, control?: string) {
  const group = libraryTool(title);
  if (!group) return false;
  // The toggle event remembers it open (useToolOpen).
  group.open = true;
  const field = control ? group.querySelector<HTMLElement>(control) : null;
  (field ?? group).scrollIntoView?.({ block: 'nearest' });
  (field ?? group.querySelector('summary'))?.focus({ preventScroll: true });
  return true;
}

/** WebKit on macOS does not focus clicked buttons by default. */
export function focusWorkspaceControl(target: EventTarget | null) {
  if (!(target instanceof Element)) return;
  const control = target.closest('button,summary,[role="separator"]');
  if (control instanceof HTMLElement && !control.matches(':disabled')) {
    control.focus({ preventScroll: true });
  }
}

/** A click on the Library grid's empty space: nothing selected (Lightroom,
 * Capture One). The photograph open in Develop stays open and the keyboard
 * focus stays where it was, so Develop (D) shows the last primary again. */
export function clearLibrarySelection() {
  useLibraryStore.getState().setLibrary({ multiSelectedPaths: [], selectionAnchorPath: null });
}

/** Develop opens on `path` (the photograph open last); an emptied selection
 * selects it again so Develop's tools and the filmstrip agree. */
export function reselectForDevelop(path: string) {
  const library = useLibraryStore.getState();
  if (library.multiSelectedPaths.length > 0) return;
  library.setLibrary({ multiSelectedPaths: [path], libraryActivePath: path, selectionAnchorPath: path });
}

/**
 * With the bars hidden (Tab) the top edge strip is the window's only title
 * bar: it drags and double-click-maximizes the window on macOS, Windows and
 * Linux alike, except in the system full screen (and in an unknown platform).
 */
export function topEdgeDragsWindow(osPlatform: string, isWindowFullScreen: boolean): boolean {
  return ['macos', 'windows', 'linux'].includes(osPlatform) && !isWindowFullScreen;
}

/**
 * What a tool key (`tool_*`, `mask_*`, `remove_objects`) does. A held key
 * repeats `keydown`: only its first press acts, the repeats do nothing
 * instead of toggling the tool over and over (G53).
 */
export function runToolKey(action: string, repeat: boolean, run: (action: string) => void): boolean {
  if (repeat) return false;
  run(action);
  return true;
}
