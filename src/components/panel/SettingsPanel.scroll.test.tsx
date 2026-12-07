import '../../i18n';
import { afterEach, expect, it, vi } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import i18n from 'i18next';
import { invoke } from '@tauri-apps/api/core';
import SettingsPanel from './SettingsPanel';
import { AppSettings } from '../ui/AppProperties';

// Mounts a big part of the app (jsdom + React); the limit of this file only (see the relaunch test).
vi.setConfig({ testTimeout: 30_000 });

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => false, invoke: vi.fn(), convertFileSrc: (p: string) => p }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: vi.fn() }));
vi.mock('@tauri-apps/plugin-process', () => ({ relaunch: vi.fn(() => Promise.resolve()) }));
vi.mock('@tauri-apps/plugin-os', () => ({ platform: () => 'macos' }));

Object.defineProperty(window, 'matchMedia', {
  configurable: true,
  value: () => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

it('opens every Preferences page at its top, not at the scroll offset of the page before (SETSCRQ2)', async () => {
  vi.mocked(invoke).mockImplementation(() => Promise.resolve([]));
  const user = userEvent.setup();
  const { container } = render(
    <SettingsPanel
      appSettings={{} as AppSettings}
      onBack={vi.fn()}
      onLibraryRefresh={vi.fn()}
      onSettingsChange={vi.fn()}
      rootPaths={[]}
    />
  );
  const pane = container.querySelector('.pref-content') as HTMLElement;
  // Real Preferences pane scrolled down after a long page (jsdom has no layout, so set it by hand).
  pane.scrollTop = 900;
  await user.click(screen.getByRole('button', { name: i18n.t('settings.categories.processing') }));
  await vi.waitFor(() => expect(pane.scrollTop).toBe(0));
  expect(pane.querySelector('.pref-page')).toBeTruthy();
});
