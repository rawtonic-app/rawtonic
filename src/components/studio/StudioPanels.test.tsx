import '../../i18n';
import { invoke } from '@tauri-apps/api/core';
import { useLibraryStore } from '../../store/useLibraryStore';
import { registerAppCommands, runAppCommand } from '../../utils/appCommands';
import { useKeyboardShortcuts } from '../../hooks/useKeyboardShortcuts';
import { StudioKeywords } from './StudioMetadata';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, renderHook, screen } from '@testing-library/react';
import StudioWorkspace, { toolsMaxWidth } from './StudioWorkspace';
import { useEditorStore } from '../../store/useEditorStore';
import { useUIStore } from '../../store/useUIStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import type { AppSettings, ImageFile, SelectedImage } from '../ui/AppProperties';
import { readModuleLayout } from '../../utils/panelLayout';
import { PEEK_HOLD_MS, PEEK_LEAVE_MS } from './useEdgePeek';
import { ContextMenuProvider } from '../../context/ContextMenuContext';
import { useSessionBar } from '../session/sessionBar';
import { showCullingChanges } from '../../utils/appUndo';
import { CATALOG_CHANGED } from '../../utils/catalogEvents';
import { forgetFlagAvailability } from '../../hooks/useFlagTargetsInLibrary';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn().mockResolvedValue({ files: [] }),
  isTauri: () => false,
  convertFileSrc: (path: string) => path
}));
vi.mock('../panel/Editor', () => ({ default: () => null }));
vi.mock('./StudioDevelop', async (original) => ({
  default: () => null,
  ToolGroup: (await original<typeof import('./StudioDevelop')>()).ToolGroup
}));
vi.mock('./StudioNavigation', () => ({
  default: ({ develop }: { develop?: boolean }) => (
    <div className="studio-navigation" data-testid="navigation" data-develop={String(Boolean(develop))}>
      {!develop && <StudioKeywords />}
    </div>
  )
}));

beforeEach(() => {
  // The session bar is a module store: a test that opens a library must not
  // leave its flag writes behind for the next one.
  useSessionBar.setState({ mark: null });
  // The flag bar asks the open library whether it holds what the bar acts on
  // (session_has_assets); here that is the one photograph the fixture opens,
  // and every other command answers as before. The answer lives for the
  // module (the flag controls share it), so no test keeps the last one's.
  forgetFlagAvailability();
  held.clear();
  held.add('/qa/current.dng');
  vi.mocked(invoke).mockImplementation((command, args) =>
    Promise.resolve(
      command === 'session_has_assets'
        ? (args as { paths: string[] }).paths.every((path) => held.has(path))
        : { files: [] }
    )
  );
  HTMLDialogElement.prototype.close = vi.fn();
  HTMLDialogElement.prototype.showModal = vi.fn();
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      disconnect() {}
    }
  );
  useSettingsStore.setState({
    appSettings: { keybinds: {} } as unknown as AppSettings,
    osPlatform: 'macos'
  });
  useUIStore.setState((s) => ({
    activeView: 'editor',
    studioToolLayout: 'split-tools',
    uiVisibility: { ...s.uiVisibility, modules: undefined }
  }));
  useEditorStore.setState({
    selectedImage: {
      path: '/qa/current.dng',
      width: 6000,
      height: 4000,
      isRaw: true,
      isReady: true
    } as SelectedImage
  });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const noop = () => {};
/** The photographs the open library holds in these tests (`session_has_assets`). */
const held = new Set<string>();
const workspaceElement = (files: ImageFile[] = []) => (
  <StudioWorkspace
    files={files}
    flagCounts={{ all: files.length, picked: 0, rejected: 0, unflagged: files.length }}
    transformWrapperRef={{ current: null }}
    onSelect={noop}
    onFilmSelect={noop}
    onOpen={noop}
    onNavigate={noop}
    onBack={noop}
    onRate={noop}
    onContextMenu={noop}
    onEditorContextMenu={noop}
    onCopy={noop}
    onPaste={noop}
    onReset={noop}
    onZoom={noop}
    requestThumbnails={noop}
    settings={null}
    onSettings={noop}
  />
);
const workspace = (files: ImageFile[] = []) => render(workspaceElement(files), { wrapper: ContextMenuProvider });

it.each(['macos', 'windows', 'linux'] as const)('reveals and focuses Library keywords on %s', (platform) => {
  useSettingsStore.setState({ osPlatform: platform });
  useUIStore.setState({ activeView: 'library' });
  const paths = ['/qa/one.dng', '/qa/two.dng'];
  const files = paths.map((path) => ({ path }) as ImageFile);
  useLibraryStore.setState({ multiSelectedPaths: paths });
  renderHook(() =>
    useKeyboardShortcuts({
      sortedImageList: [],
      handleBackToLibrary: noop,
      handleDeleteSelected: noop,
      handleImageSelect: noop,
      handlePasteFiles: noop,
      handleZoomChange: noop
    })
  );
  workspace(files);
  const scroll = vi.fn();
  const originalScroll = HTMLElement.prototype.scrollIntoView;
  HTMLElement.prototype.scrollIntoView = scroll;
  try {
    act(() => useUIStore.getState().togglePanels('left'));
    expect(screen.queryByLabelText('Add keywords')).toBeNull();
    fireEvent.keyDown(window, { key: 'k', code: 'KeyK', metaKey: platform === 'macos', ctrlKey: platform !== 'macos' });
    const input = screen.getByPlaceholderText('Add to 2 photos');
    const group = input.closest('details')!;
    expect(group.open).toBe(true);
    expect(document.activeElement).toBe(input);
    expect(scroll).toHaveBeenCalledWith({ block: 'nearest' });

    group.open = false;
    input.blur();
    act(() => {
      expect(runAppCommand('focus_keywords')).toBe(true);
    });
    expect(group.open).toBe(true);
    expect(document.activeElement).toBe(input);
  } finally {
    HTMLElement.prototype.scrollIntoView = originalScroll;
    useLibraryStore.setState({ multiSelectedPaths: [] });
  }
});

it('hides everything but the photograph and its tool bar with Shift+Tab, with strips on the edges', () => {
  const { container } = workspace();
  expect(container.querySelector('.studio-primary-panel')).not.toBeNull();
  expect(container.querySelector('.studio-secondary-panel')).not.toBeNull();
  expect(container.querySelector('.studio-filmstrip')).not.toBeNull();
  expect(container.querySelector('.studio-edge')).toBeNull();
  act(() => useUIStore.getState().togglePanels('all'));
  expect(container.querySelector('.studio-primary-panel')).toBeNull();
  expect(container.querySelector('.studio-secondary-panel')).toBeNull();
  expect(container.querySelector('.studio-filmstrip')).toBeNull();
  expect(container.querySelector('.studio-viewer-footer')).toBeNull();
  expect(container.querySelector('.studio-viewer-toolbar')).not.toBeNull();
  expect(container.querySelector('.studio-workspace.bars-hidden')).not.toBeNull();
  for (const name of ['Show the left panel', 'Show the right panel', 'Show the bars', 'Show the bars and filmstrip'])
    expect(screen.getByRole('button', { name })).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Show the left panel' }).title).toBe('Show the left panel (F7)');
});

it('brings a hidden part back from its edge strip only', () => {
  const { container } = workspace();
  act(() => useUIStore.getState().togglePanels('all'));
  fireEvent.click(screen.getByRole('button', { name: 'Show the right panel' }));
  expect(container.querySelector('.studio-primary-panel')).not.toBeNull();
  expect(container.querySelector('.studio-secondary-panel')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Show the bars and filmstrip' }));
  expect(container.querySelector('.studio-filmstrip')).not.toBeNull();
  expect(container.querySelector('.studio-viewer-footer')).not.toBeNull();
  expect(screen.queryByRole('button', { name: 'Show the bars' })).toBeNull();
  expect(readModuleLayout(useUIStore.getState().uiVisibility.modules, 'develop')).toEqual({
    left: false,
    right: true,
    filmstrip: true,
    bars: true
  });
});

it('toggles both side panels from the tool bar button and the filmstrip from the status bar', () => {
  const { container } = workspace();
  const toggle = screen.getByRole('button', { name: 'Toggle panels' });
  expect(toggle.title).toBe('Hide panels (Tab)');
  fireEvent.click(toggle);
  expect(container.querySelector('.studio-primary-panel')).toBeNull();
  expect(container.querySelector('.studio-secondary-panel')).toBeNull();
  expect(screen.getByRole('button', { name: 'Toggle panels' }).title).toBe('Show panels (Tab)');
  fireEvent.click(screen.getByRole('button', { name: 'Filmstrip' }));
  expect(container.querySelector('.studio-filmstrip')).toBeNull();
  // The status bar keeps its own button for the filmstrip; no bottom strip.
  expect(screen.queryByRole('button', { name: /^Show the bars/ })).toBeNull();
});

it("keeps the Library's layout apart from Develop's", () => {
  const { container } = workspace();
  act(() => useUIStore.getState().togglePanels('all'));
  act(() => useUIStore.setState({ activeView: 'library' }));
  expect(container.querySelector('.studio-primary-panel.is-library')).not.toBeNull();
  expect(container.querySelector('.studio-library-footer')).not.toBeNull();
  expect(container.querySelector('.studio-edge')).toBeNull();
  act(() => useUIStore.getState().togglePanels('sides'));
  expect(container.querySelector('.studio-primary-panel')).toBeNull();
  // The Library has no panel on the right.
  expect(screen.queryByRole('button', { name: 'Show the right panel' })).toBeNull();
  act(() => useUIStore.setState({ activeView: 'editor' }));
  expect(container.querySelector('.studio-workspace.bars-hidden')).not.toBeNull();
});

describe('Develop with its tools on the right', () => {
  const navigation = (container: HTMLElement, panel: string) =>
    container.querySelector(`${panel} [data-testid='navigation']`)?.getAttribute('data-develop');

  it('shows the Develop browse panel on the left, the Library its full one', () => {
    const { container } = workspace();
    expect(navigation(container, '.studio-secondary-panel')).toBe('true');
    act(() => useUIStore.setState({ activeView: 'library' }));
    expect(navigation(container, '.studio-primary-panel.is-library')).toBe('false');
    expect(container.querySelector('.studio-secondary-panel')).toBeNull();
  });

  it('hides and shows the browse panel with F7 (left panel) only', () => {
    const { container } = workspace();
    act(() => useUIStore.getState().togglePanels('left'));
    expect(container.querySelector('.studio-secondary-panel')).toBeNull();
    expect(container.querySelector('.studio-primary-panel.is-develop')).not.toBeNull();
    act(() => useUIStore.getState().togglePanels('left'));
    expect(navigation(container, '.studio-secondary-panel')).toBe('true');
  });

  it('names the side in the top bar button and moves the tools there', () => {
    const { container } = workspace();
    const button = screen.getByRole('button', { name: 'Move the Develop tools to the left' });
    expect(button.title).toBe('Move the Develop tools to the left');
    fireEvent.click(button);
    expect(useUIStore.getState().studioToolLayout).toBe('tools-left');
    expect(container.querySelector('.studio-secondary-panel')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Move the Develop tools to the right' }));
    expect(useUIStore.getState().studioToolLayout).toBe('split-tools');
  });
});

describe('hidden side panels on the window edge (Auto Hide & Show)', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());
  const strip = (side: 'left' | 'right') =>
    screen.getByRole('button', { name: `Show the ${side} panel` }).parentElement as HTMLElement;
  const center = (container: HTMLElement) => container.querySelector('.studio-center') as Element;

  it('shows the panel over the photograph as soon as the pointer stays on the edge, and hides it when the pointer leaves', () => {
    const { container } = workspace();
    act(() => useUIStore.getState().togglePanels('right'));
    expect(container.querySelector('.studio-primary-panel')).toBeNull();
    fireEvent.pointerEnter(strip('right'), { buttons: 0 });
    fireEvent.pointerMove(strip('right'), { buttons: 0 });
    act(() => vi.advanceTimersByTime(PEEK_HOLD_MS - 5));
    expect(container.querySelector('.studio-primary-panel')).toBeNull();
    act(() => vi.advanceTimersByTime(5));
    const panel = container.querySelector(".studio-primary-panel.is-peek[data-peek='right']") as Element;
    expect(panel).not.toBeNull();
    // Shown for the moment only: the stored layout still has it hidden.
    expect(readModuleLayout(useUIStore.getState().uiVisibility.modules, 'develop').right).toBe(false);
    // Moving from the strip into the panel keeps it.
    fireEvent.pointerLeave(strip('right'), { relatedTarget: panel });
    expect(container.querySelector('.studio-primary-panel.is-peek')).not.toBeNull();
    // A slip over the border and back keeps it; leaving for good hides it.
    fireEvent.pointerLeave(panel, { buttons: 0, relatedTarget: center(container) });
    act(() => vi.advanceTimersByTime(PEEK_LEAVE_MS - 50));
    // (React derives enter/leave from the `pointerout` of the element left.)
    fireEvent.pointerOut(center(container), { buttons: 0, relatedTarget: panel });
    act(() => vi.advanceTimersByTime(PEEK_LEAVE_MS * 2));
    expect(container.querySelector('.studio-primary-panel.is-peek')).not.toBeNull();
    fireEvent.pointerLeave(panel, { buttons: 0, relatedTarget: center(container) });
    act(() => vi.advanceTimersByTime(PEEK_LEAVE_MS));
    expect(container.querySelector('.studio-primary-panel')).toBeNull();
  });

  it('does not open when the pointer only crosses the edge on its way out of the window', () => {
    const { container } = workspace();
    act(() => useUIStore.getState().togglePanels('sides'));
    fireEvent.pointerEnter(strip('left'), { buttons: 0 });
    fireEvent.pointerMove(strip('left'), { buttons: 0 });
    act(() => vi.advanceTimersByTime(PEEK_HOLD_MS / 2));
    fireEvent.pointerLeave(strip('left'), { relatedTarget: null });
    act(() => vi.advanceTimersByTime(PEEK_HOLD_MS * 10));
    expect(container.querySelector('.studio-secondary-panel')).toBeNull();
  });

  it('opens on a slow approach without waiting for the pointer to rest', () => {
    const { container } = workspace();
    act(() => useUIStore.getState().togglePanels('sides'));
    // Moving on across the strip does not restart the wait.
    fireEvent.pointerEnter(strip('left'), { buttons: 0, clientX: 11 });
    for (const x of [10, 9, 8]) {
      act(() => vi.advanceTimersByTime(Math.ceil(PEEK_HOLD_MS / 3)));
      fireEvent.pointerMove(strip('left'), { buttons: 0, clientX: x });
    }
    expect(container.querySelector(".studio-secondary-panel.is-peek[data-peek='left']")).not.toBeNull();
  });

  it('does not open while a button is held (slider, brush or crop drag reaching the edge)', () => {
    const { container } = workspace();
    act(() => useUIStore.getState().togglePanels('sides'));
    fireEvent.pointerEnter(strip('left'), { buttons: 1 });
    act(() => vi.advanceTimersByTime(PEEK_HOLD_MS * 10));
    expect(container.querySelector('.studio-secondary-panel')).toBeNull();
  });

  it('keeps a peeking panel during a drag that leaves it and decides on release', () => {
    const { container } = workspace();
    act(() => useUIStore.getState().togglePanels('sides'));
    fireEvent.pointerEnter(strip('left'), { buttons: 0 });
    act(() => vi.advanceTimersByTime(PEEK_HOLD_MS));
    const panel = container.querySelector(".studio-secondary-panel.is-peek[data-peek='left']") as Element;
    expect(panel).not.toBeNull();
    fireEvent.pointerLeave(panel, { buttons: 1, relatedTarget: center(container) });
    expect(container.querySelector('.studio-secondary-panel')).not.toBeNull();
    document.elementFromPoint = vi.fn(() => center(container));
    act(() => {
      window.dispatchEvent(new MouseEvent('pointerup', { clientX: 600, clientY: 300 }));
    });
    act(() => vi.advanceTimersByTime(PEEK_LEAVE_MS));
    expect(container.querySelector('.studio-secondary-panel')).toBeNull();
  });

  it('keeps the panel when its strip is clicked', () => {
    const { container } = workspace();
    act(() => useUIStore.getState().togglePanels('right'));
    fireEvent.pointerEnter(strip('right'), { buttons: 0 });
    act(() => vi.advanceTimersByTime(PEEK_HOLD_MS));
    fireEvent.click(screen.getByRole('button', { name: 'Show the right panel' }));
    const panel = container.querySelector('.studio-primary-panel');
    expect(panel).not.toBeNull();
    expect(panel?.classList.contains('is-peek')).toBe(false);
    expect(readModuleLayout(useUIStore.getState().uiVisibility.modules, 'develop').right).toBe(true);
  });
});

it('names the open photograph in the Develop and Library footers by its file, on either separator', () => {
  const listFile = (path: string) =>
    ({
      path,
      is_raw: true,
      rating: 0,
      is_edited: false,
      tags: null,
      exif: null,
      modified: 0,
      is_virtual_copy: false,
      is_cloud_placeholder: false,
      group_id: null
    }) as ImageFile;
  const footerName = (container: HTMLElement) =>
    container.querySelector('.studio-viewer-filename')?.firstChild?.textContent ?? null;
  const cases = [
    ['/qa/Capture/A.CR2', 'A.CR2'],
    ['C:\\Photos\\Capture\\A.CR2', 'A.CR2'],
    ['C:/Photos/Capture\\A.CR2', 'A.CR2'],
    ['C:/Photos/Capture\\A.CR2?vc=abc123', 'A.CR2']
  ] as const;
  for (const [path, name] of cases) {
    const files = [listFile(path), listFile('/qa/other.dng')];
    useEditorStore.setState({ selectedImage: { ...useEditorStore.getState().selectedImage!, path } });
    const view = workspace(files);
    expect(footerName(view.container)).toBe(name);
    // The Library's viewer beside the grid (E) shares the footer with Develop.
    act(() => useUIStore.setState({ activeView: 'library', libraryLoupe: true }));
    expect(footerName(view.container)).toBe(name);
    // The full path stays the footer's tooltip, untouched.
    expect(view.container.querySelector<HTMLElement>('.studio-viewer-filename')?.title).toBe(path);
    view.unmount();
  }
});

it('shows a loose photo alone and highlighted, then restores the library on return', () => {
  const files = [{ path: '/library/a.dng', is_raw: true } as ImageFile];
  const { container } = workspace(files);
  expect(container.querySelector('.studio-counter')?.textContent).toBe('1 photo · not in library');
  const film = screen.getByRole('listbox', { name: 'Filmstrip' });
  expect(film.querySelectorAll('[role="option"]')).toHaveLength(1);
  expect(film.querySelector('.studio-photo-open')?.getAttribute('title')).toContain('current.dng');
  expect(film.querySelector('.is-current')).not.toBeNull();
  expect(film.textContent).not.toContain('a.dng');
  const importing = vi.fn();
  window.addEventListener('rawtonic:import-external-photo', importing);
  // No library: the action stays available and offers to create or open one.
  fireEvent.contextMenu(film.querySelector('[role="option"]')!);
  const available = screen.getAllByText('Add to library…').at(-1)!;
  expect(available.closest('button')?.disabled).toBe(false);
  // Nothing to explain while it runs, also under the pointer on its label.
  fireEvent.mouseEnter(available);
  expect(available.getAttribute('title')).toBe('');
  fireEvent.click(screen.getAllByText('Add to library…').at(-1)!);
  expect(importing).toHaveBeenCalledOnce();
  expect((importing.mock.calls[0][0] as CustomEvent).detail.paths).toEqual(['/qa/current.dng']);
  // A library that is busy (import unavailable) waits, and the row says why:
  // on the row and, under the pointer, on the label itself.
  act(() => useLibraryStore.getState().setLibrary({ sessionDirectory: '/library' }));
  fireEvent.contextMenu(film.querySelector('[role="option"]')!);
  const waiting = screen.getAllByText('Add to library…').at(-1)!;
  const reason = 'Not available while the library is busy: an import or another library action is running.';
  expect(waiting.closest('button')?.disabled).toBe(true);
  expect(waiting.closest('button')?.parentElement?.getAttribute('title')).toBe(reason);
  fireEvent.mouseEnter(waiting);
  expect(waiting.getAttribute('title')).toBe(reason);
  const unregister = registerAppCommands({ import_photos: { run: noop } });
  fireEvent.contextMenu(film.querySelector('[role="option"]')!);
  fireEvent.click(screen.getAllByText('Add to library…').at(-1)!);
  expect(importing).toHaveBeenCalledTimes(2);
  window.removeEventListener('rawtonic:import-external-photo', importing);
  unregister();
  act(() => useLibraryStore.getState().setLibrary({ sessionDirectory: null }));
  act(() => useUIStore.setState({ activeView: 'library' }));
  expect(container.querySelector('.studio-library-footer')?.textContent).toContain('1');
  expect(screen.getByRole('listbox').textContent).toContain('a.dng');
});

it('keeps picks and rejects off for a photo the open library does not hold, and says why', async () => {
  // B6USEW12: with a library open the photo could be flagged, and the click
  // only raised "not registered in the open library" — the library keeps
  // picks and rejects, so the buttons are off as they are without one.
  useLibraryStore.getState().setLibrary({ sessionDirectory: '/library' });
  act(() => useSessionBar.setState({ mark: async () => {} }));
  // A photograph opened from its file, not the one the library holds.
  const open = (path: string) =>
    act(() =>
      useEditorStore.getState().setEditor({ selectedImage: { ...useEditorStore.getState().selectedImage!, path } })
    );
  open('/library/a.dng');
  const { container } = workspace([{ path: '/library/a.dng', is_raw: true } as ImageFile]);
  const button = (name: string) => screen.getByRole('button', { name }) as HTMLButtonElement;
  await act(async () => {});
  const pick = button('Pick this photo');
  const reject = button('Reject this photo');
  expect(pick.disabled).toBe(true);
  expect(reject.disabled).toBe(true);
  const why = 'This photo is not in the library, so picks and rejects cannot be saved. Add it to the library first.';
  expect(pick.getAttribute('title')).toBe(why);
  expect(container.querySelector('.studio-flags')?.getAttribute('title')).toBe(why);
  fireEvent.click(reject);
  expect(useLibraryStore.getState().imageFlags).toEqual({});
  // A photograph the library holds keeps its buttons, also one it does not
  // list right now (opened from another folder).
  open('/qa/current.dng');
  await act(async () => {});
  expect(button('Pick this photo').disabled).toBe(false);
  expect(button('Reject this photo').disabled).toBe(false);
  expect(button('Reject this photo').getAttribute('title')).not.toBe(why);
});

it('asks the library again after an import registers the open photograph', async () => {
  // An import registers the photograph at its own path and keeps it open: the
  // bar must not stay off for it (B6USEW12 review).
  useLibraryStore.getState().setLibrary({ sessionDirectory: '/library' });
  act(() => useSessionBar.setState({ mark: async () => {} }));
  act(() =>
    useEditorStore
      .getState()
      .setEditor({ selectedImage: { ...useEditorStore.getState().selectedImage!, path: '/library/a.dng' } })
  );
  workspace([]);
  await act(async () => {});
  expect((screen.getByRole('button', { name: 'Pick this photo' }) as HTMLButtonElement).disabled).toBe(true);
  held.add('/library/a.dng');
  act(() => {
    window.dispatchEvent(new Event(CATALOG_CHANGED));
  });
  await act(async () => {});
  expect((screen.getByRole('button', { name: 'Pick this photo' }) as HTMLButtonElement).disabled).toBe(false);
});

it("follows the Library's selection, not the photograph the grid last opened", async () => {
  // The grid's bar acts on the selection: a registered selection keeps its
  // buttons although an unregistered photograph was opened in Develop, and
  // the other way round (B6USEW12 review).
  useLibraryStore.getState().setLibrary({ sessionDirectory: '/library' });
  act(() => useSessionBar.setState({ mark: async () => {} }));
  act(() =>
    useEditorStore
      .getState()
      .setEditor({ selectedImage: { ...useEditorStore.getState().selectedImage!, path: '/library/a.dng' } })
  );
  act(() => useUIStore.setState({ activeView: 'library', libraryLoupe: false, isFullScreen: false }));
  act(() => useLibraryStore.setState({ multiSelectedPaths: ['/qa/current.dng'] }));
  const { container } = workspace([
    { path: '/qa/current.dng', is_raw: true } as ImageFile,
    { path: '/library/a.dng', is_raw: true } as ImageFile
  ]);
  await act(async () => {});
  const pick = () => screen.getByRole('button', { name: 'Pick selected photos' }) as HTMLButtonElement;
  expect(pick().disabled).toBe(false);
  act(() => useLibraryStore.setState({ multiSelectedPaths: ['/library/a.dng'] }));
  await act(async () => {});
  expect(pick().disabled).toBe(true);
  const why =
    'Some of these photos are not in the library, so picks and rejects cannot be saved. Add them to the library first.';
  expect(pick().getAttribute('title')).toBe(why);
  expect(container.querySelector('.studio-flags')?.getAttribute('title')).toBe(why);
});

it('never paints a flag that was not stored', () => {
  // A library write that fails stores nothing (SessionWorkspace.mark reports
  // it and leaves the store alone); the button must then keep showing what is
  // saved instead of what was clicked.
  useLibraryStore.getState().setLibrary({ sessionDirectory: '/library' });
  const mark = vi.fn(async () => {});
  act(() => useSessionBar.setState({ mark }));
  workspace([{ path: '/qa/current.dng', is_raw: true } as ImageFile]);
  const reject = screen.getByRole('button', { name: 'Reject this photo' });
  expect(reject.getAttribute('aria-pressed')).toBe('false');
  fireEvent.click(reject);
  expect(mark).toHaveBeenCalledWith(-1);
  expect(reject.getAttribute('aria-pressed')).toBe('false');
  expect(useLibraryStore.getState().imageFlags).toEqual({});
  // A write that went through shows at once, and its undo takes it back.
  act(() =>
    showCullingChanges([
      { path: '/qa/current.dng', before: { kind: 'flag', value: 0 }, after: { kind: 'flag', value: -1 } }
    ])
  );
  expect(reject.getAttribute('aria-pressed')).toBe('true');
  act(() =>
    showCullingChanges([
      { path: '/qa/current.dng', before: { kind: 'flag', value: -1 }, after: { kind: 'flag', value: 0 } }
    ])
  );
  expect(reject.getAttribute('aria-pressed')).toBe('false');
});

it('offers the confirmed library duplicate instead of Add', async () => {
  useLibraryStore.getState().setLibrary({ sessionDirectory: '/library' });
  vi.mocked(invoke).mockResolvedValueOnce({ files: [{ duplicatePath: '/library/existing.dng' }] });
  const view = workspace([]);
  await act(async () => {});
  expect(view.container.querySelector('.studio-counter')?.textContent).toContain('Already in library as existing.dng');
  expect(screen.getByText(/Show in library/)).toBeTruthy();
});

it('docks the filmstrip as a grid in a side column instead of under the photograph, and remembers it', () => {
  const { container } = workspace();
  expect(container.querySelector('.studio-filmstrip')).not.toBeNull();
  expect(container.querySelector('.studio-dock')).toBeNull();
  act(() => useUIStore.getState().setFilmstripDock({ side: 'right' }));
  expect(container.querySelector('.studio-filmstrip')).toBeNull();
  expect(container.querySelector('.studio-dock.is-right')).not.toBeNull();
  act(() => useUIStore.getState().setFilmstripDock({ side: 'left' }));
  expect(container.querySelector('.studio-dock.is-left')).not.toBeNull();
  expect(useUIStore.getState().uiVisibility.filmstripDock?.side).toBe('left');
  // F6 / the footer toggle hides the docked filmstrip like the strip.
  act(() => useUIStore.getState().togglePanels('filmstrip'));
  expect(container.querySelector('.studio-dock')).toBeNull();
  act(() => useUIStore.getState().togglePanels('filmstrip'));
  expect(container.querySelector('.studio-dock')).not.toBeNull();
});

it('lets the tool column grow past 390 px only while it takes at most a third of the window', () => {
  expect(toolsMaxWidth(1100, 1)).toBe(390);
  expect(toolsMaxWidth(1290, 1)).toBe(430);
  expect(toolsMaxWidth(1920, 1)).toBe(480);
  // Interface Size zooms the column: 125 % needs a wider window for the same width.
  expect(toolsMaxWidth(1440, 1.25)).toBe(390);
  expect(toolsMaxWidth(1920, 1.25)).toBe(480);
});
