import '../../i18n';
import { afterEach, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import i18n from 'i18next';
import { invoke } from '@tauri-apps/api/core';
import { relaunch } from '@tauri-apps/plugin-process';
import SettingsPanel from './SettingsPanel';
import { useSettingsStore } from '../../store/useSettingsStore';
import { AppSettings, Invokes } from '../ui/AppProperties';

// Every test here mounts a big part of the app (jsdom + React): 1-6 s at host load 100 on a fast
// laptop, several times that on a slow loaded host, where the default 5 s limit failed ship runs
// without a defect (UISH2). The limit of this file only; most tests need far less, a hang still fails.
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

it('Save & Relaunch keeps the app open, says why and offers the button again when the settings cannot be written', async () => {
  vi.mocked(invoke).mockImplementation((command) =>
    command === Invokes.SaveSettings ? Promise.reject('disk full') : Promise.resolve([])
  );
  useSettingsStore.setState({ appSettings: { useWgpuRenderer: true } as AppSettings });
  const user = userEvent.setup();
  render(<Wired />);
  await user.click(screen.getByRole('button', { name: i18n.t('settings.categories.processing') }));
  await user.click(screen.getByLabelText(i18n.t('settings.processing.wgpuLabel')));
  await user.click(screen.getByRole('button', { name: i18n.t('settings.processing.saveRelaunch') }));
  expect((await screen.findByRole('alert')).textContent).toBe(i18n.t('settings.processing.saveRelaunchFailed'));
  expect(relaunch).not.toHaveBeenCalled();
  // The disk takes it again: the same button saves and relaunches.
  vi.mocked(invoke).mockImplementation(() => Promise.resolve([]));
  await user.click(screen.getByRole('button', { name: i18n.t('settings.processing.saveRelaunch') }));
  await vi.waitFor(() => expect(relaunch).toHaveBeenCalledTimes(1));
});

it('keeps a processing change staged for Save & Relaunch when another setting is saved meanwhile', async () => {
  vi.mocked(invoke).mockImplementation(() => Promise.resolve([]));
  useSettingsStore.setState({ appSettings: { useWgpuRenderer: true } as AppSettings });
  const user = userEvent.setup();
  render(<Wired />);
  await user.click(screen.getByRole('button', { name: i18n.t('settings.categories.processing') }));
  await user.click(screen.getByLabelText(i18n.t('settings.processing.wgpuLabel')));
  expect(screen.getByRole('button', { name: i18n.t('settings.processing.saveRelaunch') })).toBeTruthy();
  // Another setting (the AI Denoise quality for new edits) is saved.
  await act(async () => {
    useSettingsStore.setState({
      appSettings: { useWgpuRenderer: true, aiDenoiseDefaultQuality: 'fast' } as AppSettings
    });
  });
  expect((screen.getByLabelText(i18n.t('settings.processing.wgpuLabel')) as HTMLInputElement).checked).toBe(false);
  await user.click(screen.getByRole('button', { name: i18n.t('settings.processing.saveRelaunch') }));
  await vi.waitFor(() => expect(relaunch).toHaveBeenCalledTimes(1));
  const saved = vi
    .mocked(invoke)
    .mock.calls.filter(([command]) => command === Invokes.SaveSettings)
    .at(-1);
  expect(saved?.[1]).toMatchObject({ settings: { useWgpuRenderer: false, aiDenoiseDefaultQuality: 'fast' } });
});

it('Save & Relaunch reports a settings write that never finishes instead of waiting for it', async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    vi.mocked(invoke).mockImplementation((command) =>
      command === Invokes.SaveSettings ? new Promise(() => undefined) : Promise.resolve([])
    );
    useSettingsStore.setState({ appSettings: { useWgpuRenderer: true } as AppSettings });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(<Wired />);
    await user.click(screen.getByRole('button', { name: i18n.t('settings.categories.processing') }));
    await user.click(screen.getByLabelText(i18n.t('settings.processing.wgpuLabel')));
    await user.click(screen.getByRole('button', { name: i18n.t('settings.processing.saveRelaunch') }));
    await vi.advanceTimersByTimeAsync(11_000);
    expect((await screen.findByRole('alert')).textContent).toBe(i18n.t('settings.processing.saveRelaunchFailed'));
    expect(relaunch).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});
