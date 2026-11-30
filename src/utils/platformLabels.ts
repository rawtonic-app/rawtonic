/** Translate legacy Mac key notation at the display boundary. Recipes and bindings are untouched. */
export function platformLabel(label: string, platform: string): string {
  if (platform !== 'windows' && platform !== 'linux') return label;
  return label
    .replace(/([⇧⌥⌃⌘]+)(,|[^\s)。,;]+)?/g, (_, modifiers: string, key = '') => {
      const parts = [];
      if (modifiers.includes('⌘') || modifiers.includes('⌃')) parts.push('Ctrl');
      if (modifiers.includes('⇧')) parts.push('Shift');
      if (modifiers.includes('⌥')) parts.push('Alt');
      return [...parts, key].filter(Boolean).join('+');
    })
    .replace(/\b(Ctrl(?:\+[A-Za-z0-9]+)+) \/ \1\b/g, '$1')
    .replace(/\bReturn\b/g, 'Enter')
    .replace(/Alt\/Option/g, 'Alt')
    .replace(/Alt \(Alt\)/g, 'Alt')
    .replace(/Alt \(Option\)/g, 'Alt')
    .replace(/\bOption(?=[-:+)]|$)/g, 'Alt');
}

/** Plain copy is the fast remembered choice in Develop; the picker remains
 * on Shift+copy, in the Library, and on macOS. */
export function quickSettingsCopy(platform: string, view: string, shift: boolean): boolean {
  return (platform === 'windows' || platform === 'linux') && view === 'editor' && !shift;
}

/** Transform only bundled resources, before i18next inserts names and paths. */
export function platformResources<T>(resources: T, platform: string): T {
  if (typeof resources === 'string') return platformLabel(resources, platform) as T;
  if (Array.isArray(resources)) return resources.map((value) => platformResources(value, platform)) as T;
  if (resources && typeof resources === 'object') {
    return Object.fromEntries(
      Object.entries(resources).map(([key, value]) => [key, platformResources(value, platform)])
    ) as T;
  }
  return resources;
}

/** The key of the reveal command named for the platform's file manager (Finder,
 * Explorer, or "File Manager"). `names` are the three keys of one group. */
export function revealKey<N extends { finder: string; explorer: string; fileManager: string }>(
  platform: string,
  names: N
): N[keyof N] {
  if (platform === 'macos') return names.finder as N[keyof N];
  if (platform === 'linux') return names.fileManager as N[keyof N];
  return names.explorer as N[keyof N];
}

export const MENU_REVEAL = {
  finder: 'appMenu.items.show_in_finder',
  explorer: 'appMenu.items.show_in_explorer',
  fileManager: 'appMenu.items.show_in_file_manager'
} as const;
export const KEYBIND_REVEAL = {
  finder: 'settings.keybinds.actions.show_in_finder',
  explorer: 'settings.keybinds.actions.show_in_explorer',
  fileManager: 'settings.keybinds.actions.show_in_file_manager'
} as const;
export const FOLDER_REVEAL = {
  finder: 'studio.library.folders.menu.showInFinder',
  explorer: 'studio.library.folders.menu.showInExplorer',
  fileManager: 'studio.library.folders.menu.showInFileManager'
} as const;

export function fileManagerLabelKey(platform: string) {
  if (platform === 'macos') return 'contextMenus.thumbnail.showFinder';
  if (platform === 'linux') return 'contextMenus.thumbnail.showFileManager';
  return 'contextMenus.thumbnail.showExplorer';
}
