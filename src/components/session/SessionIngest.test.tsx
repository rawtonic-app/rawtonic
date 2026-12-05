import '../../i18n';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { invoke } from '@tauri-apps/api/core';
import { notify as toast, type NotifyOptions } from '../../activity/notify';
import SessionWorkspace, { type SessionSummary } from './SessionWorkspace';
import { useLibraryStore } from '../../store/useLibraryStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useUIStore } from '../../store/useUIStore';
import { ContextMenuProvider } from '../../context/ContextMenuContext';
import type { AppSettings } from '../ui/AppProperties';
import { SHOW_PREVIOUS_IMPORT, requestFolderSync } from '../../utils/folderSync';
import { requestAddFolder } from './addFolder';

// Every test here mounts a big part of the app (jsdom + React): 1-6 s at host load 100 on a fast
// laptop, several times that on a slow loaded host, where the default 5 s limit failed ship runs
// without a defect (UISH2). The limit of this file only; most tests need far less, a hang still fails.
vi.setConfig({ testTimeout: 30_000 });

type DragDropPayload =
  | { type: 'enter'; paths: string[]; position: { x: number; y: number } }
  | { type: 'drop'; paths: string[]; position: { x: number; y: number } }
  | { type: 'leave' };
const drag = vi.hoisted(() => ({ handler: null as null | ((event: { payload: DragDropPayload }) => void) }));
const events = vi.hoisted(() => new Map<string, (event: { payload: unknown }) => void>());

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, invoke: vi.fn() }));
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: async (handler: (event: { payload: DragDropPayload }) => void) => {
      drag.handler = handler;
      return () => {};
    }
  })
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name: string, callback: (event: { payload: unknown }) => void) => {
    events.set(name, callback);
    return () => {};
  })
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn(async () => null) }));
vi.mock('@tauri-apps/api/path', () => ({ join: async (...parts: string[]) => parts.join('/') }));
vi.mock('@tauri-apps/plugin-os', () => ({ platform: () => 'macos' }));
vi.mock('../../activity/notify', () => ({
  notify: {
    error: vi.fn(),
    success: vi.fn(),
    info: vi.fn(),
    dismiss: vi.fn(),
    // Whether the launch's restore failure still shows (none in these tests).
    isActive: vi.fn(() => false),
    warning: vi.fn(),
    warn: vi.fn()
  }
}));

const summary: SessionSummary = {
  directory: '/jobs/Acme',
  manifest: { name: 'Acme', mode: 'session', capture: 'Capture', output: 'Output' },
  assets: 0,
  picked: 0,
  rated: 0,
  xmp_pending: 0
};
const scanned = [
  { path: '/Volumes/CARD/DCIM/A.ARW', size: 20_000_000, duplicate: false },
  { path: '/Volumes/CARD/DCIM/B.ARW', size: 21_000_000, duplicate: true },
  { path: '/Volumes/CARD/DCIM/C.ARW', size: 22_000_000, duplicate: false }
];
let lastSession: SessionSummary | null = summary;

beforeEach(() => {
  vi.clearAllMocks();
  events.clear();
  drag.handler = null;
  lastSession = summary;
  document.body.innerHTML = '';
  useUIStore.setState({ activeView: 'library' });
  useLibraryStore.setState({
    rootPaths: [],
    imageList: [],
    multiSelectedPaths: [],
    imageFlags: {},
    sessionDirectory: null
  });
  useSettingsStore.setState({
    appSettings: {} as AppSettings,
    handleSettingsChange: async () => {},
    supportedTypes: { raw: ['arw'], nonRaw: ['jpg'] }
  });
  HTMLDialogElement.prototype.showModal = function () {
    this.setAttribute('open', '');
  };
  HTMLDialogElement.prototype.close = function () {
    this.removeAttribute('open');
  };
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    switch (command) {
      case 'session_last':
        return lastSession;
      case 'session_summary':
        return summary;
      case 'session_flags':
        return {};
      case 'session_ingest_scan':
        return (args as { paths: string[] }).paths[0] === '/Volumes/CARD2'
          ? {
              files: [scanned[0], { path: '/Volumes/CARD2/D.ARW', size: 1_000_000, duplicate: false }],
              truncated: false
            }
          : { files: scanned, truncated: false };
      case 'session_ingest_thumbnail':
        return new ArrayBuffer(0);
      case 'session_ingest_preview':
        return new ArrayBuffer(0);
      case 'session_ingest_capture_info':
        return { iso: 'ISO 200', exposure: '1/500 s', aperture: 'f/4', focalLength: '85 mm' };
      case 'session_previous_import':
        return { batch: { id: 1, kind: 'ingest', created_at: '', count: newestBatch.length }, paths: newestBatch };
      case 'session_ingest': {
        const { sources, folder } = args as { sources: string[]; folder: string | null };
        return sources.map((source) => ({
          source,
          destination: `${folder ?? '/jobs/Acme/Capture'}/${source.split('/').pop()}`,
          skipped: false,
          error: null
        }));
      }
      default:
        return { path: '/jobs/Acme', children: [] };
    }
  });
});
afterEach(() => {
  cleanup();
  localStorage.removeItem('rawtonic.ingestKeywords');
});
/** The photographs of the newest import batch (`session_previous_import`). */
let newestBatch: string[] = [];

/** The workspace with the last session reopened and the window's drop handler attached. */
async function open(navigate = vi.fn(async () => {})) {
  render(
    <ContextMenuProvider>
      <SessionWorkspace onNavigate={navigate} />
    </ContextMenuProvider>
  );
  if (lastSession) await waitFor(() => expect(useLibraryStore.getState().sessionDirectory).toBe('/jobs/Acme'));
  await waitFor(() => expect(drag.handler).not.toBeNull());
  return navigate;
}

/** Files dropped at a point over `element` (or nothing in particular). */
function drop(paths: string[], element: Element | null = null) {
  document.elementFromPoint = (() => element) as unknown as typeof document.elementFromPoint;
  act(() => {
    drag.handler!({ payload: { type: 'enter', paths, position: { x: 10, y: 10 } } });
  });
  act(() => {
    drag.handler!({ payload: { type: 'drop', paths, position: { x: 10, y: 10 } } });
  });
}

const ingestCall = () => vi.mocked(invoke).mock.calls.find(([command]) => command === 'session_ingest');
/** The text of the naming editor's example (the back-end or local name). */
const exampleText = () => document.querySelector('.naming-example code')?.textContent;

describe('Dropping photographs onto the window', () => {
  it('offers the import metadata preset to the hot folder', async () => {
    const user = userEvent.setup();
    await open();
    await user.click(screen.getByRole('button', { name: 'Hot folder' }));
    await screen.findByRole('heading', { name: 'Hot folder' });
    expect(screen.getByLabelText('Metadata preset')).toBeTruthy();
  });

  it('merges autocomplete keywords with the selected preset and remembers the entry for the next import', async () => {
    const user = userEvent.setup();
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_facets') return { keyword: [{ value: 'Places|Harbour', count: 1 }] };
      if (command === 'session_keywords_declared') return [];
      return base(command, args);
    });
    await open();
    useSettingsStore.setState({
      appSettings: {
        ...useSettingsStore.getState().appSettings!,
        importMetadataPresets: [
          {
            id: 'rights',
            name: 'My rights',
            creator: 'Photographer',
            copyright: '© {year}',
            description: '',
            iptc: { usageTerms: 'Editorial' },
            keywords: ['Editorial'],
            includeCreatorContact: false,
            overwrite: []
          }
        ]
      } as AppSettings
    });
    drop(['/Volumes/CARD/DCIM']);
    const picker = await screen.findByLabelText('Metadata preset');
    expect((picker as HTMLSelectElement).value).toBe('');
    const keywords = screen.getByLabelText<HTMLInputElement>('Keywords');
    fireEvent.change(keywords, { target: { value: 'editorial, shoot, Pla' } });
    await waitFor(() => expect(keywords.list?.options[0]?.value).toBe('editorial, shoot, Places > Harbour'));
    fireEvent.change(keywords, { target: { value: keywords.list!.options[0].value } });
    await user.selectOptions(picker, 'rights');
    await user.click(screen.getByRole('button', { name: 'Copy 2 photos' }));
    await waitFor(() => expect(ingestCall()).toBeTruthy());
    expect(ingestCall()![1]).toMatchObject({
      metadata: {
        creator: 'Photographer',
        copyright: '© {year}',
        keywords: ['Editorial', 'shoot', 'Places|Harbour'],
        includeCreatorContact: false,
        overwrite: []
      }
    });
    expect(useSettingsStore.getState().appSettings?.importMetadataPresets?.[0].keywords).toEqual(['Editorial']);

    const importButton = screen.getByRole<HTMLButtonElement>('button', { name: 'Import' });
    await waitFor(() => expect(importButton.disabled).toBe(false));
    drop(['/Volumes/CARD/DCIM']);
    expect(screen.getByLabelText<HTMLInputElement>('Keywords').value).toBe('editorial, shoot, Places > Harbour');
    expect(screen.getByLabelText<HTMLSelectElement>('Metadata preset').value).toBe('');
    await user.click(await screen.findByRole('button', { name: 'Copy 2 photos' }));
    await waitFor(() => {
      const calls = vi.mocked(invoke).mock.calls.filter(([command]) => command === 'session_ingest');
      expect(calls[1]?.[1]).toMatchObject({ metadata: { keywords: ['editorial', 'shoot', 'Places|Harbour'] } });
    });
  });

  it('copies the chosen photographs in the order the grid shows them (capture time), so {seq} follows it', async () => {
    const user = userEvent.setup();
    const base = vi.mocked(invoke).getMockImplementation()!;
    // C was taken before A: the grid lists C first, the file names say A first.
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_capture_times')
        return (args as { paths: string[] }).paths.map((path) => ({
          time: path.endsWith('C.ARW') ? '2026-10-01T09:00:00' : '2026-10-01T10:00:00',
          subsec: null,
          dateSource: 'original'
        }));
      return base(command, args);
    });
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox', { name: /\.ARW$/ })).toHaveLength(3));
    await waitFor(() =>
      expect(screen.getAllByRole('checkbox', { name: /\.ARW$/ }).map((box) => box.getAttribute('aria-label'))).toEqual([
        'C.ARW',
        'A.ARW',
        'B.ARW'
      ])
    );
    // The example name is made for the photograph that gets the first number: C, not A.
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        'session_naming_preview',
        expect.objectContaining({ source: '/Volumes/CARD/DCIM/C.ARW' })
      )
    );
    // B is a duplicate and stays unchecked: A and C are copied, C first.
    await user.click(screen.getByRole('button', { name: 'Copy 2 photos' }));
    await waitFor(() => expect(ingestCall()).toBeTruthy());
    expect((ingestCall()![1] as { sources: string[] }).sources).toEqual([
      '/Volumes/CARD/DCIM/C.ARW',
      '/Volumes/CARD/DCIM/A.ARW'
    ]);
  });

  it('asks for the example name of a RAW+JPEG pair with both files, the JPEG first in the grid (IMPD3)', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      // The JPEG was taken first: the grid shows it before its RAW.
      if (command === 'session_ingest_capture_times')
        return (args as { paths: string[] }).paths.map((path) => ({
          time: path.endsWith('.JPG') ? '2026-10-01T09:00:00' : '2026-10-01T09:00:01',
          subsec: null,
          dateSource: 'original'
        }));
      if (command === 'session_ingest_scan')
        return {
          files: [
            { path: '/Volumes/CARD/DCIM/A.JPG', size: 10, duplicate: false },
            { path: '/Volumes/CARD/DCIM/A.ARW', size: 1_000_000, duplicate: false }
          ],
          truncated: false
        };
      return base(command, args);
    });
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox', { name: /^A\./ })).toHaveLength(2));
    // The backend gets the JPEG first with the files of its name, and makes
    // the example from the RAW it pairs it with.
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        'session_naming_preview',
        expect.objectContaining({
          source: '/Volumes/CARD/DCIM/A.JPG',
          sameName: ['/Volumes/CARD/DCIM/A.JPG', '/Volumes/CARD/DCIM/A.ARW'],
          separateJpeg: false
        })
      )
    );
  });

  it('keeps the RAW example while the naming preview is debounced, not the JPEG fallback (G41)', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    let namingCalls = 0;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_capture_times')
        return (args as { paths: string[] }).paths.map((path) => ({
          time: path.endsWith('.JPG') ? '2026-10-01T09:00:00' : '2026-10-01T09:00:01',
          subsec: null,
          dateSource: 'original'
        }));
      if (command === 'session_ingest_scan')
        return {
          files: [
            { path: '/Volumes/CARD/DCIM/A.JPG', size: 10, duplicate: false },
            { path: '/Volumes/CARD/DCIM/A.ARW', size: 1_000_000, duplicate: false }
          ],
          truncated: false
        };
      if (command === 'session_naming_preview') {
        namingCalls++;
        // The first request answers with the pair's RAW name; every later one
        // stays pending, as if the new template's preview had not arrived yet.
        if (namingCalls === 1) return { name: 'A.RAF', dateSource: 'original', sidecar: false };
        return new Promise(() => {});
      }
      return base(command, args);
    });
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(exampleText()).toBe('A.RAF'));
    // Editing the template starts a new preview request that never resolves:
    // during its debounce the editor must show the last RAW example, never the
    // local JPEG fallback (`A.JPG`) of the pair's first file.
    fireEvent.change(screen.getByLabelText('Filename template'), { target: { value: 'X_{orig}' } });
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(namingCalls).toBeGreaterThanOrEqual(2);
    // The example block still shows the last RAW name, not the local fallback
    // `A.JPG` of the pair's first (JPEG) file.
    expect(exampleText()).toBe('A.RAF');
  });

  it('uses the TIFF-RAW from the scan as the local example even when its extension is not in the RAW list (IMPD6)', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_capture_times')
        return (args as { paths: string[] }).paths.map((path) => ({
          time: path.endsWith('.JPG') ? '2026-10-01T09:00:00' : '2026-10-01T09:00:01',
          subsec: null,
          dateSource: 'original'
        }));
      if (command === 'session_ingest_scan')
        return {
          files: [
            { path: '/Volumes/CARD/DCIM/A.JPG', size: 10, duplicate: false, isRaw: false },
            { path: '/Volumes/CARD/DCIM/A.TIF', size: 1_000_000, duplicate: false, isRaw: true }
          ],
          truncated: false
        };
      if (command === 'session_naming_preview') return new Promise(() => {});
      return base(command, args);
    });
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox', { name: /^A\./ })).toHaveLength(2));
    // With the backend preview pending and no prior backend result, the local
    // example must use `A.TIF` (marked `isRaw: true` by the scan), not `A.JPG`.
    await waitFor(() => expect(exampleText()).toBe('A.TIF'));
    // The separate-JPEG option must also be offered for the TIFF-RAW+JPEG pair.
    expect(screen.getByLabelText('Import JPEGs next to RAW files as separate photos')).toBeTruthy();
  });

  it('preserves a companion JPEG rating on its own path when a duplicate TIFF-RAW is selected (IMPD6)', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_scan')
        return {
          files: [
            { path: '/Volumes/CARD/DCIM/A.TIF', size: 1_000_000, duplicate: true, isRaw: true },
            { path: '/Volumes/CARD/DCIM/A.JPG', size: 10, duplicate: false, isRaw: false }
          ],
          truncated: false
        };
      return base(command, args);
    });
    const user = userEvent.setup();
    await open();
    drop(['/Volumes/CARD/DCIM']);
    const tile = await screen.findByRole('checkbox', { name: 'A.JPG' });
    await user.click(screen.getByRole('checkbox', { name: 'A.TIF' }));
    await screen.findByLabelText('Import JPEGs next to RAW files as separate photos');
    tile.focus();
    await user.keyboard('4');
    await user.click(screen.getByRole('button', { name: /^Copy \d+ photo/ }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        'session_ingest',
        expect.objectContaining({
          metadata: expect.objectContaining({
            ratings: {
              '/Volumes/CARD/DCIM/A.TIF': 4,
              '/Volumes/CARD/DCIM/A.JPG': 4
            }
          })
        })
      )
    );
  });

  it('drops the backend example when the selection becomes empty (G41)', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_capture_times')
        return (args as { paths: string[] }).paths.map(() => ({
          time: '2026-10-01T09:00:00',
          subsec: null,
          dateSource: 'original'
        }));
      if (command === 'session_ingest_scan')
        return {
          files: [
            { path: '/Volumes/CARD/DCIM/A.JPG', size: 10, duplicate: false },
            { path: '/Volumes/CARD/DCIM/A.ARW', size: 1_000_000, duplicate: false }
          ],
          truncated: false
        };
      if (command === 'session_naming_preview')
        return { name: 'BACKEND_ONLY.RAF', dateSource: 'original', sidecar: false };
      return base(command, args);
    });
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(exampleText()).toBe('BACKEND_ONLY.RAF'));
    // Select none: no request is pending, so the old example must not stay.
    for (const box of screen.getAllByRole('checkbox', { name: /^A\./ })) fireEvent.click(box);
    await waitFor(() => expect(exampleText()).not.toBe('BACKEND_ONLY.RAF'));
  });

  it('does not keep the JPEG example when the pair becomes one photograph again (G41)', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    let namingCalls = 0;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_capture_times')
        return (args as { paths: string[] }).paths.map((path) => ({
          time: path.endsWith('.JPG') ? '2026-10-01T09:00:00' : '2026-10-01T09:00:01',
          subsec: null,
          dateSource: 'original'
        }));
      if (command === 'session_ingest_scan')
        return {
          files: [
            { path: '/Volumes/CARD/DCIM/A.JPG', size: 10, duplicate: false },
            { path: '/Volumes/CARD/DCIM/A.ARW', size: 1_000_000, duplicate: false }
          ],
          truncated: false
        };
      if (command === 'session_naming_preview') {
        namingCalls++;
        // 1: pair as one photo (RAW name); 2: JPEGs separate (JPEG name);
        // 3 (pair again) never answers.
        if (namingCalls === 1) return { name: 'A.ARW', dateSource: 'original', sidecar: false };
        if (namingCalls === 2) return { name: 'A.JPG', dateSource: 'original', sidecar: false };
        return new Promise(() => {});
      }
      return base(command, args);
    });
    await open();
    drop(['/Volumes/CARD/DCIM']);
    const label = 'Import JPEGs next to RAW files as separate photos';
    await screen.findByLabelText(label);
    await waitFor(() => expect(namingCalls).toBe(1));
    await waitFor(() => expect(exampleText()).toBe('A.ARW'));
    fireEvent.click(screen.getByLabelText(label));
    await waitFor(() => expect((screen.getByLabelText(label) as HTMLInputElement).checked).toBe(true));
    await waitFor(() => expect(namingCalls).toBe(2));
    await waitFor(() => expect(exampleText()).toBe('A.JPG'));
    fireEvent.click(screen.getByLabelText(label));
    await waitFor(() => expect(namingCalls).toBe(3));
    // The JPEG example describes another photograph than the pair now: it
    // must not stay while the pair's new example is on its way.
    expect(exampleText()).toBe('A.ARW');
  });

  it('falls back to the RAW, not the JPEG, when the naming preview request fails (G41)', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_capture_times')
        return (args as { paths: string[] }).paths.map((path) => ({
          time: path.endsWith('.JPG') ? '2026-10-01T09:00:00' : '2026-10-01T09:00:01',
          subsec: null,
          dateSource: 'original'
        }));
      if (command === 'session_ingest_scan')
        return {
          files: [
            { path: '/Volumes/CARD/DCIM/A.JPG', size: 10, duplicate: false },
            { path: '/Volumes/CARD/DCIM/A.ARW', size: 1_000_000, duplicate: false }
          ],
          truncated: false
        };
      if (command === 'session_naming_preview') throw new Error('preview request failed');
      return base(command, args);
    });
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox', { name: /^A\./ })).toHaveLength(2));
    // With no back-end preview the local example must use the pair's RAW, so the
    // template `{orig}` renders the RAW name, never the JPEG that sorts first.
    await waitFor(() => expect(exampleText()).toBe('A.ARW'));
  });

  it('passes the scan generation token with capture-time requests (IMPD5T)', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_scan') {
        return { files: scanned, truncated: false, generation: 42 };
      }
      if (command === 'session_ingest_capture_times') {
        return (args as { paths: string[] }).paths.map(() => ({
          time: '2026-10-01T09:00:00',
          subsec: null,
          dateSource: 'original'
        }));
      }
      return base(command, args);
    });
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('session_ingest_capture_times', expect.objectContaining({ generation: 42 }))
    );
  });

  it('retries paths whose capture-time batch was rejected as stale when a newer scan arrives (IMPD5T)', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    let scanCount = 0;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_scan') {
        scanCount++;
        return scanCount === 1
          ? { files: scanned, truncated: false, generation: 10 }
          : {
              files: [{ path: '/Volumes/CARD2/D.ARW', size: 1_000_000, duplicate: false }],
              truncated: false,
              generation: 11
            };
      }
      if (command === 'session_ingest_capture_times') {
        const { paths, generation } = args as { paths: string[]; generation: number };
        if (generation < 11) throw 'stale';
        return paths.map((path) => ({
          time: path.endsWith('C.ARW') ? '2026-10-01T09:00:00' : '2026-10-01T10:00:00',
          subsec: null,
          dateSource: 'original'
        }));
      }
      return base(command, args);
    });
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox', { name: /\.ARW$/ })).toHaveLength(3));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('session_ingest_capture_times', expect.objectContaining({ generation: 10 }))
    );
    drop(['/Volumes/CARD2']);
    await waitFor(() =>
      expect(screen.getAllByRole('checkbox', { name: /\.ARW$/ }).map((box) => box.getAttribute('aria-label'))).toEqual([
        'C.ARW',
        'A.ARW',
        'B.ARW',
        'D.ARW'
      ])
    );
  });

  it('keeps the newest scan generation when overlapping scans finish out of order (IMPD5T)', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    let finishFirst!: (value: unknown) => void;
    let scanCount = 0;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_scan') {
        scanCount++;
        if (scanCount === 1) {
          return await new Promise((resolve) => {
            finishFirst = resolve;
          });
        }
        return {
          files: [{ path: '/Volumes/CARD2/D.ARW', size: 1_000_000, duplicate: false }],
          truncated: false,
          generation: 21
        };
      }
      if (command === 'session_ingest_capture_times') {
        return (args as { paths: string[] }).paths.map(() => ({
          time: '2026-10-01T09:00:00',
          subsec: null,
          dateSource: 'original'
        }));
      }
      return base(command, args);
    });
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(finishFirst).toBeTypeOf('function'));
    drop(['/Volumes/CARD2']);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('session_ingest_capture_times', expect.objectContaining({ generation: 21 }))
    );
    finishFirst({ files: scanned, truncated: false, generation: 20 });
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        'session_ingest_capture_times',
        expect.objectContaining({
          paths: expect.arrayContaining(['/Volumes/CARD/DCIM/A.ARW']),
          generation: 21
        })
      )
    );
    expect(invoke).not.toHaveBeenCalledWith(
      'session_ingest_capture_times',
      expect.objectContaining({ generation: 20 })
    );
  });

  it("opens the ingest dialog with the dropped files' previews, and copies only the checked ones", async () => {
    const user = userEvent.setup();
    const navigate = await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(3));
    expect(invoke).toHaveBeenCalledWith('session_ingest_scan', {
      directory: '/jobs/Acme',
      paths: ['/Volumes/CARD/DCIM']
    });
    // Nothing is copied before the user confirms.
    expect(ingestCall()).toBeUndefined();
    expect(screen.getByRole('checkbox', { name: 'B.ARW' }).getAttribute('aria-checked')).toBe('false');
    await user.click(screen.getByRole('checkbox', { name: 'C.ARW' }));
    await user.click(screen.getByRole('button', { name: 'Copy 1 photo' }));
    await waitFor(() => expect(ingestCall()).toBeTruthy());
    expect(ingestCall()![1]).toMatchObject({
      directory: '/jobs/Acme',
      sources: ['/Volumes/CARD/DCIM/A.ARW'],
      folder: null
    });
    // The grid shows the capture folder, where the photographs appear as they are copied.
    expect(navigate).toHaveBeenLastCalledWith('/jobs/Acme/Capture');
    await waitFor(() => expect(toast.success).toHaveBeenCalled());
    expect(invoke).not.toHaveBeenCalledWith('session_album_add', expect.anything());
  });

  it('lays the dialog out as a scrolling grid beside a settings column, with the note in its own footer', async () => {
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(3));
    const dialog = document.querySelector('dialog.session-ingest-dialog')!;
    const form = dialog.querySelector('form.session-ingest-form')!;
    const body = form.querySelector(':scope > .session-ingest-body')!;
    const settings = screen.getByRole('group', { name: 'Import settings' });
    // Thumbnails and settings side by side; destination, naming and
    // metadata are collapsible sections of the settings column.
    expect(body.querySelector(':scope > .session-ingest-source .session-ingest-grid')).toBeTruthy();
    expect(settings.parentElement).toBe(body);
    expect(
      Array.from(settings.querySelectorAll(':scope > details.session-ingest-section')).map(
        (section) => section.querySelector('summary')!.textContent
      )
    ).toEqual(['Import destination', 'File naming', 'Metadata']);
    // The note and the import button: the form's last row, inside the
    // dialog, not in a scrolling area that could carry it over the dialog.
    const note = screen.getByText('You can keep editing during the import.');
    const footer = note.closest('.session-dialog-footer')!;
    expect(footer.parentElement).toBe(form);
    expect(form.lastElementChild).toBe(footer);
    expect(footer.contains(screen.getByRole('button', { name: 'Copy 2 photos' }))).toBe(true);
    expect(settings.contains(footer)).toBe(false);
  });

  it('Escape in the naming token list closes the list, not the import dialog', async () => {
    const user = userEvent.setup();
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(3));
    await user.click(screen.getByRole('button', { name: 'Add a naming token' }));
    const search = screen.getByRole('searchbox', { name: 'Search tokens' });
    search.focus();
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('searchbox', { name: 'Search tokens' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Copy 2 photos' })).toBeTruthy();
    // Escape with the focus moved back to the + Token button while the
    // list is open also closes only the list.
    await user.click(screen.getByRole('button', { name: 'Add a naming token' }));
    screen.getByRole('button', { name: 'Add a naming token' }).focus();
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('searchbox', { name: 'Search tokens' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Copy 2 photos' })).toBeTruthy();
    // A second Escape, from the dialog itself, closes it.
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Copy 2 photos' })).toBeNull());
  });

  it('shows a photograph large inside the dialog; Escape returns to the grid and keeps the dialog open', async () => {
    const user = userEvent.setup();
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(3));
    await user.dblClick(screen.getByRole('checkbox', { name: 'A.ARW' }));
    const view = screen.getByRole('region', { name: 'Large view' });
    expect(invoke).toHaveBeenCalledWith('session_ingest_preview', {
      path: '/Volumes/CARD/DCIM/A.ARW',
      maxSize: expect.any(Number)
    });
    await waitFor(() => expect(view.textContent).toContain('ISO 200 · 1/500 s · f/4 · 85 mm'));
    await user.keyboard('{ArrowRight}');
    expect(view.textContent).toContain('B.ARW');
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('region', { name: 'Large view' })).toBeNull();
    expect(document.querySelector('dialog')?.hasAttribute('open')).toBe(true);
    expect(screen.getAllByRole('checkbox')).toHaveLength(3);
    await waitFor(() => expect(document.activeElement?.getAttribute('aria-label')).toBe('B.ARW'));
    // The library's P/X/U flags do not act on the library behind the dialog.
    await user.keyboard('p');
    expect(invoke).not.toHaveBeenCalledWith('session_set_flag', expect.anything());
  });

  it('dropped onto an album: imports, then adds the photographs to that album', async () => {
    const user = userEvent.setup();
    await open();
    const row = document.createElement('button');
    row.dataset.albumDrop = 'album-7';
    row.dataset.albumName = 'Client picks';
    document.body.append(row);
    drop(['/Volumes/CARD/DCIM/A.ARW'], row);
    const label = await screen.findByLabelText('Add to album “Client picks” after import');
    expect((label as HTMLInputElement).checked).toBe(true);
    await user.click(screen.getByRole('button', { name: 'Copy 2 photos' }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('session_album_add', {
        directory: '/jobs/Acme',
        id: 'album-7',
        paths: ['/jobs/Acme/Capture/A.ARW', '/jobs/Acme/Capture/C.ARW']
      })
    );
  });

  it('a RAW+JPEG pair is one photograph: the JPEG is not counted, not added to the album, and can be imported separately', async () => {
    const user = userEvent.setup();
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_scan')
        return {
          files: [
            { path: '/Volumes/CARD/DCIM/A.ARW', size: 20_000_000, duplicate: false },
            { path: '/Volumes/CARD/DCIM/A.JPG', size: 5_000_000, duplicate: false },
            { path: '/Volumes/CARD/DCIM/C.ARW', size: 22_000_000, duplicate: false }
          ],
          truncated: false
        };
      if (command === 'session_ingest')
        return [
          {
            source: '/Volumes/CARD/DCIM/A.ARW',
            destination: '/jobs/Acme/Capture/A.ARW',
            skipped: false,
            error: null,
            companion: '/jobs/Acme/Capture/A.JPG',
            companion_of: null
          },
          {
            source: '/Volumes/CARD/DCIM/A.JPG',
            destination: '/jobs/Acme/Capture/A.JPG',
            skipped: false,
            error: null,
            companion: null,
            companion_of: '/jobs/Acme/Capture/A.ARW'
          },
          { source: '/Volumes/CARD/DCIM/C.ARW', destination: '/jobs/Acme/Capture/C.ARW', skipped: false, error: null }
        ];
      return base(command, args);
    });
    await open();
    const row = document.createElement('button');
    row.dataset.albumDrop = 'album-7';
    row.dataset.albumName = 'Client picks';
    document.body.append(row);
    drop(['/Volumes/CARD/DCIM'], row);
    const separate = await screen.findByLabelText('Import JPEGs next to RAW files as separate photos');
    expect((separate as HTMLInputElement).checked).toBe(false);
    await user.click(screen.getByRole('button', { name: 'Copy 3 photos' }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('session_album_add', {
        directory: '/jobs/Acme',
        id: 'album-7',
        paths: ['/jobs/Acme/Capture/A.ARW', '/jobs/Acme/Capture/C.ARW']
      })
    );
    expect(ingestCall()![1]).toMatchObject({ separateJpeg: false });
    await waitFor(() => expect(toast.success).toHaveBeenCalled());
    const message = vi.mocked(toast.success).mock.calls[0][0] as string;
    expect(message).toContain('2 photos copied');
    expect(message).toContain('1 JPEGs kept with their RAWs');
  });

  it('opening a library finishes its interrupted ingest; photographs waiting for their card are said, not resumed', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    let jobs = [
      { id: 'job-1', total: 5, open: 2, available: 2 },
      { id: 'job-2', total: 3, open: 3, available: 0 }
    ];
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_jobs') return jobs;
      if (command === 'session_ingest_resume') {
        jobs = [jobs[1]];
        return [
          { source: '/Volumes/CARD/DCIM/D.ARW', destination: '/jobs/Acme/Capture/D.ARW', skipped: false, error: null },
          {
            source: '/Volumes/CARD/DCIM/D.JPG',
            destination: '/jobs/Acme/Capture/D.JPG',
            skipped: false,
            error: null,
            companion_of: '/jobs/Acme/Capture/D.ARW'
          }
        ];
      }
      return base(command, args);
    });
    await open();
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('session_ingest_resume', { directory: '/jobs/Acme' }));
    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(
        'An interrupted import was finished: 1 photos · 1 JPEGs kept with their RAWs'
      )
    );
    // Under the activity centre's Needs attention, with Import now and Forget.
    await waitFor(() => expect(toast.warn).toHaveBeenCalled());
    const [text, options] = vi.mocked(toast.warn).mock.calls[0] as [string, NotifyOptions];
    expect(text).toMatch(/3 photos of an interrupted import wait for their card or drive/);
    await options.actions!.find((action) => action.label === 'Forget them')!.run();
    expect(invoke).toHaveBeenCalledWith('session_ingest_forget', { directory: '/jobs/Acme', id: 'job-2' });
  });

  it('the card connected later: Import now finishes the waiting ingest without opening the library again', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    let jobs = [{ id: 'job-2', total: 3, open: 3, available: 0 }];
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_jobs') return jobs;
      if (command === 'session_ingest_resume') {
        jobs = [];
        return [
          { source: '/Volumes/CARD/DCIM/F.ARW', destination: '/jobs/Acme/Capture/F.ARW', skipped: false, error: null }
        ];
      }
      return base(command, args);
    });
    await open();
    await waitFor(() => expect(toast.warn).toHaveBeenCalled());
    expect(invoke).not.toHaveBeenCalledWith('session_ingest_resume', expect.anything());
    const [, options] = vi.mocked(toast.warn).mock.calls[0] as [string, NotifyOptions];
    jobs = [{ id: 'job-2', total: 3, open: 3, available: 3 }];
    await act(async () => {
      await options.actions!.find((action) => action.label === 'Import now')!.run();
    });
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('session_ingest_resume', { directory: '/jobs/Acme' }));
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith('An interrupted import was finished: 1 photos'));
  });

  it('a resumed ingest reports its failures as an ingest does', async () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    let jobs = [{ id: 'job-1', total: 2, open: 2, available: 2 }];
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_jobs') return jobs;
      if (command === 'session_ingest_resume') {
        jobs = [];
        return [
          { source: '/Volumes/CARD/DCIM/D.ARW', destination: '/jobs/Acme/Capture/D.ARW', skipped: false, error: null },
          { source: '/Volumes/CARD/DCIM/E.ARW', destination: null, skipped: false, error: 'Cannot read source' }
        ];
      }
      return base(command, args);
    });
    await open();
    await waitFor(() => expect(toast.error).toHaveBeenCalled());
    expect(String(vi.mocked(toast.error).mock.calls[0][0])).toContain('Cannot read source');
    expect(toast.success).not.toHaveBeenCalled();
  });

  it('dropped onto a folder of the library: copies into that folder', async () => {
    const user = userEvent.setup();
    const navigate = await open();
    const row = document.createElement('div');
    row.dataset.folderDrop = '/jobs/Acme/Selects';
    document.body.append(row);
    drop(['/Volumes/CARD/DCIM'], row);
    await screen.findByRole('button', { name: 'Use Capture instead' });
    expect(screen.getAllByText('Acme / Selects').length).toBeGreaterThan(0);
    await user.click(screen.getByRole('button', { name: 'Copy 2 photos' }));
    await waitFor(() => expect(ingestCall()).toBeTruthy());
    expect(ingestCall()![1]).toMatchObject({ folder: '/jobs/Acme/Selects' });
    expect(navigate).toHaveBeenLastCalledWith('/jobs/Acme/Selects');
  });

  it('after the copy the grid shows the new photographs (Previous Import), unless the user moved on or opened a photograph meanwhile', async () => {
    const user = userEvent.setup();
    const shown = vi.fn();
    window.addEventListener(SHOW_PREVIOUS_IMPORT, shown);
    try {
      await open();
      drop(['/Volumes/CARD/DCIM']);
      await user.click(await screen.findByRole('button', { name: 'Copy 2 photos' }));
      await waitFor(() => expect(shown).toHaveBeenCalledTimes(1));

      // Another folder opened while the card was copying: the view stays there.
      const base = vi.mocked(invoke).getMockImplementation()!;
      vi.mocked(invoke).mockImplementation(async (command, args) => {
        if (command === 'session_ingest') useLibraryStore.setState({ currentFolderPath: '/jobs/Acme/Selects' });
        return base(command, args);
      });
      drop(['/Volumes/CARD/DCIM']);
      await user.click(await screen.findByRole('button', { name: 'Copy 2 photos' }));
      await waitFor(() => expect(vi.mocked(invoke).mock.calls.filter(([c]) => c === 'session_ingest')).toHaveLength(2));
      await act(async () => {});
      expect(shown).toHaveBeenCalledTimes(1);

      // A photograph opened in the Library's loupe while copying stays open.
      useLibraryStore.setState({ currentFolderPath: null });
      vi.mocked(invoke).mockImplementation(async (command, args) => {
        if (command === 'session_ingest') useUIStore.setState({ libraryLoupe: true });
        return base(command, args);
      });
      drop(['/Volumes/CARD/DCIM']);
      await user.click(await screen.findByRole('button', { name: 'Copy 2 photos' }));
      await waitFor(() => expect(vi.mocked(invoke).mock.calls.filter(([c]) => c === 'session_ingest')).toHaveLength(3));
      await act(async () => {});
      expect(shown).toHaveBeenCalledTimes(1);
    } finally {
      useUIStore.setState({ libraryLoupe: false });
      window.removeEventListener(SHOW_PREVIOUS_IMPORT, shown);
    }
  });

  // RATE2 (Lenovo WRATE2 set D): culling in the grid while the import ran,
  // its end switched to Previous Import and emptied the selection; every
  // rating key after it rated nothing.
  it('keeps the view of a user who works while the import runs and offers Show instead', async () => {
    const user = userEvent.setup();
    const shown = vi.fn();
    window.addEventListener(SHOW_PREVIOUS_IMPORT, shown);
    try {
      await open();
      const base = vi.mocked(invoke).getMockImplementation()!;
      // A tethered capture arriving while the card copies forms its own,
      // newer batch (only in the second half of this test).
      let captureDuringImport = false;
      vi.mocked(invoke).mockImplementation(async (command, args) => {
        if (command !== 'session_ingest') return base(command, args);
        // A rating key in the grid while the photographs are copied.
        document.body.dispatchEvent(new KeyboardEvent('keydown', { key: '3', code: 'Digit3', bubbles: true }));
        const results = (await base(command, args)) as { destination: string }[];
        newestBatch = captureDuringImport ? ['/jobs/Acme/Capture/TETHER_0001.ARW'] : results.map((r) => r.destination);
        return results;
      });
      drop(['/Volumes/CARD/DCIM']);
      await user.click(await screen.findByRole('button', { name: 'Copy 2 photos' }));
      await waitFor(() => expect(toast.success).toHaveBeenCalled());
      await act(async () => {});
      expect(shown).not.toHaveBeenCalled();
      const [content, options] = vi.mocked(toast.success).mock.calls.at(-1)!;
      expect(typeof content).toBe('function');
      const offer = options?.actions?.find((action) => action.label === 'Show');
      expect(offer).toBeTruthy();
      offer!.run();
      await waitFor(() => expect(shown).toHaveBeenCalledTimes(1));

      // Another library open: that import's Show opens nothing there.
      const library = useLibraryStore.getState().sessionDirectory;
      useLibraryStore.setState({ sessionDirectory: '/jobs/Other' });
      offer!.run();
      await act(async () => {});
      expect(shown).toHaveBeenCalledTimes(1);
      useLibraryStore.setState({ sessionDirectory: library });

      // A newer batch (a hot folder's or a tethered camera's capture): Show
      // would open other photographs, so it does nothing.
      const ours = newestBatch;
      newestBatch = ['/jobs/Acme/Hot/H0001.ARW'];
      offer!.run();
      await act(async () => {});
      expect(shown).toHaveBeenCalledTimes(1);
      newestBatch = ours;

      // Also when that capture began while the import still ran.
      captureDuringImport = true;
      vi.mocked(toast.success).mockClear();
      drop(['/Volumes/CARD/DCIM']);
      await user.click(await screen.findByRole('button', { name: 'Copy 2 photos' }));
      await waitFor(() => expect(toast.success).toHaveBeenCalled());
      const during = vi
        .mocked(toast.success)
        .mock.calls.at(-1)![1]
        ?.actions?.find((a) => a.label === 'Show');
      during!.run();
      await act(async () => {});
      expect(shown).toHaveBeenCalledTimes(1);
      captureDuringImport = false;

      // The next import withdraws the last one's Show.
      vi.mocked(toast.success).mockReturnValueOnce('import-show');
      drop(['/Volumes/CARD/DCIM']);
      await user.click(await screen.findByRole('button', { name: 'Copy 2 photos' }));
      await waitFor(() => expect(vi.mocked(invoke).mock.calls.filter(([c]) => c === 'session_ingest')).toHaveLength(3));
      drop(['/Volumes/CARD/DCIM']);
      await user.click(await screen.findByRole('button', { name: 'Copy 2 photos' }));
      await waitFor(() => expect(toast.dismiss).toHaveBeenCalledWith('import-show'));
    } finally {
      window.removeEventListener(SHOW_PREVIOUS_IMPORT, shown);
    }
  });

  it('a folder outside the library is not a destination: the drop goes to Capture', async () => {
    const user = userEvent.setup();
    await open();
    const row = document.createElement('div');
    row.dataset.folderDrop = '/Users/someone/Pictures';
    document.body.append(row);
    drop(['/Volumes/CARD/DCIM'], row);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(3));
    expect(screen.queryByRole('button', { name: 'Use Capture instead' })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Copy 2 photos' }));
    await waitFor(() => expect(ingestCall()).toBeTruthy());
    expect(ingestCall()![1]).toMatchObject({ folder: null });
  });

  it("more files dropped onto the open dialog join its list, keeping the user's choices", async () => {
    const user = userEvent.setup();
    await open();
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(3));
    await user.click(screen.getByRole('checkbox', { name: 'A.ARW' }));
    drop(['/Volumes/CARD2']);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(4));
    // A.ARW was listed already: it stays unchecked; the new D.ARW is checked.
    expect(screen.getByRole('checkbox', { name: 'A.ARW' }).getAttribute('aria-checked')).toBe('false');
    expect(screen.getByRole('checkbox', { name: 'D.ARW' }).getAttribute('aria-checked')).toBe('true');
    await user.click(screen.getByRole('button', { name: 'Copy 2 photos' }));
    await waitFor(() => expect(ingestCall()).toBeTruthy());
    expect(ingestCall()![1]).toMatchObject({ sources: ['/Volumes/CARD/DCIM/C.ARW', '/Volumes/CARD2/D.ARW'] });
  });

  it('in a catalog, a folder of its list on another drive is a destination, shown with its full path and drive', async () => {
    const user = userEvent.setup();
    lastSession = {
      ...summary,
      directory: '/Users/me/Main.catalog',
      manifest: { ...summary.manifest, name: 'Main', mode: 'catalog' }
    };
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === 'session_last' || command === 'session_summary') return lastSession;
      if (command === 'session_flags') return {};
      if (command === 'session_ingest_scan') return { files: scanned, truncated: false };
      if (command === 'session_ingest') return [];
      return { path: '/Users/me/Main.catalog', children: [] };
    });
    render(
      <ContextMenuProvider>
        <SessionWorkspace onNavigate={vi.fn(async () => {})} />
      </ContextMenuProvider>
    );
    await waitFor(() => expect(useLibraryStore.getState().sessionDirectory).toBe('/Users/me/Main.catalog'));
    await waitFor(() => expect(drag.handler).not.toBeNull());
    const row = document.createElement('div');
    row.dataset.folderDrop = '/Volumes/Shoots/2026/Day 2';
    document.body.append(row);
    drop(['/Volumes/CARD/DCIM'], row);
    await screen.findByText('/Volumes/Shoots/2026/Day 2');
    expect(screen.getByText('On the drive “Shoots”')).toBeTruthy();
    await user.click(screen.getByRole('button', { name: 'Copy 2 photos' }));
    await waitFor(() => expect(ingestCall()).toBeTruthy());
    expect(ingestCall()![1]).toMatchObject({ folder: '/Volumes/Shoots/2026/Day 2' });
  });

  it('“Import into this folder…” opens the dialog with that destination and no photographs yet', async () => {
    await open();
    act(() => {
      window.dispatchEvent(new CustomEvent('rawtonic-open-ingest', { detail: { folder: '/jobs/Acme/Selects' } }));
    });
    await screen.findByText('/jobs/Acme/Selects');
    expect(screen.getAllByText('Acme / Selects').length).toBeGreaterThan(0);
    expect(screen.queryAllByRole('checkbox')).toHaveLength(0);
    expect(invoke).not.toHaveBeenCalledWith('session_ingest_scan', expect.anything());
    expect(screen.getByText(/Drop photos or folders here/)).toBeTruthy();
  });

  it('does not open the ingest dialog over Synchronize Folder', async () => {
    await open();
    act(() => requestFolderSync(null));
    act(() => {
      drag.handler!({ payload: { type: 'enter', paths: ['/Volumes/CARD/DCIM'], position: { x: 10, y: 10 } } });
    });
    expect(document.querySelector('.session-drop-overlay')).toBeNull();
    drop(['/Volumes/CARD/DCIM']);
    expect(invoke).not.toHaveBeenCalledWith('session_ingest_scan', expect.anything());
  });

  it('a Cancel pressed before the ingest reached the backend copies nothing', async () => {
    const user = userEvent.setup();
    let arrive!: () => void;
    let hold = false;
    await open(
      vi.fn(() =>
        hold
          ? new Promise<void>((resolve) => {
              arrive = resolve;
            })
          : Promise.resolve()
      )
    );
    drop(['/Volumes/CARD/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(3));
    hold = true;
    await user.click(screen.getByRole('button', { name: 'Copy 2 photos' }));
    // The running import is in the activity centre, with Cancel.
    const slot = await waitFor(() => {
      const button = document.querySelector<HTMLButtonElement>('.activity-slot-button');
      expect(button).not.toBeNull();
      return button!;
    });
    await user.click(slot);
    await user.click(within(screen.getByRole('dialog', { name: 'Activity' })).getByRole('button', { name: 'Cancel' }));
    expect(invoke).toHaveBeenCalledWith('session_cancel_ingest');
    await act(async () => arrive());
    await waitFor(() => expect(document.querySelector('.activity-slot-button')).toBeNull());
    expect(ingestCall()).toBeUndefined();
  });

  it('without an open library nothing opens and nothing is copied', async () => {
    lastSession = null;
    await open();
    drop(['/Volumes/CARD/DCIM']);
    expect(toast.info).toHaveBeenCalled();
    expect(screen.queryAllByRole('checkbox')).toHaveLength(0);
    expect(invoke).not.toHaveBeenCalledWith('session_ingest_scan', expect.anything());
  });
});

describe('Copy or add where they are (catalogs)', () => {
  const catalog: SessionSummary = {
    ...summary,
    directory: '/Users/me/Main.catalog',
    manifest: { ...summary.manifest, name: 'Main', mode: 'catalog' }
  };
  const onCard = [
    { path: '/Volumes/EOS_DIGITAL/DCIM/100CANON/A.CR3', size: 30_000_000, duplicate: false, medium: 'card' }
  ];
  const onDrive = [
    { path: '/Volumes/Archive/2026/B.CR3', size: 30_000_000, duplicate: false, medium: 'disk' },
    { path: '/Volumes/Archive/2026/C.CR3', size: 30_000_000, duplicate: false, medium: 'disk' }
  ];
  beforeEach(() => {
    lastSession = catalog;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_last' || command === 'session_summary') return lastSession;
      if (command === 'session_flags') return {};
      if (command === 'session_ingest_scan')
        return {
          files: (args as { paths: string[] }).paths[0].includes('DCIM') ? onCard : onDrive,
          truncated: false
        };
      if (command === 'session_ingest') return [];
      return { path: '/Users/me/Main.catalog', children: [] };
    });
  });
  const radio = (name: RegExp) => screen.getByRole('radio', { name }) as HTMLInputElement;
  async function openCatalog() {
    const navigate = vi.fn(async () => {});
    render(
      <ContextMenuProvider>
        <SessionWorkspace onNavigate={navigate} />
      </ContextMenuProvider>
    );
    await waitFor(() => expect(useLibraryStore.getState().sessionDirectory).toBe('/Users/me/Main.catalog'));
    await waitFor(() => expect(drag.handler).not.toBeNull());
    return navigate;
  }

  it('photographs on a drive default to copy; adding externally is an explicit choice', async () => {
    const user = userEvent.setup();
    const navigate = await openCatalog();
    drop(['/Volumes/Archive/2026']);
    await waitFor(() => expect(radio(/Copy to/).checked).toBe(true));
    await user.click(radio(/Add where they are/));
    expect(screen.getByText(/stay where they are/)).toBeTruthy();
    // No naming or second copy for photographs that stay where they are.
    expect(screen.queryByText('Second copy')).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Add 2 photos' }));
    await waitFor(() => expect(ingestCall()).toBeTruthy());
    expect(ingestCall()![1]).toMatchObject({ mode: 'add', folder: null, sources: onDrive.map((f) => f.path) });
    expect(navigate).toHaveBeenLastCalledWith('/Volumes/Archive/2026');
  });

  it('adding photographs where they are never ejects their drive, even one counted as a card', async () => {
    // A drive with DCIM at its top is listed as a card; "Eject after the
    // import" was left on from an earlier card import.
    localStorage.setItem('rawtonic.ingestEjectAfter', '1');
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_ingest_cards') return [{ mountPoint: '/Volumes/Archive', name: 'Archive' }];
      if (command === 'session_eject_card') return null;
      if (command === 'session_ingest')
        return (args as { sources: string[] }).sources.map((source) => ({ source, destination: source }));
      return base(command, args);
    });
    const user = userEvent.setup();
    try {
      await openCatalog();
      drop(['/Volumes/Archive/2026']);
      await waitFor(() => expect(radio(/Copy to/).checked).toBe(true));
      await user.click(radio(/Add where they are/));
      await user.click(screen.getByRole('button', { name: 'Add 2 photos' }));
      await waitFor(() => expect(ingestCall()).toBeTruthy());
      expect(ingestCall()![1]).toMatchObject({ mode: 'add' });
      await waitFor(() => expect(screen.queryByRole('button', { name: 'Add 2 photos' })).toBeNull());
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(vi.mocked(invoke).mock.calls.some(([command]) => command === 'session_eject_card')).toBe(false);
    } finally {
      localStorage.removeItem('rawtonic.ingestEjectAfter');
    }
  });

  it('photographs on a card are copied; adding them is disabled with the reason', async () => {
    const user = userEvent.setup();
    await openCatalog();
    drop(['/Volumes/EOS_DIGITAL/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(1));
    expect(radio(/Copy to/).checked).toBe(true);
    expect(radio(/Add where they are/).disabled).toBe(true);
    expect(screen.getAllByText(/must be copied off it/).length).toBeGreaterThan(0);
    await user.click(screen.getByRole('button', { name: 'Copy 1 photo' }));
    await waitFor(() => expect(ingestCall()).toBeTruthy());
    expect(ingestCall()![1]).toMatchObject({ mode: 'copy' });
  });

  it('is recomputed when the sources change: a card added to drive photographs switches to copy', async () => {
    const user = userEvent.setup();
    await openCatalog();
    drop(['/Volumes/Archive/2026']);
    await waitFor(() => expect(radio(/Copy to/).checked).toBe(true));
    await user.click(radio(/Add where they are/));
    drop(['/Volumes/EOS_DIGITAL/DCIM']);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(3));
    expect(radio(/Copy to/).checked).toBe(true);
    expect(radio(/Add where they are/).disabled).toBe(true);
    // The user's own choice is not kept across a new dialog either.
    await user.click(screen.getByRole('button', { name: 'Close' }));
    drop(['/Volumes/Archive/2026']);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(2));
    expect(radio(/Copy to/).checked).toBe(true);
  });

  it('a drop onto a folder copies into it', async () => {
    await openCatalog();
    const row = document.createElement('div');
    row.dataset.folderDrop = '/Volumes/Shoots/2026';
    document.body.append(row);
    drop(['/Volumes/Archive/2026'], row);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(2));
    expect(radio(/Copy to/).checked).toBe(true);
    expect(radio(/Add where they are/).disabled).toBe(false);
  });

  it('a session has no switch: it always copies', async () => {
    lastSession = summary;
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === 'session_last' || command === 'session_summary') return summary;
      if (command === 'session_flags') return {};
      if (command === 'session_ingest_scan') return { files: onDrive, truncated: false };
      return { path: '/jobs/Acme', children: [] };
    });
    await open();
    drop(['/Volumes/Archive/2026']);
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(2));
    expect(screen.queryAllByRole('radio')).toHaveLength(0);
    expect(screen.getByRole('button', { name: 'Copy 2 photos' })).toBeTruthy();
  });
});

describe('Folders › Add Folder… (G39 AF)', () => {
  const catalog: SessionSummary = {
    ...summary,
    directory: '/Users/me/Main.catalog',
    manifest: { ...summary.manifest, name: 'Main', mode: 'catalog' }
  };
  const files = ['/Volumes/Archive/2026/B.CR3', '/Volumes/Archive/2026/day2/C.CR3'];
  const respond = (library: SessionSummary) =>
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === 'session_last' || command === 'session_summary') return library;
      if (command === 'session_flags') return {};
      if (command === 'catalog_add_folder_scan')
        return { files, photographs: 2, companions: 0, registered: 1, unreadable: [], owned: [], truncated: false };
      if (command === 'session_ingest_scan')
        return {
          files: files.map((path) => ({ path, size: 1, duplicate: false, medium: 'disk' })),
          truncated: false
        };
      if (command === 'session_ingest')
        return (args as { sources: string[] }).sources.map((source) => ({
          source,
          destination: source,
          skipped: false,
          error: null
        }));
      return { path: library.directory, children: [] };
    });

  it('in a catalog, shows the folder and registers its photographs where they are, as one ingest', async () => {
    const user = userEvent.setup();
    lastSession = catalog;
    respond(catalog);
    const navigate = vi.fn(async () => {});
    render(
      <ContextMenuProvider>
        <SessionWorkspace onNavigate={navigate} />
      </ContextMenuProvider>
    );
    await waitFor(() => expect(useLibraryStore.getState().sessionDirectory).toBe('/Users/me/Main.catalog'));
    const show = vi.fn(async () => {});
    act(() => {
      expect(requestAddFolder({ folder: '/Volumes/Archive/2026', show })).toBe(true);
    });
    await screen.findByText('2 photos to add');
    expect(screen.getByText('1 file already in the catalog is skipped.')).toBeTruthy();
    await user.click(screen.getByRole('button', { name: 'Add 2 photos' }));
    await waitFor(() => expect(ingestCall()).toBeTruthy());
    expect(show).toHaveBeenCalled();
    expect(ingestCall()![1]).toMatchObject({
      directory: '/Users/me/Main.catalog',
      mode: 'add',
      sources: files,
      folder: null,
      separateJpeg: false,
      metadata: null,
      album: null
    });
    expect(navigate).toHaveBeenLastCalledWith('/Volumes/Archive/2026');
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith('2 photos added'));
  });

  it('JPEGs joining RAWs already in the catalog keep the folder shown (no Previous Import)', async () => {
    const user = userEvent.setup();
    lastSession = catalog;
    respond(catalog);
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === 'session_last' || command === 'session_summary') return catalog;
      if (command === 'session_flags') return {};
      if (command === 'catalog_add_folder_scan')
        return {
          files: ['/Volumes/Archive/A.NEF', '/Volumes/Archive/A.JPG'],
          photographs: 0,
          companions: 1,
          registered: 1,
          unreadable: [],
          owned: [],
          truncated: false
        };
      if (command === 'session_ingest')
        return [
          { source: '/Volumes/Archive/A.NEF', destination: '/Volumes/Archive/A.NEF', skipped: true, error: null },
          {
            source: '/Volumes/Archive/A.JPG',
            destination: '/Volumes/Archive/A.JPG',
            skipped: false,
            error: null,
            companion_of: '/Volumes/Archive/A.NEF'
          }
        ];
      return { path: catalog.directory, children: [] };
    });
    render(
      <ContextMenuProvider>
        <SessionWorkspace onNavigate={vi.fn(async () => {})} />
      </ContextMenuProvider>
    );
    await waitFor(() => expect(useLibraryStore.getState().sessionDirectory).toBe('/Users/me/Main.catalog'));
    const shown = vi.fn();
    window.addEventListener(SHOW_PREVIOUS_IMPORT, shown);
    act(() => {
      requestAddFolder({ folder: '/Volumes/Archive', show: async () => {} });
    });
    await user.click(await screen.findByRole('button', { name: 'Keep the JPEGs with their RAWs' }));
    await waitFor(() => expect(ingestCall()).toBeTruthy());
    await waitFor(() => expect(toast.success).toHaveBeenCalled());
    expect(shown).not.toHaveBeenCalled();
    window.removeEventListener(SHOW_PREVIOUS_IMPORT, shown);
  });

  it('in a project, the folder is only shown; Copy into this session… opens the verified copy import', async () => {
    const user = userEvent.setup();
    respond(summary);
    await open();
    const show = vi.fn(async () => {});
    act(() => {
      requestAddFolder({ folder: '/Volumes/Archive/2026', show });
    });
    await screen.findByText(/sessions keep their own files/);
    await user.click(screen.getByRole('button', { name: 'Copy into this session…' }));
    await waitFor(() => expect(screen.getAllByRole('checkbox')).toHaveLength(2));
    expect(screen.getByRole('button', { name: 'Copy 2 photos' })).toBeTruthy();
    expect(show).not.toHaveBeenCalled();
    expect(vi.mocked(invoke).mock.calls.some(([command]) => command === 'catalog_add_folder_scan')).toBe(false);
  });
});

describe('Memory cards (IMPD)', () => {
  const card = { mountPoint: '/Volumes/CARD', name: 'CARD' };
  const withCards = () => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) =>
      command === 'session_ingest_cards' ? [card] : command === 'session_eject_card' ? null : base(command, args)
    );
  };
  const insert = () =>
    act(() => {
      events.get('card-inserted')!({ payload: card });
    });

  it('an inserted card opens the import with the card as its source, once, and not when the preference is off', async () => {
    withCards();
    await open();
    await waitFor(() => expect(events.has('card-inserted')).toBe(true));
    insert();
    await waitFor(() => expect(screen.getByRole('checkbox', { name: 'A.ARW' })).toBeTruthy());
    expect(
      vi
        .mocked(invoke)
        .mock.calls.filter(([command]) => command === 'session_ingest_scan')
        .map(([, a]) => a)
    ).toEqual([{ directory: '/jobs/Acme', paths: ['/Volumes/CARD'] }]);
    // Listed as a source, shown as the one in use.
    await waitFor(() => expect(screen.getByRole('button', { name: 'CARD' }).getAttribute('aria-pressed')).toBe('true'));
    // A second insertion while the dialog is open does not start again.
    insert();
    expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === 'session_ingest_scan')).toHaveLength(1);
  });

  it('does not open over another dialog of the app', async () => {
    withCards();
    await open();
    await waitFor(() => expect(events.has('card-inserted')).toBe(true));
    const other = document.createElement('div');
    other.setAttribute('aria-modal', 'true');
    document.body.appendChild(other);
    insert();
    expect(screen.queryByRole('checkbox', { name: 'A.ARW' })).toBeNull();
    other.remove();
  });

  it('does nothing with the preference off', async () => {
    withCards();
    useSettingsStore.setState({ appSettings: { openImportOnCard: false } as AppSettings });
    await open();
    await waitFor(() => expect(events.has('card-inserted')).toBe(true));
    insert();
    expect(screen.queryByRole('checkbox', { name: 'A.ARW' })).toBeNull();
  });

  it('sends the ratings with the import and ejects the card only after every photograph came off it', async () => {
    withCards();
    const user = userEvent.setup();
    await open();
    await waitFor(() => expect(events.has('card-inserted')).toBe(true));
    insert();
    const tile = await screen.findByRole('checkbox', { name: 'A.ARW' });
    tile.focus();
    await user.keyboard('4');
    await user.click(await screen.findByRole('checkbox', { name: 'Eject CARD after the import' }));
    await user.click(screen.getByRole('button', { name: 'Copy 2 photos' }));
    await waitFor(() => expect(ingestCall()).toBeTruthy());
    expect(ingestCall()![1]).toMatchObject({
      sources: ['/Volumes/CARD/DCIM/A.ARW', '/Volumes/CARD/DCIM/C.ARW'],
      metadata: { ratings: { '/Volumes/CARD/DCIM/A.ARW': 4 } }
    });
    await waitFor(() =>
      expect(vi.mocked(invoke).mock.calls.find(([command]) => command === 'session_eject_card')?.[1]).toEqual({
        mountPoint: '/Volumes/CARD'
      })
    );
  });
});
