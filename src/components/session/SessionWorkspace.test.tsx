import { useProcessStore } from '../../store/useProcessStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useActivityStore } from '../../store/useActivityStore';
import { runAppCommand } from '../../utils/appCommands';
import type { AppSettings } from '../ui/AppProperties';
import '../../i18n';
import { describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor, act, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import SessionWorkspace, {
  restoreLastSession,
  RESTORE_FAILED_NOTICE,
  SLOW_RESTORE_MS,
  type SessionSummary
} from './SessionWorkspace';
import { useLibraryStore } from '../../store/useLibraryStore';
import { open } from '@tauri-apps/plugin-dialog';
import { invoke } from '@tauri-apps/api/core';
import { notify, notify as toast } from '../../activity/notify';
import { useUIStore } from '../../store/useUIStore';
import { savedViewHeld } from '../../utils/restoreView';
import { PHOTO_WRITES_SETTLED } from '../../utils/photoWrites';
import { debouncedSave } from '../../hooks/useEditorActions';
import type { Adjustments } from '../../utils/adjustments';
import { setupSessionWorkspaceTest, summary, createSession } from './SessionWorkspace.testSupport';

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
    // The launch's restore failure is over once a library opens.
    isActive: vi.fn(() => false)
  }
}));

setupSessionWorkspaceTest();

describe('Session workspace keyboard flows', () => {
  it('opens Preferences from welcome without a library', async () => {
    useUIStore.setState({ isSettingsOpen: false });
    render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
    await userEvent.click(screen.getByRole('button', { name: 'Settings' }));
    expect(useUIStore.getState().isSettingsOpen).toBe(true);
    useUIStore.setState({ isSettingsOpen: false });
  });
  it("suggests today's local date in the project name", async () => {
    const user = userEvent.setup();
    render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
    await user.click(screen.getByRole('button', { name: 'Create a session' }));
    const now = new Date();
    const date = [
      now.getFullYear(),
      String(now.getMonth() + 1).padStart(2, '0'),
      String(now.getDate()).padStart(2, '0')
    ].join('-');
    expect((screen.getByLabelText('Session name') as HTMLInputElement).placeholder).toBe(`${date}_Client_Job`);
  });

  it('keeps the chosen tools side visible after opening and cancelling a form', async () => {
    const user = userEvent.setup();
    render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
    await user.click(screen.getByRole('radio', { name: 'Tools on the right' }));
    await user.click(screen.getByRole('button', { name: 'Create a session' }));
    await user.click(screen.getByRole('button', { name: 'Close' }));
    expect((screen.getByRole('radio', { name: 'Tools on the right' }) as HTMLInputElement).checked).toBe(true);
    expect(localStorage.getItem('rawtonic.studio.layout')).toBe('split-tools');
  });

  it.each([
    ['session', '/jobs'],
    ['catalog', '/jobs'],
    ['session', 'C:\\Jobs']
  ] as const)('creates a %s in %s from its welcome choice', async (mode, parent) => {
    const user = userEvent.setup();
    const navigate = vi.fn(async () => {});
    const label = mode;
    vi.mocked(open).mockResolvedValueOnce(parent);
    const separator = parent.startsWith('/') ? '/' : '\\';
    const directory = `${parent}${separator}Acme${mode === 'catalog' ? '.catalog' : ''}`;
    const created = { ...summary, directory, manifest: { ...summary.manifest, mode } };
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) =>
      command === 'session_create' || command === 'session_summary' ? created : base(command, args)
    );
    render(<SessionWorkspace onNavigate={navigate} />);
    await user.click(screen.getByRole('button', { name: `Create a ${label}` }));
    expect(within(screen.getByRole('dialog')).getAllByRole('radio')).toHaveLength(2);
    const nameField = screen.getByLabelText(mode === 'catalog' ? 'Catalog name' : 'Session name');
    expect(document.activeElement).toBe(nameField);
    await user.type(nameField, 'Acme');
    await user.click(screen.getByRole('button', { name: 'Location' }));
    await user.click(screen.getByRole('button', { name: `Create ${label}` }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('session_create', {
        directory,
        name: 'Acme',
        catalog: mode === 'catalog'
      })
    );
    await waitFor(() => expect(navigate).toHaveBeenCalledWith(`${directory}${separator}Capture`, true));
    expect(useLibraryStore.getState().subfolderDefaultRoot).toBe(
      mode === 'session' ? directory : `${directory}${separator}Capture`
    );
    expect(screen.getByText('Acme')).toBeTruthy();
    expect(localStorage.getItem('rawtonic.studio.layout')).toBe('tools-left');
  });
  it('shows the Windows tether capture shortcut and updates it when rebound', async () => {
    const user = userEvent.setup();
    useSettingsStore.setState({ osPlatform: 'windows' });
    render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
    await user.click(screen.getByRole('button', { name: 'Create a session' }));
    await user.type(screen.getByLabelText('Session name'), 'Acme');
    await user.click(screen.getByRole('button', { name: 'Location' }));
    await user.click(screen.getByRole('button', { name: 'Create session' }));

    const tether = await screen.findByRole('button', { name: 'Tether' });
    expect(tether.title).toContain('Ctrl+Shift+K');
    act(() =>
      useSettingsStore.setState({
        appSettings: { lastRootPath: null, keybinds: { tether_capture: ['ctrl', 'KeyJ'] } } as AppSettings
      })
    );
    expect(tether.title).toContain('Ctrl+J');
  });

  it('keeps offline and pending-XMP status available as compact icons', async () => {
    const user = userEvent.setup();
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) =>
      command === 'session_create' || command === 'session_summary'
        ? { ...summary, missing: 3, xmp_pending: 2 }
        : base(command, args)
    );
    render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
    await user.click(screen.getByRole('button', { name: 'Create a session' }));
    await user.type(screen.getByLabelText('Session name'), 'Acme');
    await user.click(screen.getByRole('button', { name: 'Location' }));
    await user.click(screen.getByRole('button', { name: 'Create session' }));
    act(() =>
      useLibraryStore.setState({
        imageList: [0, 1, 2].map((i) => ({ path: `/missing${i}.arw`, is_offline: true })) as ReturnType<
          typeof useLibraryStore.getState
        >['imageList']
      })
    );
    expect(await screen.findByRole('img', { name: '3 offline' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '2 XMP not updated' })).toBeTruthy();
  });

  it('re-reads the XMP count after a rating settles and after a Develop save is written', async () => {
    const user = userEvent.setup();
    const base = vi.mocked(invoke).getMockImplementation()!;
    let pending = 0;
    let finishSave: () => void = () => {};
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_create' || command === 'session_summary') return { ...summary, xmp_pending: pending };
      // Develop's last save is still being written when the view changes;
      // its XMP fails.
      if (command === 'save_metadata_and_update_thumbnail')
        return new Promise<void>((resolve) => {
          finishSave = () => {
            pending = 2;
            resolve();
          };
        });
      return base(command, args);
    });
    render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
    await user.click(screen.getByRole('button', { name: 'Create a session' }));
    await user.type(screen.getByLabelText('Session name'), 'Acme');
    await user.click(screen.getByRole('button', { name: 'Location' }));
    await user.click(screen.getByRole('button', { name: 'Create session' }));
    await screen.findByText('Acme');
    expect(screen.queryByRole('button', { name: /XMP not updated/ })).toBeNull();
    // A rating's XMP could not be written: its write settles.
    vi.useFakeTimers();
    pending = 1;
    act(() => {
      window.dispatchEvent(
        new CustomEvent(PHOTO_WRITES_SETTLED, {
          detail: { id: 1, kind: 'set_rating_for_paths', paths: ['/a'], failed: [] }
        })
      );
    });
    await act(async () => vi.advanceTimersByTimeAsync(0));
    expect(screen.getByRole('button', { name: '1 XMP not updated' })).toBeTruthy();
    // Opening an album leaves Develop first and flushes its save after.
    act(() => useUIStore.setState({ activeView: 'editor' }));
    debouncedSave('/jobs/Acme/Capture/a.ARW', {} as Adjustments);
    act(() => useUIStore.setState({ activeView: 'library' }));
    const save = debouncedSave.flush();
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    expect(invoke).toHaveBeenCalledWith(
      'save_metadata_and_update_thumbnail',
      expect.objectContaining({
        path: '/jobs/Acme/Capture/a.ARW'
      })
    );
    // Not counted before the save is written.
    expect(screen.getByRole('button', { name: '1 XMP not updated' })).toBeTruthy();
    await act(async () => {
      finishSave();
      await save;
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(screen.getByRole('button', { name: '2 XMP not updated' })).toBeTruthy();
  });

  it('counts pending XMP files again when a batch write settles, also one that failed', async () => {
    const user = userEvent.setup();
    const base = vi.mocked(invoke).getMockImplementation()!;
    let pendingXmp = 0;
    vi.mocked(invoke).mockImplementation(async (command, args) =>
      command === 'session_create' || command === 'session_summary'
        ? { ...summary, xmp_pending: pendingXmp }
        : base(command, args)
    );
    render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
    await user.click(screen.getByRole('button', { name: 'Create a session' }));
    await user.type(screen.getByLabelText('Session name'), 'Acme');
    await user.click(screen.getByRole('button', { name: 'Location' }));
    await user.click(screen.getByRole('button', { name: 'Create session' }));
    await screen.findByText('Acme');
    expect(screen.queryByRole('button', { name: /XMP not updated/ })).toBeNull();
    // A paste onto closed photographs whose XMP could not be written.
    pendingXmp = 2;
    act(() => {
      window.dispatchEvent(
        new CustomEvent(PHOTO_WRITES_SETTLED, {
          detail: { id: 1, kind: 'paste', paths: ['/a', '/b'], failed: ['/a', '/b'] }
        })
      );
    });
    expect(await screen.findByRole('button', { name: '2 XMP not updated' })).toBeTruthy();
  });

  it('surfaces a failed create without navigating or dismissing the entered name', async () => {
    const user = userEvent.setup();
    const navigate = vi.fn(async () => {});
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === 'library_flush') return [];
      if (command === 'save_settings') return true;
      throw new Error('A library already exists here');
    });
    render(<SessionWorkspace onNavigate={navigate} />);
    await user.click(screen.getByRole('button', { name: 'Create a session' }));
    await user.type(screen.getByLabelText('Session name'), 'Acme');
    await user.click(screen.getByRole('button', { name: 'Location' }));
    await user.click(screen.getByRole('button', { name: 'Create session' }));
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('already exists'));
    expect(navigate).not.toHaveBeenCalled();
    expect((screen.getByLabelText('Session name') as HTMLInputElement).value).toBe('Acme');
  });
  it('does not treat letters in the session name as culling commands', async () => {
    const user = userEvent.setup();
    render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
    await user.click(screen.getByRole('button', { name: 'Create a session' }));
    await user.type(screen.getByLabelText('Session name'), 'Pixel portraits');
    expect((screen.getByLabelText('Session name') as HTMLInputElement).value).toBe('Pixel portraits');
    expect(invoke).not.toHaveBeenCalledWith('session_set_flag', expect.anything());
  });
});

it('owns P in a managed session instead of also invoking the legacy preset shortcut', async () => {
  const user = userEvent.setup();
  const navigate = vi.fn(async () => {});
  render(<SessionWorkspace onNavigate={navigate} />);
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(navigate).toHaveBeenCalled());
  useLibraryStore.setState({
    multiSelectedPaths: ['/jobs/Acme/Capture/test.jpg']
  });
  const legacyShortcut = vi.fn();
  window.addEventListener('keydown', legacyShortcut);
  await user.keyboard('p');
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith('session_set_flag', {
      directory: '/jobs/Acme',
      paths: ['/jobs/Acme/Capture/test.jpg'],
      flag: 1
    })
  );
  expect(legacyShortcut).not.toHaveBeenCalled();
  window.removeEventListener('keydown', legacyShortcut);
});

it('rejects with X and keeps ⇧X', async () => {
  const user = userEvent.setup();
  const navigate = vi.fn(async () => {});
  render(<SessionWorkspace onNavigate={navigate} />);
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(navigate).toHaveBeenCalled());
  useLibraryStore.setState({
    multiSelectedPaths: ['/jobs/Acme/Capture/test.jpg']
  });
  const later = vi.fn();
  window.addEventListener('keydown', later);
  await user.keyboard('x');
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('session_set_flag', expect.objectContaining({ flag: -1 })));
  vi.mocked(invoke).mockClear();
  await user.keyboard('{Shift>}X{/Shift}');
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith('session_set_flag', {
      directory: '/jobs/Acme',
      paths: ['/jobs/Acme/Capture/test.jpg'],
      flag: -1
    })
  );
  window.removeEventListener('keydown', later);
});

it('contains modal shortcuts and closes with Escape without invoking editor commands', async () => {
  const user = userEvent.setup();
  render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  expect(document.activeElement).toBe(screen.getByLabelText('Session name'));
  const editorKey = vi.fn();
  window.addEventListener('keydown', editorKey);
  await user.keyboard('{Escape}');
  expect(document.querySelector('dialog[open]')).toBeNull();
  expect(editorKey).not.toHaveBeenCalled();
  window.removeEventListener('keydown', editorKey);
});

it('restores persisted flags and serializes rapid P/X/U writes without speculative state', async () => {
  const path = '/jobs/Acme/Capture/test.jpg';
  const originalMock = vi.mocked(invoke).getMockImplementation()!;
  const pending: Array<(value: unknown) => void> = [];
  vi.mocked(invoke).mockImplementation((command, args) => {
    if (command === 'session_flags') return Promise.resolve({ [path]: 1 });
    if (command === 'session_set_flag') return new Promise((resolve) => pending.push(resolve));
    return originalMock(command, args);
  });
  const user = await createSession();
  expect(useLibraryStore.getState().imageFlags[path]).toBe(1);
  act(() => useLibraryStore.setState({ multiSelectedPaths: [path] }));
  await user.keyboard('{Shift>}X{/Shift}pu');
  expect(pending).toHaveLength(1);
  expect(useLibraryStore.getState().imageFlags[path]).toBe(1);
  await act(async () => pending[0]([{ path, before: { kind: 'flag', value: 1 }, after: { kind: 'flag', value: -1 } }]));
  expect(useLibraryStore.getState().imageFlags[path]).toBe(-1);
  await waitFor(() => expect(pending).toHaveLength(2));
  await act(async () => pending[1]([{ path, before: { kind: 'flag', value: -1 }, after: { kind: 'flag', value: 1 } }]));
  await waitFor(() => expect(pending).toHaveLength(3));
  await act(async () => pending[2]([{ path, before: { kind: 'flag', value: 1 }, after: { kind: 'flag', value: 0 } }]));
  expect(useLibraryStore.getState().imageFlags[path]).toBe(0);
  expect(
    vi
      .mocked(invoke)
      .mock.calls.filter(([command]) => command === 'session_set_flag')
      .map(([, args]) => (args as { flag: number }).flag)
  ).toEqual([-1, 1, 0]);
});

it('preserves visible flags on failure and ignores acknowledgements from a previous session', async () => {
  const user = await createSession();
  const path = '/jobs/Acme/Capture/test.jpg';
  act(() => useLibraryStore.setState({ multiSelectedPaths: [path], imageFlags: { [path]: 1 } }));
  // The flag write fails; the question before it (the library's membership)
  // answers as usual.
  const original = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((command, args) =>
    command === 'session_set_flag' ? Promise.reject(new Error('Disk unavailable')) : original(command, args)
  );
  await user.keyboard('{Shift>}X{/Shift}');
  await waitFor(() => expect(toast.error).toHaveBeenCalledWith(expect.stringContaining('Disk unavailable')));
  expect(useLibraryStore.getState().imageFlags[path]).toBe(1);
  let finish!: (value: unknown) => void;
  vi.mocked(invoke).mockImplementation((command, args) =>
    command === 'session_set_flag'
      ? new Promise((resolve) => {
          finish = resolve;
        })
      : original(command, args)
  );
  await user.keyboard('{Shift>}X{/Shift}');
  await waitFor(() => expect(finish).toBeTypeOf('function'));
  act(() => useLibraryStore.setState({ sessionDirectory: '/jobs/Another', imageFlags: {} }));
  await act(async () => finish([{ path, before: { kind: 'flag', value: 1 }, after: { kind: 'flag', value: -1 } }]));
  expect(useLibraryStore.getState().imageFlags).toEqual({});
  vi.mocked(invoke).mockImplementation(original);
});

describe('restoring the last session', () => {
  it('says what it is opening when the volume takes long (macOS permission dialog)', async () => {
    vi.useFakeTimers();
    try {
      let finish: (value: SessionSummary) => void = () => {};
      vi.mocked(invoke).mockImplementation(async (command) =>
        command === 'session_last'
          ? new Promise<SessionSummary>((resolve) => (finish = resolve))
          : command === 'library_flush'
            ? []
            : '/Volumes/External/QA/startup-5000'
      );
      const navigate = vi.fn(async () => {});
      const restored = restoreLastSession(navigate, vi.fn());
      expect(useProcessStore.getState().startupLibraryReady).toBe(false);
      await act(async () => {
        vi.advanceTimersByTime(SLOW_RESTORE_MS + 10);
      });
      // A running task of the activity centre, not a toast.
      const restoring = () => useActivityStore.getState().entries.find((entry) => entry.id === 'session-restore');
      expect(restoring()).toMatchObject({ status: 'running' });
      expect(restoring()?.title).toContain('Opening startup-5000 (/Volumes/External/QA/startup-5000)');
      finish(summary);
      await act(async () => {
        await restored;
      });
      expect(restoring()).toBeUndefined();
      expect(navigate).toHaveBeenCalledWith(summary);
      expect(useProcessStore.getState().startupLibraryReady).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it('shows the full drive and recovery step when the last library cannot reopen', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    const detail = 'Read the library database journal mode: unable to open database file';
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_last') throw `The drive with this library is full: /jobs/Old\n${detail}`;
      return base(command, args);
    });
    const navigate = vi.fn(async () => {});
    await restoreLastSession(navigate, vi.fn());
    expect(navigate).not.toHaveBeenCalled();
    expect(notify.error).toHaveBeenCalledWith(
      'The drive with this library is full (/jobs/Old). Free some space, then open the library again.',
      { autoClose: false, detail, toastId: RESTORE_FAILED_NOTICE }
    );
  });

  it("opens another library and takes the launch's failure notice away (UT3 2026-11-01)", async () => {
    useSettingsStore.setState({ appSettings: { recentLibraries: ['/jobs/Old'] } as AppSettings });
    const beta = { ...summary, directory: '/jobs/Beta', manifest: { ...summary.manifest, name: 'Beta' } };
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) =>
      command === 'session_last'
        ? summary
        : command === 'session_open'
          ? beta
          : command === 'session_summary'
            ? (args as { directory: string }).directory === '/jobs/Beta'
              ? beta
              : summary
            : command === 'library_flush'
              ? []
              : base(command, args)
    );
    // The last library failed at launch.
    act(() => notify.error('Last library could not open: The drive is away', { toastId: RESTORE_FAILED_NOTICE }));
    // Whether the notice still shows (the mocked notify has no entries).
    vi.mocked(notify.isActive).mockReturnValue(true);
    render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
    act(() => {
      expect(runAppCommand('recent:/jobs/Old')).toBe(true);
    });
    await waitFor(() => expect(useLibraryStore.getState().sessionDirectory).toBe('/jobs/Beta'));
    // Opening another library made the launch's failure no longer so.
    await waitFor(() => expect(notify.dismiss).toHaveBeenCalledWith(RESTORE_FAILED_NOTICE));
  });

  it('reopens a library on the collection it was closed on, and on its folder when that is gone', async () => {
    const beta = { ...summary, directory: '/jobs/Beta', manifest: { ...summary.manifest, name: 'Beta' } };
    const base = vi.mocked(invoke).getMockImplementation()!;
    const albums = [{ id: 'abc', name: 'Best', parent: null, count: 2, kind: 'album' }];
    vi.mocked(invoke).mockImplementation(async (command, args) =>
      command === 'session_open' || command === 'session_summary'
        ? beta
        : command === 'session_albums'
          ? albums
          : command === 'session_album_paths'
            ? ['/jobs/Beta/Photos/a.nef', '/jobs/Beta/Photos/b.nef']
            : command === 'library_flush'
              ? []
              : base(command, args)
    );
    const last = (activeAlbumId: string) => ({
      currentFolderPath: 'Album: Best',
      expandedFolders: [],
      activeAlbumId,
      expandedAlbumGroups: [],
      sessionDirectory: '/jobs/Beta'
    });
    const onNavigate = vi.fn(async () => {});
    const onSelectAlbum = vi.fn();
    useSettingsStore.setState({
      appSettings: {
        lastRootPath: null,
        recentLibraries: ['/jobs/Beta'],
        lastFolderState: last('session-album:abc')
      } as AppSettings
    });
    render(<SessionWorkspace onNavigate={onNavigate} onSelectAlbum={onSelectAlbum} />);
    await act(async () => {
      expect(runAppCommand('recent:/jobs/Beta')).toBe(true);
    });
    expect(onSelectAlbum).toHaveBeenCalledWith(
      'session-album:abc',
      'Best',
      ['/jobs/Beta/Photos/a.nef', '/jobs/Beta/Photos/b.nef'],
      false
    );
    // The collection is gone: the library's own folder stays.
    onSelectAlbum.mockClear();
    onNavigate.mockClear();
    useSettingsStore.setState({
      appSettings: {
        lastRootPath: null,
        recentLibraries: ['/jobs/Beta'],
        lastFolderState: last('session-album:deleted')
      } as AppSettings
    });
    await act(async () => {
      expect(runAppCommand('recent:/jobs/Beta')).toBe(true);
    });
    expect(onNavigate).toHaveBeenCalledWith('/jobs/Beta/Capture', true);
    expect(onSelectAlbum).not.toHaveBeenCalled();
  });

  it('reopens a catalog on an added folder outside it (Windows paths), and on the library when the folder is gone', async () => {
    const beta = { ...summary, directory: 'C:\\Users\\a\\catalog 3', manifest: { ...summary.manifest, name: 'Beta' } };
    const base = vi.mocked(invoke).getMockImplementation()!;
    let folderThere = true;
    let others: { path: string; exists: boolean; photos: number }[] = [];
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_open' || command === 'session_summary') return beta;
      if (command === 'library_flush') return [];
      if (command === 'catalog_folders')
        return {
          catalog: true,
          volumes: [
            {
              folders: [{ path: '\\\\?\\C:\\Users\\a\\raws 9', exists: folderThere, photos: 9 }, ...others],
              roots: []
            }
          ]
        };
      if (command === 'get_folder_tree') {
        const path = (args as { path: string }).path;
        if (path.endsWith('raws 9') && !folderThere) throw new Error('gone');
        return { path, name: 'x', isDir: true, children: [] };
      }
      return base(command, args);
    });
    const onNavigate = vi.fn(async () => {});
    const set = () =>
      useSettingsStore.setState({
        appSettings: {
          lastRootPath: null,
          recentLibraries: [beta.directory],
          lastFolderState: {
            currentFolderPath: 'C:\\Users\\a\\raws 9',
            expandedFolders: [],
            activeAlbumId: null,
            expandedAlbumGroups: [],
            sessionDirectory: '\\\\?\\C:\\Users\\a\\catalog 3'
          }
        } as AppSettings
      });
    set();
    render(<SessionWorkspace onNavigate={onNavigate} />);
    const reopen = () =>
      act(async () => {
        expect(runAppCommand(`recent:${beta.directory}`)).toBe(true);
      });
    await reopen();
    expect(onNavigate).toHaveBeenCalledWith('C:\\Users\\a\\raws 9', true);
    // The folder is gone: the library's own folder.
    folderThere = false;
    onNavigate.mockClear();
    set();
    await reopen();
    expect(onNavigate).toHaveBeenCalledWith('C:\\Users\\a\\catalog 3\\Capture', true);
    expect(onNavigate).not.toHaveBeenCalledWith('C:\\Users\\a\\raws 9', true);
    // Another catalog folder is there: the library opens on it, not on an empty view.
    others = [{ path: 'D:\\Shots\\day 2', exists: true, photos: 4 }];
    onNavigate.mockClear();
    set();
    await reopen();
    expect(onNavigate).toHaveBeenCalledWith('D:\\Shots\\day 2', true);
  });

  it('opens Missing Photos, highlighted, when no catalog folder is on disk, and keeps the saved folder', async () => {
    const beta = { ...summary, directory: 'C:\\Users\\a\\catalog 3', manifest: { ...summary.manifest, name: 'Beta' } };
    const base = vi.mocked(invoke).getMockImplementation()!;
    let there = false;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_open' || command === 'session_summary') return beta;
      if (command === 'library_flush') return [];
      if (command === 'catalog_folders')
        return {
          catalog: true,
          volumes: [{ folders: [{ path: 'D:\\Shots\\raws 9', exists: there, photos: 9 }], roots: [] }]
        };
      if (command === 'get_folder_tree') {
        const path = (args as { path: string }).path;
        if (!there && path.endsWith('raws 9')) throw new Error('gone');
        return { path, name: 'x', isDir: true, children: [] };
      }
      if (command === 'session_offline') return [{ path: 'D:\\Shots\\raws 9\\a.nef' }];
      return base(command, args);
    });
    const info = vi.spyOn(console, 'info').mockImplementation(() => {});
    const onNavigate = vi.fn(async () => {});
    const onSelectAlbum = vi.fn();
    const saved = {
      currentFolderPath: 'D:\\Shots\\raws 9',
      expandedFolders: [],
      activeAlbumId: null,
      expandedAlbumGroups: [],
      sessionDirectory: beta.directory
    };
    useSettingsStore.setState({
      appSettings: { lastRootPath: null, recentLibraries: [beta.directory], lastFolderState: saved } as AppSettings
    });
    render(<SessionWorkspace onNavigate={onNavigate} onSelectAlbum={onSelectAlbum} />);
    // Let the open finish and re-enable Recent before opening the same library again.
    await act(async () => {
      expect(runAppCommand(`recent:${beta.directory}`)).toBe(true);
    });
    expect(onSelectAlbum).toHaveBeenCalled();
    expect(onSelectAlbum.mock.calls[0][0]).toBe('session-missing');
    expect(info.mock.calls.filter((c) => String(c[0]).includes('showing Missing Photos'))).toHaveLength(1);
    // Not the user's selection: the saved one is untouched and held back from saving.
    expect(useSettingsStore.getState().appSettings?.lastFolderState).toEqual(saved);
    expect(savedViewHeld(beta.directory, 'Album: Missing Photos', 'session-missing')).toBe(true);
    // The folder is back: it is restored, nothing falls back.
    there = true;
    onNavigate.mockClear();
    onSelectAlbum.mockClear();
    await act(async () => {
      expect(runAppCommand(`recent:${beta.directory}`)).toBe(true);
    });
    expect(onNavigate).toHaveBeenCalledWith('D:\\Shots\\raws 9', true);
    expect(onSelectAlbum).not.toHaveBeenCalled();
    info.mockRestore();
  });

  it('stays quiet when the session opens quickly', async () => {
    vi.useFakeTimers();
    try {
      vi.mocked(toast.info).mockClear();
      vi.mocked(invoke).mockImplementation(async (command) => (command === 'library_flush' ? [] : summary));
      await act(async () => {
        await restoreLastSession(
          vi.fn(async () => {}),
          vi.fn()
        );
        vi.advanceTimersByTime(SLOW_RESTORE_MS * 2);
      });
      expect(toast.info).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });
});
