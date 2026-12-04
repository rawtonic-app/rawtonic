// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import {
  deferSettingsSave,
  flushSettingsSaves,
  relaunchAfterSettingsSaves,
  saveSettings,
  SETTINGS_WRITE_NAME
} from './useSettingsStore';
import { libraryChanges, PRESETS_UNREAD_NAME, setPresetsUnread, UNREPORTED_WRITE_NAME } from './libraryFiles';
import { AppSettings, Invokes } from '../components/ui/AppProperties';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/plugin-os', () => ({ platform: () => 'macos' }));

const snapshot = (theme: string) => ({ theme }) as unknown as AppSettings;
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

beforeEach(() => {
  vi.clearAllMocks();
  libraryChanges.reset();
  setPresetsUnread(false);
});

import { useSettingsStore } from './useSettingsStore';
it('gives a newly assigned key to its new command and clears the default owner', async () => {
  vi.mocked(invoke).mockResolvedValue(undefined);
  useSettingsStore.setState({ appSettings: { keybinds: {} } as AppSettings });
  await useSettingsStore.getState().assignKeybind('virtual_copy', ['ctrl', 'KeyG']);
  expect(useSettingsStore.getState().appSettings?.keybinds?.stack_group).toEqual([]);
  expect(useSettingsStore.getState().keybindReassigned.virtual_copy).toEqual(['stack_group']);
});

it('clears reassignment notices when a displaced command changes and on reset', async () => {
  vi.mocked(invoke).mockResolvedValue(undefined);
  useSettingsStore.setState({ appSettings: { keybinds: {} } as AppSettings, keybindReassigned: {} });
  await useSettingsStore.getState().assignKeybind('virtual_copy', ['ctrl', 'KeyG']);
  await useSettingsStore.getState().assignKeybind('stack_group', ['ctrl', 'KeyF12']);
  expect(useSettingsStore.getState().keybindReassigned.virtual_copy).toBeUndefined();
  await useSettingsStore.getState().assignKeybind('stack_group', ['ctrl', 'KeyG']);
  expect(useSettingsStore.getState().keybindReassigned.stack_group).toEqual(['virtual_copy']);
  await useSettingsStore.getState().handleSettingsChange({ keybinds: {} } as AppSettings);
  expect(useSettingsStore.getState().keybindReassigned).toEqual({});
});

it('lets a Slider Key share its letter with a tap shortcut, but not with another Slider Key', async () => {
  vi.mocked(invoke).mockResolvedValue(undefined);
  useSettingsStore.setState({ appSettings: { keybinds: {} } as AppSettings, keybindReassigned: {} });
  // G is the grid: Vibrance on G leaves it be. A tool on Q takes it from the
  // Spot tool (a tap shortcut), but leaves Exposure be.
  await useSettingsStore.getState().assignKeybind('slider_vibrance', ['KeyG']);
  await useSettingsStore.getState().assignKeybind('tool_crop', ['KeyQ']);
  let keybinds = useSettingsStore.getState().appSettings?.keybinds;
  expect(keybinds).toEqual({ slider_vibrance: ['KeyG'], tool_crop: ['KeyQ'], tool_spot: ['KeyO'] });
  expect(useSettingsStore.getState().keybindReassigned).toEqual({ tool_crop: ['tool_spot'], slider_vibrance: [] });
  // Dehaze on Q takes the key from Exposure, as two shortcuts would.
  await useSettingsStore.getState().assignKeybind('slider_dehaze', ['KeyQ']);
  keybinds = useSettingsStore.getState().appSettings?.keybinds;
  expect(keybinds?.slider_dehaze).toEqual(['KeyQ']);
  expect(keybinds?.slider_exposure).toEqual([]);
  expect(useSettingsStore.getState().keybindReassigned.slider_dehaze).toEqual(['slider_exposure']);
});

it('refuses a Slider Key that is no plain letter, or one that rejects or flags on an aborted hold', async () => {
  vi.mocked(invoke).mockResolvedValue(undefined);
  useSettingsStore.setState({ appSettings: { keybinds: {} } as AppSettings, keybindReassigned: {} });
  for (const combo of [['KeyX'], ['KeyP'], ['KeyU'], ['Digit3'], ['shift', 'KeyK'], ['ctrl', 'KeyK'], ['ArrowUp']])
    await useSettingsStore.getState().assignKeybind('slider_tint', combo);
  expect(useSettingsStore.getState().appSettings?.keybinds).toEqual({});
  await useSettingsStore.getState().assignKeybind('slider_tint', ['KeyK']);
  expect(useSettingsStore.getState().appSettings?.keybinds).toEqual({ slider_tint: ['KeyK'] });
  // Clearing is fine.
  await useSettingsStore.getState().assignKeybind('slider_tint', []);
  expect(useSettingsStore.getState().appSettings?.keybinds).toEqual({ slider_tint: [] });
});

it('sends a save at once, and the next only after the earlier one finished', async () => {
  const finish: Array<(value?: unknown) => void> = [];
  const fail: Array<(reason: unknown) => void> = [];
  vi.mocked(invoke).mockImplementation(
    () =>
      new Promise((resolve, reject) => {
        finish.push(resolve);
        fail.push(reject);
      })
  );
  const first = saveSettings(snapshot('light'));
  expect(invoke).toHaveBeenCalledTimes(1);
  const second = saveSettings(snapshot('dark'));
  const third = saveSettings(snapshot('grey'));
  await flush();
  expect(invoke).toHaveBeenCalledTimes(1);
  // A failed save still lets the next one go, and reports its own failure.
  fail[0]('disk full');
  await expect(first).rejects.toBe('disk full');
  await flush();
  expect(invoke).toHaveBeenCalledTimes(2);
  finish[1]();
  await second;
  await flush();
  finish[2]();
  await third;
  expect(vi.mocked(invoke).mock.calls.map(([, args]) => (args as { settings: AppSettings }).settings.theme)).toEqual([
    'light',
    'dark',
    'grey'
  ]);
  expect(vi.mocked(invoke).mock.calls.every(([command]) => command === Invokes.SaveSettings)).toBe(true);
  // Nothing under way any more: the next save goes out at once.
  await flush();
  const fourth = saveSettings(snapshot('black'));
  expect(invoke).toHaveBeenCalledTimes(4);
  finish[3]();
  await fourth;
});

it('quitting waits for a delayed settings save', async () => {
  let finish!: (value?: unknown) => void;
  vi.mocked(invoke).mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      })
  );
  void saveSettings(snapshot('dark'));
  let flushed: string[] | null = null;
  const flushing = flushSettingsSaves().then((failures) => (flushed = failures));
  await flush();
  // Still writing: the quit has not been told everything is saved.
  expect(flushed).toBeNull();
  finish();
  await flushing;
  expect(flushed).toEqual([]);
});

it('quitting writes a failed settings save once more and reports it when that fails too', async () => {
  vi.mocked(invoke).mockRejectedValue('disk full');
  await expect(saveSettings(snapshot('dark'))).rejects.toBe('disk full');
  expect(await flushSettingsSaves()).toEqual([SETTINGS_WRITE_NAME]);
  expect(vi.mocked(invoke).mock.calls.map(([, args]) => (args as { settings: AppSettings }).settings.theme)).toEqual([
    'dark',
    'dark'
  ]);
  // The retry succeeds: nothing is left unsaved.
  vi.mocked(invoke).mockResolvedValue(undefined);
  expect(await flushSettingsSaves()).toEqual([]);
  expect(invoke).toHaveBeenCalledTimes(3);
  expect(await flushSettingsSaves()).toEqual([]);
  expect(invoke).toHaveBeenCalledTimes(3);
});

it('Save and Relaunch keeps the app open when the settings cannot be written', async () => {
  vi.mocked(invoke).mockRejectedValue('disk full');
  await expect(saveSettings(snapshot('dark'))).rejects.toBe('disk full');
  const relaunch = vi.fn(() => Promise.resolve());
  // The album and preset queue is asked too; it could not be asked here, so
  // it is reported as well and the app stays open.
  const failed = await relaunchAfterSettingsSaves(relaunch);
  expect(failed).toEqual([SETTINGS_WRITE_NAME, UNREPORTED_WRITE_NAME]);
  expect(relaunch).not.toHaveBeenCalled();
  // Once the disk takes it again, the retry writes it and the app relaunches.
  vi.mocked(invoke).mockResolvedValue([]);
  expect(await relaunchAfterSettingsSaves(relaunch)).toEqual([]);
  expect(relaunch).toHaveBeenCalledTimes(1);
});

it('Save and Relaunch waits for an album save and keeps the app open when it cannot be written', async () => {
  let finishAlbum!: (value: undefined) => void;
  let flushAnswer: string[] = [];
  vi.mocked(invoke).mockImplementation(((command: Invokes) => {
    if (command === Invokes.SaveSettings) return Promise.resolve(undefined);
    if (command === Invokes.LibraryChange) return new Promise<undefined>((resolve) => (finishAlbum = resolve));
    if (command === Invokes.LibraryFlush) return Promise.resolve(flushAnswer);
    return Promise.resolve(undefined);
  }) as typeof invoke);
  // The album change is being written when Save & Relaunch is clicked.
  void libraryChanges
    .enqueue(() => invoke(Invokes.LibraryChange, { change: { kind: 'rename', id: 'a', name: 'A' } }))
    .catch(() => undefined);
  const relaunch = vi.fn(() => Promise.resolve());
  let flushed: string[] | null = null;
  const relaunching = relaunchAfterSettingsSaves(relaunch).then((failures) => (flushed = failures));
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(flushed).toBeNull();
  expect(relaunch).not.toHaveBeenCalled();
  // The backend could not write it: the app stays open with the message, as
  // for a settings save, and the relaunch never ran.
  flushAnswer = ['Album list could not be saved: disk full'];
  finishAlbum(undefined);
  await relaunching;
  expect(flushed).toEqual(['Album list could not be saved: disk full']);
  expect(relaunch).not.toHaveBeenCalled();
  // Saved now: Save & Relaunch writes it and restarts the app.
  flushAnswer = [];
  expect(await relaunchAfterSettingsSaves(relaunch)).toEqual([]);
  expect(relaunch).toHaveBeenCalledTimes(1);
});

it('Save and Relaunch keeps the app open while preset changes cannot be written (unread presets.json)', async () => {
  vi.mocked(invoke).mockResolvedValue([]);
  const relaunch = vi.fn(() => Promise.resolve());
  setPresetsUnread(true);
  expect(await relaunchAfterSettingsSaves(relaunch)).toEqual([PRESETS_UNREAD_NAME]);
  expect(relaunch).not.toHaveBeenCalled();
});

it('Save and Relaunch proceeds after an edit rejected because its target album was deleted', async () => {
  const error = 'Album gone is not there any more';
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === Invokes.LibraryChange) throw error;
    return [];
  });
  await expect(
    libraryChanges.enqueue(() =>
      invoke(Invokes.LibraryChange, {
        change: { kind: 'addToAlbum', albumId: 'gone', paths: ['photo.dng'] }
      })
    )
  ).rejects.toBe(error);
  const relaunch = vi.fn(() => Promise.resolve());
  expect(await relaunchAfterSettingsSaves(relaunch)).toEqual([]);
  expect(relaunch).toHaveBeenCalledExactlyOnceWith();
});

it('quitting waits for a hung settings save only so long, then reports it', async () => {
  vi.useFakeTimers();
  try {
    vi.mocked(invoke).mockImplementation(() => new Promise(() => undefined));
    void saveSettings(snapshot('dark'));
    const flushing = flushSettingsSaves(5_000);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(await flushing).toEqual([SETTINGS_WRITE_NAME]);
  } finally {
    vi.useRealTimers();
  }
});

it('sends a held-back settings change after the pause, the newest only, and at once when quitting (METW1)', async () => {
  vi.useFakeTimers();
  try {
    vi.mocked(invoke).mockReset().mockResolvedValue(undefined);
    const sent: string[] = [];
    deferSettingsSave(() => sent.push('first'), 600);
    deferSettingsSave(() => sent.push('second'), 600);
    await vi.advanceTimersByTimeAsync(599);
    expect(sent).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    expect(sent).toEqual(['second']);
    // Quitting within the pause sends it at once, and only once.
    deferSettingsSave(() => sent.push('third'), 600);
    void flushSettingsSaves();
    expect(sent).toEqual(['second', 'third']);
    await vi.advanceTimersByTimeAsync(600);
    expect(sent).toEqual(['second', 'third']);
  } finally {
    vi.useRealTimers();
  }
});
