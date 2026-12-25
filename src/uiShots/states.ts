// Every dialog and panel state of the UI-shots harness. A state is reached the way a person
// reaches it where that is cheap (a click on the real control, an app command of the menu bar),
// else by setting the store the control sets. `settings` are the preferences the app starts with.
import { Panel } from '../components/ui/AppProperties';
import { notify } from '../activity/notify';
import { useActivityStore } from '../store/useActivityStore';
import { useExportCollisionStore } from '../store/useExportCollisionStore';
import { useCopySettingsDialog } from '../components/studio/CopySettingsDialog';
import { INITIAL_ADJUSTMENTS, INITIAL_MASK_CONTAINER } from '../utils/adjustments';
import { createSubMask } from '../utils/maskUtils';
import { Mask, SubMaskMode } from '../components/panel/right/Masks';
import { fileSources, handlers } from './mockIpc';
import { useUpdateStore } from '../store/useUpdateStore';
import {
  openDevelop,
  click,
  clickKey,
  command,
  openPreferences,
  rightClick,
  selectPhotos,
  stores,
  tr,
  typeInto,
  wait,
  waitFor,
  find,
  press
} from './ctx';
import type { MockLibrary } from './defaultHandlers';
import type { WaveformData } from '../components/ui/AppProperties';
import { useSamplePointsStore } from '../utils/samplePoints';
import { useScopePointerStore } from '../utils/scopeSamples';

export interface UiState {
  id: string;
  group: string;
  settings?: Record<string, unknown>;
  /** The library the app restores at start (default: a 48-photo session; null: none, first run). */
  library?: MockLibrary | null;
  /** English test texts the state injects itself (not interface text): the translation check skips them. */
  fixtures?: string[];
  /** Backend answers the app needs from its first request on (set before it starts). */
  prepare?(): void;
  setup(): Promise<void>;
}

/** Scopes of an sRGB frame: the vectorscope's targets, skin line and range,
 * and a rim gauge lit in the red and blue directions. */
const VECTORSCOPE_FIXTURE: WaveformData = {
  width: 256,
  height: 256,
  luma: '',
  rgb: '',
  parade: '',
  vectorscope: '',
  vectorscopeTargets: [
    { name: 'R', percent: 75, x: 110.8, y: 53.0 },
    { name: 'Yl', percent: 75, x: 53.0, y: 121.1 },
    { name: 'G', percent: 75, x: 70.2, y: 196.1 },
    { name: 'Cy', percent: 75, x: 145.2, y: 203.0 },
    { name: 'B', percent: 75, x: 203.0, y: 134.9 },
    { name: 'Mg', percent: 75, x: 185.8, y: 59.9 },
    { name: 'R', percent: 100, x: 105.1, y: 28.0 },
    { name: 'Yl', percent: 100, x: 28.0, y: 118.8 },
    { name: 'G', percent: 100, x: 50.9, y: 218.8 },
    { name: 'Cy', percent: 100, x: 150.9, y: 228.0 },
    { name: 'B', percent: 100, x: 228.0, y: 137.2 },
    { name: 'Mg', percent: 100, x: 205.1, y: 37.2 }
  ],
  skinLineDegrees: 123,
  skinRange: { fromDegrees: 121, toDegrees: 133, radius: 42 },
  vectorscopeZoom: 1,
  rimClipping: Array.from({ length: 72 }, (_, bin) => (bin >= 19 && bin <= 21 ? 0.004 : bin === 70 ? 0.0002 : 0))
};

const none = async () => {};
const state = (group: string, id: string, setup: () => Promise<void>, rest: Partial<UiState> = {}): UiState => ({
  group,
  id,
  setup,
  ...rest
});

/** The six tool tabs of Develop (Adjust, Color, Detail, Crop, Retouch, Layers). */
const developTabs = () => [
  ...(
    [...document.querySelectorAll('nav')].find((n) => n.querySelectorAll('button').length === 6) ?? document.body
  ).querySelectorAll<HTMLElement>('button')
];

/** The session menu (the library's name in the bar), then one of its items. */
async function sessionMenu(key: string): Promise<void> {
  await click('button[aria-haspopup=menu]');
  await click('.rawtonic-menu-item, [role=menuitem]', tr(key));
  await wait(600);
}

/** Sets a range input through the browser's own setter, so that React sees the change. */
async function setRange(position: 'min' | 'max'): Promise<void> {
  const tileWidth = () => document.querySelector('[role=option]')?.getBoundingClientRect().width ?? 0;
  const before = tileWidth();
  const slider = (await waitFor(() => find('input[type=range]'), 'size slider')) as HTMLInputElement;
  const value = position === 'min' ? slider.min : slider.max;
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(slider, value);
  slider.dispatchEvent(new Event('input', { bubbles: true }));
  slider.dispatchEvent(new Event('change', { bubbles: true }));
  await wait(600);
  const after = tileWidth();
  if (position === 'min' ? !(after < before) : !(after > before))
    throw new Error(`UI shots: the grid did not follow the size slider (tile ${before} → ${after} px)`);
}

const LAYER_FIXTURES = ['Sky', 'Subject', 'Dodge', 'Radial', 'Linear'];

/** Develop's Layers tab with three layers, Dodge (two components) selected; `hidden` hides Subject and Dodge's second component. */
async function openLayers(hidden = false): Promise<void> {
  await openDevelop(Panel.Adjustments);
  // Dodge has two components, so its rows (and the second one's mode button) are shown.
  const size = { width: 6000, height: 4000 };
  const components = [createSubMask(Mask.Radial, size), createSubMask(Mask.Linear, size, SubMaskMode.Subtractive)];
  if (hidden) components[1] = { ...components[1], visible: false };
  const layers = ['Sky', 'Subject', 'Dodge'].map((name, i) => ({
    ...structuredClone(INITIAL_MASK_CONTAINER),
    id: `m${i}`,
    name,
    visible: !(hidden && name === 'Subject'),
    subMasks: name === 'Dodge' ? components : []
  }));
  const adjustments = stores.editor.getState().adjustments;
  stores.editor.setState({ adjustments: { ...adjustments, masks: layers } as never });
  const tabs = developTabs();
  tabs[5]?.click();
  await wait(700);
  // Select Dodge as a person does: its component rows show under it.
  await clickKey('button', 'studio.develop.layers.select', { name: 'Dodge' });
  await wait(400);
}

/** Develop's Adjust tab with White balance and the effects switched off. */
async function openSectionsOff(): Promise<void> {
  await openDevelop(Panel.Adjustments);
  const adjustments = stores.editor.getState().adjustments;
  stores.editor.setState({
    adjustments: {
      ...adjustments,
      sectionVisibility: { ...adjustments.sectionVisibility, whiteBalance: false, effects: false }
    } as never
  });
  await wait(400);
}

const PREFERENCE_PAGES = [
  'general',
  'interface',
  'processing',
  'developDefaults',
  'previews',
  'storage',
  'tethering',
  'shortcuts',
  'about'
];

export const STATES: UiState[] = [
  // ── Start
  state('Start', 'first-run', none, { library: null }),
  state('Start', 'first-run-tools-right', none, { library: null, settings: { studioToolLayout: 'right' } }),

  // ── Library
  state('Library', 'library-grid', none),
  state('Library', 'library-empty-folder', none, { library: { mode: 'session', photos: 0 } }),
  state('Library', 'library-catalog', none, { library: { mode: 'catalog', photos: 48 } }),
  state('Library', 'library-selected', () => selectPhotos(1)),
  state('Library', 'library-multi-selected', () => selectPhotos(5)),
  state('Library', 'library-search-text', async () => {
    const input = await waitFor(() => find('input[type=search], input[type=text]'), 'search box');
    await typeInto(input as HTMLInputElement, 'DSC_100');
  }),
  state('Library', 'library-search-no-match', async () => {
    const input = await waitFor(() => find('input[type=search], input[type=text]'), 'search box');
    await typeInto(input as HTMLInputElement, 'nothing like this');
  }),
  state('Library', 'library-context-menu', async () => {
    await rightClick(await waitFor(() => find('[role=option]'), 'a photo tile'));
  }),

  // ── Session bar and library dialogs
  state('Session', 'session-menu', async () => {
    await click('button[aria-haspopup=menu]');
  }),
  state('Session', 'import-dialog', () => clickKey('button', 'session.bar.ingest')),
  // Tokens with a separator between them, on one line, and the counter's fields.
  ...(['{date}_{orig_base}', '{date}_{job}_{seq:4}'] as const).map((template, i) =>
    state('Session', i ? 'import-naming-counter' : 'import-naming-date', async () => {
      await clickKey('button', 'session.bar.ingest');
      const code = await waitFor(() => find('.naming-code input'), 'the format code');
      await typeInto(code as HTMLInputElement, template);
      if (i) return;
      const tops = [...document.querySelectorAll('.naming-chip')].map((chip) => chip.getBoundingClientRect().top);
      if (tops.length !== 2 || tops[0] !== tops[1]) throw new Error(`date and name are not on one line (${tops})`);
    })
  ),
  state('Session', 'hot-folder', () => clickKey('button', 'session.bar.hotFolder')),
  state('Session', 'tether-panel', () => clickKey('button', 'session.bar.tether')),
  state('Session', 'new-library', () => command('new_session')),
  state('Session', 'catalog-export', async () => {
    await selectPhotos(3);
    await sessionMenu('session.catalogExport.menu');
    // The dialog's default once the ownership report is in: the photos' originals are included.
    await waitFor(
      () => document.querySelector('input[type=checkbox]:checked'),
      'the default of Include original files'
    );
  }),
  state('Session', 'catalog-import', () => sessionMenu('session.catalogImport.menu'), {
    library: { mode: 'catalog', photos: 48 }
  }),
  state('Session', 'library-transfer', () => sessionMenu('session.transfer.transfer')),
  state('Session', 'library-backup', () => sessionMenu('session.transfer.backup')),
  state('Session', 'library-restore', () => sessionMenu('session.transfer.restore')),
  state('Session', 'library-sync', () => sessionMenu('session.sync.menuLibrary')),
  state('Session', 'library-folders', () => sessionMenu('session.folders.menu')),

  state(
    'Session',
    'session-menu-catalog',
    async () => {
      await click('button[aria-haspopup=menu]');
    },
    { library: { mode: 'catalog', photos: 48 } }
  ),

  // ── Library panels
  state('Library', 'library-metadata-browser', async () => {
    await clickKey('button', 'studio.library.metadataFilter.button');
    await wait(500);
  }),
  state('Library', 'library-grid-compact', () => setRange('min')),
  state('Library', 'library-grid-large', () => setRange('max')),
  state('Library', 'library-left-panel-hidden', () => command('toggle_left_panel')),

  // ── Notices and the activity centre
  state('Notices', 'toast-success', async () => {
    await notify.success('Exported 3 photos to /Users/anna/Pictures/Output', { autoClose: false });
    await wait(500);
  }),
  state(
    'Notices',
    'activity-centre',
    async () => {
      notify.error('Could not write the sidecar of DSC_1001.nef: the disk is full.', { autoClose: false });
      notify.info('Preparing previews: 12 of 48', { autoClose: false });
      await wait(500);
      await command('show_activity');
    },
    { fixtures: ['the disk is full', 'Preparing previews'] }
  ),

  state(
    'Notices',
    'privacy-notice',
    async () => {
      await wait(300);
    },
    {
      prepare: () => {
        handlers.privacy_notice_pending = () => true;
      }
    }
  ),
  state(
    'Notices',
    'update-offer',
    async () => {
      useUpdateStore.setState({
        update: {
          version: '1.4.0',
          releaseUrl: 'https://example.invalid/release',
          appImage: false,
          downloadUrl: 'https://example.invalid/Rawtonic.dmg',
          assetName: 'Rawtonic.dmg',
          assetSize: 96_000_000,
          notes: '## New\n- Faster grid\n- Fixes',
          inApp: true,
          fallback: null
        },
        checked: true
      });
      await wait(500);
    },
    { fixtures: ['1.4.0'] }
  ),
  state('Notices', 'update-downloading', async () => {
    useUpdateStore.setState({
      update: {
        version: '1.4.0',
        releaseUrl: 'https://example.invalid/release',
        appImage: false,
        downloadUrl: 'https://example.invalid/Rawtonic.dmg',
        assetName: 'Rawtonic.dmg',
        assetSize: 96_000_000,
        notes: '',
        inApp: true,
        fallback: null
      },
      installVersion: '1.4.0',
      install: { phase: 'downloading', downloaded: 41_000_000, total: 96_000_000 },
      checked: true
    });
    await wait(500);
  }),
  state('Notices', 'update-failed', async () => {
    useUpdateStore.setState({
      update: {
        version: '1.4.0',
        releaseUrl: 'https://example.invalid/release',
        appImage: false,
        downloadUrl: 'https://example.invalid/Rawtonic.dmg',
        assetName: 'Rawtonic.dmg',
        assetSize: 96_000_000,
        notes: '',
        inApp: true,
        fallback: null
      },
      installVersion: '1.4.0',
      install: { phase: 'failed', failure: { kind: 'signature' } as never, during: 'download' },
      checked: true
    });
    await wait(500);
  }),
  state('Notices', 'camera-help', async () => {
    stores.ui.getState().setCameraHelp({ path: '/Demo/Session/Capture/DSC_1000.nef', reason: 'unreadable' });
    await wait(500);
  }),

  // ── Modals of the app
  state(
    'Modals',
    'confirm-delete',
    async () => {
      stores.ui.getState().setUI({
        confirmModalState: {
          isOpen: true,
          title: 'Delete photos',
          message: 'Move 3 photos to the Trash folder of this session? You can restore them from there.',
          confirmText: 'Move to Trash',
          confirmVariant: 'destructive',
          cancelText: 'Cancel'
        }
      });
      await wait(400);
    },
    { fixtures: ['Delete photos', 'Move 3 photos', 'Move to Trash', 'Cancel'] }
  ),
  state(
    'Modals',
    'confirm-three-buttons',
    async () => {
      stores.ui.getState().setUI({
        confirmModalState: {
          isOpen: true,
          title: 'Unsaved changes',
          message: 'Settings were changed since the last save.',
          confirmText: 'Save',
          secondaryText: "Don't save",
          cancelText: 'Cancel'
        }
      });
      await wait(400);
    },
    { fixtures: ['Unsaved changes', 'Settings were changed', 'Save', 'Cancel'] }
  ),
  state('Modals', 'create-folder', async () => {
    stores.ui.getState().setUI({ isCreateFolderModalOpen: true, folderActionTarget: '/Demo/Session/Capture' });
    await wait(400);
  }),
  state('Modals', 'rename-folder', async () => {
    stores.ui.getState().setUI({ isRenameFolderModalOpen: true, folderActionTarget: '/Demo/Session/Capture' });
    await wait(400);
  }),
  state('Modals', 'rename-file', async () => {
    await selectPhotos(1);
    stores.ui
      .getState()
      .setUI({ isRenameFileModalOpen: true, renameTargetPaths: ['/Demo/Session/Capture/DSC_1000.nef'] });
    await wait(400);
  }),
  state('Modals', 'collage', async () => {
    stores.ui.getState().setUI({
      collageModalState: {
        isOpen: true,
        sourceImages: ['DSC_1000.nef', 'DSC_1001.nef', 'DSC_1002.nef', 'DSC_1003.nef'].map((n) => ({
          path: `/Demo/Session/Capture/${n}`
        }))
      }
    });
    await wait(500);
  }),
  state('Modals', 'merge-hdr', async () => {
    stores.ui.getState().setUI({
      mergeModalState: {
        error: null,
        isOpen: true,
        isProcessing: false,
        job: null,
        kind: 'hdr',
        overlayBase64: null,
        previewBase64: null,
        progressMessage: null,
        report: null,
        sourcePaths: ['DSC_1000.nef', 'DSC_1001.nef', 'DSC_1002.nef'].map((n) => `/Demo/Session/Capture/${n}`)
      }
    });
    await wait(500);
  }),
  state('Modals', 'merge-error', async () => {
    stores.ui.getState().setUI({
      mergeModalState: {
        error: 'The photos cannot be aligned: too little overlap between DSC_1001.nef and DSC_1002.nef.',
        isOpen: true,
        isProcessing: false,
        job: null,
        kind: 'panorama',
        overlayBase64: null,
        previewBase64: null,
        progressMessage: null,
        report: null,
        sourcePaths: ['DSC_1000.nef', 'DSC_1001.nef', 'DSC_1002.nef'].map((n) => `/Demo/Session/Capture/${n}`)
      }
    });
    await wait(500);
  }),
  state('Modals', 'export-collision', async () => {
    void useExportCollisionStore.getState().ask({
      total: 12,
      unchangedOwn: { count: 4, names: ['DSC_1000.jpg', 'DSC_1001.jpg'] },
      changedOwn: { count: 5, names: ['DSC_1002.jpg'] },
      other: { count: 3, names: ['holiday.jpg'] },
      originals: 1
    });
    await wait(400);
  }),
  state('Modals', 'copy-settings', async () => {
    await selectPhotos(1);
    useCopySettingsDialog.getState().open({
      mode: 'copy',
      source: {
        path: '/Demo/Session/Capture/DSC_1000.nef',
        isRaw: true,
        adjustments: {
          ...structuredClone(INITIAL_ADJUSTMENTS),
          exposure: 0.7,
          contrast: 20,
          saturation: -10,
          masks: [{ ...structuredClone(INITIAL_MASK_CONTAINER), id: 'a', name: 'Sky', subMasks: [] }]
        } as never
      },
      targets: [],
      remembered: [],
      rememberedLayers: [],
      onChoose: () => {}
    });
    await wait(500);
  }),

  // ── Develop tabs
  ...['Adjust', 'Color', 'Detail', 'Crop', 'Retouch', 'Layers'].map((name, index) =>
    state('Develop', `develop-tab-${name.toLowerCase()}`, async () => {
      await openDevelop(Panel.Adjustments);
      const tabs = developTabs();
      if (!tabs[index]) throw new Error(`no Develop tab ${index}`);
      tabs[index].click();
      await wait(600);
    })
  ),

  // ── Commands that open a dialog
  state('Dialogs', 'command-palette', async () => {
    await command('command_palette');
  }),
  state('Dialogs', 'duplicates', () => command('find_duplicates')),
  state('Dialogs', 'proof-sheet', async () => {
    await selectPhotos(6);
    await command('proof_sheet');
  }),
  state('Dialogs', 'shift-capture-time', async () => {
    await selectPhotos(4);
    await command('shift_capture_time');
  }),
  state('Dialogs', 'auto-stack', async () => {
    await selectPhotos(6);
    await command('auto_stack');
  }),
  state('Dialogs', 'report-problem', () => command('report_problem')),
  state('Dialogs', 'export-dialog', async () => {
    await selectPhotos(3);
    await command('toggle_export');
  }),
  state(
    'Dialogs',
    'export-dialog-notice',
    async () => {
      // A notice and the activity panel raised while the modal Export dialog is open (TOPL1):
      // both must show above it.
      await selectPhotos(3);
      await command('toggle_export');
      await notify.info('DSC_1001.nefx cannot be opened: this file format is not supported yet.', { autoClose: false });
      await wait(300);
      // As a finished background task does (useTauriListeners): the toolbar button and the
      // shortcut are blocked behind the modal.
      useActivityStore.getState().setOpen(true);
    },
    { fixtures: ['cannot be opened'] }
  ),

  // ── Develop
  state('Develop', 'develop-adjust', () => openDevelop(Panel.Adjustments)),
  state('Develop', 'develop-sample-points', async () => {
    // Sample points: their readings come from the native side's scope frame.
    const readings = [
      { rgb: [214, 160, 128], luma: 172, vector: [114, 104], srgb: [214, 160, 128], lab: [69.5, 15.6, 22.9] },
      { rgb: [48, 92, 160], luma: 86, vector: [156, 150], srgb: [48, 92, 160], lab: [39.4, 4.2, -40.1] },
      { rgb: [250, 244, 236], luma: 245, vector: [126, 126], srgb: [250, 244, 236], lab: [96.3, 0.6, 3.5] }
    ];
    handlers.sample_scope_points = (args) => ({
      generation: 1,
      samples: ((args?.points as unknown[]) ?? []).map((_, i) => readings[i % readings.length])
    });
    await openDevelop(Panel.Adjustments);
    const photo = stores.editor.getState().selectedImage?.path ?? '';
    for (const [x, y] of [
      [0.3, 0.4],
      [0.6, 0.2],
      [0.8, 0.7]
    ])
      useSamplePointsStore.getState().add(photo, x, y);
    stores.editor.setState({
      isWaveformVisible: true,
      activeWaveformChannel: 'vectorscope',
      waveform: VECTORSCOPE_FIXTURE,
      scopesGeneration: 1
    });
    await wait(400);
  }),
  state('Develop', 'develop-scopes-vectorscope', async () => {
    await openDevelop(Panel.Adjustments);
    const settings = stores.settings.getState().appSettings;
    if (settings) stores.settings.setState({ appSettings: { ...settings, vectorscopeSkinRange: true } });
    // Serve a blank scope PNG so the ring takes the same load path as in the app.
    const id = '1b5f2c1e-8d3a-4f6b-9c2d-7e1a3b5c9d0f';
    const png = document.createElement('canvas');
    png.width = png.height = 256;
    fileSources.set(id, png.toDataURL());
    stores.editor.setState({
      isWaveformVisible: true,
      activeWaveformChannel: 'vectorscope',
      waveform: { ...VECTORSCOPE_FIXTURE, vectorscope: id, generation: 1 },
      scopesGeneration: 1
    });
    useScopePointerStore.setState({
      pointer: {
        generation: 1,
        sample: { rgb: [214, 160, 128], luma: 172, vector: [114, 104], srgb: [214, 160, 128], lab: [69.5, 15.6, 22.9] }
      }
    });
    await waitFor(() => document.querySelector('.studio-scope-pointer'), 'vectorscope pointer ring');
  }),
  state('Develop', 'develop-crop', () => openDevelop(Panel.Crop)),
  state('Develop', 'develop-masks', () => openDevelop(Panel.Masks)),
  state('Develop', 'develop-presets', () => openDevelop(Panel.Presets)),
  state('Develop', 'develop-metadata', () => openDevelop(Panel.Metadata)),
  state('Develop', 'develop-export', () => openDevelop(Panel.Export)),
  state(
    'Develop',
    'develop-cant-open',
    async () => {
      handlers.load_image = () => {
        throw 'The RAW mode of this camera is not supported yet.';
      };
      await openDevelop(Panel.Adjustments, false);
    },
    { fixtures: ['not supported yet'] }
  ),

  state('Develop', 'develop-layers-with-masks', () => openLayers(), {
    fixtures: LAYER_FIXTURES
  }),
  // A hidden layer and a hidden component: their eyes show the exception (UIACC1).
  state('Develop', 'develop-layers-hidden', () => openLayers(true), { fixtures: LAYER_FIXTURES }),
  state(
    'Develop',
    'develop-scopes-layer-pinned',
    async () => {
      await openLayers();
      // The scopes limited to Dodge, pinned as a person does (its name above
      // the histogram), and counted so by the native side.
      await click('.studio-scope-layer-name');
      stores.editor.setState({
        isWaveformVisible: true,
        activeWaveformChannel: 'vectorscope',
        waveform: VECTORSCOPE_FIXTURE,
        scopesLayer: 'm2'
      });
      await wait(300);
    },
    { fixtures: LAYER_FIXTURES }
  ),
  state('Develop', 'develop-layers-hidden-light', () => openLayers(true), {
    fixtures: LAYER_FIXTURES,
    settings: { interfaceShade: 'medium-grey' }
  }),
  // Sections switched off: the eye marks them, their controls are dimmed (UIACC1).
  state('Develop', 'develop-sections-off', () => openSectionsOff()),
  state('Develop', 'develop-sections-off-light', () => openSectionsOff(), {
    settings: { interfaceShade: 'medium-grey' }
  }),
  state(
    'Develop',
    'develop-tools-right',
    async () => {
      await openDevelop(Panel.Adjustments);
    },
    { settings: { studioToolLayout: 'right' } }
  ),

  // ── Preferences
  ...PREFERENCE_PAGES.map((page) => state('Preferences', `prefs-${page}`, () => openPreferences(page)))
];

void stores;
void tr;
void wait;
void press;

/** Not a state of the app: a page with one defect of each kind, to prove that the checks see them
 * (`npm run ui:shots -- --selftest`). */
export const SELFTEST: UiState = {
  id: 'selftest',
  group: 'Selftest',
  library: null,
  async setup() {
    const root = document.createElement('div');
    root.style.cssText =
      'position:fixed;inset:0;z-index:99999;background:#222;color:#fff;padding:20px;font:14px sans-serif';
    root.innerHTML = `
      <div style="width:80px;overflow:hidden;white-space:nowrap">A long text cut off without an ellipsis</div>
      <button id="st-x" style="width:10px;height:10px;outline:none">x</button><button style="width:10px;height:10px;outline:none">y</button>
      <div style="margin:30px 0;display:flex;gap:10px"><button data-testid="st-circle-a" style="width:10px;height:10px;outline:none">a</button><button data-testid="st-circle-b" style="width:10px;height:10px;outline:none">b</button></div>
      <div style="margin:30px 0"><button data-testid="st-spaced" style="width:12px;height:12px;outline:none">s</button></div>
      <div style="position:relative;height:30px;margin:10px 0">
        <button style="position:absolute;left:0;width:120px;height:24px;outline:none">One</button>
        <button style="position:absolute;left:60px;width:120px;height:24px;outline:none">Two</button>
      </div>
      <div style="height:20px;overflow:auto"><button data-testid="st-scrolled" style="display:block;margin-top:8px;width:120px;height:40px;outline:none">Half scrolled away</button></div>
      <button data-testid="st-below" style="display:block;width:120px;height:28px;outline:none">Below the scroller</button>
      <div style="width:100px;border:1px solid #888"><span style="display:inline-block;width:300px">sticks out of its box</span></div>
      <div style="position:absolute;right:-60px;top:240px">text that leaves the window</div>
      <p>Save the file to your disk and open it with the program</p>`;
    document.body.appendChild(root);
    document.getElementById('st-x')?.focus();
    await wait(100);
  }
};
