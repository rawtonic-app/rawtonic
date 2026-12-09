// Shared setup of the SessionWorkspace test files (SessionWorkspace*.test.tsx), split so that
// vitest runs them in parallel. Each file keeps its own `vi.mock` calls: they are hoisted per file.
import { afterEach, beforeEach, expect, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { invoke } from '@tauri-apps/api/core';
import SessionWorkspace, { type SessionSummary } from './SessionWorkspace';
import { useEditorStore } from '../../store/useEditorStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useUIStore } from '../../store/useUIStore';
import { useLibraryStore } from '../../store/useLibraryStore';
import { forgetFlagAvailability } from '../../hooks/useFlagTargetsInLibrary';

export const summary: SessionSummary = {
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
export const backend = (command: string, created: SessionSummary): unknown =>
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

/** Registers the hooks every SessionWorkspace test file needs; call it once at the top of the file. */
export function setupSessionWorkspaceTest() {
  // The last test's tree too: a menu's hover timer firing after the test
  // environment is gone threw "window is not defined" (flaky check.sh runs).
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
  });
  beforeEach(() => {
    cleanup();
    useEditorStore.setState({ selectedImage: null });
    // The flag controls' answer to the open library lives for the module:
    // no test starts with the previous one's answer.
    forgetFlagAvailability();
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
}

export async function createSession() {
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
