import { closedSecondWindow } from '../store/useSecondWindowStore';
import { samplePlan } from '../utils/folderSync.fixture';
import { handlers } from './mockIpc';
import { fakeImages, folderTree, sessionSummary, SESSION_DIR } from './mockData';

export interface MockLibrary {
  mode: 'session' | 'catalog';
  photos: number;
}

/** Answers for an app that starts without a library, with default preferences. */
export function installDefaultHandlers(
  settings: Record<string, unknown> = {},
  library: MockLibrary | null = null
): void {
  const empty = () => [];
  Object.assign(handlers, {
    second_window_state: () => closedSecondWindow,
    load_settings: () => structuredClone(settings),
    privacy_notice_pending: () => false,
    get_supported_file_types: () => ({ raw: ['nef', 'cr3', 'arw', 'dng'], nonRaw: ['jpg', 'png', 'tif'] }),
    get_albums: empty,
    interrupted_batches: empty,
    load_presets: empty,
    load_builtin_presets: empty,
    export_queue_jobs: empty,
    edit_with_interrupted: empty,
    session_missed_duplicates: empty,
    session_missed_merged_duplicates: empty,
    gpu_backend_status: () => ({
      inUse: 'metal',
      adapter: 'Apple GPU',
      step: 'clean',
      avoided: '',
      crashed: '',
      crashedOn: null,
      keptAtOnce: false,
      fallbackFailed: false,
      notice: null
    }),
    check_updates: () => null,
    crash_reports_pending: empty,
    get_lensfun_makers: () => ['Nikon', 'Canon', 'Sony', 'Fujifilm'],
    get_lensfun_lenses_for_maker: empty,
    'plugin:app|version': () => '0.0.0-ui-shots',
    'plugin:os|locale': () => 'en-US',
    gpu_compiling: () => false,
    gpu_start_error: () => null
  });
  Object.assign(handlers, {
    'plugin:path|join': (a: { paths?: string[] } | undefined) => (a?.paths ?? []).join('/'),
    'plugin:path|dirname': (a: { path?: string } | undefined) => (a?.path ?? '').split('/').slice(0, -1).join('/'),
    'plugin:path|basename': (a: { path?: string } | undefined) => (a?.path ?? '').split('/').pop(),
    storage_usage: () =>
      (
        [
          'thumbnails',
          'previews',
          'decoded',
          'aiResults',
          'models',
          'compiledModels',
          'logs',
          'session',
          'exif',
          'systemModels'
        ] as const
      ).map((category, i) => ({
        category,
        bytes: (i + 1) * 123_456_789,
        files: (i + 1) * 410,
        path: `/Users/anna/Library/Caches/Rawtonic/${category}`,
        incomplete: false,
        clearable: i < 6,
        error: false
      })),
    capture_time_preview: (args: { paths?: string[] } | undefined) => ({
      library: '/Demo/Session',
      items: (args?.paths ?? []).map((path, i) => ({
        assetId: `a${i}`,
        path,
        camera: i % 2 ? 'Canon EOS R6' : 'NIKON Z f',
        source: { local: `2026-11-2${i} 10:1${i}:00`, subsec: null, offset: '+01:00' },
        corrected: null
      })),
      excluded: []
    }),
    session_facets: () => ({
      captureDate: [
        ['2026', 48],
        ['2025', 212]
      ].map(([value, count]) => ({ value, count })),
      camera: [
        ['NIKON Z f', 20],
        ['Canon EOS R6', 14],
        ['SONY ILCE-7M4', 9],
        ['FUJIFILM X-T5', 5]
      ].map(([value, count]) => ({ value, count })),
      lens: [
        ['NIKKOR Z 24-70mm f/2.8 S', 30],
        ['RF 70-200mm F2.8 L IS USM', 18]
      ].map(([value, count]) => ({ value, count })),
      keyword: [
        ['portrait', 12],
        ['ceremony', 9],
        ['family', 7]
      ].map(([value, count]) => ({ value, count }))
    }),
    load_image: () => ({
      width: 6000,
      height: 4000,
      metadata: null,
      exif: {},
      is_raw: true,
      ai_denoise: 0,
      ai_denoise_version: 1
    }),
    library_export_catalog_owned: (args: { paths?: string[] } | undefined) => ({
      total: args?.paths?.length ?? 0,
      owned: [],
      inside: args?.paths?.length ?? 0,
      bytes: 74_300_000 * (args?.paths?.length ?? 0),
      exported: false
    }),
    // Several rows in one group, so the rows' spacing is checked too.
    folder_sync_scan: () => {
      const plan = samplePlan();
      const first = plan.newFiles[0];
      plan.newFiles = [first, ...['N2', 'N3'].map((n) => ({ ...first, path: `/lib/Capture/${n}.ARW` }))];
      plan.files += 2;
      return plan;
    },
    session_flags: () => ({}),
    session_ingest_jobs: empty,
    stacks_list: empty,
    session_offline: empty,
    session_albums: empty,
    catalog_folders: () => null
  });
  if (library) {
    Object.assign(handlers, {
      session_last: () => sessionSummary(library.mode, library.photos),
      get_folder_tree: () => folderTree(library.mode, library.photos),
      begin_image_listing: () => {
        const files = fakeImages(library.photos).slice(0, 512);
        return { listing_id: null, offset: 0, total: files.length, files };
      },
      session_summary: () => sessionSummary(library.mode, library.photos)
    });
  }
  void SESSION_DIR;
}
