import '../../i18n';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import StudioWorkspace from './StudioWorkspace';
import { useEditorStore } from '../../store/useEditorStore';
import { useUIStore } from '../../store/useUIStore';
import { useLibraryStore } from '../../store/useLibraryStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import type { AppSettings, ImageFile, SelectedImage } from '../ui/AppProperties';
// @ts-expect-error node:fs is untyped in the frontend tsconfig
import { readFileSync } from 'node:fs';

// Every test here mounts a big part of the app (jsdom + React): 1-6 s at host load 100 on a fast
// laptop, several times that on a slow loaded host, where the default 5 s limit failed ship runs
// without a defect (UISH2). The limit of this file only; most tests need far less, a hang still fails.
vi.setConfig({ testTimeout: 30_000 });

vi.mock('../panel/Editor', () => ({ default: () => null }));
vi.mock('./StudioDevelop', () => ({
  default: () => null,
  ToolGroup: () => null
}));
vi.mock('./StudioNavigation', () => ({ default: () => null }));

beforeEach(() => {
  HTMLDialogElement.prototype.close = vi.fn();
  HTMLDialogElement.prototype.showModal = vi.fn();
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      disconnect() {}
    }
  );
  useUIStore.setState({ activeView: 'editor' });
  useEditorStore.setState({
    selectedImage: {
      path: '/qa/current.dng',
      width: 6000,
      height: 4000,
      isRaw: true,
      isReady: true
    } as SelectedImage
  });
  useLibraryStore.setState({ multiSelectedPaths: ['/qa/other.dng'] });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

it.each([
  { label: 'the open photo when it is outside the Library', paths: [], targets: ['/qa/current.dng'] },
  {
    label: 'the selected range in Develop',
    paths: ['/qa/current.dng', '/qa/other.dng', '/qa/third.dng'],
    targets: ['/qa/other.dng', '/qa/third.dng']
  }
])('pastes onto $label and resets the open photo', ({ paths, targets }) => {
  const paste = vi.fn(),
    reset = vi.fn(),
    copy = vi.fn(),
    noop = vi.fn();
  if (paths.length > 0) useLibraryStore.setState({ multiSelectedPaths: targets });
  render(
    <StudioWorkspace
      files={paths.map((path) => ({ path }) as ImageFile)}
      flagCounts={{ all: 0, picked: 0, rejected: 0, unflagged: 0 }}
      transformWrapperRef={{ current: null }}
      onSelect={noop}
      onFilmSelect={noop}
      onOpen={noop}
      onNavigate={noop}
      onBack={noop}
      onRate={noop}
      onContextMenu={noop}
      onEditorContextMenu={noop}
      onCopy={copy}
      onPaste={paste}
      onReset={reset}
      onZoom={noop}
      requestThumbnails={noop}
      settings={null}
      onSettings={noop}
    />
  );
  fireEvent.click(screen.getByRole('button', { name: 'Reset all adjustments' }));
  fireEvent.click(screen.getByRole('button', { name: 'Paste adjustments' }));
  fireEvent.click(screen.getByRole('button', { name: 'Copy adjustments' }));
  expect(reset).toHaveBeenCalledExactlyOnceWith(['/qa/current.dng']);
  expect(paste).toHaveBeenCalledExactlyOnceWith(targets);
  if (paths.length > 0) {
    expect(screen.getByText('2 selected').getAttribute('role')).toBe('status');
    expect(
      (screen.getByRole('button', { name: /^Sync adjustments to the selected photos/ }) as HTMLButtonElement).disabled
    ).toBe(false);
  }
  expect(copy).toHaveBeenCalledExactlyOnceWith(undefined, { quick: false });
  act(() => useEditorStore.setState((state) => ({ selectedImage: { ...state.selectedImage!, isReady: false } })));
  fireEvent.click(screen.getByRole('button', { name: 'Reset all adjustments' }));
  fireEvent.click(screen.getByRole('button', { name: 'Paste adjustments' }));
  fireEvent.click(screen.getByRole('button', { name: 'Copy adjustments' }));
  expect(reset).toHaveBeenCalledTimes(1);
  expect(paste).toHaveBeenCalledTimes(1);
  expect(copy).toHaveBeenCalledTimes(1);
});

it('names Undo and Redo and shows configured keys alongside the Before/After controls', () => {
  useSettingsStore.setState({ appSettings: { keybinds: {} } as unknown as AppSettings, osPlatform: 'macos' });
  useEditorStore.setState({ splitView: false, showOriginal: false });
  const noop = vi.fn();
  render(
    <StudioWorkspace
      files={[]}
      flagCounts={{ all: 0, picked: 0, rejected: 0, unflagged: 0 }}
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
  expect(screen.getByRole('button', { name: 'Undo' }).title).toBe('Undo (⌘Z)');
  act(() =>
    useSettingsStore.setState({
      osPlatform: 'linux',
      appSettings: { keybinds: { redo: ['ctrl', 'shift', 'KeyZ'] } } as unknown as AppSettings
    })
  );
  expect(screen.getByRole('button', { name: 'Undo' }).title).toBe('Undo (Ctrl+Z)');
  expect(screen.getByRole('button', { name: 'Redo' }).title).toBe('Redo (Ctrl+Shift+Z)');
  expect(screen.queryByRole('button', { name: 'Before' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Split' })).toBeNull();
  const button = screen.getByRole('button', { name: 'Before/After' });
  expect(button.title).toBe('Before/After (Y) · hold \\ for the whole photo before');
  fireEvent.click(button);
  expect(useEditorStore.getState().splitView).toBe(true);
  expect(button.getAttribute('aria-pressed')).toBe('true');
  fireEvent.click(button);
  expect(useEditorStore.getState().splitView).toBe(false);
});

it("shows the export's progress in a still ring and names AI Denoise while a photo waits for it", async () => {
  const { useProcessStore } = await import('../../store/useProcessStore');
  const { Status } = await import('../ui/ExportImportProperties');
  useProcessStore.setState({
    exportState: {
      status: Status.Exporting,
      errorMessage: '',
      progress: { current: 0, total: 1 },
      denoising: ['/qa/current.dng']
    }
  });
  const noop = vi.fn();
  render(
    <StudioWorkspace
      files={[]}
      flagCounts={{ all: 0, picked: 0, rejected: 0, unflagged: 0 }}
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
  const button = screen.getByRole('button', { name: 'Exporting 0 / 1 · AI Denoise…' });
  // A turning icon composites the window on every display frame and slows
  // the export's GPU passes; the ring moves only as files are written.
  expect(button.querySelector('.animate-spin')).toBeNull();
  const ring = () => button.querySelector('.activity-ring');
  expect(ring()?.classList.contains('is-indeterminate')).toBe(false);
  const offset = () => Number(button.querySelector('.activity-ring-value')?.getAttribute('stroke-dashoffset'));
  const empty = offset();
  act(() =>
    useProcessStore.setState((s) => ({
      exportState: { ...s.exportState, denoising: [], selecting: ['/qa/import.orf'] }
    }))
  );
  expect(screen.getByRole('button', { name: 'Exporting 0 / 1 · AI selections…' })).toBe(button);
  act(() =>
    useProcessStore.setState((s) => ({
      exportState: { ...s.exportState, selecting: [], progress: { current: 1, total: 1 } }
    }))
  );
  expect(screen.getByRole('button', { name: 'Exporting 1 / 1' })).toBe(button);
  expect(empty).toBeGreaterThan(0);
  expect(offset()).toBe(0);
  act(() =>
    useProcessStore.setState({
      exportState: { status: Status.Idle, errorMessage: '', progress: { current: 0, total: 0 } }
    })
  );
});

it('opens the export queue from the top bar beside the work, counting what is not finished', async () => {
  const { useProcessStore } = await import('../../store/useProcessStore');
  const job = { label: '2 photos as JPG', createdAt: '', total: 2, done: 0, failed: 0, failures: [] };
  useProcessStore.setState({
    exportQueue: [
      { ...job, id: 'a', state: 'running' },
      { ...job, id: 'b', state: 'done', done: 2 }
    ]
  });
  const noop = vi.fn();
  render(
    <StudioWorkspace
      files={[]}
      flagCounts={{ all: 0, picked: 0, rejected: 0, unflagged: 0 }}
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
  const button = screen.getByRole('button', { name: 'Queue (1)' });
  fireEvent.click(button);
  // Not a modal dialog: Develop stays usable while the panel is open.
  const panel = screen.getByRole('complementary', { name: 'Export queue' });
  expect(panel.closest('dialog')).toBeNull();
  expect(screen.getAllByRole('listitem', { hidden: false }).length).toBeGreaterThanOrEqual(2);
  fireEvent.click(screen.getByRole('button', { name: 'Close export queue' }));
  expect(screen.queryByRole('complementary', { name: 'Export queue' })).toBeNull();
  act(() => useProcessStore.setState({ exportQueue: [] }));
});

it.each([
  { viewport: 1728, collapse: '0' },
  { viewport: 1280, collapse: '2' }
])('keeps the Library toolbar in one row with a folder selected at $viewport px', ({ viewport, collapse }) => {
  // The top bar is the same in Library, loupe and Develop (O-08): labeled
  // actions there, filters in their own row.
  useUIStore.setState({ activeView: 'library' });
  useLibraryStore.setState({
    sessionDirectory: '/qa/library',
    currentFolderPath: '/qa/library/photos',
    activeAlbumId: null
  });
  useSettingsStore.setState({ appSettings: { uiScale: 1, keybinds: {} } as AppSettings });
  const style = document.createElement('style');
  style.textContent = readFileSync('src/components/studio/studio.css', 'utf8') as string;
  document.head.append(style);
  const windowWidth = window.innerWidth;
  window.innerWidth = viewport;
  const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockImplementation(function (
    this: HTMLElement
  ) {
    return this.classList.contains('studio-library-toolbar') ? window.innerWidth - 366 : 0;
  });
  const scrollWidth = vi.spyOn(HTMLElement.prototype, 'scrollWidth', 'get').mockImplementation(function (
    this: HTMLElement
  ) {
    const search = this.querySelector('.studio-search');
    if (!this.classList.contains('studio-library-toolbar') || !search) return 0;
    // jsdom resolves the CSS cascade but doesn't lay out flex items. Model
    // the other controls and padding as 740 px at compact levels.
    const searchWidth = Math.max(160, parseFloat(getComputedStyle(search).minWidth));
    return (this.dataset.collapse === '0' ? 900 : 740) + searchWidth;
  });
  const noop = vi.fn();
  try {
    const view = render(
      <StudioWorkspace
        files={[]}
        flagCounts={{ all: 120, picked: 12, rejected: 3, unflagged: 105 }}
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
    const toolbar = view.container.querySelector<HTMLElement>('.studio-library-toolbar')!;
    expect(toolbar.contains(screen.getByRole('searchbox'))).toBe(true);
    expect(toolbar.contains(screen.getByRole('button', { name: 'Include subfolders' }))).toBe(true);
    expect(toolbar.classList.contains('is-in-header')).toBe(false);
    expect(toolbar.dataset.collapse).toBe(collapse);
    expect(toolbar.dataset.wrap).toBeUndefined();
  } finally {
    window.innerWidth = windowWidth;
    clientWidth.mockRestore();
    scrollWidth.mockRestore();
    style.remove();
  }
});
