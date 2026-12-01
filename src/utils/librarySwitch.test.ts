// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { debouncedSave, flushRecipeSaves } from '../hooks/useEditorActions';
import { confirmSwitchWithUnsaved, switchLibraryAfterSaves, type UnsavedChoice } from './quit';
import { INITIAL_ADJUSTMENTS, type Adjustments } from './adjustments';
import { Invokes } from '../components/ui/AppProperties';
import { useUIStore } from '../store/useUIStore';
import { notify } from '../activity/notify';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: vi.fn() }));
vi.mock('../activity/notify', () => ({ notify: { error: vi.fn(), warning: vi.fn() } }));

// The backend as the save command sees it: recipes per library, written
// into the library open now.
let active: string;
let recipes: Record<string, Record<string, Adjustments>>;
let failing: boolean;
let sidecarProtected: boolean;
const SIDECAR_NOTE = 'Saved in the library; the sidecar file next to the photo could not be written: Access is denied';
const PHOTO = '/photos/same.dng';
const edit = (exposure: number) => ({ ...INITIAL_ADJUSTMENTS, exposure });

beforeEach(() => {
  active = 'A';
  failing = false;
  sidecarProtected = false;
  recipes = { A: {}, B: { [PHOTO]: edit(-1) } };
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command === Invokes.SaveMetadataAndUpdateThumbnail) {
      if (failing) throw new Error('disk full');
      const { path, adjustments } = args as { path: string; adjustments: Adjustments };
      recipes[active][path] = adjustments;
      // The library has the edit, the sidecar file beside the photo not.
      return sidecarProtected ? { sidecarUnwritten: SIDECAR_NOTE } : undefined;
    }
    if (command === Invokes.SessionOpen) {
      active = (args as { directory: string }).directory;
      return undefined;
    }
    throw new Error(`unexpected ${command}`);
  });
});
afterEach(() => {
  debouncedSave.cancel();
  vi.clearAllMocks();
});

const open = (directory: string) => () => invoke(Invokes.SessionOpen, { directory }).then(() => directory);
/** An edit in A whose save failed: kept as unsaved, as the editor does. */
async function failedEditInA() {
  failing = true;
  debouncedSave(PHOTO, edit(2));
  await debouncedSave.flush();
}

it('refuses a library switch while an edit cannot be saved, until the user decides', async () => {
  await failedEditInA();
  const ask = vi.fn(async (): Promise<UnsavedChoice> => 'cancel');
  expect(await switchLibraryAfterSaves(open('B'), ask)).toBeNull();
  expect(ask).toHaveBeenCalledWith(['Edits of same.dng']);
  expect(active).toBe('A');

  // Retry: saved into A, then B opens.
  ask.mockImplementationOnce(async () => {
    failing = false;
    return 'retry';
  });
  expect(await switchLibraryAfterSaves(open('B'), ask)).toBe('B');
  expect(recipes.A[PHOTO]).toEqual(edit(2));
  expect(recipes.B[PHOTO]).toEqual(edit(-1));
});

it('switches without asking when only the sidecar file could not be written: the library has the edit (G53)', async () => {
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
  try {
    sidecarProtected = true;
    // Two autosaves of the same photograph (a slider drag): one warning.
    debouncedSave(PHOTO, edit(2));
    await debouncedSave.flush();
    debouncedSave(PHOTO, edit(3));
    await debouncedSave.flush();
    expect(vi.mocked(notify.warning).mock.calls).toEqual([[SIDECAR_NOTE]]);
    expect(recipes.A[PHOTO]).toEqual(edit(3));

    // Nothing is unsaved, so no "Edits Not Saved" question: the edit is in A.
    const ask = vi.fn(async (): Promise<UnsavedChoice> => 'discard');
    expect(await flushRecipeSaves()).toEqual([]);
    expect(await switchLibraryAfterSaves(open('B'), ask)).toBe('B');
    expect(ask).not.toHaveBeenCalled();
    expect(recipes.A[PHOTO]).toEqual(edit(3));
  } finally {
    warn.mockRestore();
  }
});

it('warns again once the sidecar was written and fails again', async () => {
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
  try {
    sidecarProtected = true;
    debouncedSave(PHOTO, edit(2));
    await debouncedSave.flush();
    sidecarProtected = false;
    debouncedSave(PHOTO, edit(3));
    await debouncedSave.flush();
    sidecarProtected = true;
    debouncedSave(PHOTO, edit(4));
    await debouncedSave.flush();
    expect(vi.mocked(notify.warning)).toHaveBeenCalledTimes(2);
  } finally {
    warn.mockRestore();
  }
});

it('discarding the unsaved edits switches, and they never reach the new library', async () => {
  await failedEditInA();
  const ask = vi.fn(async (): Promise<UnsavedChoice> => 'discard');
  expect(await switchLibraryAfterSaves(open('B'), ask)).toBe('B');
  expect(active).toBe('B');
  failing = false;
  // Flushes after the switch (an export, a file operation, quitting) do
  // not retry A's edit into B.
  expect(await flushRecipeSaves()).toEqual([]);
  expect(recipes.B[PHOTO]).toEqual(edit(-1));
  expect(recipes.A).toEqual({});
});

it('drops a debounced save made during the switch instead of writing it to the new library', async () => {
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
  try {
    const switched = switchLibraryAfterSaves(async () => {
      // The photograph of A is still open while B opens.
      debouncedSave(PHOTO, edit(3));
      await open('B')();
      await debouncedSave.flush();
      return 'B';
    }, vi.fn());
    expect(await switched).toBe('B');
    await debouncedSave.flush();
    expect(await flushRecipeSaves()).toEqual([]);
    expect(recipes.B[PHOTO]).toEqual(edit(-1));
    expect(warn).toHaveBeenCalledWith(expect.stringContaining('made before the library was switched'));
    // B's own edits are saved again.
    debouncedSave(PHOTO, edit(4));
    await debouncedSave.flush();
    expect(recipes.B[PHOTO]).toEqual(edit(4));
  } finally {
    warn.mockRestore();
  }
});

it('makes the app inert from the first save, but not while asking', async () => {
  let saved: () => void = () => {};
  vi.mocked(invoke).mockImplementationOnce(
    () => new Promise<undefined>((resolve) => (saved = () => resolve(undefined)))
  );
  debouncedSave(PHOTO, edit(3));
  const asked: boolean[] = [];
  const switched = switchLibraryAfterSaves(open('B'), async () => {
    asked.push(useUIStore.getState().switchingLibrary);
    return 'retry';
  });
  // The save is being written: nothing can be edited meanwhile.
  await vi.waitFor(() =>
    expect(invoke).toHaveBeenCalledWith(Invokes.SaveMetadataAndUpdateThumbnail, expect.anything())
  );
  expect(useUIStore.getState().switchingLibrary).toBe(true);
  saved();
  expect(await switched).toBe('B');
  expect(asked).toEqual([]);
  expect(useUIStore.getState().switchingLibrary).toBe(false);
  // Asked after a failure: the question holds the app, the shield does not.
  await failedEditInA();
  failing = true;
  const cancelled = await switchLibraryAfterSaves(open('B'), async () => {
    asked.push(useUIStore.getState().switchingLibrary);
    return 'cancel';
  });
  expect(cancelled).toBeNull();
  expect(asked).toEqual([false]);
  expect(useUIStore.getState().switchingLibrary).toBe(false);
});

it('makes the app inert while the next library opens, and only then', async () => {
  const during: boolean[] = [];
  const opened = await switchLibraryAfterSaves(async () => {
    during.push(useUIStore.getState().switchingLibrary);
    return open('B')();
  });
  expect(opened).toBe('B');
  expect(during).toEqual([true]);
  expect(useUIStore.getState().switchingLibrary).toBe(false);
  // Also when opening fails.
  await expect(
    switchLibraryAfterSaves(async () => {
      throw new Error('gone');
    })
  ).rejects.toThrow('gone');
  expect(useUIStore.getState().switchingLibrary).toBe(false);
});

const modal = () => useUIStore.getState().confirmModalState;

it.each([
  ['retry', (state: ReturnType<typeof modal>) => state.onConfirm?.()],
  ['discard', (state: ReturnType<typeof modal>) => state.onSecondary?.()],
  ['cancel', (state: ReturnType<typeof modal>) => state.onCancel?.()]
] as const)('the unsaved-edits question resolves %s from its own button', async (choice, press) => {
  const asked = confirmSwitchWithUnsaved(['Edits of same.dng']);
  const state = modal();
  expect(state.isOpen).toBe(true);
  expect(state.secondaryVariant).toBe('destructive');
  press(state);
  expect(await asked).toBe(choice);
});
