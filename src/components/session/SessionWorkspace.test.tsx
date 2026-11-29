import { useProcessStore } from '../../store/useProcessStore';
import { useEditorStore } from '../../store/useEditorStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useActivityStore } from '../../store/useActivityStore';
import { appCommand, runAppCommand } from '../../utils/appCommands';
import type { AppSettings } from '../ui/AppProperties';
import '../../i18n';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor, cleanup, act, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import SessionWorkspace, {
  countHotFolderCapture,
  leavesTetheredLibrary,
  restoreLastSession,
  RESTORE_FAILED_NOTICE,
  SLOW_RESTORE_MS,
  type SessionSummary
} from './SessionWorkspace';
import { flattenPresets, parseKeywords } from './nextCapture';
import { useLibraryStore } from '../../store/useLibraryStore';
import { open } from '@tauri-apps/plugin-dialog';
import { invoke } from '@tauri-apps/api/core';
import { useGeometryOffers } from '../../utils/sourceGeometry';
import { notify, notify as toast } from '../../activity/notify';
import { useUIStore } from '../../store/useUIStore';
import { ContextMenuProvider } from '../../context/ContextMenuContext';
import { savedViewHeld } from '../../utils/restoreView';
import { PHOTO_WRITES_SETTLED } from '../../utils/photoWrites';
import { debouncedSave } from '../../hooks/useEditorActions';
import type { Adjustments } from '../../utils/adjustments';
import { IMPORTS_CHANGED } from '../../utils/folderSync';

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

const summary: SessionSummary = {
  directory: '/jobs/Acme',
  manifest: {
    name: 'Acme',
    mode: 'session',
    capture: 'Capture',
    output: 'Output'
  },
  assets: 0,
  picked: 0,
  rated: 0,
  xmp_pending: 0
};
/** The backend's answers: the session's, and what the app's own queues hear
 * (`library_flush` finds nothing to write; the album and preset writes and the
 * settings' save are written). */
const backend = (command: string, created: SessionSummary): unknown =>
  command === 'session_create' || command === 'session_summary'
    ? created
    : command === 'session_set_flag'
      ? []
      : command === 'session_flags'
        ? {}
        : command === 'library_flush'
          ? []
          : command === 'list_directory'
            ? { path: '/jobs/Acme', children: [] }
            : true;

// The last test's tree too: a menu's hover timer firing after the test
// environment is gone threw "window is not defined" (flaky check.sh runs).
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});
beforeEach(() => {
  cleanup();
  useEditorStore.setState({ selectedImage: null });
  vi.clearAllMocks();
  localStorage.clear();
  useSettingsStore.setState({ appSettings: null });
  useUIStore.setState({ studioToolLayout: 'tools-left' });
  useUIStore.setState({ activeView: 'library' });
  useLibraryStore.setState({
    rootPaths: [],
    imageList: [],
    multiSelectedPaths: [],
    imageFlags: {},
    sessionDirectory: null
  });
  HTMLDialogElement.prototype.showModal = function () {
    this.setAttribute('open', '');
  };
  HTMLDialogElement.prototype.close = function () {
    this.removeAttribute('open');
  };
  vi.mocked(invoke).mockImplementation(async (command) => backend(command, summary));
});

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

async function createSession() {
  const user = userEvent.setup();
  const navigate = vi.fn(async () => {});
  render(<SessionWorkspace onNavigate={navigate} />);
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(navigate).toHaveBeenCalled());
  return user;
}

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
  vi.mocked(invoke).mockRejectedValueOnce(new Error('Disk unavailable'));
  await user.keyboard('{Shift>}X{/Shift}');
  await waitFor(() => expect(toast.error).toHaveBeenCalledWith(expect.stringContaining('Disk unavailable')));
  expect(useLibraryStore.getState().imageFlags[path]).toBe(1);
  let finish!: (value: unknown) => void;
  vi.mocked(invoke).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      })
  );
  await user.keyboard('{Shift>}X{/Shift}');
  act(() => useLibraryStore.setState({ sessionDirectory: '/jobs/Another', imageFlags: {} }));
  await act(async () => finish([{ path, before: { kind: 'flag', value: 1 }, after: { kind: 'flag', value: -1 } }]));
  expect(useLibraryStore.getState().imageFlags).toEqual({});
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

it('flattens preset folders for the next-capture choice', () => {
  expect(
    flattenPresets([
      { preset: { id: 'a', name: 'Studio', adjustments: { contrast: 10 } } },
      { folder: { name: 'Film', children: [{ id: 'b', name: 'Warm', adjustments: {} }] } }
    ]).map((p) => p.name)
  ).toEqual(['Studio', 'Film / Warm']);
});

it('starts a hot folder for the session with a preset as next capture adjustments', async () => {
  const user = userEvent.setup();
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'load_presets'
      ? [{ preset: { id: 'p1', name: 'Studio', adjustments: { contrast: 12 } } }]
      : command === 'hot_folder_start'
        ? { folder: '/tether', session: '/jobs/Acme', imported: 0, nextCapture: { mode: 'preset' } }
        : base(command, args)
  );
  render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(screen.getByRole('button', { name: /Hot folder/ })).toHaveProperty('disabled', false));
  await user.click(screen.getByRole('button', { name: /Hot folder/ }));
  await user.type(screen.getByLabelText('Watched folder'), '/tether');
  await waitFor(() => expect(screen.getByRole('option', { name: 'Preset: Studio' })).toBeTruthy());
  await user.selectOptions(screen.getByLabelText('Next capture adjustments'), 'preset:p1');
  await user.click(screen.getByLabelText('Include subfolders'));
  await user.selectOptions(screen.getByLabelText('Next capture rating'), '3');
  await user.type(screen.getByLabelText('Next capture keywords'), 'studio, Acme, studio');
  await user.click(screen.getByRole('button', { name: 'Start watching' }));
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith('hot_folder_start', {
      directory: '/jobs/Acme',
      folder: '/tether',
      template: '{orig}',
      nextCapture: { mode: 'preset', name: 'Studio', adjustments: { contrast: 12 } },
      metadata: { rating: 3, keywords: ['studio', 'Acme'], import: null },
      includeSubfolders: true
    })
  );
  expect(screen.getByRole('button', { name: /Hot folder · 0/ })).toBeTruthy();
});

it('starts a hot folder with a saved import metadata preset', async () => {
  const user = userEvent.setup();
  const preset = {
    id: 'm1',
    name: 'Rights',
    creator: 'Ada Photo',
    copyright: '© {year} Ada',
    description: '',
    iptc: { usageTerms: 'Editorial' },
    keywords: ['wedding'],
    includeCreatorContact: false,
    overwrite: []
  };
  useSettingsStore.setState({ appSettings: { importMetadataPresets: [preset] } as unknown as AppSettings });
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'hot_folder_start'
      ? { folder: '/tether', session: '/jobs/Acme', imported: 0, nextCapture: { mode: 'defaults' } }
      : base(command, args)
  );
  render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(screen.getByRole('button', { name: /Hot folder/ })).toHaveProperty('disabled', false));
  await user.click(screen.getByRole('button', { name: /Hot folder/ }));
  await user.type(screen.getByLabelText('Watched folder'), '/tether');
  await user.selectOptions(screen.getByLabelText('Metadata preset'), 'm1');
  await user.click(screen.getByRole('button', { name: 'Start watching' }));
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith(
      'hot_folder_start',
      expect.objectContaining({ metadata: { rating: 0, keywords: [], import: preset } })
    )
  );
});

it('starts watching with the new metadata preset ID after its save finishes', async () => {
  const user = userEvent.setup();
  useSettingsStore.setState({ appSettings: { importMetadataPresets: [] } as unknown as AppSettings });
  const base = vi.mocked(invoke).getMockImplementation()!;
  let finishSave!: () => void;
  const pending = new Promise<void>((resolve) => {
    finishSave = resolve;
  });
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command === 'save_settings') return pending;
    if (command === 'hot_folder_start')
      return { folder: '/tether', session: '/jobs/Acme', imported: 0, nextCapture: { mode: 'defaults' } };
    return base(command, args);
  });
  render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(screen.getByRole('button', { name: /Hot folder/ })).toHaveProperty('disabled', false));
  await user.click(screen.getByRole('button', { name: /Hot folder/ }));
  await user.type(screen.getByLabelText('Watched folder'), '/tether');
  const presetPicker = screen.getByLabelText('Metadata preset');
  await user.selectOptions(presetPicker, 'new');
  const metadata = within(presetPicker.closest('section')!);
  await user.type(metadata.getByLabelText('Preset name'), 'Rights');
  await user.type(metadata.getByLabelText('Creator'), 'Ada Photo');
  await user.click(metadata.getByRole('button', { name: 'Save preset' }));
  try {
    await user.selectOptions(screen.getByLabelText('Next capture rating'), '3');
    const start = screen.getByRole('button', { name: 'Start watching' });
    await user.click(start);
    expect(vi.mocked(invoke).mock.calls.some(([command]) => command === 'hot_folder_start')).toBe(false);
    expect(start).toHaveProperty('disabled', true);
  } finally {
    await act(async () => finishSave());
  }
  const [saved] = useSettingsStore.getState().appSettings!.importMetadataPresets!;
  expect(saved.id).toEqual(expect.any(String));
  expect(saved.id).not.toBe('');
  await user.click(screen.getByRole('button', { name: 'Start watching' }));
  expect(invoke).toHaveBeenCalledWith(
    'hot_folder_start',
    expect.objectContaining({ metadata: { rating: 3, keywords: [], import: saved } })
  );
});

it('resumes the hot folder a library keeps when it opens, and shows a missing folder', async () => {
  const user = userEvent.setup();
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'hot_folder_resume'
      ? {
          folder: '/Volumes/Tether/Hot',
          session: '/jobs/Acme',
          imported: 0,
          nextCapture: { mode: 'defaults' },
          metadata: {
            rating: 2,
            keywords: ['studio'],
            import: {
              id: 'm1',
              name: 'Rights',
              creator: 'Ada',
              copyright: '',
              description: '',
              iptc: {},
              keywords: [],
              includeCreatorContact: false,
              overwrite: []
            }
          },
          includeSubfolders: true,
          missing: true
        }
      : command === 'hot_folder_stop'
        ? null
        : base(command, args)
  );
  render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('hot_folder_resume', { directory: '/jobs/Acme' }));
  const button = await screen.findByRole('button', { name: /folder missing/ });
  expect(toast.info).toHaveBeenCalledWith(expect.stringContaining('Hot not found'));
  // The dialog shows what is watched; Stop forgets it for this library.
  await user.click(button);
  expect((screen.getByLabelText('Watched folder') as HTMLInputElement).value).toBe('/Volumes/Tether/Hot');
  expect((screen.getByLabelText('Include subfolders') as HTMLInputElement).checked).toBe(true);
  expect((screen.getByLabelText('Next capture keywords') as HTMLInputElement).value).toBe('studio');
  // The metadata preset it was started with is shown again, not lost.
  expect((screen.getByLabelText('Creator') as HTMLInputElement).value).toBe('Ada');
  await user.click(screen.getByRole('button', { name: 'Stop watching' }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('hot_folder_stop', { directory: '/jobs/Acme' }));
  expect(screen.getByRole('button', { name: 'Hot folder' })).toBeTruthy();
  expect(vi.mocked(invoke).mock.calls.filter(([c]) => c === 'hot_folder_resume')).toHaveLength(1);
});

it("goes on counting a resumed hot folder's captures from the count the library keeps", async () => {
  const resumed = {
    folder: '/Volumes/Tether/Hot',
    session: '/jobs/Acme',
    imported: 12,
    nextCapture: { mode: 'defaults' as const }
  };
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'hot_folder_resume' ? resumed : base(command, args)
  );
  const user = userEvent.setup();
  render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  // After a restart the button shows the captures from before it, not 0.
  expect(await screen.findByText('Hot folder · 12')).toBeTruthy();

  const file = { source: '/Volumes/Tether/Hot/A.ARW', skipped: false, error: null };
  expect(countHotFolderCapture(resumed, file)?.imported).toBe(13);
  // A verified duplicate or a failure is not a capture.
  expect(countHotFolderCapture(resumed, { ...file, skipped: true })?.imported).toBe(12);
  expect(countHotFolderCapture(resumed, { ...file, error: 'disk full' })?.imported).toBe(12);
  expect(countHotFolderCapture(null, file)).toBeNull();
});

it('reads next-capture keywords from a comma-separated list', () => {
  expect(parseKeywords(' studio, Acme;; studio ,')).toEqual(['studio', 'Acme']);
});

it('previews and imports a Lightroom catalog into the open catalog', async () => {
  const warnings = Array.from({ length: 1000 }, (_, index) => `Photo ${index}: FillLight could not be converted`);
  const user = userEvent.setup();
  const catalog = { ...summary, manifest: { ...summary.manifest, mode: 'catalog' } };
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'session_create' || command === 'session_summary'
      ? catalog
      : command === 'library_import_preview'
        ? {
            name: 'Lightroom Catalog',
            sourceFingerprint: 'opaque-fingerprint',
            kind: 'lightroom',
            photos: 12,
            copies: 1,
            edited: 5,
            albums: 2,
            keywords: 0,
            roots: [{ folder: '/Volumes/Old/2026', photos: 12, found: 0 }],
            notRead: { smartAlbums: 3, localAdjustments: 0, unlocated: 0, keywordSynonyms: 0 }
          }
        : command === 'library_import'
          ? {
              imported: 12,
              withSettings: 5,
              missing: 0,
              copiesSkipped: 1,
              albums: 2,
              smartAlbumsSkipped: ['Camera: no counterpart for “camera” (words)'],
              smartAlbumsByFacts: ['Tamron: filled as the files’ capture data is read'],
              errors: [],
              warnings
            }
          : base(command, args)
  );
  render(
    <ContextMenuProvider>
      <SessionWorkspace onNavigate={vi.fn(async () => {})} />
    </ContextMenuProvider>
  );
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(screen.getByTitle('/jobs/Acme')).toBeTruthy());
  await user.click(screen.getByTitle('/jobs/Acme'));
  await user.click(await screen.findByRole('menuitem', { name: /Import from Lightroom/ }));
  await user.type(screen.getByLabelText('Library to import'), '/LR/Catalog.lrcat');
  await user.click(screen.getByRole('button', { name: 'Check' }));
  expect(await screen.findByText(/12 photos, 5 with edits, 2 albums/)).toBeTruthy();
  await user.type(screen.getByLabelText('New location of /Volumes/Old/2026'), '/Volumes/New/2026');
  // The committed import is announced, so the folder tree and Previous
  // Import list what it added without a restart.
  const announced: string[] = [];
  const listeners = [IMPORTS_CHANGED].map((name) => {
    const listener = () => announced.push(name);
    window.addEventListener(name, listener);
    return [name, listener] as const;
  });
  await user.click(screen.getByRole('button', { name: /Import into Acme/ }));
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith('library_import', {
      source: '/LR/Catalog.lrcat',
      directory: '/jobs/Acme',
      sourceFingerprint: 'opaque-fingerprint',
      relinks: [{ from: '/Volumes/Old/2026', to: '/Volumes/New/2026' }]
    })
  );
  expect(toast.warning).toHaveBeenCalledWith('Imported edits with settings that could not be converted: 1000.', {
    detail: warnings.join('\n'),
    autoClose: false
  });
  expect(toast.warning).toHaveBeenCalledWith('Smart collections left out because a rule has no counterpart: 1.', {
    detail: 'Camera: no counterpart for “camera” (words)',
    autoClose: false
  });
  expect(toast.warning).toHaveBeenCalledWith(
    expect.stringContaining('Smart albums by camera, lens, ISO or capture date fill as the files'),
    { detail: 'Tamron: filled as the files’ capture data is read', autoClose: false }
  );
  expect(toast.success).toHaveBeenCalledWith(
    expect.stringContaining('12 photos imported (5 with edits, 2 albums)'),
    expect.anything()
  );
  await waitFor(() => expect(announced).toEqual(expect.arrayContaining([IMPORTS_CHANGED])));
  // The disk trees are read again too (a folder made since the last read).
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('get_pinned_folder_trees', expect.anything()));
  for (const [name, listener] of listeners) window.removeEventListener(name, listener);
});

it('requires another check when the catalog changed before import', async () => {
  const user = userEvent.setup();
  const catalog = { ...summary, manifest: { ...summary.manifest, mode: 'catalog' } };
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'session_create' || command === 'session_summary'
      ? catalog
      : command === 'library_import_preview'
        ? {
            name: 'Lightroom Catalog',
            sourceFingerprint: 'opaque-fingerprint',
            kind: 'lightroom',
            photos: 12,
            copies: 1,
            edited: 5,
            albums: 2,
            keywords: 0,
            roots: [{ folder: '/Volumes/Old/2026', photos: 12, found: 0 }],
            notRead: { smartAlbums: 3, localAdjustments: 0, unlocated: 0, keywordSynonyms: 0 }
          }
        : command === 'library_import'
          ? Promise.reject('catalog_changed_since_check')
          : base(command, args)
  );
  render(
    <ContextMenuProvider>
      <SessionWorkspace onNavigate={vi.fn(async () => {})} />
    </ContextMenuProvider>
  );
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(screen.getByTitle('/jobs/Acme')).toBeTruthy());
  await user.click(screen.getByTitle('/jobs/Acme'));
  await user.click(await screen.findByRole('menuitem', { name: /Import from Lightroom/ }));
  await user.type(screen.getByLabelText('Library to import'), '/LR/Catalog.lrcat');
  await user.click(screen.getByRole('button', { name: 'Check' }));
  expect(await screen.findByText(/12 photos, 5 with edits, 2 albums/)).toBeTruthy();
  await user.type(screen.getByLabelText('New location of /Volumes/Old/2026'), '/Volumes/New/2026');
  const check = screen.getByRole<HTMLButtonElement>('button', { name: 'Check' });
  const importButton = screen.getByRole<HTMLButtonElement>('button', { name: /Import into Acme/ });
  await user.click(importButton);
  await screen.findByText('The catalog changed since it was checked. Check it again.');
  expect(check.disabled).toBe(false);
  expect(importButton.disabled).toBe(true);
  await user.click(check);
  await waitFor(() => expect(importButton.disabled).toBe(false));
});

// KWL1: Lightroom keyword attributes with no counterpart here are named in
// the import check, never dropped silently.
it('names the Lightroom keywords whose export, person or name attributes do not come over', async () => {
  const user = userEvent.setup();
  localStorage.clear();
  const catalog = { ...summary, manifest: { ...summary.manifest, mode: 'catalog' } };
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'session_create' || command === 'session_summary'
      ? catalog
      : command === 'library_import_preview'
        ? {
            sourceFingerprint: 'opaque-fingerprint',
            name: 'KWL1',
            kind: 'lightroom',
            photos: 2,
            copies: 0,
            edited: 0,
            albums: 0,
            keywords: 19,
            roots: [],
            notRead: {
              smartAlbums: 0,
              localAdjustments: 0,
              unlocated: 0,
              keywordSynonyms: 3,
              keywordsNotExported: ['Clients', 'private_term', ...Array.from({ length: 10 }, (_, i) => `k${i + 1}`)],
              keywordsExportedWithoutParents: ['Clients|Acme'],
              personKeywords: ['Jane Doe'],
              keywordsWithLevelSeparator: [['pipe|term']]
            }
          }
        : base(command, args)
  );
  render(
    <ContextMenuProvider>
      <SessionWorkspace onNavigate={vi.fn(async () => {})} />
    </ContextMenuProvider>
  );
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(screen.getByTitle('/jobs/Acme')).toBeTruthy());
  await user.click(screen.getByTitle('/jobs/Acme'));
  await user.click(await screen.findByRole('menuitem', { name: /Import from Lightroom/ }));
  await user.type(screen.getByLabelText('Library to import'), '/LR/KWL1.lrcat');
  await user.click(screen.getByRole('button', { name: 'Check' }));
  expect(await screen.findByText(/19 keywords in the keyword list, 3 keyword synonyms \(not imported\)/)).toBeTruthy();
  // Twelve names: ten in the line, all of them behind a native disclosure
  // (a focusable summary that browsers open with Enter or Space; jsdom only
  // implements the click).
  const line = screen.getByText(
    'Keywords Lightroom leaves out of exports (Rawtonic exports them): Clients, private_term, k1, k2, k3, k4, k5, k6, k7, k8, …'
  );
  expect(line.tagName).toBe('SUMMARY');
  const details = line.closest('details')!;
  expect(details.open).toBe(false);
  await user.click(line);
  expect(details.open).toBe(true);
  expect(details.textContent).toContain('k8, k9, k10');
  expect(
    screen.getByText('Keywords Lightroom exports without their parents (Rawtonic exports every level): Clients > Acme')
  ).toBeTruthy();
  expect(screen.getByText('Person keywords (imported as keywords; Rawtonic has no people): Jane Doe')).toBeTruthy();
  // The literal name as Lightroom holds it, apart from a real `pipe > term`.
  expect(screen.getByText('Keyword names holding | (imported as levels): "pipe|term" → pipe > term')).toBeTruthy();
});

// KWL1 review: a check answered after the source changed is dropped, so
// Import never submits a library whose keyword notes were not shown.
it('drops an import check answered after the library to import changed', async () => {
  const user = userEvent.setup();
  localStorage.clear();
  const catalog = { ...summary, manifest: { ...summary.manifest, mode: 'catalog' } };
  let answer: (value: unknown) => void = () => {};
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'session_create' || command === 'session_summary'
      ? catalog
      : command === 'library_import_preview'
        ? new Promise((resolve) => (answer = resolve))
        : base(command, args)
  );
  render(
    <ContextMenuProvider>
      <SessionWorkspace onNavigate={vi.fn(async () => {})} />
    </ContextMenuProvider>
  );
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(screen.getByTitle('/jobs/Acme')).toBeTruthy());
  await user.click(screen.getByTitle('/jobs/Acme'));
  await user.click(await screen.findByRole('menuitem', { name: /Import from Lightroom/ }));
  await user.type(screen.getByLabelText('Library to import'), '/LR/First.lrcat');
  await user.click(screen.getByRole('button', { name: 'Check' }));
  await user.type(screen.getByLabelText('Library to import'), '-other');
  answer({
    sourceFingerprint: 'first-fingerprint',
    name: 'First',
    kind: 'lightroom',
    photos: 1,
    copies: 0,
    edited: 0,
    albums: 0,
    keywords: 0,
    roots: [],
    notRead: { smartAlbums: 0, localAdjustments: 0, unlocated: 0, keywordSynonyms: 0 }
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(screen.queryByText(/First/)).toBeNull();
  expect((screen.getByRole('button', { name: /Import into Acme/ }) as HTMLButtonElement).disabled).toBe(true);
  // A recheck of the same library turns Import off until it answers, and a
  // failed one leaves no preview behind.
  await user.click(screen.getByRole('button', { name: 'Check' }));
  answer({
    sourceFingerprint: 'second-fingerprint',
    name: 'Second',
    kind: 'lightroom',
    photos: 1,
    copies: 0,
    edited: 0,
    albums: 0,
    keywords: 0,
    roots: [],
    notRead: { smartAlbums: 0, localAdjustments: 0, unlocated: 0, keywordSynonyms: 0 }
  });
  await screen.findByText(/Second/);
  const importButton = () => screen.getByRole('button', { name: /Import into Acme/ }) as HTMLButtonElement;
  expect(importButton().disabled).toBe(false);
  let fail: (error: Error) => void = () => {};
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'library_import_preview' ? new Promise((_, reject) => (fail = reject)) : base(command, args)
  );
  await user.click(screen.getByRole('button', { name: 'Check' }));
  // Off while the check runs…
  expect(screen.queryByText(/Second/)).toBeNull();
  expect(importButton().disabled).toBe(true);
  fail(new Error('locked'));
  // …and after it fails.
  await screen.findByText(/locked/);
  expect(importButton().disabled).toBe(true);
});

it('offers "Apply Capture One straightening and crop" for photos an earlier import did not read, never by itself', async () => {
  const user = userEvent.setup();
  localStorage.clear();
  useGeometryOffers.setState({ offers: [] });
  const catalog = { ...summary, manifest: { ...summary.manifest, mode: 'catalog' } };
  const offers = [
    { path: '/photos/A.NEF', rotation: 5, orientationSteps: 0 },
    { path: '/photos/B.NEF', rotation: -2.5, orientationSteps: 1 }
  ];
  const warnings = offers.map(
    ({ path }) => `${path}: kept as imported earlier; Capture One shows it straightened by 5°`
  );
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'session_create' || command === 'session_summary'
      ? catalog
      : command === 'library_import_preview'
        ? {
            sourceFingerprint: 'opaque-fingerprint',
            name: 'Session',
            kind: 'captureOne',
            photos: 2,
            copies: 0,
            edited: 2,
            albums: 0,
            keywords: 10,
            roots: [],
            notRead: { smartAlbums: 0, localAdjustments: 0, unlocated: 0, keywordSynonyms: 1 }
          }
        : command === 'library_import'
          ? {
              imported: 2,
              withSettings: 2,
              missing: 0,
              copiesSkipped: 0,
              albums: 0,
              errors: [],
              warnings,
              geometryOffers: offers
            }
          : command === 'library_apply_source_geometry'
            ? {
                recipeChanges: [],
                unchanged: (args as { offers: { path: string }[] }).offers.map((o) => o.path),
                errors: []
              }
            : base(command, args)
  );
  render(
    <ContextMenuProvider>
      <SessionWorkspace onNavigate={vi.fn(async () => {})} />
    </ContextMenuProvider>
  );
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(screen.getByTitle('/jobs/Acme')).toBeTruthy());
  await user.click(screen.getByTitle('/jobs/Acme'));
  await user.click(await screen.findByRole('menuitem', { name: /Import from Lightroom/ }));
  await user.type(screen.getByLabelText('Library to import'), '/C1/Trip.cosessiondb');
  await user.click(screen.getByRole('button', { name: 'Check' }));
  // The keyword library is announced, unused terms included; synonyms are not imported.
  expect(await screen.findByText(/10 keywords in the keyword list, 1 keyword synonym \(not imported\)/)).toBeTruthy();
  await user.click(await screen.findByRole('button', { name: /Import into Acme/ }));
  await waitFor(() => expect(toast.warning).toHaveBeenCalled());
  // Nothing was applied by the import itself.
  expect(invoke).not.toHaveBeenCalledWith('library_apply_source_geometry', expect.anything());
  const options = vi.mocked(toast.warning).mock.calls.at(-1)![1] as {
    actions: { label: string; run(): unknown }[];
  };
  expect(options.actions.map((a) => a.label)).toEqual([
    'Apply Capture One straightening and crop to A.NEF',
    'Apply Capture One straightening and crop to B.NEF',
    'Apply Capture One straightening and replace crops using each frame’s aspect ratio (Photos: 2)'
  ]);
  expect(useGeometryOffers.getState().offers[0].photos).toEqual(offers);
  // Another library is open: the offers wait, nothing is written there.
  useLibraryStore.setState({ sessionDirectory: '/jobs/Other' });
  await options.actions[0].run();
  expect(invoke).not.toHaveBeenCalledWith('library_apply_source_geometry', expect.anything());
  expect(useGeometryOffers.getState().offers[0].photos).toEqual(offers);
  useLibraryStore.setState({ sessionDirectory: '/jobs/Acme' });
  // One photo, then the rest ("for all listed photos").
  await options.actions[0].run();
  expect(invoke).toHaveBeenCalledWith('library_apply_source_geometry', {
    source: '/C1/Trip.cosessiondb',
    directory: '/jobs/Acme',
    relinks: [],
    offers: [offers[0]]
  });
  expect(useGeometryOffers.getState().offers[0].photos).toEqual([offers[1]]);
  await options.actions[2].run();
  expect(invoke).toHaveBeenCalledWith(
    'library_apply_source_geometry',
    expect.objectContaining({ offers: [offers[1]] })
  );
  expect(useGeometryOffers.getState().offers).toEqual([]);
});

it('starts from Lightroom or Capture One on the welcome screen: a catalog first, then the import', async () => {
  const user = userEvent.setup();
  const catalog = { ...summary, manifest: { ...summary.manifest, mode: 'catalog' } };
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'session_create' || command === 'session_summary' ? catalog : base(command, args)
  );
  render(
    <ContextMenuProvider>
      <SessionWorkspace onNavigate={vi.fn(async () => {})} />
    </ContextMenuProvider>
  );
  await user.click(screen.getByRole('button', { name: 'Import from Lightroom or Capture One…' }));
  // The import needs a catalog: no session/catalog choice to get wrong.
  expect(within(screen.getByRole('dialog')).queryByRole('radio')).toBeNull();
  await user.type(screen.getByLabelText('Catalog name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create catalog' }));
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith('session_create', {
      directory: '/jobs/Acme.catalog',
      name: 'Acme',
      catalog: true
    })
  );
  expect(await screen.findByLabelText('Library to import')).toBeTruthy();
});

it('creates a catalog with the name its field shows when none is typed (CAT-NAME)', async () => {
  const user = userEvent.setup();
  const catalog = { ...summary, manifest: { ...summary.manifest, mode: 'catalog' } };
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'session_create' || command === 'session_summary' ? catalog : base(command, args)
  );
  render(
    <ContextMenuProvider>
      <SessionWorkspace onNavigate={vi.fn(async () => {})} />
    </ContextMenuProvider>
  );
  await user.click(screen.getByRole('button', { name: 'Import from Lightroom or Capture One…' }));
  expect((screen.getByLabelText('Catalog name') as HTMLInputElement).placeholder).toBe('Photo library');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  const create = screen.getByRole('button', { name: 'Create catalog' });
  expect((create as HTMLButtonElement).disabled).toBe(false);
  await user.click(create);
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith('session_create', {
      directory: '/jobs/Photo library.catalog',
      name: 'Photo library',
      catalog: true
    })
  );
});

it('keeps a tethered camera while the library is still restoring and disconnects it in another library', () => {
  // tether_status answered before session_last: no library known yet.
  expect(leavesTetheredLibrary('/jobs/Acme', null)).toBe(false);
  expect(leavesTetheredLibrary('/jobs/Acme/', '/jobs/Acme')).toBe(false);
  expect(leavesTetheredLibrary('/jobs/Acme', '/jobs/Other')).toBe(true);
  expect(leavesTetheredLibrary(null, '/jobs/Other')).toBe(false);
});

it('suspends a hot folder resumed for a library that was left meanwhile', async () => {
  const user = userEvent.setup();
  const base = vi.mocked(invoke).getMockImplementation()!;
  let answer: (status: unknown) => void = () => {};
  const beta = { ...summary, directory: '/jobs/Beta', manifest: { ...summary.manifest, name: 'Beta' } };
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    const directory = (args as { directory?: string } | undefined)?.directory;
    if (command === 'hot_folder_resume')
      return directory === '/jobs/Acme' ? new Promise((resolve) => (answer = resolve)) : null;
    if (command === 'session_open') return beta;
    if (command === 'session_summary') return directory === '/jobs/Beta' ? beta : summary;
    return base(command, args);
  });
  render(
    <ContextMenuProvider>
      <SessionWorkspace onNavigate={vi.fn(async () => {})} />
    </ContextMenuProvider>
  );
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('hot_folder_resume', { directory: '/jobs/Acme' }));
  // Another library opens before Acme's hot folder has resumed.
  await user.click(screen.getByTitle('/jobs/Acme'));
  await user.click(await screen.findByRole('menuitem', { name: /^Open/ }));
  await waitFor(() => expect(screen.getByTitle('/jobs/Beta')).toBeTruthy());
  await act(async () =>
    answer({ folder: '/Volumes/Tether/Hot', session: '/jobs/Acme', imported: 0, nextCapture: { mode: 'defaults' } })
  );
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('hot_folder_suspend', { directory: '/jobs/Acme' }));
  expect(screen.queryByRole('button', { name: /Hot folder ·/ })).toBeNull();
});

it('lets form controls receive keys that the dialog does not handle', async () => {
  const user = userEvent.setup();
  render(<SessionWorkspace onNavigate={vi.fn()} />);
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  const field = screen.getByLabelText('Session name');
  const handler = vi.fn();
  field.addEventListener('keydown', handler);
  await user.keyboard('a{ArrowLeft}');
  expect(handler.mock.calls.map(([event]) => event.key)).toEqual(['a', 'ArrowLeft']);
  await user.keyboard('{Escape}');
  expect(handler).toHaveBeenCalledTimes(2);
  expect(document.querySelector('dialog[open]')).toBeNull();
});

it('opens recent libraries through the normal workflow, records success and clears only the menu', async () => {
  useSettingsStore.setState({ appSettings: { recentLibraries: ['/jobs/Old'] } as AppSettings });
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'session_open' ? summary : base(command, args)
  );
  const navigate = vi.fn(async () => {});
  render(<SessionWorkspace onNavigate={navigate} />);
  act(() => {
    expect(runAppCommand('recent:/jobs/Old')).toBe(true);
  });
  await waitFor(() => expect(navigate).toHaveBeenCalledWith('/jobs/Acme/Capture', true));
  await waitFor(() =>
    expect(useSettingsStore.getState().appSettings?.recentLibraries).toEqual(['/jobs/Acme', '/jobs/Old'])
  );
  expect(invoke).toHaveBeenCalledWith('save_settings', {
    settings: expect.objectContaining({ recentLibraries: ['/jobs/Acme', '/jobs/Old'] })
  });
  act(() => {
    expect(runAppCommand('clear_recent')).toBe(true);
  });
  expect(useSettingsStore.getState().appSettings?.recentLibraries).toEqual([]);
  expect(appCommand('recent:/jobs/Old')).toBeUndefined();
  expect(useLibraryStore.getState().sessionDirectory).toBe('/jobs/Acme');
});

it('keeps offline recents after a failed open and never records the failed attempt', async () => {
  useSettingsStore.setState({ appSettings: { recentLibraries: ['/offline/Session'] } as AppSettings });
  // The library's open fails; the app's own queues still hear their answers.
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === 'library_flush') return [];
    if (command === 'save_settings') return true;
    throw new Error('Drive is disconnected');
  });
  const navigate = vi.fn(async () => {});
  render(<SessionWorkspace onNavigate={navigate} />);
  act(() => {
    runAppCommand('recent:/offline/Session');
  });
  await waitFor(() => expect(toast.error).toHaveBeenCalledWith('Error: Drive is disconnected'));
  expect(navigate).not.toHaveBeenCalled();
  expect(useSettingsStore.getState().appSettings?.recentLibraries).toEqual(['/offline/Session']);
});

it('hides welcome when a launch file opens without a library', () => {
  const view = render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
  expect(view.container.querySelector('.session-welcome')).toBeTruthy();
  act(() =>
    useEditorStore.setState({
      selectedImage: { path: '/photo.arw', width: 6000, height: 4000 } as NonNullable<
        ReturnType<typeof useEditorStore.getState>['selectedImage']
      >
    })
  );
  expect(view.container.querySelector('.session-welcome')).toBeNull();
});
it('counts the same photographs as the loaded grid', async () => {
  const user = userEvent.setup();
  const view = render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() => expect(view.container.querySelector('.session-count-total')).toBeTruthy());
  act(() =>
    useLibraryStore.setState({
      imageList: Array.from({ length: 8 }, (_, i) => ({ path: `/photo${i}.arw`, is_offline: i === 0 })) as ReturnType<
        typeof useLibraryStore.getState
      >['imageList']
    })
  );
  act(() => useLibraryStore.setState({ imageFlags: { '/photo0.arw': 1, '/other.arw': 1 } }));
  expect(view.container.querySelector('.session-count-total')?.textContent).toContain('8 photos');
  expect(view.container.querySelector('.session-count-total')?.textContent).toContain('1 picked');
  expect(screen.getByRole('img', { name: '1 offline' })).toBeTruthy();
  act(() =>
    useLibraryStore.setState({
      imageList: [...useLibraryStore.getState().imageList, { path: '/photo0.arw?vc=copy' }] as ReturnType<
        typeof useLibraryStore.getState
      >['imageList']
    })
  );
  expect(view.container.querySelector('.session-count-total')?.textContent).toContain('9 photos');
  // A virtual copy has its own flag: unflagged until it is picked.
  expect(view.container.querySelector('.session-count-total')?.textContent).toContain('1 picked');
  act(() => useLibraryStore.setState({ imageFlags: { '/photo0.arw': 1, '/photo0.arw?vc=copy': 1 } }));
  expect(view.container.querySelector('.session-count-total')?.textContent).toContain('2 picked');
});

it('offers to create or open a library for Add to library… without one, then adds the loose photo', async () => {
  // As in a browser: close() queues the dialog's close event.
  HTMLDialogElement.prototype.close = function () {
    if (!this.hasAttribute('open')) return;
    this.removeAttribute('open');
    setTimeout(() => this.dispatchEvent(new Event('close')), 0);
  };
  const user = userEvent.setup();
  render(
    <ContextMenuProvider>
      <SessionWorkspace onNavigate={vi.fn(async () => {})} />
    </ContextMenuProvider>
  );
  act(() => {
    window.dispatchEvent(new CustomEvent('rawtonic:import-external-photo', { detail: { paths: ['/loose/a.raf'] } }));
  });
  const dialog = await screen.findByRole('dialog');
  expect(within(dialog).getByRole('heading', { name: 'Create a session or catalog' })).toBeTruthy();
  expect(within(dialog).getByRole('note').textContent).toContain('the photo is added next');
  expect(within(dialog).getByRole('button', { name: 'Open a session or catalog' })).toBeTruthy();
  await user.type(screen.getByLabelText('Session name'), 'Acme');
  await user.click(screen.getByRole('button', { name: 'Location' }));
  await user.click(screen.getByRole('button', { name: 'Create session' }));
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith('session_ingest_scan', expect.objectContaining({ paths: ['/loose/a.raf'] }))
  );
  await act(async () => new Promise((resolve) => setTimeout(resolve, 20)));
  expect(screen.getByRole('heading', { name: 'Import Photos' })).toBeTruthy();
  expect(screen.getByRole('dialog', { hidden: true }).hasAttribute('open')).toBe(true);
});

it('adds the loose photo after opening an existing library from that dialog', async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === 'session_open' ? summary : base(command, args)
  );
  HTMLDialogElement.prototype.close = function () {
    if (!this.hasAttribute('open')) return;
    this.removeAttribute('open');
    setTimeout(() => this.dispatchEvent(new Event('close')), 0);
  };
  const user = userEvent.setup();
  render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
  act(() => {
    window.dispatchEvent(new CustomEvent('rawtonic:import-external-photo', { detail: { paths: ['/loose/a.raf'] } }));
  });
  await user.click(
    within(await screen.findByRole('dialog')).getByRole('button', { name: 'Open a session or catalog' })
  );
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith('session_ingest_scan', expect.objectContaining({ paths: ['/loose/a.raf'] }))
  );
  await act(async () => new Promise((resolve) => setTimeout(resolve, 20)));
  expect(screen.getByRole('heading', { name: 'Import Photos' })).toBeTruthy();
});

it('forgets a pending Add to library… when the library dialog is cancelled', async () => {
  const user = userEvent.setup();
  render(<SessionWorkspace onNavigate={vi.fn(async () => {})} />);
  act(() => {
    window.dispatchEvent(new CustomEvent('rawtonic:import-external-photo', { detail: { paths: ['/loose/a.raf'] } }));
  });
  await user.click(await screen.findByRole('button', { name: 'Close' }));
  await user.click(screen.getByRole('button', { name: 'Create a session' }));
  expect(screen.queryByRole('note')).toBeNull();
});
