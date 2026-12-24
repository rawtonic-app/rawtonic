// FLAGOUT2: the P/U/X keys and the Flag menu items act on the same
// photographs as the bar's buttons, so a photograph the open library does not
// hold gets no pick, no reject and no failure notice (B6USEW12).
//
// The bar's buttons live in StudioWorkspace, the keys and the menu items in
// SessionWorkspace; both read one answer from
// `useFlagTargetsInLibrary`/`flagTargetsInLibrary`. The bar and its buttons
// are covered in StudioPanels.test.tsx; here the real SessionWorkspace and the
// real question the bar asks meet, so the answer the keys read is the one the
// bar produced.
import { useLibraryStore } from '../../store/useLibraryStore';
import { useEditorStore } from '../../store/useEditorStore';
import { useUIStore } from '../../store/useUIStore';
import { invoke } from '@tauri-apps/api/core';
import { notify } from '../../activity/notify';
import { resetActivityBridges, startActivityBridges } from '../../activity/bridges';
import { resetActivityStore, useActivityStore } from '../../store/useActivityStore';
import { menuCommandEnabled } from '../../hooks/useAppMenu';
import { runAppCommand } from '../../utils/appCommands';
import { useFlagTargetsInLibrary } from '../../hooks/useFlagTargetsInLibrary';
import { useCatalogUndoStore } from '../../utils/appUndo';
import type { SelectedImage } from '../ui/AppProperties';
import '../../i18n';
import { describe, expect, it, vi } from 'vitest';
import { act, renderHook, waitFor } from '@testing-library/react';
import { createSession, setupSessionWorkspaceTest, summary } from './SessionWorkspace.testSupport';

vi.mock('@tauri-apps/api/core', () => ({
  isTauri: () => false,
  invoke: vi.fn()
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({
  open: vi.fn(async () => '/jobs')
}));
vi.mock('@tauri-apps/api/path', () => ({
  join: async (base: string, ...parts: string[]) => [base, ...parts].join(base.includes('\\') ? '\\' : '/')
}));
vi.mock('@tauri-apps/plugin-os', () => ({ platform: () => 'macos' }));
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {} }));
vi.mock('../../activity/notify', () => ({
  notify: {
    error: vi.fn(),
    warning: vi.fn(),
    success: vi.fn(),
    info: vi.fn(),
    dismiss: vi.fn(),
    isActive: vi.fn(() => false)
  }
}));

setupSessionWorkspaceTest();

/** The library holds `held` and nothing else (`session_has_assets`, the one
 * question the bar and the keys share). */
const libraryHolds = (held: string[]) => {
  const original = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((command, args) =>
    command === 'session_has_assets'
      ? Promise.resolve((args as { paths: string[] }).paths.every((path) => held.includes(path)))
      : original(command, args)
  );
};

/** Shows `path` in Develop and asks the library about it exactly as the bar's
 * buttons do; returns the answer once it arrived. */
const showsInDevelop = async (path: string) => {
  act(() => useLibraryStore.setState({ multiSelectedPaths: [] }));
  act(() => useEditorStore.setState({ selectedImage: { path, isReady: true } as SelectedImage }));
  act(() => useUIStore.setState({ activeView: 'editor', libraryLoupe: false, isFullScreen: false }));
  const canFlag = renderHook(() => useFlagTargetsInLibrary(useLibraryStore.getState().sessionDirectory, [path]));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('session_has_assets', expect.anything()));
  return canFlag;
};

describe('flag keys and menu items for photographs outside the open library', () => {
  it('marks nothing and stays quiet for a photograph the library does not hold', async () => {
    const loose = '/elsewhere/loose.dng';
    libraryHolds(['/jobs/Acme/Capture/test.jpg']);
    const user = await createSession();
    const canFlag = await showsInDevelop(loose);
    await waitFor(() => expect(canFlag.result.current).toBe(false));
    // The Flag menu items are off, so they grey out, and the keys run nothing.
    expect(menuCommandEnabled('flag_pick')).toBe(false);
    expect(menuCommandEnabled('flag_reject')).toBe(false);
    expect(menuCommandEnabled('flag_unflag')).toBe(false);
    expect(runAppCommand('flag_pick')).toBe(false);
    vi.mocked(invoke).mockClear();
    await user.keyboard('p');
    await user.keyboard('x');
    expect(invoke).not.toHaveBeenCalledWith('session_set_flag', expect.anything());
    expect(notify.error).not.toHaveBeenCalled();
  });

  it('waits for an answer still on its way instead of writing a refused batch', async () => {
    const loose = '/elsewhere/loose.dng';
    const original = vi.mocked(invoke).getMockImplementation()!;
    let answer!: (inLibrary: boolean) => void;
    vi.mocked(invoke).mockImplementation((command, args) =>
      command === 'session_has_assets'
        ? new Promise<boolean>((resolve) => {
            answer = resolve;
          })
        : original(command, args)
    );
    const user = await createSession();
    const canFlag = await showsInDevelop(loose);
    const steps = useCatalogUndoStore.getState().past.length;
    // P while the bar's question about the loose photograph is still open: the
    // write waits for the answer instead of submitting a batch the library
    // answers with "not registered in the open library".
    await user.keyboard('p');
    await act(async () => {});
    expect(invoke).not.toHaveBeenCalledWith('session_set_flag', expect.anything());
    await act(async () => answer(false));
    await waitFor(() => expect(canFlag.result.current).toBe(false));
    await act(async () => {});
    expect(invoke).not.toHaveBeenCalledWith('session_set_flag', expect.anything());
    expect(notify.error).not.toHaveBeenCalled();
    // A refused batch changes nothing and leaves no undo step behind.
    expect(useCatalogUndoStore.getState().past.length).toBe(steps);
  });

  it('keeps the answer of another target set from standing in for a loose photo', async () => {
    // Review round 2: the batch's answer can arrive after the loose photo's,
    // and a single stored answer would then let the bar offer picks for a
    // photograph the library does not hold.
    const loose = '/elsewhere/loose.dng';
    const batch = ['/jobs/Acme/Capture/a.dng', '/jobs/Acme/Capture/b.dng'];
    const original = vi.mocked(invoke).getMockImplementation()!;
    const answer = new Map<string, (inLibrary: boolean) => void>();
    vi.mocked(invoke).mockImplementation((command, args) =>
      command === 'session_has_assets'
        ? new Promise<boolean>((resolve) => {
            answer.set((args as { paths: string[] }).paths.join(','), resolve);
          })
        : original(command, args)
    );
    const user = await createSession();
    const directory = useLibraryStore.getState().sessionDirectory;
    const batchAnswer = renderHook(() => useFlagTargetsInLibrary(directory, batch));
    await waitFor(() => expect(answer.size).toBe(1));
    const looseAnswer = await showsInDevelop(loose);
    await waitFor(() => expect(answer.size).toBe(2));
    // The loose photo's answer first, the batch's behind it: the loose photo
    // stays off, in the bar and in the Flag menu.
    await act(async () => answer.get(loose)!(false));
    await waitFor(() => expect(looseAnswer.result.current).toBe(false));
    await act(async () => answer.get(batch.join(','))!(true));
    expect(batchAnswer.result.current).toBe(true);
    expect(looseAnswer.result.current).toBe(false);
    expect(menuCommandEnabled('flag_pick')).toBe(false);
    vi.mocked(invoke).mockClear();
    await user.keyboard('p');
    expect(invoke).not.toHaveBeenCalledWith('session_set_flag', expect.anything());
    expect(notify.error).not.toHaveBeenCalled();
  });

  it('leaves Undo and Redo alone when a key is refused', async () => {
    // Review round 2: a refused batch must not go through catalogAction —
    // that clears the catalog Redo stack before the write is refused. The key
    // still runs here (the bar's answer is not in yet), so the refusal
    // happens in the write, not in the key's own gate.
    const loose = '/elsewhere/loose.dng';
    const original = vi.mocked(invoke).getMockImplementation()!;
    let answer!: (inLibrary: boolean) => void;
    vi.mocked(invoke).mockImplementation((command, args) =>
      command === 'session_has_assets'
        ? new Promise<boolean>((resolve) => {
            answer = resolve;
          })
        : original(command, args)
    );
    const user = await createSession();
    const canFlag = await showsInDevelop(loose);
    const redo = { order: 7, action: 'rating' as const, changes: [], directory: '/jobs/Acme' };
    act(() => useCatalogUndoStore.setState({ future: [redo] }));
    const past = useCatalogUndoStore.getState().past;
    await user.keyboard('p');
    await act(async () => answer(false));
    await waitFor(() => expect(canFlag.result.current).toBe(false));
    await act(async () => {});
    expect(invoke).not.toHaveBeenCalledWith('session_set_flag', expect.anything());
    expect(notify.error).not.toHaveBeenCalled();
    expect(useCatalogUndoStore.getState().future).toEqual([redo]);
    expect(useCatalogUndoStore.getState().past).toEqual(past);
  });

  it('still flags the library’s own photograph from the keys and the menu', async () => {
    const path = '/jobs/Acme/Capture/test.jpg';
    libraryHolds([path]);
    const user = await createSession();
    const canFlag = await showsInDevelop(path);
    await waitFor(() => expect(canFlag.result.current).toBe(true));
    expect(menuCommandEnabled('flag_pick')).toBe(true);
    expect(runAppCommand('flag_pick')).toBe(true);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('session_set_flag', {
        directory: summary.directory,
        paths: [path],
        flag: 1
      })
    );
    vi.mocked(invoke).mockClear();
    await user.keyboard('x');
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('session_set_flag', {
        directory: summary.directory,
        paths: [path],
        flag: -1
      })
    );
  });

  it('offers a refused flag again with the value that was pressed', async () => {
    resetActivityStore();
    resetActivityBridges();
    const stop = startActivityBridges();
    const path = '/jobs/Acme/Capture/test.jpg';
    const user = await createSession();
    act(() => useLibraryStore.setState({ multiSelectedPaths: [path] }));
    const original = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((command, args) =>
      command === 'session_set_flag' ? Promise.reject(new Error('database is locked')) : original(command, args)
    );
    await user.keyboard('x');
    const refused = () => useActivityStore.getState().entries.find((entry) => entry.id === 'write:not-saved');
    await waitFor(() => expect(refused()?.actions).toHaveLength(1));
    expect(refused()).toMatchObject({ paths: [path] });
    vi.mocked(invoke).mockImplementation(original);
    vi.mocked(invoke).mockClear();
    // Another photograph is selected by now: the refused one is flagged.
    act(() => useLibraryStore.setState({ multiSelectedPaths: ['/jobs/Acme/Capture/next.jpg'] }));
    await act(async () => void refused()!.actions![0].run());
    await waitFor(() => expect(refused()).toBeUndefined());
    expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === 'session_set_flag')).toEqual([
      ['session_set_flag', { directory: summary.directory, paths: [path], flag: -1 }]
    ]);
    stop();
  });
});
