// SLK3 (G53): the Slider keys row in Preferences, as a user meets it.
import '../../i18n';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import i18next from 'i18next';
import type { ParseKeys } from 'i18next';
import { invoke } from '@tauri-apps/api/core';
import SettingsPanel from './SettingsPanel';
import { useSettingsStore } from '../../store/useSettingsStore';
import { AppSettings, Invokes } from '../ui/AppProperties';
import { KEYBIND_DEFINITIONS } from '../../utils/keyboardUtils';

// The panel mounts a big part of the app (jsdom + React), 1-6 s on a fast host (UISH2).
vi.setConfig({ testTimeout: 30_000 });

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => false, invoke: vi.fn(), convertFileSrc: (p: string) => p }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: vi.fn() }));
vi.mock('@tauri-apps/plugin-process', () => ({ relaunch: vi.fn(() => Promise.resolve()) }));
vi.mock('@tauri-apps/plugin-os', () => ({ platform: () => 'macos' }));

Object.defineProperty(window, 'matchMedia', {
  configurable: true,
  value: () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })
});

/** The panel as the app wires it: settings from the store, saved through it. */
function Wired() {
  const appSettings = useSettingsStore((s) => s.appSettings);
  const save = useSettingsStore((s) => s.handleSettingsChange);
  return (
    <SettingsPanel
      appSettings={appSettings as AppSettings}
      onBack={vi.fn()}
      onLibraryRefresh={vi.fn()}
      onSettingsChange={save}
      rootPaths={[]}
    />
  );
}

const t = (key: ParseKeys) => i18next.t(key);

/** The Slider keys section of the keybind table, as the section heading names it. */
function slidersSection(): HTMLElement {
  return screen.getByText(t('settings.keybinds.sections.sliders')).parentElement as HTMLElement;
}

/** The row of Slider Key `name`: the button the user clicks to record its hold letter. */
function sliderRow(name: string): HTMLElement {
  const def = KEYBIND_DEFINITIONS.find((d) => d.action === `slider_${name}`)!;
  const label = t(def.description as ParseKeys);
  return within(slidersSection()).getByRole('button', { name: (accessibleName) => accessibleName.startsWith(label) });
}

/** What the row shows where its key sits: the keycap, "Not assigned" or "Press a key...". */
function keycap(name: string): string {
  return sliderRow(name).textContent ?? '';
}

/** Opens Preferences on the page holding the keybind table. */
async function openSliders(user: ReturnType<typeof userEvent.setup>) {
  render(<Wired />);
  await user.click(screen.getByRole('button', { name: t('settings.categories.shortcuts') }));
}

const keybinds = () => useSettingsStore.getState().appSettings?.keybinds;
const savedSettings = () =>
  vi
    .mocked(invoke)
    .mock.calls.filter(([command]) => command === Invokes.SaveSettings)
    .at(-1)?.[1];

beforeEach(() => {
  vi.mocked(invoke).mockResolvedValue([]);
  useSettingsStore.setState({ appSettings: { keybinds: {} } as AppSettings, keybindReassigned: {} });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('Slider keys in Preferences', () => {
  it('hold Q W E R A S D F Z and T; Tint, Vibrance, Structure and Dehaze start unbound', async () => {
    const user = userEvent.setup();
    await openSliders(user);
    expect(
      Object.fromEntries(
        [
          'exposure',
          'contrast',
          'brightness',
          'saturation',
          'highlights',
          'shadows',
          'whites',
          'blacks',
          'clarity',
          'temperature'
        ].map((name) => [name, keycap(name)])
      )
    ).toEqual({
      exposure: 'Q',
      contrast: 'W',
      brightness: 'E',
      saturation: 'R',
      highlights: 'A',
      shadows: 'S',
      whites: 'D',
      blacks: 'F',
      clarity: 'Z',
      temperature: 'T'
    });
    for (const name of ['tint', 'vibrance', 'structure', 'dehaze'])
      expect(keycap(name)).toBe(t('settings.controls.notAssigned'));
  });

  it('stores a free plain letter on an unbound slider and saves it', async () => {
    const user = userEvent.setup();
    await openSliders(user);
    await user.click(sliderRow('vibrance'));
    await user.keyboard('g');
    expect(keybinds()).toEqual({ slider_vibrance: ['KeyG'] });
    expect(keycap('vibrance')).toBe('G');
    expect(savedSettings()).toMatchObject({ settings: { keybinds: { slider_vibrance: ['KeyG'] } } });
  });

  it('refuses P, U, X, digits and combos: the row keeps waiting and nothing is stored', async () => {
    const user = userEvent.setup();
    await openSliders(user);
    await user.click(sliderRow('vibrance'));
    for (const refused of ['p', 'u', 'x', '3']) {
      await user.keyboard(refused);
      expect(keybinds()).toEqual({});
      expect(keycap('vibrance')).toBe(t('settings.controls.pressKey'));
    }
    // A modifier makes a combo, not a hold.
    await user.keyboard('{Shift>}k{/Shift}');
    expect(keybinds()).toEqual({});
    // A free plain letter still goes in.
    await user.keyboard('k');
    expect(keybinds()).toEqual({ slider_vibrance: ['KeyK'] });
  });

  it('takes a hold letter from another slider, says so, and leaves that letter tap alone', async () => {
    const user = userEvent.setup();
    await openSliders(user);
    await user.click(sliderRow('vibrance'));
    await user.keyboard('q');
    // Q was Exposure's hold; the tap on Q (the Spot tool) is a tap shortcut and keeps its key.
    expect(keybinds()).toEqual({ slider_vibrance: ['KeyQ'], slider_exposure: [] });
    expect(keybinds()?.tool_spot).toBeUndefined();
    expect(keycap('exposure')).toBe(t('settings.controls.notAssigned'));
    expect(keycap('vibrance')).toBe('Q');
    // The row names the command that lost the key.
    expect(
      screen.getByText(
        i18next.t('settings.controls.reassignedFrom', { commands: i18next.t('studio.develop.sliders.exposure') })
      )
    ).toBeTruthy();
  });

  it('clears an assigned hold letter with Escape, which does not reach Preferences', async () => {
    const user = userEvent.setup();
    await openSliders(user);
    await user.click(sliderRow('vibrance'));
    await user.keyboard('g');
    expect(keybinds()).toEqual({ slider_vibrance: ['KeyG'] });
    await user.click(sliderRow('vibrance'));
    // The row consumes the Escape (useKeyboardShortcuts skips a prevented
    // Escape): clearing a hold letter must not also close Preferences.
    expect(fireEvent.keyDown(window, { key: 'Escape', code: 'Escape' })).toBe(false);
    expect(keybinds()).toEqual({ slider_vibrance: [] });
    expect(keycap('vibrance')).toBe(t('settings.controls.notAssigned'));
  });
});
