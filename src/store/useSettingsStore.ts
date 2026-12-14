import {
  KEYBIND_DEFINITIONS,
  effectiveCombos,
  isSliderKeyAction,
  splitByView,
  validSliderKeyCombo
} from '../utils/keyboardUtils';
import { create } from 'zustand';
import { invoke } from '@tauri-apps/api/core';
import { platform } from '@tauri-apps/plugin-os';
import { AppSettings, SupportedTypes, Invokes } from '../components/ui/AppProperties';
import { libraryChanges } from './libraryFiles';
import { applyInterfaceShade } from '../utils/themes';
import { relaunchAfterPhotoSaves } from '../utils/quit';

interface SettingsState {
  appSettings: AppSettings | null;
  /** Counts the settings saves the backend has written: what it reads
   * changed (a later save also writes what an earlier failed one held). */
  settingsWrites: number;
  supportedTypes: SupportedTypes | null;
  osPlatform: string;

  keybindReassigned: Record<string, string[]>;
  assignKeybind: (action: string, combo: string[]) => Promise<void>;

  // Actions
  initPlatform: () => void;
  setAppSettings: (settings: AppSettings | null) => void;
  setSupportedTypes: (types: SupportedTypes | null) => void;
  handleSettingsChange: (newSettings: AppSettings) => Promise<void>;
}

let inFlight: Promise<void> | null = null;
/** The snapshot of the last save when that save failed; null once a later save succeeded. */
let unsaved: AppSettings | null = null;

/** What a settings save that could not be written is called in the quit prompt. */
export const SETTINGS_WRITE_NAME = 'Preferences';
/** How long quitting waits for the settings saves before it reports them unsaved. */
export const SETTINGS_FLUSH_TIMEOUT_MS = 10_000;
/** How long Save & Relaunch waits for the album and preset changes. */
export const RELAUNCH_FLUSH_TIMEOUT_MS = 10_000;

/**
 * Saves a settings snapshot, after every earlier save has finished (at once
 * when none is under way). The backend saves off the main thread, so two
 * snapshots sent together could otherwise be written in the other order and
 * the older one win.
 */
export function saveSettings(settings: AppSettings): Promise<void> {
  const send = () => invoke<void>(Invokes.SaveSettings, { settings });
  const save = inFlight ? inFlight.then(send) : Promise.resolve(send());
  // Saves run one after another, so the last to settle decides what is on disk.
  const settled = save.then(
    () => {
      unsaved = null;
      useSettingsStore.setState((state) => ({ settingsWrites: state.settingsWrites + 1 }));
    },
    () => {
      unsaved = settings;
    }
  );
  inFlight = settled;
  void settled.then(() => {
    if (inFlight === settled) inFlight = null;
  });
  return save;
}

/** Resolves once every queued settings save has settled (at once when none
 * is under way): what the backend reads from then on is the newest settings. */
export async function settingsSavesSettled(): Promise<void> {
  while (inFlight) await inFlight;
}

/** A settings change held back for a pause (`deferSettingsSave`): sent at
 * the latest when quitting or relaunching drains the saves. */
const deferred = new Map<string, { timer: ReturnType<typeof setTimeout>; send: () => void }>();

/**
 * Sends `send` (a settings change) once `delayMs` pass without another
 * deferred change for the same key, which replaces it; quitting and relaunching send it at
 * once. For changes made in quick succession (filter clicks) whose save
 * should not compete with what the click shows.
 */
export function deferSettingsSave(send: () => void, delayMs: number, key = 'filterCriteria') {
  const held = deferred.get(key);
  if (held) clearTimeout(held.timer);
  deferred.set(key, {
    send,
    timer: setTimeout(() => {
      deferred.delete(key);
      send();
    }, delayMs)
  });
}

/** Sends all held-back settings changes now. */
function sendDeferredSaves() {
  const held = [...deferred.values()];
  deferred.clear();
  for (const { timer, send } of held) {
    clearTimeout(timer);
    send();
  }
}

async function drainSettingsSaves(): Promise<string[]> {
  sendDeferredSaves();
  while (inFlight) await inFlight;
  // The last save failed: write its snapshot once more.
  if (unsaved) await saveSettings(unsaved).catch(() => undefined);
  while (inFlight) await inFlight;
  return unsaved ? [SETTINGS_WRITE_NAME] : [];
}

/**
 * Waits for the queued settings saves before quitting or relaunching
 * (a `QuitFlush`): resolves with `[SETTINGS_WRITE_NAME]` when the newest
 * settings could not be written, also when the saves did not finish within
 * `timeoutMs`, else with nothing.
 */
export function flushSettingsSaves(timeoutMs = SETTINGS_FLUSH_TIMEOUT_MS): Promise<string[]> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const expired = new Promise<string[]>((resolve) => {
    timer = setTimeout(() => resolve([SETTINGS_WRITE_NAME]), timeoutMs);
  });
  return Promise.race([drainSettingsSaves(), expired]).finally(() => clearTimeout(timer));
}

/**
 * Relaunches once every queued settings save and every album and preset
 * change is written (a relaunch ends the process without the quit drain;
 * `libraryChanges` also sends a preset list a debounce still holds). One that
 * could not be written keeps the app open with the message, as for a failed
 * settings save (`#596`); so does one that is still running when the wait
 * ends. Resolves with what could not be saved, nothing when the app restarted.
 */
export async function relaunchAfterSettingsSaves(relaunch: () => Promise<void>): Promise<string[]> {
  // Settings first: saving the processing settings is what needs the
  // restart. The two write their own files. Then photo edits and metadata
  // writes, as a quit would: a restart that would lose one keeps the app
  // open with what is not saved.
  return relaunchAfterPhotoSaves(async () => {
    const settings = await flushSettingsSaves();
    const library = await libraryChanges.flush(RELAUNCH_FLUSH_TIMEOUT_MS);
    return [...settings, ...library];
  }, relaunch);
}

export const useSettingsStore = create<SettingsState>((set, get) => ({
  keybindReassigned: {},
  assignKeybind: async (action, combo) => {
    const settings = get().appSettings;
    if (!settings) return;
    // A Slider Key is a plain letter, never P, U or X (their tap changes data).
    if (isSliderKeyAction(action) && combo.length && !validSliderKeyCombo(combo)) return;
    const keybinds = { ...settings.keybinds, [action]: combo };
    const displaced: string[] = [];
    for (const def of KEYBIND_DEFINITIONS) {
      if (def.action === action || splitByView([action, def.action]) || !combo.length) continue;
      // Holds and taps share letters; only a slider displaces a slider.
      if (isSliderKeyAction(def.action) !== isSliderKeyAction(action)) continue;
      const previous = effectiveCombos(def, settings.keybinds);
      if (previous.some((key) => key.join('+') === combo.join('+'))) {
        keybinds[def.action] = previous.find((key) => key.join('+') !== combo.join('+')) ?? [];
        displaced.push(def.action);
      }
    }
    const affected = new Set([action, ...displaced]);
    const notices = Object.fromEntries(
      Object.entries(get().keybindReassigned).filter(
        ([owner, previous]) => !affected.has(owner) && !previous.some((id) => affected.has(id))
      )
    );
    const saving = get().handleSettingsChange({ ...settings, keybinds });
    set({ keybindReassigned: { ...notices, [action]: displaced } });
    await saving;
  },
  appSettings: null,
  settingsWrites: 0,
  supportedTypes: null,
  osPlatform: '',

  initPlatform: () => {
    try {
      set({ osPlatform: platform() });
    } catch (_err) {
      set({ osPlatform: '' });
    }
  },

  setAppSettings: (settings) => {
    applyInterfaceShade(settings?.interfaceShade);
    set({ appSettings: settings, keybindReassigned: {} });
  },

  setSupportedTypes: (types) => set({ supportedTypes: types }),

  handleSettingsChange: async (newSettings: AppSettings) => {
    if (!newSettings) {
      console.error('handleSettingsChange was called with null settings. Aborting save operation.');
      return;
    }

    // `searchCriteria` is not an AppSettings field but may be present at runtime; it is never saved.
    const { searchCriteria: _searchCriteria, ...settingsToSave } = newSettings as AppSettings & {
      searchCriteria?: unknown;
    };
    applyInterfaceShade(newSettings.interfaceShade);
    const previous = get().appSettings?.keybinds;
    const notices = Object.fromEntries(
      Object.entries(get().keybindReassigned).filter(([owner, taken]) =>
        [owner, ...taken].every((id) => JSON.stringify(previous?.[id]) === JSON.stringify(newSettings.keybinds?.[id]))
      )
    );
    set({ appSettings: newSettings, keybindReassigned: notices });

    try {
      await saveSettings(settingsToSave);
    } catch (err) {
      console.error('Failed to save settings:', err);
    }
  }
}));
