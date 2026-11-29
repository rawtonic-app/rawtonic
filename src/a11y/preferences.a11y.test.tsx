import '../i18n';
import { afterEach, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import i18n from 'i18next';
import SettingsPanel from '../components/panel/SettingsPanel';
import PreferencesDialog from '../components/studio/PreferencesDialog';
import { useSettingsStore } from '../store/useSettingsStore';
import type { AppSettings } from '../components/ui/AppProperties';
import { expectNoNewViolations, type Allowed } from '../utils/axeAudit.testSupport';

// Every test here mounts a big part of the app (jsdom + React): 1-6 s at host load 100 on a fast
// laptop, several times that on a slow loaded host, where the default 5 s limit failed ship runs
// without a defect (UISH2). The limit of this file only; most tests need far less, a hang still fails.
vi.setConfig({ testTimeout: 30_000 });

vi.mock('@tauri-apps/api/core', () => ({
  isTauri: () => false,
  invoke: vi.fn(() => Promise.resolve([])),
  convertFileSrc: (p: string) => p
}));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: vi.fn() }));
vi.mock('@tauri-apps/plugin-process', () => ({ relaunch: vi.fn() }));
vi.mock('@tauri-apps/plugin-os', () => ({ platform: () => 'macos' }));
vi.mock('@tauri-apps/api/app', () => ({ getVersion: () => Promise.resolve('0.0.0') }));

Object.defineProperty(window, 'matchMedia', {
  configurable: true,
  value: () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })
});

afterEach(cleanup);

const ALLOWED: Allowed[] = [];

/** Settings that bring out the lists and chips: AI tagging on, a saved lens, tags and shortcuts. */
const SEEDED = {
  keybinds: {},
  enableAiTagging: true,
  myLenses: [{ maker: 'Nikon', model: 'AF-S 24-70mm f/2.8G' }],
  customAiTags: ['harbour', 'portrait'],
  taggingShortcuts: ['client', 'select', 'web']
} as unknown as AppSettings;

/** Preferences as the app wires it: settings from the store, saved through it. */
function Wired() {
  const appSettings = useSettingsStore((s) => s.appSettings);
  return (
    <SettingsPanel
      appSettings={appSettings as AppSettings}
      onBack={vi.fn()}
      onLibraryRefresh={vi.fn()}
      onSettingsChange={async (next) => useSettingsStore.setState({ appSettings: next })}
      rootPaths={[]}
    />
  );
}

const categoriesOf = () =>
  within(screen.getByRole('navigation'))
    .getAllByRole('button')
    .filter((b) => b.hasAttribute('aria-pressed'));

const openPreferences = async () => {
  useSettingsStore.setState({ appSettings: SEEDED, osPlatform: 'macos' });
  render(
    <PreferencesDialog>
      <Wired />
    </PreferencesDialog>
  );
  await act(async () => {});
  // The seeded chips and the saved lens are on the page being audited.
  await act(async () => fireEvent.click(screen.getByRole('button', { name: 'General' })));
  expect(screen.getByRole('button', { name: 'Remove shortcut "web"' })).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Remove tag "harbour"' })).toBeTruthy();
};

// One test per category: nine full axe scans in one test ran past the 5 s limit on a loaded
// host. A category added later fails the count check.
const CATEGORY_COUNT = 9;

it('Preferences: the categories are the ones audited below', async () => {
  await openPreferences();
  expect(categoriesOf()).toHaveLength(CATEGORY_COUNT);
});

// Each test renders Preferences and runs one full axe scan of a page; the Controls page lists every
// shortcut. Whole-test durations were 0.5–2 s at host load 5–30 (vitest JSON, FTT1 2026-11-29) and one
// reached 5 s at load ≈ 50; 15 s is headroom, not a prediction.
it.each(Array.from({ length: CATEGORY_COUNT }, (_, index) => index))(
  'Preferences: category %i has no new accessibility violations',
  { timeout: 15_000 },
  async (index) => {
    await openPreferences();
    const category = categoriesOf()[index];
    const name = category.textContent ?? '';
    const changed = category.getAttribute('aria-pressed') !== 'true';
    const previous = document.querySelector('.pref-page');
    await act(async () => fireEvent.click(category));
    if (changed) {
      // AnimatePresence can keep the previous page mounted during the switch.
      await waitFor(
        () => {
          const current = document.querySelector('.pref-page');
          expect(current).toBeTruthy();
          expect(current).not.toBe(previous);
        },
        { timeout: 3000 }
      );
    }
    await expectNoNewViolations(`preferences ${name}`, ALLOWED);
  }
);

it('names each shortcut button by its action and key, and says when an action has no key', async () => {
  useSettingsStore.setState({ appSettings: { keybinds: {} } as unknown as AppSettings, osPlatform: 'macos' });
  render(
    <SettingsPanel
      appSettings={{ keybinds: {} } as unknown as AppSettings}
      onBack={vi.fn()}
      onLibraryRefresh={vi.fn()}
      onSettingsChange={vi.fn()}
      rootPaths={[]}
    />
  );
  await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Controls' })));
  expect(screen.getByRole('button', { name: 'Undo adjustment ⌘ + Z' })).toBeTruthy();
  // No default key: the key cap reads "Not assigned" instead of staying empty.
  expect(screen.getByRole('button', { name: 'Copy selected file(s) Not assigned' })).toBeTruthy();
});

it('keeps the keyboard in the list when a tagging shortcut or tag chip is removed', async () => {
  useSettingsStore.setState({ appSettings: SEEDED, osPlatform: 'macos' });
  render(
    <PreferencesDialog>
      <Wired />
    </PreferencesDialog>
  );
  await act(async () => fireEvent.click(screen.getByRole('button', { name: 'General' })));
  const chip = (name: string) => screen.getByRole('button', { name: `Remove shortcut "${name}"` });
  // Middle chip: the next one takes the focus.
  chip('select').focus();
  await act(async () => fireEvent.click(chip('select')));
  expect(document.activeElement).toBe(chip('web'));
  // Last chip: the one before it.
  await act(async () => fireEvent.click(chip('web')));
  expect(document.activeElement).toBe(chip('client'));
  // Only chip: the field that adds shortcuts.
  await act(async () => fireEvent.click(chip('client')));
  expect(document.activeElement).toBe(screen.getByPlaceholderText('Add shortcuts (comma separated)...'));
});

it('keeps the keyboard in the list when an AI tag chip is removed, after the chip has left the page', async () => {
  useSettingsStore.setState({ appSettings: SEEDED, osPlatform: 'macos' });
  render(
    <PreferencesDialog>
      <Wired />
    </PreferencesDialog>
  );
  await act(async () => fireEvent.click(screen.getByRole('button', { name: 'General' })));
  const harbour = screen.getByRole('button', { name: 'Remove tag "harbour"' });
  const portrait = screen.getByRole('button', { name: 'Remove tag "portrait"' });
  harbour.focus();
  await act(async () => fireEvent.click(harbour));
  expect(document.activeElement).toBe(portrait);
  await waitFor(() => expect(harbour.isConnected).toBe(false), { timeout: 3000 });
  expect(document.activeElement).toBe(portrait);
  await act(async () => fireEvent.click(portrait));
  await waitFor(() => expect(portrait.isConnected).toBe(false), { timeout: 3000 });
  expect(document.activeElement).toBe(screen.getByPlaceholderText(i18n.t('settings.tagging.addCustomPlaceholder')));
});
