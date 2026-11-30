import { describe, expect, it } from 'vitest';
import {
  platformLabel,
  platformResources,
  quickSettingsCopy,
  fileManagerLabelKey,
  revealKey,
  MENU_REVEAL,
  FOLDER_REVEAL
} from './platformLabels';

describe('platform shortcut labels', () => {
  it.each(['windows', 'linux'])('formats legacy translated hints on %s', (platform) => {
    expect(platformLabel('Export (⇧⌘E), Auto (⌘L), Alt/Option-click', platform)).toBe(
      'Export (Ctrl+Shift+E), Auto (Ctrl+L), Alt-click'
    );
    expect(platformLabel('Capture (⌘K / Ctrl+K)', platform)).toBe('Capture (Ctrl+K)');
    expect(platformLabel('Preferences (⌘,)', platform)).toBe('Preferences (Ctrl+,)');
    expect(platformLabel('Reference (⇧Return, ⌘Return)', platform)).toBe('Reference (Shift+Enter, Ctrl+Enter)');
  });
  it('preserves Mac labels', () => {
    const label = 'Export (⇧⌘E), Alt/Option-click';
    expect(platformLabel(label, 'macos')).toBe(label);
  });
});

it('keeps the picker on Mac, in Library, and with Shift; plain copy in Develop is quick', () => {
  for (const platform of ['windows', 'linux']) {
    expect(quickSettingsCopy(platform, 'editor', false)).toBe(true);
    expect(quickSettingsCopy(platform, 'editor', true)).toBe(false);
    expect(quickSettingsCopy(platform, 'library', false)).toBe(false);
  }
  expect(quickSettingsCopy('macos', 'editor', false)).toBe(false);
});

it('formats hard-coded hints in every locale', async () => {
  const locales = import.meta.glob('../i18n/locales/*.json', { eager: true, import: 'default' });
  // One assertion over all strings: a hundred thousand `expect` calls took over a second.
  const wrong: string[] = [];
  const visit = (value: unknown) => {
    if (typeof value === 'string') {
      if (/[⌘⇧⌥⌃]|Alt\/Option/.test(platformLabel(value, 'windows')) || platformLabel(value, 'macos') !== value)
        wrong.push(value);
    } else if (value && typeof value === 'object') Object.values(value).forEach(visit);
  };
  expect(Object.keys(locales)).toHaveLength(13);
  Object.values(locales).forEach(visit);
  expect(wrong).toEqual([]);
});

it.each(['windows', 'linux', 'macos'])('preserves interpolated names on %s', async (platform) => {
  const { createInstance } = await import('i18next');
  const instance = createInstance();
  const resources = { en: { translation: { hint: '{{name}} (⌘Return), {{tool}}' } } };
  await instance.init({
    resources: platformResources(resources, platform),
    lng: 'en',
    interpolation: { escapeValue: false }
  });
  expect(instance.t(['hint'].join(''), { name: '⌘photo Option', tool: 'My Option', defaultValue: '' })).toBe(
    platform === 'macos' ? '⌘photo Option (⌘Return), My Option' : '⌘photo Option (Ctrl+Enter), My Option'
  );
  expect(resources.en.translation.hint).toBe('{{name}} (⌘Return), {{tool}}');
});

it('uses neutral Linux wording in all 13 locales and keeps Mac/Windows keys', () => {
  expect(fileManagerLabelKey('macos')).toBe('contextMenus.thumbnail.showFinder');
  expect(fileManagerLabelKey('windows')).toBe('contextMenus.thumbnail.showExplorer');
  expect(fileManagerLabelKey('linux')).toBe('contextMenus.thumbnail.showFileManager');
  const locales = import.meta.glob('../i18n/locales/*.json', { eager: true, import: 'default' });
  for (const locale of Object.values(locales)) {
    const strings = locale as { contextMenus: { thumbnail: { showFileManager: string } } };
    expect(strings.contextMenus.thumbnail.showFileManager.length).toBeGreaterThan(0);
  }
});

it('the reveal command is named for the platform file manager', () => {
  expect(revealKey('macos', MENU_REVEAL)).toBe('appMenu.items.show_in_finder');
  expect(revealKey('windows', MENU_REVEAL)).toBe('appMenu.items.show_in_explorer');
  expect(revealKey('linux', MENU_REVEAL)).toBe('appMenu.items.show_in_file_manager');
  // The folder menu in the Library.
  expect(revealKey('macos', FOLDER_REVEAL)).toBe('studio.library.folders.menu.showInFinder');
  expect(revealKey('windows', FOLDER_REVEAL)).toBe('studio.library.folders.menu.showInExplorer');
});
