import { imageFlag } from '../../utils/culling';
import { buildComboMap, normalizeCombo, shortcutHint } from '../../utils/keyboardUtils';
import { withMovedLibrary, withRecentLibrary } from '../../utils/recentLibraries';
import { validNamingTemplate, validSequenceStart, type NamePreview } from '../../utils/namingTemplates';
import { INGEST_RESIZE_EDGES, useIngestDialogSize } from './useIngestDialogSize';
import NamingEditor from '../ui/NamingEditor';
import KeywordInput from '../ui/KeywordInput';
import { libraryKeywords } from '../../utils/keywordOps';
import LibraryTransferDialog, { type TransferPurpose } from './LibraryTransferDialog';
import CatalogExportDialog from './CatalogExportDialog';
import { useTextMetadataCache } from '../studio/StudioMetadata';
import { useSnapshotStore } from '../../store/useSnapshotStore';
import { ACTIVITY_PHOTOS_VIEW_ID, holdPhotos } from '../../activity/showPhotos';
import CatalogImportDialog, { type CatalogImportReceipt } from './CatalogImportDialog';
import { leftOutLines, smartNoteLines, type LeftOut, type SmartNote } from './importReport';
import FolderSyncDialog from './FolderSyncDialog';
import SessionXmpStatus, { XMP_RESOLVED_EVENT } from './SessionXmpStatus';
import { sourceFileName } from '../../entities/photo/photoRef';
import ActivityCentre from '../activity/ActivityCentre';
import { useActivityStore } from '../../store/useActivityStore';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { invoke, isTauri } from '@tauri-apps/api/core';
import { openDialog } from '../../utils/fileDialog';
import { join } from '@tauri-apps/api/path';
import { listen } from '@tauri-apps/api/event';
import {
  ArrowDownToLine,
  ArrowRight,
  Camera,
  Check,
  ChevronDown,
  Database,
  FolderOpen,
  FolderPlus,
  FolderSync,
  FolderPlus as FolderAdd,
  MemoryStick,
  Maximize2,
  Minimize2,
  HardDrive,
  Import,
  RefreshCcw,
  LoaderCircle,
  X
} from 'lucide-react';
import { notify } from '../../activity/notify';
import { libraryFullNotice } from '../../utils/libraryErrors';
/** A notice's id (`notify`). */
type NoticeId = ReturnType<typeof notify.success>;
import { useLibraryStore } from '../../store/useLibraryStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useEditorStore } from '../../store/useEditorStore';
import { storedStudioLayout, useUIStore } from '../../store/useUIStore';
import { refreshStacks } from '../../store/useStackStore';
import { Invokes } from '../ui/AppProperties';
import RawtonicMark from '../ui/RawtonicMark';
import FirstStartToolsSide from './FirstStartToolsSide';
import type { FolderTree } from '../../utils/folderTree';
import NextCaptureFields from './NextCaptureFields';
import TetherPanel, { type TetherStatus } from './TetherPanel';
import {
  DEFAULT_NEXT_CAPTURE,
  flattenPresets,
  nextCaptureOf,
  type NextCapture,
  type NextCaptureForm,
  type NextCaptureMetadata,
  type PresetChoice,
  type PresetItemJson
} from './nextCapture';
import { useContextMenu } from '../../context/ContextMenuContext';
import { useSessionBar } from './sessionBar';
import { SESSION_ALBUMS_CHANGED, openSessionAlbum, type SessionAlbum } from '../studio/StudioAlbums';
import { holdSavedView, isInside, samePath, savedView, settleSavedView, type SavedView } from '../../utils/restoreView';
import { outermost, relativePathBelow, type CatalogFoldersView } from '../../utils/catalogFolders';
import { MISSING_VIEW_ID, OFFLINE_CHANGED, OFFLINE_COUNTED, openMissingView, watchVolumes } from '../../utils/offline';
import { watchXmpSidecars } from '../../utils/xmpCheck';
import { typedKeyword } from '../../utils/keywordTree';
import { requestAutoAdvance } from '../../utils/photoStepping';
import { importEndView, watchUserActivity, type ImportEndView, type UserActivity } from '../../utils/importInteraction';
import { hotFolderCommand } from '../../utils/hotFolderCommands';
import {
  FOLDER_SYNC_APPLIED,
  IMPORTS_CHANGED,
  OPEN_FOLDER_SYNC_EVENT,
  PREVIOUS_IMPORT_VIEW_ID,
  SHOW_PREVIOUS_IMPORT,
  openPreviousImport,
  previousImport,
  type OpenFolderSyncDetail
} from '../../utils/folderSync';
import IngestMetadata, { type ImportMetadata } from './IngestMetadata';
import IngestPreviewGrid, { fileName, type IngestCandidate } from './IngestPreviewGrid';
import {
  OPEN_INGEST_EVENT,
  folderAcceptsDrop,
  useWindowFileDrop,
  volumeOf,
  type FileDrop,
  type OpenIngestDetail
} from './fileDrop';
import { throttleAsync } from '../../utils/throttle';
import { onPhotoWritesSettled } from '../../utils/photoWrites';
import { hasRawJpegPairs, preselectIngestMode, type IngestMode } from './ingestMode';
import { VOLUMES_CHANGED as VOLUMES_CHANGED_EVENT } from '../../utils/offline';
import {
  cardInsertAction,
  cardToEject,
  companionRaws,
  onCard,
  sameNameFiles,
  scannedRawPaths,
  withImportKeywords,
  withRatings,
  type MemoryCard
} from './ingestReview';
import { useProcessStore } from '../../store/useProcessStore';
import { Status } from '../ui/ExportImportProperties';
import { Trans, useTranslation } from 'react-i18next';
import i18n from 'i18next';
import { invokeInOrder } from '../../utils/catalogWrites';
import {
  closeOpenPhotoForLibraryWrite,
  flushRecipeSaves,
  holdsUnsavedRecipe,
  recipesChangedOutside
} from '../../hooks/useEditorActions';
import { useLibraryActions } from '../../hooks/useLibraryActions';
import { applySourceGeometry, rememberGeometryOffers, type GeometryOffer } from '../../utils/sourceGeometry';
import {
  catalogAction,
  followLibraryMove,
  importedRecipesAction,
  showCullingChanges,
  useCatalogUndoStore,
  type CullingChange,
  type RecipeSnapshot
} from '../../utils/appUndo';
import './session.css';
import { noteTool } from '../contribute/usageStats';
import { flagTargets, viewerShown } from '../../utils/viewerMode';
import { flagTargetsInLibrary, flagTargetsInLibraryNow } from '../../hooks/useFlagTargetsInLibrary';
import {
  notifyAppCommandsChanged,
  COMMAND_DIALOG_SELECTOR,
  registerAppCommands,
  runAppCommand
} from '../../utils/appCommands';
import { flushBeforeQuit, switchLibraryAfterSaves } from '../../utils/quit';
import AddFolderDialog from './AddFolderDialog';
import SessionFoldersDialog from './SessionFoldersDialog';
import {
  openableFolderPath,
  outsideFolders,
  sessionFolderPath,
  SET_ROLE_FOLDER_EVENT,
  type FolderRole,
  type SessionFolder,
  type SetRoleFolderDetail
} from '../../utils/sessionFolders';
import type { FolderChange } from './SessionFoldersDialog';
import { listenForAddFolder, type AddFolderDetail } from './addFolder';
import { dirname, pathSeparator } from '../../utils/path';
import { byPathKey } from '../../utils/pathKey';
import { useCompactBar } from '../../window/useCompactBar';

/** The folder trees of a session's folders outside it (G38). */
function sessionFolderTrees(paths: string[]): Promise<FolderTree[]> {
  return Promise.all(
    paths.map((path) =>
      invoke<FolderTree>(Invokes.GetFolderTree, { path, expandedFolders: [path], showImageCounts: true })
    )
  );
}

export interface SessionSummary {
  directory: string;
  manifest: {
    name: string;
    mode: 'session' | 'catalog';
    capture: string;
    output: string;
    selects?: string;
  };
  /** The session's Capture, Selects and Output folders (G38); none for a catalog. */
  folders?: SessionFolder[];
  assets: number;
  picked: number;
  rated: number;
  xmp_pending: number;
  /** Photographs whose file is missing or on a disconnected drive. */
  missing?: number;
}
interface Progress {
  current: number;
  total: number;
  mbps: number;
}
interface ImportResult {
  source: string;
  error: string | null;
  skipped: boolean;
  destination: string | null;
  /** The card sidecar copied beside the copy (and adopted). */
  sidecar?: string | null;
  /** A problem that did not keep the photograph out (its sidecar). */
  warning?: string | null;
  /** On a RAW's result: its companion JPEG copied beside it. */
  companion?: string | null;
  /** On a companion JPEG's result: the RAW's copy it belongs to (the
   * backend's `ImportResult` keeps its snake_case field names). */
  companion_of?: string | null;
  /** A skipped duplicate: the photograph with the same content that the library holds. */
  duplicate_of?: string | null;
}
/** Says what an ingest did (`session_ingest`, `session_ingest_resume`):
 * photographs copied or added (a RAW+JPEG pair counts once), duplicates
 * skipped, sidecars and companions kept, the album; failures and warnings
 * stay on screen. */
function reportIngest(
  results: ImportResult[],
  {
    adding = false,
    resumed = false,
    cancelled = false,
    album = null,
    albumError = null,
    show
  }: {
    adding?: boolean;
    resumed?: boolean;
    cancelled?: boolean;
    album?: string | null;
    albumError?: string | null;
    /** Offered as Show: the user worked meanwhile, so the view stayed. */
    show?: () => void;
  }
): NoticeId | null {
  let showNotice: NoticeId | null = null;
  const failures = results.filter((r) => r.error);
  // A companion JPEG is part of its RAW's photograph, not one of its own.
  const photos = results.filter((r) => !r.companion_of);
  const skipped = photos.filter((r) => r.skipped).length;
  // One rule for every way in: a file whose content a photograph of the
  // library has is a duplicate, said so with that photograph's name; a file
  // already registered at its own place is only "already in".
  const duplicates = photos.filter((r) => r.skipped && r.duplicate_of);
  const registered = skipped - duplicates.length;
  const copied = photos.filter((r) => !r.error).length - skipped;
  const companions = results.filter((r) => r.companion_of && !r.error && !r.skipped).length;
  const sidecars = results.filter((r) => r.sidecar && !r.error).length;
  const warnings = results.filter((r) => r.warning);
  if (failures.length)
    notify.error(
      i18n.t('session.toasts.ingestFailed', {
        copied,
        count: failures.length,
        error: failures[0].error
      }),
      { autoClose: false }
    );
  else if (results.length || !resumed) {
    const summary = [
      resumed
        ? i18n.t('session.toasts.ingestResumed', { n: copied })
        : adding
          ? i18n.t('session.toasts.added', { count: copied })
          : i18n.t('session.toasts.ingested', { count: copied }),
      duplicates.length
        ? i18n.t('session.toasts.duplicatesSkipped', {
            count: duplicates.length,
            name: sourceFileName(duplicates[0].duplicate_of ?? ''),
            file: sourceFileName(duplicates[0].source)
          })
        : null,
      registered ? i18n.t('session.toasts.alreadyInLibrary', { count: registered }) : null,
      sidecars ? i18n.t('session.toasts.sidecarsCopied', { count: sidecars }) : null,
      companions ? i18n.t('session.toasts.companionsKept', { n: companions }) : null,
      album && !albumError ? i18n.t('session.toasts.addedToAlbum', { name: album }) : null,
      cancelled ? i18n.t('session.toasts.ingestCancelled') : null
    ]
      .filter(Boolean)
      .join(' · ');
    if (show) {
      const label = i18n.t('session.toasts.showImported');
      showNotice = notify.success(
        ({ closeToast }) => (
          <div>
            <span>{summary}</span>{' '}
            <button
              type="button"
              onClick={() => {
                closeToast();
                show();
              }}
            >
              {label}
            </button>
          </div>
        ),
        { title: summary, closeOnClick: false, autoClose: 8000, actions: [{ label, run: show, settles: true }] }
      );
    } else notify.success(summary);
  }
  if (warnings.length)
    notify.warning(i18n.t('session.toasts.importWarnings', { count: warnings.length, error: warnings[0].warning }), {
      autoClose: false
    });
  if (albumError)
    notify.error(i18n.t('session.toasts.albumAddFailed', { name: album, error: albumError }), {
      autoClose: false
    });
  return showNotice;
}
/** Mirrors `ingest::queue::JobSummary` (`session_ingest_jobs`). */
interface IngestJobSummary {
  id: string;
  total: number;
  open: number;
  available: number;
}
/** Mirrors `session_bridge::IngestScan`. */
interface IngestScan {
  files: IngestCandidate[];
  truncated: boolean;
  generation?: number;
}
/** Mirrors `session_bridge::IngestedFile` (`session-ingest-imported`). */
export interface IngestedFile {
  index: number;
  total: number;
  source: string;
  destination: string | null;
  assetId: string | null;
  skipped: boolean;
  error: string | null;
}
/** Where photographs dropped onto the window go: a folder of the library
 * instead of its capture folder, and an album to add them to afterwards. */
interface IngestTarget {
  folder: string | null;
  album: { id: string; name: string } | null;
}
const NO_TARGET: IngestTarget = { folder: null, album: null };
/** Whether any dialog of the app is open (Rename, a confirmation,
 * Preferences, the export dialog…): an inserted card must not open the
 * import over it. */
const anotherDialogOpen = () =>
  typeof document !== 'undefined' && document.querySelector('dialog[open], [aria-modal="true"]') !== null;
/** `session_bridge::CARD_INSERTED`: a memory card was connected. */
const CARD_INSERTED_EVENT = 'card-inserted';
/** Sent when a file operation's undo or redo changed a session folder's
 * role (`SESSION_FOLDERS_CHANGED` in file_operations.rs). */
const SESSION_FOLDERS_CHANGED_EVENT = 'session-folders-changed';
const EJECT_AFTER_KEY = 'rawtonic.ingestEjectAfter';
const IMPORT_KEYWORDS_KEY = 'rawtonic.ingestKeywords';
/** "Eject the card after the import", as last set (off at first). */
const storedEjectAfter = () => {
  try {
    return window.localStorage?.getItem(EJECT_AFTER_KEY) === '1';
  } catch {
    return false;
  }
};
const cardName = (mount: string) =>
  mount
    .replace(/[\\/]+$/, '')
    .split(/[\\/]/)
    .pop() || mount;
/** The ingest dialog's file dialog filter when the app's list of formats
 * has not loaded (it normally comes from `get_supported_file_types`). */
const FALLBACK_RAW = ['arw', 'dng', 'cr3', 'cr2', 'nef', 'raf', 'rw2', 'orf'];
const FALLBACK_EXTENSIONS = [
  'arw',
  'dng',
  'cr3',
  'cr2',
  'nef',
  'raf',
  'rw2',
  'orf',
  'jpg',
  'jpeg',
  'png',
  'tif',
  'tiff',
  'heic',
  'heif',
  'hif',
  'webp',
  'avif',
  'jxl'
];
export interface HotFolderStatus {
  folder: string;
  session: string;
  /** Photographs this hot folder brought in since it was started (kept
   * by the library, so the count survives a restart). */
  imported: number;
  nextCapture: NextCapture;
  metadata?: NextCaptureMetadata;
  includeSubfolders?: boolean;
  /** The watched folder cannot be read now (say its drive is unplugged). */
  missing?: boolean;
}

/** What the hot folder did with one file (`hot-folder-imported`). */
interface HotFolderImported {
  source: string;
  skipped: boolean;
  error: string | null;
}

/** The hot folder after it handled `file`: its count of photographs taken
 * goes on from the count the library keeps (`imported` survives restarts:
 * the photographs this hot folder brought in since it was started); a
 * verified duplicate or a failure is not counted. */
export function countHotFolderCapture(status: HotFolderStatus | null, file: HotFolderImported): HotFolderStatus | null {
  if (!status || file.error || file.skipped) return status;
  return { ...status, imported: status.imported + 1 };
}

/** Mirrors `library_import::ImportPreview`. */
interface ImportPreview {
  sourceFingerprint: string;
  name: string;
  kind: 'lightroom' | 'captureOne';
  photos: number;
  copies: number;
  edited: number;
  albums: number;
  keywords: number;
  roots: { folder: string; photos: number; found: number }[];
  notRead: {
    smartAlbums: number;
    localAdjustments: number;
    unlocated: number;
    keywordSynonyms: number;
    /** Lightroom keyword attributes Rawtonic has no counterpart for (KWL1),
     * by path; absent when none. */
    keywordsNotExported?: string[];
    keywordsExportedWithoutParents?: string[];
    personKeywords?: string[];
    /** Names from the top as the other editor holds them. */
    keywordsWithLevelSeparator?: string[][];
  };
}

/** The import check's lines for keywords whose other-editor attributes do
 * not come over (KWL1), each naming its keywords as typed here. */
const KEYWORD_NOTES = [
  'keywordsNotExported',
  'keywordsExportedWithoutParents',
  'personKeywords',
  'keywordsWithLevelSeparator'
] as const;

/** The keywords of one `KEYWORD_NOTES` line as typed here; a literal name
 * holding `|` is shown in quotes as the other editor holds it, then the path
 * it becomes here (which a real hierarchy of those names shares). */
function keywordNoteNames(notRead: ImportPreview['notRead'], field: (typeof KEYWORD_NOTES)[number]): string[] {
  if (field === 'keywordsWithLevelSeparator')
    return (notRead[field] ?? []).map((levels) =>
      [
        levels.map((level) => (/[,<>|]|^"/.test(level) ? `"${level}"` : level)).join(' > '),
        typedKeyword(levels.join('|'))
      ].join(' → ')
    );
  return (notRead[field] ?? []).map(typedKeyword);
}

interface ImportReport {
  imported: number;
  /** Of `imported`, photos the catalog held before. */
  alreadyThere?: number;
  /** Of `imported`, photos removed from the library earlier: they stay out. */
  stillRemoved?: number;
  /** Newly added photos that brought an edit. */
  withSettings: number;
  missing: number;
  /** Up to three of the files not found, each as last folder and file name. */
  missingExamples?: string[];
  copiesAlreadyThere?: number;
  copiesSkipped: number;
  smartAlbumsSkipped?: SmartNote[];
  smartAlbumsByFacts?: SmartNote[];
  /** Settings the imported edits do not hold, one group each. */
  leftOut?: LeftOut[];
  /** Imported edits named in `leftOut` or `warnings`, each once. */
  leftOutEdits?: number;
  /** Virtual copies imported as virtual copies of their photograph. */
  copies?: number;
  /** Crops trimmed to the camera's frame (they reached beyond it). */
  cropsClipped?: number;
  albums: number;
  /** Lightroom stacks made (or completed by a repeated import). */
  stacks?: number;
  aiMasksOnOpen: number;
  warnings?: string[];
  /** Edits a repeated import brought up to date (still as the last import
   * left them): their recipes before and after, one Undo step. */
  recipeChanges?: RecipeSnapshot[];
  /** Photos kept as imported earlier whose Capture One straightening an
   * earlier import did not read: "Apply Capture One straightening and crop". */
  geometryOffers?: GeometryOffer[];
  /** Edits changed here and in the other editor: kept, the other editor's
   * settings came in as new virtual copies (one line each). */
  editsKept?: string[];
  errors: string[];
}

interface Props {
  onNavigate: (path: string | null, newRoot?: boolean) => Promise<void>;
  /** Shows a collection or Previous Import (`useAppNavigation`). */
  onSelectAlbum?: (id: string, name: string, paths: string[], preserveEditor?: boolean) => void | Promise<void>;
  /** Lists the shown view again, keeping the selection and an open photograph. */
  onRefresh?: () => Promise<void>;
  nativeTitlebar?: boolean;
  windowControls?: ReactNode;
}

/** Photos the import report offers their own "Apply" button; the rest use "all". */
const SOURCE_GEOMETRY_PHOTO_ACTIONS = 5;

/** How long a session may take to open before the app says what it waits for. */
export const SLOW_RESTORE_MS = 3000;

/** The launch's "Last library could not open" notice. It needs attention
 * until a library opens: then it is no longer so and goes (UT3 2026-11-01:
 * it stayed after another library opened). */
export const RESTORE_FAILED_NOTICE = 'session-restore-failed';

/** A library opened: the launch's restore failure, if any, is over. */
export function openedLibrary() {
  if (notify.isActive(RESTORE_FAILED_NOTICE)) notify.dismiss(RESTORE_FAILED_NOTICE);
}

/** The activity centre's entry of a running import. */
const INGEST_ACTIVITY = 'import:ingest';

/** Reopens the last session. Opening a session on another volume can wait on
 * macOS's permission dialog for that volume; after a few seconds the app says
 * which session it is opening instead of showing nothing. */
export function restoreLastSession(
  navigate: (summary: SessionSummary) => Promise<void>,
  setError: (message: string) => void
) {
  // Launch photos wait until this navigation can no longer clear the editor.
  useProcessStore.getState().setProcess({ startupLibraryReady: false });
  const notice = 'session-restore';
  const slow = window.setTimeout(() => {
    void invoke<string | null>(Invokes.SessionLastDirectory)
      .then((directory) => {
        if (!directory) return;
        useActivityStore.getState().start({
          id: notice,
          source: 'app',
          title: i18n.t('session.restore.opening', { name: directory.split(/[\\/]/).pop(), directory })
        });
      })
      .catch(() => {});
  }, SLOW_RESTORE_MS);
  const done = () => {
    window.clearTimeout(slow);
    useActivityStore.getState().finish(notice);
  };
  // Edits made in a folder while the library is still restoring are
  // saved there first, as before any library switch.
  return switchLibraryAfterSaves(async () => {
    const last = await invoke<SessionSummary | null>(Invokes.SessionLast);
    done();
    if (last) await navigate(last).catch((e) => setError(String(e)));
    return true;
  })
    .then((restored) => {
      if (!restored) done();
    })
    .catch((e) => {
      done();
      const full = libraryFullNotice(e);
      notify.error(full?.title ?? i18n.t('session.restore.failed', { error: String(e) }), {
        ...(full && { detail: full.detail }),
        toastId: RESTORE_FAILED_NOTICE,
        autoClose: false
      });
    })
    .finally(() => useProcessStore.getState().setProcess({ startupLibraryReady: true }));
}

/** A catalog's folders (Add Folder keeps photos where they are), with
 * whether each is on disk now. Empty for a session. */
async function catalogFolderList(
  directory: string,
  roots: string[]
): Promise<{ path: string; exists: boolean; photos: number }[]> {
  const view = await invoke<CatalogFoldersView>(Invokes.CatalogFolders, { directory, roots }).catch(() => null);
  return view?.catalog ? view.volumes.flatMap((volume) => volume.folders) : [];
}

async function folderExists(path: string): Promise<boolean> {
  return invoke(Invokes.GetFolderTree, { path, expandedFolders: [], showImageCounts: false }).then(
    () => true,
    () => false
  );
}

/** Opens a saved collection or Previous Import again; nothing happens (the
 * library's folder stays shown) when it is gone or empty. */
async function reopenView(
  directory: string,
  view: Exclude<SavedView, { kind: 'folder' }>,
  select: NonNullable<Props['onSelectAlbum']>
) {
  if (view.kind === 'previousImport') {
    const { paths } = await previousImport(directory);
    if (paths.length) await select(PREVIOUS_IMPORT_VIEW_ID, i18n.t('studio.library.albums.previousImport'), paths);
    return;
  }
  const albums = (await invoke<SessionAlbum[]>(Invokes.SessionAlbums, { directory })) ?? [];
  const album = albums.find((a) => a.id === view.id && a.kind !== 'group');
  if (album) await openSessionAlbum(directory, album, select);
}

/** Whether the open library is another one than the library a camera was
 * connected for. Not while no library is known yet (restoring, or this
 * view remounted): that is not leaving it. */
export function leavesTetheredLibrary(tetheredFor: string | null, openLibrary: string | null) {
  if (!tetheredFor || !openLibrary) return false;
  return tetheredFor.replace(/\/$/, '') !== openLibrary.replace(/\/$/, '');
}

function localDateStamp(): string {
  const now = new Date();
  return [now.getFullYear(), String(now.getMonth() + 1).padStart(2, '0'), String(now.getDate()).padStart(2, '0')].join(
    '-'
  );
}

export default function SessionWorkspace({
  onNavigate,
  onSelectAlbum,
  onRefresh,
  nativeTitlebar = false,
  windowControls
}: Props) {
  const { refreshAllFolderTrees } = useLibraryActions();
  const { t } = useTranslation();
  const [session, setSession] = useState<SessionSummary | null>(null);
  const [form, setForm] = useState<'create' | 'ingest' | 'hotfolder' | 'import' | null>(null);
  /** Loose photos waiting for a library to be created or opened (Add to library…). */
  const [addAfterLibrary, setAddAfterLibrary] = useState<string[] | null>(null);
  const [barElement, setBarElement] = useState<HTMLDivElement | null>(null);
  const compactBar = useCompactBar(barElement);
  const [importSource, setImportSource] = useState('');
  const [importPreview, setImportPreview] = useState<ImportPreview | null>(null);
  const [relinks, setRelinks] = useState<Record<string, string>>({});
  const [hotFolder, setHotFolder] = useState<HotFolderStatus | null>(null);
  const [hotPath, setHotPath] = useState('');
  const [nextCaptureForm, setNextCaptureForm] = useState<NextCaptureForm>(DEFAULT_NEXT_CAPTURE);
  const [savingCaptureMetadata, setSavingCaptureMetadata] = useState(false);
  const [tetherOpen, setTetherOpen] = useState(false);
  const [tether, setTether] = useState<TetherStatus | null>(null);
  const captureShortcut = useSettingsStore((state) =>
    shortcutHint('tether_capture', state.appSettings?.keybinds, state.osPlatform)
  );
  const tetherTitle = tether
    ? t('session.bar.tetherConnected', { camera: tether.camera.model })
    : t('session.bar.tetherTitle', { context: session?.manifest.mode });
  const [includeSubfolders, setIncludeSubfolders] = useState(false);
  // The library whose kept hot folder was asked to resume.
  const resumedFor = useRef<string | null>(null);
  const [presets, setPresets] = useState<PresetChoice[]>([]);
  const [name, setName] = useState('');
  const [parent, setParent] = useState('');
  const [catalog, setCatalog] = useState(false);
  const [transfer, setTransfer] = useState<TransferPurpose | null>(null);
  const [catalogExport, setCatalogExport] = useState<{ selected: string[]; shown: string[] } | null>(null);
  const [foldersOpen, setFoldersOpen] = useState(false);
  const [catalogImport, setCatalogImport] = useState(false);
  /** Synchronize Folder's review dialog, for a folder (null: the whole library). */
  const [syncing, setSyncing] = useState<{ folder: string | null } | null>(null);
  // Coming from Lightroom or Capture One: a new catalog first, then the import.
  const [importAfterCreate, setImportAfterCreate] = useState(false);
  const [sources, setSources] = useState<IngestCandidate[]>([]);
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  // The grid's shown order (capture time or file name, whatever the sort
  // chose), which the import copies and sequences in; null: the grid has not
  // mounted yet, keep the scan order rather than an empty list.
  const [ingestOrder, setIngestOrder] = useState<string[] | null>(null);
  // Star ratings given in the import dialog, applied to the imported copies.
  const [ratings, setRatings] = useState<Record<string, number>>({});
  // Memory cards connected now, offered as one-click sources.
  const [cards, setCards] = useState<MemoryCard[]>([]);
  const [ejectAfter, setEjectAfter] = useState(storedEjectAfter);
  const [scanning, setScanning] = useState(false);
  const [target, setTarget] = useState<IngestTarget>(NO_TARGET);
  const [addToAlbum, setAddToAlbum] = useState(true);
  // Copy or add where they are (catalogs), preselected by the sources.
  const [mode, setMode] = useState<IngestMode>('copy');
  const [importMode, setImportMode] = useState<IngestMode>('copy');
  const [fileDrag, setFileDrag] = useState(false);
  // Cancel pressed for the running ingest (also before it reached the backend).
  const cancelRequested = useRef(false);
  // The ingest dialog's list as scans add to it (`addSources`).
  const listed = useRef<IngestCandidate[]>([]);
  const scanList = useRef(0);
  const [scanGeneration, setScanGeneration] = useState(0);
  const scansRunning = useRef(0);
  const [backup, setBackup] = useState<string | null>(null);
  const [importMetadata, setImportMetadata] = useState<ImportMetadata | null>(null);
  const [importKeywords, setImportKeywords] = useState('');
  const [knownImportKeywords, setKnownImportKeywords] = useState<string[]>([]);
  // RAW+JPEG pairs come in as one photograph unless this is set.
  const [separateJpeg, setSeparateJpeg] = useState(false);
  const [template, setTemplate] = useState('{orig}');
  const [sequenceStart, setSequenceStart] = useState(1);
  // The ingest dialog's example name made by the backend from the first
  // chosen photograph's own EXIF and card sidecar, for the template,
  // counter and photograph it was made for.
  const [namePreview, setNamePreview] = useState<{ key: string; photo: string; result: NamePreview | null } | null>(
    null
  );
  // The chosen photographs in the order the grid shows them (capture time or
  // file name, whatever the sort chose): the order the import copies and
  // numbers (`{seq}`) them in, and the first one is the example name's.
  // Photographs not in the grid's list (the grid mounted after this) keep the
  // scan order, last.
  const chosenInOrder = useMemo(() => {
    const ordered = ingestOrder ?? [];
    const shown = new Set(ordered);
    return [
      ...ordered.filter((path) => chosen.has(path)),
      ...sources.filter((file) => chosen.has(file.path) && !shown.has(file.path)).map((file) => file.path)
    ];
  }, [ingestOrder, sources, chosen]);
  const previewSource = form === 'ingest' ? (chosenInOrder[0] ?? null) : null;
  // A RAW+JPEG pair comes in as one photograph named after its RAW: the
  // backend makes the example from the RAW when the first file is the pair's
  // JPEG, from the chosen files of that name (`session_naming_preview`).
  const previewSameName = useMemo(
    () => (previewSource ? sameNameFiles(previewSource, chosenInOrder) : []),
    [previewSource, chosenInOrder]
  );
  // The local naming example (while the backend's preview is debounced or
  // failed) must come from the same photograph the backend uses: the RAW of
  // a RAW+JPEG pair, never the pair's JPEG. `companionRaws` maps a companion
  // to its RAW the way `rawtonic_ingest` pairs them (unless the JPEGs are
  // imported separately, when the companion is a photograph of its own).
  const rawSources = useMemo(() => scannedRawPaths(sources), [sources]);
  const fallbackOriginal = useMemo(() => {
    if (!previewSource || separateJpeg) return previewSource;
    const raw = rawSources ?? useSettingsStore.getState().supportedTypes?.raw ?? FALLBACK_RAW;
    return companionRaws(previewSameName, raw).get(previewSource) ?? previewSource;
  }, [previewSource, previewSameName, separateJpeg, rawSources]);
  const previewKey = `${previewSource}\n${previewSameName.join('\n')}\n${separateJpeg}\n${template}\n${sequenceStart}\n${session?.manifest.name ?? ''}`;
  const previewWanted =
    !!previewSource && isTauri() && validNamingTemplate(template, 'ingest') && validSequenceStart(sequenceStart);
  // The photograph the example describes (not the template): the last answer
  // may stay on screen only while it still describes the same photograph.
  const previewPhoto = `${previewSource}\n${previewSameName.join('\n')}\n${separateJpeg}`;
  // A request for this key is debounced or running until its answer, success
  // or failure, is stored under the key.
  const previewPending = previewWanted && namePreview?.key !== previewKey && namePreview?.photo === previewPhoto;
  useEffect(() => {
    if (!previewWanted || !previewSource) return;
    let current = true;
    const timer = window.setTimeout(() => {
      invoke<NamePreview>(Invokes.SessionNamingPreview, {
        source: previewSource,
        template,
        job: session?.manifest.name ?? '',
        sequence: sequenceStart,
        sequenceStart,
        sameName: previewSameName,
        separateJpeg
      })
        .then((result) => current && setNamePreview({ key: previewKey, photo: previewPhoto, result }))
        .catch(() => current && setNamePreview({ key: previewKey, photo: previewPhoto, result: null }));
    }, 150);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [
    previewKey,
    previewPhoto,
    previewWanted,
    previewSource,
    previewSameName,
    separateJpeg,
    template,
    sequenceStart,
    session?.manifest.name
  ]);
  const [busy, setBusy] = useState(false);
  const [importing, setImporting] = useState(false);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [error, setError] = useState('');
  const dialog = useRef<HTMLDialogElement>(null);
  const ingestSize = useIngestDialogSize();
  const restored = useRef(false);
  const summaryRequest = useRef(0);
  const selectedPhoto = useEditorStore((s) => s.selectedImage);
  const imageList = useLibraryStore((s) => s.imageList);
  const imageFlags = useLibraryStore((s) => s.imageFlags);
  const gridPicked = useMemo(
    () => imageList.filter((image) => imageFlag(imageFlags, image.path) === 1).length,
    [imageList, imageFlags]
  );
  const gridMissing = useMemo(() => imageList.filter((image) => image.is_offline).length, [imageList]);
  const roots = useLibraryStore((s) => s.rootPaths);

  const navigate = useCallback(
    async (summary: SessionSummary) => {
      summaryRequest.current++;
      const root = summary.directory;
      // Read before the first navigation below saves the library's own folder
      // over it: what the grid showed when this library was last open.
      const lastView = useSettingsStore.getState().appSettings?.lastFolderState;
      // The session's own folders outside it are listed beside its tree.
      const outside = outsideFolders(summary.folders);
      const [tree, flags, outsideTrees] = await Promise.all([
        invoke<FolderTree>(Invokes.GetFolderTree, {
          path: root,
          expandedFolders: [root],
          showImageCounts: true
        }),
        invoke<Record<string, number>>(Invokes.SessionFlags, { directory: root }),
        sessionFolderTrees(outside)
      ]);
      // Opening a library completes first start even if the default was kept.
      if (storedStudioLayout('layout') === null) {
        const ui = useUIStore.getState();
        ui.setStudioToolLayout(ui.studioToolLayout);
      }
      setSession(summary);
      openedLibrary();
      // The session root and the catalog's Photos root show their whole
      // subtree by default, matching the folder count.
      const subfolderDefaultRoot =
        summary.manifest.mode === 'catalog' ? await join(root, summary.manifest.capture) : root;
      useLibraryStore.getState().setLibrary({
        sessionDirectory: root,
        libraryKind: summary.manifest.mode,
        sessionFolders: summary.folders ?? [],
        subfolderDefaultRoot,
        imageFlags: byPathKey(flags),
        rootPaths: [root, ...outsideTrees.map((t) => t.path)],
        folderTrees: [tree, ...outsideTrees],
        expandedFolders: new Set([root])
      });
      const settings = useSettingsStore.getState();
      if (settings.appSettings)
        settings.handleSettingsChange({
          ...settings.appSettings,
          rootFolders: [root]
        });
      // The Capture folder; the session itself while it is not available,
      // and while it is missing but not the app's own default to make again
      // (a configured folder whose parent was renamed is never made at its
      // old path: opening it would create exactly that folder again).
      const capture = openableFolderPath(summary.folders, 'capture', await join(root, summary.manifest.capture));
      // Back to the source it was closed on (folder, collection, Previous
      // Import); the library's own folder when that is gone.
      // Product decision (coordinator, G76): only sources the library itself
      // lists are restored (its folders, added catalog folders, collections,
      // Previous Import). A transient browse root (Show Folder, or the parent
      // of an added folder) is not kept across opens (rootFolders is reset
      // below) and the Folders panel would not list it: restoring it would
      // show photos with nothing selected.
      const browseRoots = [root, ...outsideTrees.map((t) => t.path)];
      const catalogFolders = await catalogFolderList(root, browseRoots);
      // A catalog folder gone from disk (renamed, drive away) is still a
      // catalog folder but shows nothing: it is not restored.
      const there = catalogFolders.filter((f) => f.exists).map((f) => f.path);
      const view = savedView(lastView, root, [...browseRoots, ...catalogFolders.map((f) => f.path)]);
      let folder = capture ?? root;
      let missingFallback = false;
      if (view?.kind === 'folder' && (await folderExists(view.path))) folder = view.path;
      else {
        // A catalog whose own folder holds no photographs (they stay in the
        // folders that were added) opens on the first of those folders that
        // is there, not on an empty view with nothing selected.
        const own = capture ?? root;
        const first = outermost(there)[0];
        const ownHasPhotos = catalogFolders.some((f) => isInside(f.path, own) && f.photos > 0);
        if (catalogFolders.length && first && !ownHasPhotos) folder = first;
        // None of the catalog's folders is on disk (drive away, folders
        // renamed): open Missing Photos, which lists what is being looked for
        // (Lightroom's "?" folders), not an empty view with nothing selected.
        // It is only a stand-in: the saved selection stays, so it is
        // restored when the folders are back.
        else if (catalogFolders.length && !first && !ownHasPhotos && onSelectAlbum && (!view || view.kind === 'folder'))
          missingFallback = true;
      }
      if (missingFallback) holdSavedView(root, folder, MISSING_VIEW_ID);
      await onNavigate(folder, true);
      if (missingFallback && onSelectAlbum) {
        console.info(`Library ${root}: no catalog folder is on disk; showing Missing Photos`);
        await openMissingView(root, i18n.t('offline.missingView'), onSelectAlbum).catch(settleSavedView);
      }
      if (view && view.kind !== 'folder' && onSelectAlbum) {
        await reopenView(root, view, onSelectAlbum).catch(() => {});
      }
      const current = useSettingsStore.getState();
      if (current.appSettings)
        void current.handleSettingsChange({
          ...current.appSettings,
          recentLibraries: withRecentLibrary(current.appSettings.recentLibraries, root)
        });
    },
    [onNavigate, onSelectAlbum]
  );

  useEffect(() => {
    if (!isTauri() || restored.current) return;
    // Startup settings initialize the existing editor independently. Delay restore
    // until they are loaded, rather than racing two different folder navigations.
    const unsubscribe = useSettingsStore.subscribe((state) => {
      if (!state.appSettings) return;
      unsubscribe();
      if (restored.current) return;
      restored.current = true;
      restoreLastSession(navigate, setError);
    });
    if (useSettingsStore.getState().appSettings) {
      unsubscribe();
      if (restored.current) return;
      restored.current = true;
      restoreLastSession(navigate, setError);
    }
    return unsubscribe;
  }, [navigate]);

  // A library the launch named (a command-line path, a second launch, a
  // library file handed over by the system): opened through the same command
  // as the recent list, once the remembered library has finished opening.
  const libraryToOpen = useProcessStore((s) => s.libraryToOpen);
  const startupReady = useProcessStore((s) => s.startupLibraryReady);
  useEffect(() => {
    if (!libraryToOpen || !startupReady) return;
    useProcessStore.getState().setProcess({ libraryToOpen: null });
    void switchLibraryAfterSaves(async () => {
      try {
        await navigate(await invoke<SessionSummary>(Invokes.SessionOpen, { directory: libraryToOpen }));
      } catch (e) {
        const full = libraryFullNotice(e);
        setError(full?.title ?? String(e));
        if (full) notify.error(full.title, { detail: full.detail });
        else notify.error(String(e));
      }
      return true;
    });
  }, [libraryToOpen, startupReady, navigate]);

  // A session folder moved (Move the whole session, or its undo/redo): its
  // recent-libraries entry and the undo history follow, and the open
  // session opens again there (the same library: its history stays). Another
  // open library (a catalog holding its photos) is refreshed by
  // useTauriListeners.
  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    let stop: (() => void) | undefined;
    void listen<{ from: string; to: string }>('session-moved', ({ payload }) => {
      const settings = useSettingsStore.getState();
      if (settings.appSettings)
        void settings.handleSettingsChange({
          ...settings.appSettings,
          recentLibraries: withMovedLibrary(settings.appSettings.recentLibraries, payload.from, payload.to)
        });
      if (useLibraryStore.getState().sessionDirectory !== payload.from) {
        followLibraryMove(payload.from, payload.to);
        return;
      }
      void invoke<SessionSummary>(Invokes.SessionOpen, { directory: payload.to })
        .then((summary) => {
          followLibraryMove(payload.from, summary.directory);
          return navigate(summary);
        })
        .catch((err) => {
          followLibraryMove(payload.from, payload.to, false);
          setError(String(err));
        });
    }).then((fn) => {
      if (disposed) fn();
      else stop = fn;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, [navigate]);

  useLayoutEffect(() => {
    if (form) {
      dialog.current?.showModal();
      dialog.current?.querySelector<HTMLElement>('form input:not([type="radio"]), form button')?.focus();
      setError('');
    } else dialog.current?.close();
  }, [form]);

  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    let stop: (() => void) | undefined;
    void listen<Progress>('session-ingest-progress', (event) => setProgress(event.payload)).then((fn) => {
      if (disposed) fn();
      else stop = fn;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  // A camera that came back after a cable pull is connected again by the
  // backend, also while the tether panel is closed.
  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    let stop: (() => void) | undefined;
    void listen<{ connected: boolean; status?: TetherStatus }>('tether-state', (event) => {
      if (event.payload.connected && event.payload.status) setTether(event.payload.status);
    }).then((fn) => {
      if (disposed) fn();
      else stop = fn;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  // The memory cards connected now, while the import dialog is open: listed
  // as sources, and again when a drive comes or goes.
  useEffect(() => {
    if (form !== 'ingest' || !isTauri()) return;
    let disposed = false;
    let stop: (() => void) | undefined;
    const list = () =>
      void invoke<MemoryCard[]>(Invokes.SessionIngestCards)
        .then((found) => {
          if (!disposed) setCards(Array.isArray(found) ? found : []);
        })
        .catch(() => {});
    list();
    void listen(VOLUMES_CHANGED_EVENT, list).then((fn) => {
      if (disposed) fn();
      else stop = fn;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, [form]);

  // A memory card inserted opens the import with it as the source (the
  // preference, on by default as in Capture One and Lightroom), once per
  // insertion: never over a running import, tethering or another dialog;
  // during an export it waits until the export has finished.
  const cardInserted = useRef<(card: MemoryCard) => void>(() => {});
  cardInserted.current = (card) => {
    const action = cardInsertAction({
      enabled: useSettingsStore.getState().appSettings?.openImportOnCard ?? true,
      importing,
      tethering: Boolean(tether?.camera),
      exporting: useProcessStore.getState().exportState.status === Status.Exporting,
      dialogOpen: Boolean(form) || !session || anotherDialogOpen()
    });
    if (action === 'open') openIngest([card.mountPoint]);
    else if (action === 'wait') {
      const stopWaiting = useProcessStore.subscribe((state) => {
        if (state.exportState.status === Status.Exporting) return;
        stopWaiting();
        // Still there, and still nothing else going on.
        void invoke<MemoryCard[]>(Invokes.SessionIngestCards)
          .then((found) => {
            if (Array.isArray(found) && found.some((c) => c.mountPoint === card.mountPoint)) cardInserted.current(card);
          })
          .catch(() => {});
      });
    }
  };
  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    let stop: (() => void) | undefined;
    void listen<MemoryCard>(CARD_INSERTED_EVENT, (event) => cardInserted.current(event.payload)).then((fn) => {
      if (disposed) fn();
      else stop = fn;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  // The photograph count follows an ingest as each photograph arrives.
  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    let stop: (() => void) | undefined;
    const recount = throttleAsync(() => refreshRef.current(), 500);
    void listen<IngestedFile>('session-ingest-imported', (event) => {
      if (!event.payload.error && !event.payload.skipped) recount();
    }).then((fn) => {
      if (disposed) fn();
      else stop = fn;
    });
    return () => {
      disposed = true;
      recount.cancel();
      stop?.();
    };
  }, []);

  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    let stop: (() => void) | undefined;
    void listen<HotFolderImported>('hot-folder-imported', (event) => {
      const { error, skipped, source } = event.payload;
      setHotFolder((current) => countHotFolderCapture(current, event.payload));
      // A hot folder imports on its own, file after file: the activity centre, not a toast per file.
      if (error)
        notify.error(i18n.t('session.toasts.hotFolderFailed', { file: source.split(/[\\/]/).pop(), error }), {
          background: true
        });
      else if (!skipped) void refreshRef.current();
    }).then((fn) => {
      if (disposed) fn();
      else stop = fn;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  // The watched folder went away (an unplugged drive) or came back.
  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    let stop: (() => void) | undefined;
    void listen<{ missing: boolean }>('hot-folder-state', (event) => {
      setHotFolder((current) => current && { ...current, missing: event.payload.missing });
    }).then((fn) => {
      if (disposed) fn();
      else stop = fn;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  // A hot folder feeds the session it was started for; another library
  // pauses it (the library keeps it and resumes it when opened again).
  useEffect(() => {
    if (hotFolder && session && !hotFolder.session.startsWith(session.directory.replace(/\/$/, ''))) {
      void hotFolderCommand(Invokes.HotFolderSuspend, { directory: hotFolder.session }).catch(() => {});
      setHotFolder(null);
    }
  }, [session, hotFolder]);

  // The library a camera was connected for, kept while the camera is away
  // (unplugged, waiting to be connected again): leaving that library also
  // cancels the pending reconnect.
  const tetheredFor = useRef<string | null>(null);
  // A tethered camera feeds the library it was connected for: another
  // library disconnects it (its photos must not land in the wrong one).
  useEffect(() => {
    if (!isTauri()) return;
    // A camera still connected (the window was reloaded).
    void invoke<TetherStatus | null>(Invokes.TetherStatus)
      .then((status) => {
        if (!status?.camera || typeof status.session !== 'string') return;
        // Also a camera that is away: leaving its library cancels its
        // reconnect — at once if another library is already open.
        tetheredFor.current = status.session.replace(/\/$/, '');
        if (leavesTetheredLibrary(tetheredFor.current, useLibraryStore.getState().sessionDirectory)) {
          tetheredFor.current = null;
          void invoke(Invokes.TetherDisconnect).catch(() => {});
          return;
        }
        if (status.connected !== false) setTether(status);
      })
      .catch(() => {});
  }, []);
  useEffect(() => {
    if (tether) tetheredFor.current = tether.session.replace(/\/$/, '');
  }, [tether]);
  // The open library as the store knows it: set when a library opens, kept
  // while this view is remounted (fullscreen) or still restoring it.
  const openLibrary = useLibraryStore((s) => s.sessionDirectory);
  useEffect(() => {
    if (!leavesTetheredLibrary(tetheredFor.current, openLibrary)) return;
    tetheredFor.current = null;
    void invoke(Invokes.TetherDisconnect).catch(() => {});
    setTether(null);
    setTetherOpen(false);
  }, [openLibrary, tether]);

  // Opening a library (also at start-up) resumes the hot folder it keeps.
  const sessionDirectory = session?.directory ?? null;
  const openDirectory = useRef(sessionDirectory);
  openDirectory.current = sessionDirectory;
  useEffect(() => {
    if (!sessionDirectory || resumedFor.current === sessionDirectory) return;
    resumedFor.current = sessionDirectory;
    // Still the library shown when the answer comes.
    const current = () => openDirectory.current === sessionDirectory;
    hotFolderCommand<HotFolderStatus | null>(Invokes.HotFolderResume, { directory: sessionDirectory })
      .then((status) => {
        if (typeof status?.folder !== 'string') return;
        // Resumed for a library left meanwhile: it must not feed the next one.
        if (!current()) {
          void invoke(Invokes.HotFolderSuspend, { directory: sessionDirectory });
          return;
        }
        setHotFolder(status);
        const folder = status.folder.split(/[\\/]/).pop();
        if (status.missing) notify.info(i18n.t('session.toasts.watchingMissing', { folder }));
        else notify.info(i18n.t('session.toasts.watchingResumed', { folder }));
      })
      .catch((e) => {
        if (current()) notify.error(i18n.t('session.toasts.hotFolderResumeFailed', { error: String(e) }));
      });
  }, [sessionDirectory]);

  // Opening a library (also at start-up) finishes the ingests a quit,
  // crash or card taken out left unfinished in it (`ingest::queue`); what
  // waits for a card or drive not connected is said, with Import now (the
  // card connected meanwhile) and Forget.
  const resumeIngests = useRef<(directory: string) => Promise<void>>(async () => {});
  resumeIngests.current = async (directory: string) => {
    const current = () => openDirectory.current === directory;
    try {
      const jobs = await invoke<IngestJobSummary[]>(Invokes.SessionIngestJobs, { directory });
      if (!current() || !jobs.length) return;
      if (jobs.some((job) => job.available > 0)) {
        setImporting(true);
        setImportMode('copy');
        try {
          const results = await invoke<ImportResult[]>(Invokes.SessionIngestResume, { directory });
          reportIngest(results, { resumed: true });
        } finally {
          setImporting(false);
          window.dispatchEvent(new Event(IMPORTS_CHANGED));
          if (current()) await refreshRef.current();
        }
      }
      if (!current()) return;
      const waiting = (await invoke<IngestJobSummary[]>(Invokes.SessionIngestJobs, { directory })).filter(
        (job) => job.open > 0
      );
      for (const job of waiting) {
        const toastId = `ingest-waiting-${job.id}`;
        // Waits for its card or drive: under Needs attention until imported
        // or forgotten.
        notify.warn(i18n.t('session.toasts.ingestWaiting', { n: job.open }), {
          toastId,
          source: 'import',
          actions: [
            { label: i18n.t('session.toasts.ingestRetry'), settles: true, run: () => resumeIngests.current(directory) },
            {
              label: i18n.t('session.toasts.ingestForget'),
              settles: true,
              run: () =>
                invoke(Invokes.SessionIngestForget, { directory, id: job.id }).catch((e) => notify.error(String(e)))
            }
          ]
        });
      }
    } catch (e) {
      if (current()) notify.error(i18n.t('session.toasts.ingestResumeFailed', { error: String(e) }));
    }
  };
  // A running import is one task of the activity centre, with Cancel.
  useEffect(() => {
    const activity = useActivityStore.getState();
    if (!importing) {
      activity.finish(INGEST_ACTIVITY);
      return;
    }
    activity.start({
      id: INGEST_ACTIVITY,
      source: 'import',
      title: progress
        ? i18n.t(importMode === 'add' ? 'session.progress.adding' : 'session.progress.verifying', {
            current: progress.current,
            count: progress.total
          })
        : i18n.t('activity.import.starting'),
      detail: progress ? `${progress.mbps.toFixed(1)} MB/s` : undefined,
      progress: progress ? { done: progress.current, total: progress.total } : undefined,
      cancel: () => {
        cancelRequested.current = true;
        void invoke(Invokes.SessionCancelIngest);
      }
    });
  }, [importing, progress, importMode]);
  const ingestResumedFor = useRef<string | null>(null);
  useEffect(() => {
    if (!sessionDirectory || !isTauri() || ingestResumedFor.current === sessionDirectory) return;
    ingestResumedFor.current = sessionDirectory;
    void resumeIngests.current(sessionDirectory);
  }, [sessionDirectory]);

  const startHotFolder = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!session || savingCaptureMetadata) return;
    const { nextCapture, metadata } = nextCaptureOf(nextCaptureForm, presets);
    try {
      const status = await hotFolderCommand<HotFolderStatus>(Invokes.HotFolderStart, {
        directory: session.directory,
        folder: hotPath,
        template,
        nextCapture,
        metadata,
        includeSubfolders
      });
      setHotFolder(status);
      setForm(null);
      notify.success(t('session.toasts.watching', { folder: hotPath.split(/[\\/]/).pop() }));
    } catch (e) {
      setError(String(e));
    }
  };
  const stopHotFolder = async () => {
    try {
      await hotFolderCommand(Invokes.HotFolderStop, { directory: session?.directory ?? null });
      setHotFolder(null);
    } catch (e) {
      setError(String(e));
    }
  };
  const openHotFolder = async () => {
    if (hotFolder) {
      setHotPath(hotFolder.folder);
      setIncludeSubfolders(!!hotFolder.includeSubfolders);
      setNextCaptureForm((form) => ({
        ...form,
        rating: hotFolder.metadata?.rating ?? 0,
        keywords: (hotFolder.metadata?.keywords ?? []).join(', '),
        import: hotFolder.metadata?.import ?? null
      }));
    }
    setForm('hotfolder');
    try {
      setPresets(flattenPresets((await invoke<PresetItemJson[]>(Invokes.LoadPresets)) ?? []));
    } catch {
      setPresets([]);
    }
  };

  const relinkList = () =>
    Object.entries(relinks)
      .filter(([, to]) => to.trim())
      .map(([from, to]) => ({ from, to: to.trim() }));
  // A check answered after the source changed, or after a newer check
  // started, is dropped: Import must submit the library the preview shows.
  const previewRequest = useRef(0);
  const clearImportPreview = () => {
    previewRequest.current += 1;
    setImportPreview(null);
  };
  /** Checks the library to import. `relinkOnly`: the same library again
   * for a changed folder location (the relink field's blur), which keeps the
   * shown preview until it answers so a click on Import right after typing
   * still imports; a Check turns Import off until it answers, since the
   * catalog may have changed since the last one. A failed check leaves no
   * preview. */
  const previewImport = async (relinkOnly = false) => {
    setError('');
    if (relinkOnly) previewRequest.current += 1;
    else clearImportPreview();
    const request = previewRequest.current;
    try {
      const preview = await invoke<ImportPreview>(Invokes.LibraryImportPreview, {
        source: importSource.trim(),
        relinks: relinkList()
      });
      if (request !== previewRequest.current) return;
      if (relinkOnly && preview.sourceFingerprint !== importPreview?.sourceFingerprint) {
        setImportPreview(null);
        setError(t('session.import.catalogChanged'));
        return;
      }
      setImportPreview(preview);
    } catch (e) {
      if (request === previewRequest.current) {
        setImportPreview(null);
        setError(e === 'catalog_changed_since_check' ? t('session.import.catalogChanged') : String(e));
      }
    }
  };
  const runImport = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!session || !importPreview) return;
    setBusy(true);
    setError('');
    try {
      noteTool('ingest');
      // Edits made in Develop count as the photographer's before the import
      // compares them, and no editor keeps a recipe it brings up to date.
      const unsaved = await closeOpenPhotoForLibraryWrite();
      if (unsaved) {
        setError(t('session.toasts.importUnsavedEdits', { n: unsaved }));
        return;
      }
      const report = await invoke<ImportReport>(Invokes.LibraryImport, {
        source: importSource.trim(),
        directory: session.directory,
        sourceFingerprint: importPreview.sourceFingerprint,
        relinks: relinkList()
      });
      // A repeated import says what was there already instead of counting it
      // as imported again.
      const notNew = (report.alreadyThere ?? 0) + (report.stillRemoved ?? 0);
      const added = report.imported - notNew;
      const addedCopies = (report.copies ?? 0) - (report.copiesAlreadyThere ?? 0);
      const missing = report.missingExamples ?? [];
      notify.success(
        [
          added || !notNew
            ? t('session.toasts.imported', {
                count: added,
                withSettings: report.withSettings,
                albums: report.albums
              })
            : null,
          report.alreadyThere ? t('session.toasts.importAlreadyThere', { count: report.alreadyThere }) : null,
          report.stillRemoved ? t('session.toasts.importStillRemoved', { count: report.stillRemoved }) : null,
          report.missing
            ? t('session.toasts.importNotFound', { count: report.missing }) +
              (missing.length ? `: ${missing.join(', ')}${report.missing > missing.length ? ', …' : ''}` : '')
            : null,
          addedCopies ? t('session.toasts.importCopies', { count: addedCopies }) : null,
          report.copiesAlreadyThere
            ? t('session.toasts.importCopiesAlreadyThere', { count: report.copiesAlreadyThere })
            : null,
          report.copiesSkipped ? t('session.toasts.importCopiesSkipped', { count: report.copiesSkipped }) : null,
          report.stacks ? t('session.toasts.importStacks', { count: report.stacks }) : null,
          report.recipeChanges?.length
            ? t('session.toasts.importEditsUpdated', { count: report.recipeChanges.length })
            : null,
          report.cropsClipped ? t('session.toasts.importCropsClipped', { count: report.cropsClipped }) : null,
          report.aiMasksOnOpen ? t('session.toasts.importAiMasksOnOpen', { count: report.aiMasksOnOpen }) : null
        ]
          .filter(Boolean)
          .join(' · '),
        { autoClose: 8000 }
      );
      importedRecipesAction(report.recipeChanges ?? []);
      await recipesChangedOutside((report.recipeChanges ?? []).map((change) => change.path));
      if (report.editsKept?.length)
        notify.warning(t('session.toasts.importEditsKept', { n: report.editsKept.length }), {
          detail: report.editsKept.join('\n'),
          autoClose: false
        });
      const offers = report.geometryOffers ?? [];
      rememberGeometryOffers({
        directory: session.directory,
        source: importSource.trim(),
        relinks: relinkList(),
        photos: offers
      });
      const unconverted = [...leftOutLines(report.leftOut ?? [], t), ...(report.warnings ?? [])];
      if (unconverted.length)
        notify.warning(t('session.toasts.importUnconvertedSettings', { n: report.leftOutEdits }), {
          detail: unconverted.join('\n'),
          autoClose: false,
          ...(offers.length
            ? {
                // The photographer's explicit choice, never automatic: the
                // straightening, quarter turns and crop only, one Undo step.
                actions: [
                  ...offers.slice(0, SOURCE_GEOMETRY_PHOTO_ACTIONS).map(({ path }) => ({
                    label: t('session.toasts.sourceGeometryPhoto', { name: path.split(/[\\/]/).pop() }),
                    run: () => applySourceGeometry(session.directory, [path])
                  })),
                  {
                    label: t('session.toasts.sourceGeometryAll', { n: offers.length }),
                    run: () =>
                      applySourceGeometry(
                        session.directory,
                        offers.map((o) => o.path)
                      )
                  }
                ]
              }
            : {})
        });
      if (report.smartAlbumsSkipped?.length)
        notify.warning(t('session.toasts.importSmartAlbumsSkipped', { n: report.smartAlbumsSkipped.length }), {
          detail: smartNoteLines(report.smartAlbumsSkipped, t).join('\n'),
          autoClose: false
        });
      if (report.smartAlbumsByFacts?.length)
        notify.warning(t('session.toasts.importSmartAlbumsByFacts', { n: report.smartAlbumsByFacts.length }), {
          detail: smartNoteLines(report.smartAlbumsByFacts, t).join('\n'),
          autoClose: false
        });
      if (report.errors.length) notify.error(report.errors[0], { autoClose: false });
      window.dispatchEvent(new Event(SESSION_ALBUMS_CHANGED));
      // The import is committed: Previous Import counts its photographs and
      // the folder tree lists their folders. Photographs whose files were
      // not found are not imported, so nothing offline is added.
      window.dispatchEvent(new Event(IMPORTS_CHANGED));
      // Photographs may be in folders created since the disk trees were read.
      void refreshAllFolderTrees();
      setForm(null);
      await refresh();
      // Show the new photographs: the catalog's own folder can be empty, they
      // stay where the other program had them. The dialog was modal while it
      // ran, so there is no other work to take the user away from.
      if (added > 0) window.dispatchEvent(new Event(SHOW_PREVIOUS_IMPORT));
      void refreshStacks(session.directory);
    } catch (e) {
      if (e === 'catalog_changed_since_check') {
        clearImportPreview();
        setError(t('session.import.catalogChanged'));
      } else {
        setError(String(e));
      }
    } finally {
      setBusy(false);
    }
  };

  const refresh = useCallback(async () => {
    if (!session) return;
    const request = ++summaryRequest.current;
    const summary = await invoke<SessionSummary>(Invokes.SessionSummary, {
      directory: session.directory
    });
    if (request === summaryRequest.current && useLibraryStore.getState().sessionDirectory === session.directory)
      setSession(summary);
  }, [session]);
  // An import asks for its new photographs. Heard here, not by the Albums
  // tool: that is gone while the side panel is hidden.
  useEffect(() => {
    if (!onSelectAlbum) return;
    const open = () => {
      const directory = useLibraryStore.getState().sessionDirectory;
      if (!directory) return;
      void openPreviousImport(directory, i18n.t('studio.library.albums.previousImport'), (...view) => {
        // Not for a library left while it was read.
        if (useLibraryStore.getState().sessionDirectory === directory) return onSelectAlbum(...view);
      }).catch((e) => notify.error(i18n.t('errors.operationFailed'), { detail: String(e) }));
    };
    window.addEventListener(SHOW_PREVIOUS_IMPORT, open);
    return () => window.removeEventListener(SHOW_PREVIOUS_IMPORT, open);
  }, [onSelectAlbum]);
  /** An import from another catalog ended: what is shown follows it in
   * place, as after the other imports. The view, the selection and the open
   * photograph stay. */
  const showImportedCatalog = async (receipt: CatalogImportReceipt, endView: ImportEndView) => {
    if (!session) return;
    const { directory } = session;
    // Another library was opened meanwhile: this one is read when it opens.
    if (useLibraryStore.getState().sessionDirectory !== directory) return;
    const { added, replaced, virtualCopies, stacks, albumsCreated, snapshotsKept, changedPaths } = receipt;
    if (!(added || replaced || virtualCopies || stacks || albumsCreated || snapshotsKept || changedPaths.length))
      return;
    // Previous Import is now another batch. A photographer at work in the one
    // shown keeps it (Show opens the new one).
    const library = useLibraryStore.getState();
    if (endView === 'offer' && added && library.activeAlbumId === PREVIOUS_IMPORT_VIEW_ID) {
      holdPhotos(
        PREVIOUS_IMPORT_VIEW_ID,
        t('studio.library.albums.previousImport'),
        library.imageList.map((image) => image.path)
      );
      library.setLibrary({ activeAlbumId: ACTIVITY_PHOTOS_VIEW_ID });
    }
    // Everything typed so far is saved first; what cannot be saved (the
    // import changed it meanwhile) stays in its editor, which says so.
    await flushBeforeQuit();
    const unsaved = new Set(await flushRecipeSaves());
    const saved = changedPaths.filter((path) => !unsaved.has(path) && !holdsUnsavedRecipe(path));
    await recipesChangedOutside(saved).catch(() => {});
    // The import may have kept a snapshot of a photograph whose list is shown.
    const snapshots = useSnapshotStore.getState();
    if (snapshots.path && changedPaths.includes(snapshots.path))
      void snapshots.load(snapshots.path).catch((e) => notify.error(String(e)));
    window.dispatchEvent(new Event(SESSION_ALBUMS_CHANGED));
    window.dispatchEvent(new Event(IMPORTS_CHANGED));
    if (receipt.offline) window.dispatchEvent(new Event(OFFLINE_CHANGED));
    const text = useTextMetadataCache.getState();
    if (text.session === directory) void text.load(directory);
    void refreshAllFolderTrees();
    await Promise.all([refresh(), onRefresh?.()]).catch((e) => notify.error(String(e)));
  };
  // A folder changed in Session Folders: the summary, the folders listed
  // beside the session and the fixed folders follow.
  const refreshFolders = useCallback(async (directory: string) => {
    const summary = await invoke<SessionSummary>(Invokes.SessionSummary, { directory });
    if (useLibraryStore.getState().sessionDirectory !== directory) return;
    setSession(summary);
    const outside = outsideFolders(summary.folders);
    const trees = await sessionFolderTrees(outside);
    const { folderTrees, setLibrary } = useLibraryStore.getState();
    setLibrary({
      sessionFolders: summary.folders ?? [],
      rootPaths: [directory, ...trees.map((t) => t.path)],
      folderTrees: [...folderTrees.filter((tree) => tree.path === directory), ...trees]
    });
  }, []);
  // Undoing or redoing "Move contents" gives the folder role back to the
  // old folder or again to the new one (G38): the Library shows the roles
  // as they now are.
  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    let stop: (() => void) | undefined;
    void listen<{ session: string; refused?: string | null }>(SESSION_FOLDERS_CHANGED_EVENT, ({ payload }) => {
      // The files moved back, but the role could not (another role has
      // that folder now): said, and the roles shown as they are.
      if (payload.refused)
        notify.warning(i18n.t('session.folders.roleNotRestored', { error: payload.refused }), {
          autoClose: false
        });
      const directory = useLibraryStore.getState().sessionDirectory;
      if (directory) void refreshFolders(directory).catch(() => {});
    }).then((fn) => {
      if (disposed) fn();
      else stop = fn;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, [refreshFolders]);
  // A folder made the Capture, Selects or Output folder in the folder tree's
  // menu (G38): the same command Session Folders calls, with the folder the
  // user right-clicked instead of one picked in the dialog. Nothing moves,
  // so there is nothing to offer here; a refusal says why as a failure.
  const setRoleFolder = useCallback(
    async (role: FolderRole, path: string) => {
      const library = useLibraryStore.getState().sessionDirectory;
      if (!library) return;
      try {
        const change = await invoke<FolderChange>(Invokes.SessionSetFolder, {
          directory: library,
          role,
          path,
          moveContents: false
        });
        await refreshFolders(library);
        const name = i18n.t(`session.folders.role.${role}`);
        notify.success(
          change.folder.available
            ? i18n.t('studio.library.folders.roleSet', { folder: path, name })
            : i18n.t('studio.library.folders.roleSetMissing', { folder: path, name })
        );
      } catch (e) {
        notify.error(
          i18n.t('studio.library.folders.roleSetFailed', {
            name: i18n.t(`session.folders.role.${role}`),
            error: String(e)
          }),
          { autoClose: false }
        );
      }
    },
    [refreshFolders]
  );
  const refreshRef = useRef(refresh);
  refreshRef.current = refresh;
  // An XMP conflict resolved from the grid's menu: the bar's count follows.
  useEffect(() => {
    const changed = () => void refreshRef.current().catch(() => {});
    window.addEventListener(XMP_RESOLVED_EVENT, changed);
    return () => window.removeEventListener(XMP_RESOLVED_EVENT, changed);
  }, []);
  // Undo/redo can restore flags without going through mark(): refresh the
  // picked and pending-XMP counts after the catalog operation settles.
  useEffect(
    () =>
      useCatalogUndoStore.subscribe((state, previous) => {
        if (previous.busy && !state.busy) void refreshRef.current().catch(() => {});
      }),
    []
  );
  // Each settled photo write (editor save, batch paste/preset/reset, rating,
  // label…; written or not) can change how many XMP files are behind.
  useEffect(() => {
    const recount = throttleAsync(() => refreshRef.current().catch(() => {}), 1000);
    const stop = onPhotoWritesSettled(() => void recount());
    return () => {
      stop();
      recount.cancel();
    };
  }, []);
  // The folder list's "Synchronize Folder…".
  useEffect(() => {
    const open = (e: Event) => setSyncing({ folder: (e as CustomEvent<OpenFolderSyncDetail>).detail.folder });
    window.addEventListener(OPEN_FOLDER_SYNC_EVENT, open);
    return () => window.removeEventListener(OPEN_FOLDER_SYNC_EVENT, open);
  }, []);
  /** The library menu's "Synchronize Folder…": which folder (the one shown, else the library's). */
  const chooseFolderToSync = async () => {
    if (!session) return;
    try {
      // An album view's "folder" is its name ("Album: …"), not a place.
      const shown = useLibraryStore.getState().currentFolderPath;
      const picked = await openDialog({
        title: t('session.sync.chooseFolder'),
        directory: true,
        multiple: false,
        defaultPath: shown && !shown.startsWith('Album: ') ? shown : session.directory
      });
      if (typeof picked === 'string') setSyncing({ folder: picked });
    } catch (e) {
      notify.error(String(e));
    }
  };
  // A relink, or a check that found photographs gone or back, changes how
  // many photographs are offline.
  useEffect(() => {
    const changed = () => void refreshRef.current().catch(() => {});
    window.addEventListener(OFFLINE_CHANGED, changed);
    window.addEventListener(OFFLINE_COUNTED, changed);
    return () => {
      window.removeEventListener(OFFLINE_CHANGED, changed);
      window.removeEventListener(OFFLINE_COUNTED, changed);
    };
  }, []);
  // XMP sidecars another program changed: found on open, when the app is
  // back in front and when a folder is shown, then counted on the bar.
  useEffect(
    () =>
      sessionDirectory
        ? watchXmpSidecars(sessionDirectory, () => void refreshRef.current().catch(() => {}))
        : undefined,
    [sessionDirectory]
  );
  // A drive connected, ejected or mounted elsewhere while a library is open.
  const libraryOpen = Boolean(session?.directory);
  useEffect(() => (libraryOpen ? watchVolumes() : undefined), [libraryOpen]);

  const mark = useCallback(
    (flag: number, only?: string[]) => {
      const selectedImage = useEditorStore.getState().selectedImage;
      // Develop, the loupe and the full screen flag the photograph shown.
      const paths = only
        ? [...only]
        : flagTargets(useUIStore.getState(), selectedImage?.path, useLibraryStore.getState().multiSelectedPaths);
      if (!session || paths.length === 0) return;
      return (async () => {
        // The library keeps picks and rejects: a photograph it does not hold
        // is never written, and a key pressed while the bar's answer is still
        // on its way waits here for it instead of submitting a batch the
        // library answers with "not registered in the open library"
        // (FLAGOUT2, B6USEW12). A refused batch stops before catalogAction:
        // it changes nothing, leaves no undo step and does not clear Redo.
        if (!(await flagTargetsInLibraryNow(session.directory, paths))) return;
        // Rapid P/X/U commands must reach SQLite in keyboard order. Apply only
        // acknowledged changes, and never paint a previous session's response.
        noteTool('culling');
        await catalogAction(
          'flag',
          async ({ resolvePaths }) => {
            const changed = await invokeInOrder<CullingChange[]>(Invokes.SessionSetFlag, {
              directory: session.directory,
              paths: resolvePaths(paths),
              flag
            });
            if (useLibraryStore.getState().sessionDirectory === session.directory) {
              showCullingChanges(changed);
              void refresh().catch((e) =>
                notify.error(t('session.toasts.flagsSavedRefreshFailed', { error: String(e) }))
              );
            }
            return changed;
          },
          paths
        ).catch((e) => {
          const full = libraryFullNotice(e);
          if (full) notify.error(full.title, { detail: full.detail });
          else notify.error(t('session.toasts.flagsFailed', { error: String(e) }));
        });
      })();
    },
    [session, refresh, t]
  );
  const { showContextMenu } = useContextMenu();
  const setCenterSlot = useCallback((center: HTMLDivElement | null) => useSessionBar.getState().set({ center }), []);
  const setEndSlot = useCallback((end: HTMLDivElement | null) => useSessionBar.getState().set({ end }), []);
  useEffect(() => {
    useSessionBar.getState().set({ mark: session ? mark : null });
    return () => useSessionBar.getState().set({ mark: null });
  }, [mark, session]);

  // The File and Photo menus' commands (useAppMenu) run what the identity
  // menu, the Import button and P/U/X run; the latest closures, by ref.
  const menuCommands = useRef({
    flag: (_flag: number) => {},
    newSession: () => {},
    openSession: () => {},
    openRecent: (_directory: string) => {},
    importPhotos: () => {},
    idle: false,
    flaggable: false,
    open: false
  });
  menuCommands.current = {
    flag: (flag: number) => {
      void mark(flag);
      const ui = useUIStore.getState();
      requestAutoAdvance(
        viewerShown(ui)
          ? useEditorStore.getState().selectedImage?.path
          : (useLibraryStore.getState().libraryActivePath ?? undefined)
      );
    },
    newSession: () => {
      setImportAfterCreate(false);
      setForm('create');
    },
    openSession: () => void openSession(),
    openRecent: (directory: string) => void openRecentDirectory(directory),
    importPhotos: () => openIngest(),
    idle: !busy && !importing && !form,
    // As the keys: with a library open, no dialog over it.
    flaggable: !!session && !form,
    open: !!session
  };
  // Busy, importing and the open form live here, not in a store.
  useEffect(notifyAppCommandsChanged, [busy, importing, form, session]);
  useEffect(() => {
    const now = () => menuCommands.current;
    const flag = (value: number) => ({
      enabled: () => {
        const targets = flagTargets(
          useUIStore.getState(),
          useEditorStore.getState().selectedImage?.path,
          useLibraryStore.getState().multiSelectedPaths
        );
        return (
          now().flaggable &&
          !document.querySelector(COMMAND_DIALOG_SELECTOR) &&
          targets.length > 0 &&
          // The library keeps picks and rejects: as the bar's buttons, the
          // keys and these items do nothing for photographs it does not hold
          // (FLAGOUT2, B6USEW12).
          flagTargetsInLibrary(useLibraryStore.getState().sessionDirectory, targets)
        );
      },
      run: () => now().flag(value)
    });
    return registerAppCommands({
      new_session: { enabled: () => now().idle, run: () => now().newSession() },
      open_session: { enabled: () => now().idle, run: () => now().openSession() },
      import_photos: { enabled: () => now().idle && now().open, run: () => now().importPhotos() },
      flag_pick: flag(1),
      flag_unflag: flag(0),
      flag_reject: flag(-1)
    });
  }, []);

  const recentLibraries = useSettingsStore((state) => state.appSettings?.recentLibraries);
  const settingsLoaded = useSettingsStore((state) => !!state.appSettings);
  useEffect(() => {
    if (!settingsLoaded || recentLibraries !== undefined || !isTauri()) return;
    let active = true;
    void invoke<string | null>(Invokes.SessionLastDirectory)
      .then((directory) => {
        const current = useSettingsStore.getState();
        if (active && directory && current.appSettings && current.appSettings.recentLibraries === undefined) {
          void current.handleSettingsChange({ ...current.appSettings, recentLibraries: [directory] });
        }
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [settingsLoaded, recentLibraries]);
  useEffect(
    () =>
      registerAppCommands({
        clear_recent: {
          enabled: () => !!useSettingsStore.getState().appSettings?.recentLibraries?.length,
          run: () => {
            const current = useSettingsStore.getState();
            if (current.appSettings) void current.handleSettingsChange({ ...current.appSettings, recentLibraries: [] });
          }
        },
        ...Object.fromEntries(
          (recentLibraries ?? []).map((directory) => [
            `recent:${directory}`,
            {
              menu: { group: 'recent' as const, label: directory },
              enabled: () => menuCommands.current.idle,
              run: () => menuCommands.current.openRecent(directory)
            }
          ])
        )
      }),
    [recentLibraries]
  );

  useLayoutEffect(() => {
    const handler = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement;
      if (form) {
        // The import dialog's photo grid and its large view take their own
        // keys (arrows, Enter, Space; Escape leaves the large view, not the
        // dialog). Global shortcuts ignore keys while a dialog is open.
        if (target?.closest?.('.session-ingest-preview')) return;
        // A popup inside the dialog (the naming editor's token list or
        // preset name) closes itself on Escape and keeps the dialog open.
        if (target?.closest?.('[data-escape-local]')) return;
        if (e.key === 'Escape') {
          e.stopImmediatePropagation();
          e.preventDefault();
          if (!busy) setForm(null);
        }
        return;
      }
      if (
        document.querySelector('dialog[open], [aria-modal="true"]') ||
        target.closest('input,textarea,select,[contenteditable="true"]')
      )
        return;
      const settings = useSettingsStore.getState();
      const actions =
        buildComboMap(settings.appSettings?.keybinds).get(normalizeCombo(e, settings.osPlatform).join('+')) ?? [];
      for (const action of actions) {
        if (action.startsWith('flag_') && runAppCommand(action)) {
          e.preventDefault();
          e.stopImmediatePropagation();
          break;
        }
      }
    };
    window.addEventListener('keydown', handler, true);
    return () => window.removeEventListener('keydown', handler, true);
  }, [mark, form, session, busy]);

  const chooseFolder = async (setter: (value: string) => void, title: string, purpose: string) => {
    try {
      const value = await openDialog({ directory: true, multiple: false, title, purpose });
      if (typeof value === 'string') setter(value);
    } catch (e) {
      setError(String(e));
    }
  };
  const openSession = async () => {
    const directory = await openDialog({
      directory: true,
      multiple: false,
      title: t('session.dialogs.openTitle'),
      purpose: 'library'
    });
    if (typeof directory !== 'string') return;
    await openRecentDirectory(directory);
  };
  const openRecentDirectory = async (directory: string) => {
    setBusy(true);
    setError('');
    try {
      await switchLibraryAfterSaves(async () =>
        navigate(await invoke<SessionSummary>(Invokes.SessionOpen, { directory }))
      );
    } catch (e) {
      const full = libraryFullNotice(e);
      setError(full?.title ?? String(e));
      if (full) notify.error(full.title, { detail: full.detail });
      else notify.error(String(e));
    } finally {
      setBusy(false);
    }
  };
  const openImport = () => {
    clearImportPreview();
    setRelinks({});
    setForm('import');
  };
  /** Imports into the open catalog, else creates one to import into. */
  const startImport = () => {
    if (session?.manifest.mode === 'catalog') return openImport();
    setImportAfterCreate(true);
    setForm('create');
  };
  /** The name a new library gets: the one typed, else for a catalog the
   * name its field shows ("Photo library", as Lightroom and Capture One open
   * into a default catalog); a session's field shows only an example. */
  const libraryName = (asCatalog: boolean) => name.trim() || (asCatalog ? t('session.create.catalogPlaceholder') : '');
  const create = async (event: React.FormEvent) => {
    event.preventDefault();
    setBusy(true);
    setError('');
    const asCatalog = catalog || importAfterCreate;
    const chosenName = libraryName(asCatalog);
    if (!chosenName) {
      setBusy(false);
      return;
    }
    try {
      const directory = await join(parent, chosenName + (asCatalog ? '.catalog' : ''));
      const created = await switchLibraryAfterSaves(async () => {
        await navigate(
          await invoke<SessionSummary>(Invokes.SessionCreate, {
            directory,
            name: chosenName,
            catalog: asCatalog
          })
        );
        return true;
      });
      if (!created) return;
      if (importAfterCreate) {
        setImportAfterCreate(false);
        openImport();
      } else if (addAfterLibrary) {
        // Straight on to the import review in the same open dialog: closing
        // it first would queue a close event that dismisses the review.
        const paths = addAfterLibrary;
        setAddAfterLibrary(null);
        openIngest(paths);
      } else setForm(null);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };
  /** Lists the photographs in `paths` (folders opened up) in the ingest
   * dialog, after those already there unless `replace`. Photographs the
   * library already holds start unchecked. */
  const addSources = async (paths: string[], replace: boolean) => {
    // A new list (a new dialog) makes scans still running for the old one stale.
    const list = replace ? ++scanList.current : scanList.current;
    if (replace) {
      listed.current = [];
      setSources([]);
      setScanGeneration(0);
      setIngestOrder(null);
      setChosen(new Set());
      setRatings({});
      scansRunning.current = 0;
      setScanning(false);
    }
    if (!paths.length) return;
    scansRunning.current++;
    setScanning(true);
    try {
      const scan = await invoke<IngestScan>(Invokes.SessionIngestScan, {
        directory: session?.directory ?? null,
        paths
      });
      if (list !== scanList.current) return;
      setScanGeneration((current) => Math.max(current, scan.generation ?? 0));
      const known = new Set(listed.current.map((file) => file.path));
      const added = scan.files.filter((file) => !known.has(file.path));
      listed.current = [...listed.current, ...added];
      setSources(listed.current);
      setChosen((selected) => {
        const next = new Set(selected);
        for (const file of added) if (!file.duplicate) next.add(file.path);
        return next;
      });
      if (!listed.current.length) setError(t('session.ingest.noPhotos'));
      else if (scan.truncated) setError(t('session.ingest.truncated', { n: scan.files.length.toLocaleString() }));
      else setError('');
    } catch (e) {
      if (list === scanList.current) setError(String(e));
    } finally {
      if (list === scanList.current && --scansRunning.current <= 0) setScanning(false);
    }
  };
  const openIngest = (paths: string[] = [], next: IngestTarget = NO_TARGET) => {
    setImportMetadata(null);
    try {
      setImportKeywords(window.localStorage?.getItem(IMPORT_KEYWORDS_KEY) ?? '');
    } catch {
      // Keep the last value in this running app when storage is unavailable.
    }
    setTarget(next);
    setAddToAlbum(true);
    setForm('ingest');
    void addSources(paths, true);
  };
  useEffect(() => {
    const directory = session?.directory;
    if (form !== 'ingest' || !directory) return;
    let current = true;
    void libraryKeywords(directory)
      .then((values) => {
        if (current) setKnownImportKeywords(values.map(({ value }) => value));
      })
      .catch(() => {});
    return () => {
      current = false;
      setKnownImportKeywords([]);
    };
  }, [form, session?.directory]);
  const importExternal = useRef<(paths: string[]) => void>(() => {});
  importExternal.current = (paths) => {
    if (importing) return;
    if (session) return openIngest(paths);
    if (busy || form) return;
    // No library yet: create or open one first, then add (addAfterLibrary).
    setAddAfterLibrary(paths);
    setCatalog(false);
    setImportAfterCreate(false);
    setForm('create');
  };
  useEffect(() => {
    // Dialog dismissed without a library: the photo is not added later.
    if (!form && !session && !busy) setAddAfterLibrary(null);
  }, [form, session, busy]);
  useEffect(() => {
    // An opened library (Open… in the create dialog, which stays open):
    // the import review replaces the dialog's content without closing it.
    if (!session || !addAfterLibrary || busy || form !== 'create') return;
    const paths = addAfterLibrary;
    setAddAfterLibrary(null);
    openIngest(paths);
    // openIngest is recreated each render; the trigger is the library arriving.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session, addAfterLibrary, busy, form]);
  useEffect(() => {
    const open = (event: Event) => importExternal.current((event as CustomEvent<{ paths: string[] }>).detail.paths);
    window.addEventListener('rawtonic:import-external-photo', open);
    return () => window.removeEventListener('rawtonic:import-external-photo', open);
  }, []);
  const extensions = () => {
    const types = useSettingsStore.getState().supportedTypes;
    return types ? [...types.raw, ...types.nonRaw] : FALLBACK_EXTENSIONS;
  };
  const chooseSources = async (folders: boolean) => {
    try {
      const value = await openDialog(
        folders
          ? { multiple: true, directory: true, title: t('session.ingest.chooseFolderTitle'), purpose: 'ingest' }
          : {
              multiple: true,
              directory: false,
              title: t('session.ingest.chooseTitle'),
              purpose: 'ingest',
              filters: [{ name: t('session.ingest.photographs'), extensions: extensions() }]
            }
      );
      const paths = Array.isArray(value) ? value : value ? [value] : [];
      if (paths.length) await addSources(paths, false);
    } catch (e) {
      setError(String(e));
    }
  };

  /** Files dropped onto the window: the ingest dialog with them (never a
   * silent copy), onto an album or folder with that as the target. */
  const onFileDrop = ({ paths, target: onto }: FileDrop) => {
    if (!session) {
      notify.info(t('session.drop.noLibrary'));
      return;
    }
    if (importing) {
      notify.info(t('session.drop.importing'));
      return;
    }
    // Synchronize Folder and the library copy are dialogs of their own.
    if (syncing || transfer) return;
    if (form && form !== 'ingest') return;
    const next: IngestTarget = {
      folder:
        onto?.kind === 'folder' && folderAcceptsDrop(onto.path, session.directory, session.manifest.mode === 'catalog')
          ? onto.path
          : null,
      album: onto?.kind === 'album' ? { id: onto.id, name: onto.name } : null
    };
    if (form === 'ingest') {
      // More files dropped onto the open dialog join the list.
      if (next.folder || next.album) setTarget(next);
      void addSources(paths, false);
    } else openIngest(paths, next);
  };
  useWindowFileDrop(onFileDrop, setFileDrag);
  // The folder list's "Import into this folder…": the dialog with that
  // destination and no photographs yet.
  const importInto = useRef<(folder: string) => void>(() => {});
  importInto.current = (folder: string) => {
    if (!session || importing) return;
    if (form === 'ingest') setTarget((current) => ({ ...current, folder }));
    else if (!form) openIngest([], { folder, album: null });
  };
  useEffect(() => {
    const open = (e: Event) => importInto.current((e as CustomEvent<OpenIngestDetail>).detail.folder);
    window.addEventListener(OPEN_INGEST_EVENT, open);
    return () => window.removeEventListener(OPEN_INGEST_EVENT, open);
  }, []);
  // The folder tree's "Set as Capture/Selects/Output Folder…" (G38), the
  // latest closure of the handler that owns the session summary.
  const setRoleFolderRef = useRef(setRoleFolder);
  setRoleFolderRef.current = setRoleFolder;
  useEffect(() => {
    const set = (e: Event) => {
      const { role, folder } = (e as CustomEvent<SetRoleFolderDetail>).detail;
      void setRoleFolderRef.current(role, folder);
    };
    window.addEventListener(SET_ROLE_FOLDER_EVENT, set);
    return () => window.removeEventListener(SET_ROLE_FOLDER_EVENT, set);
  }, []);

  // Folders › "Add Folder…" (useAppNavigation): its dialog, for the folder chosen.
  const [addFolder, setAddFolder] = useState<AddFolderDetail | null>(null);
  const openAddFolder = useRef<(detail: AddFolderDetail) => void>(() => {});
  openAddFolder.current = (detail) => {
    if (!session) return void detail.show();
    if (importing) {
      notify.info(t('session.drop.importing'));
      return;
    }
    setAddFolder(detail);
  };
  useEffect(() => listenForAddFolder((detail) => openAddFolder.current(detail)), []);

  // Recomputed whenever the sources or the target change, never kept from
  // the last import (ingestMode.ts has the rules).
  const modeChoice = preselectIngestMode({
    catalog: session?.manifest.mode === 'catalog',
    files: sources,
    intoFolder: Boolean(target.folder)
  });
  const preselected = modeChoice.mode;
  useEffect(() => setMode(preselected), [sources, target.folder, preselected]);
  const ingestMode: IngestMode = mode === 'add' && modeChoice.canAdd ? 'add' : 'copy';
  // The choice of separate JPEGs is offered only when there are pairs.
  const supportedTypes = useSettingsStore((state) => state.supportedTypes);
  const pairsChosen = useMemo(
    () =>
      hasRawJpegPairs(
        sources.filter((file) => chosen.has(file.path)).map((file) => file.path),
        rawSources ?? supportedTypes?.raw ?? FALLBACK_RAW
      ),
    [sources, chosen, rawSources, supportedTypes]
  );

  // The card the listed photographs all come from (for Eject after import).
  const sourceCard =
    sources.length > 0
      ? (cards.find((card) => sources.every((file) => onCard(file.path, card.mountPoint))) ?? null)
      : null;

  const ingest = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!session) return;
    const files = chosenInOrder;
    if (!files.length) return;
    const adding = ingestMode === 'add';
    try {
      window.localStorage?.setItem(IMPORT_KEYWORDS_KEY, importKeywords);
    } catch {
      // The keywords still apply to this import.
    }
    setForm(null);
    await runIngest(files, {
      adding,
      folder: adding ? null : target.folder,
      album: addToAlbum ? target.album : null,
      separateJpeg,
      metadata: withRatings(
        withImportKeywords(importMetadata, importKeywords, knownImportKeywords),
        ratings,
        files,
        separateJpeg
          ? undefined
          : companionRaws(files, rawSources ?? useSettingsStore.getState().supportedTypes?.raw ?? FALLBACK_RAW)
      ),
      eject: ejectAfter ? (sourceCard?.mountPoint ?? null) : null
    });
  };

  /** Runs an ingest of `files` (the import dialog's, or Folders › Add
   * Folder… in a catalog, which adds where they are): one task of the
   * activity centre with Cancel, the photographs appearing as each comes
   * in, the result reported, the library's counts refreshed. */
  /** The notice offering Show for the last import (`reportIngest`). */
  const importShowNotice = useRef<NoticeId | null>(null);
  // Another library: the last import's Show is not for it.
  useEffect(
    () => () => {
      if (importShowNotice.current != null) notify.dismiss(importShowNotice.current);
      importShowNotice.current = null;
    },
    [session?.directory]
  );
  const runIngest = async (
    files: string[],
    {
      adding,
      folder,
      album,
      separateJpeg,
      metadata,
      eject = null,
      destination: shown
    }: {
      adding: boolean;
      folder: string | null;
      album: { id: string; name: string } | null;
      separateJpeg: boolean;
      metadata: ImportMetadata | null;
      /** The card to eject once every photograph came off it verified. */
      eject?: string | null;
      /** The folder the grid shows meanwhile (else the first one's). */
      destination?: string;
    }
  ) => {
    if (!session) return;
    cancelRequested.current = false;
    // The last import's Show would open this one's photographs.
    if (importShowNotice.current != null) notify.dismiss(importShowNotice.current);
    importShowNotice.current = null;
    setImporting(true);
    setProgress({ current: 0, total: files.length, mbps: 0 });
    let activity: UserActivity | null = null;
    try {
      // The grid shows where the photographs go, and they appear in it as
      // each is copied (useTauriListeners, `session-ingest-imported`).
      // Added photographs appear in their own folders: the first one's is shown.
      const destination = shown ?? (adding ? dirname(files[0]) : (folder ?? sessionFolderPath(session, 'capture')));
      setImportMode(adding ? 'add' : 'copy');
      if (useUIStore.getState().activeView !== 'editor') await onNavigate(destination);
      // The view this import shows; still shown afterwards, it changes to Previous Import.
      const shownView = useLibraryStore.getState().currentFolderPath;
      // From here on a key, click or scroll means the user works meanwhile.
      activity = watchUserActivity();
      // Cancel pressed before the ingest started (the backend clears its
      // cancel flag when it starts): nothing is copied.
      if (cancelRequested.current) return;
      noteTool('ingest');
      const results = await invoke<ImportResult[]>(Invokes.SessionIngest, {
        directory: session.directory,
        sources: files,
        mode: adding ? 'add' : 'copy',
        template,
        sequenceStart,
        backup,
        folder,
        separateJpeg,
        metadata,
        // Kept with the ingest job, so a resumed import fills the album too.
        album: album?.id ?? null
      });
      let albumError: string | null = null;
      if (album) {
        // Photographs only: a companion JPEG is no photograph of the library.
        const paths = results
          .filter((r) => r.destination && !r.error && !r.companion_of)
          .map((r) => r.destination as string);
        if (paths.length)
          try {
            await invoke(Invokes.SessionAlbumAdd, { directory: session.directory, id: album.id, paths });
            window.dispatchEvent(new Event(SESSION_ALBUMS_CHANGED));
          } catch (e) {
            albumError = String(e);
          }
      }
      // Only a copy ejects: photographs added where they are stay on that
      // drive, and taking it away would leave them offline.
      const card = cancelRequested.current || adding ? null : cardToEject(eject, files, results);
      if (card)
        void invoke(Invokes.SessionEjectCard, { mountPoint: card })
          .then(() => notify.success(t('session.ingest.ejected', { name: cardName(card) })))
          .catch((e) => notify.warn(t('session.ingest.ejectFailed', { name: cardName(card), error: String(e) })));
      await refresh();
      // Lightroom shows the new photographs after Import; a dated destination
      // (Photos/2026/2026-10-31) would otherwise leave the shown folder empty.
      // A photograph open in Develop, the loupe or full screen stays open, and
      // so does whatever the user culls while the import runs: the view, its
      // selection and their rating keys stay theirs, the notice offers Show.
      // Decided now, after the refresh, with what is shown now.
      const endView = importEndView({
        // A JPEG joining a RAW already there forms no import batch.
        imported: results.some((r) => r.destination && !r.skipped && !r.error && !r.companion_of),
        viewerShown: viewerShown(useUIStore.getState()),
        sameView: useLibraryStore.getState().currentFolderPath === shownView,
        acted: activity.acted()
      });
      activity.stop();
      const directory = session.directory;
      // Show opens Previous Import only while that is this import's batch:
      // a newer one (the next import, a hot folder's or a tethered camera's
      // capture, also one that began while this import ran) holds other
      // photographs, and Show then does nothing; so in another library.
      const mine = results.find((r) => r.destination && !r.skipped && !r.error && !r.companion_of)?.destination;
      importShowNotice.current = reportIngest(results, {
        adding,
        cancelled: results.length < files.length,
        album: album?.name ?? null,
        albumError,
        show:
          endView === 'offer' && mine
            ? () => {
                if (useLibraryStore.getState().sessionDirectory !== directory) return;
                void previousImport(directory)
                  .then(({ paths }) => {
                    if (
                      useLibraryStore.getState().sessionDirectory === directory &&
                      paths.some((path) => samePath(path, mine))
                    )
                      window.dispatchEvent(new Event(SHOW_PREVIOUS_IMPORT));
                  })
                  .catch(() => {});
              }
            : undefined
      });
      if (endView === 'show') window.dispatchEvent(new Event(SHOW_PREVIOUS_IMPORT));
    } catch (e) {
      notify.error(String(e), { autoClose: false });
    } finally {
      activity?.stop();
      setImporting(false);
      window.dispatchEvent(new Event(IMPORTS_CHANGED));
    }
  };

  // Where the ingest copies to: the full path, so a folder on another drive
  // is plain to see, and that drive's name.
  const destinationPath = target.folder ?? (session ? sessionFolderPath(session, 'capture') : '/Capture');
  const relativeDestination = session && relativePathBelow(destinationPath, session.directory);
  const destinationLabel = relativeDestination
    ? [session?.manifest.name, ...relativeDestination.split(/[\\/]/)].join(' / ')
    : fileName(destinationPath);
  const destinationVolume = volumeOf(destinationPath);

  return (
    <>
      {/* One bar for the job (left), the workspace's modules (middle, filled
          by the studio) and the job's actions (right), like Lightroom's
          identity plate and module picker on a single row. */}
      <div
        ref={setBarElement}
        className={`session-bar${compactBar ? ' is-compact' : ''}`}
        data-tauri-drag-region={nativeTitlebar || undefined}
      >
        <div className="session-bar-start" data-tauri-drag-region={nativeTitlebar || undefined}>
          <span className="session-mark" title={t('session.bar.markTitle')} aria-hidden>
            <RawtonicMark size={18} />
          </span>
          <button
            className="session-identity"
            onClick={(e) => {
              const rect = e.currentTarget.getBoundingClientRect();
              showContextMenu(rect.left, rect.bottom + 4, [
                {
                  label: t('session.menu.open'),
                  icon: FolderOpen,
                  onClick: () => void openSession()
                },
                {
                  label: t('session.menu.new'),
                  icon: FolderPlus,
                  onClick: () => {
                    setImportAfterCreate(false);
                    setForm('create');
                  }
                },
                {
                  label: t('session.menu.importFrom'),
                  icon: Import,
                  onClick: startImport
                },
                {
                  label: t('session.sync.menu'),
                  icon: RefreshCcw,
                  disabled: !session,
                  onClick: () => void chooseFolderToSync()
                },
                {
                  // Every folder of the library, drives not connected included
                  // (their photographs are listed as not available).
                  label: t('session.sync.menuLibrary'),
                  icon: RefreshCcw,
                  disabled: !session,
                  onClick: () => setSyncing({ folder: null })
                },
                {
                  // Capture, Selects and Output, inside or outside the session (G38).
                  label: t('session.folders.menu'),
                  icon: FolderOpen,
                  disabled: session?.manifest.mode !== 'session',
                  onClick: () => setFoldersOpen(true)
                },
                {
                  // The selection, or what the folder or album shows (G39).
                  label: t('session.catalogExport.menu'),
                  icon: Database,
                  disabled: !session,
                  onClick: () => {
                    const { multiSelectedPaths, imageList } = useLibraryStore.getState();
                    setCatalogExport({
                      selected: [...multiSelectedPaths],
                      shown: imageList.map((image) => image.path)
                    });
                  }
                },
                {
                  // Into catalogs only: a session stays self-contained (G40).
                  label: t('session.catalogImport.menu'),
                  icon: Import,
                  disabled: session?.manifest.mode !== 'catalog',
                  onClick: () => setCatalogImport(true)
                },
                {
                  label: t('session.transfer.transfer'),
                  icon: FolderOpen,
                  disabled: !session || !!hotFolder,
                  onClick: () => setTransfer('transfer')
                },
                {
                  label: t('session.transfer.backup'),
                  icon: Database,
                  disabled: !session || !!hotFolder,
                  onClick: () => setTransfer('backup')
                },
                {
                  label: t('session.transfer.restore'),
                  icon: FolderOpen,
                  disabled: !!hotFolder,
                  onClick: () => setTransfer('restore')
                }
              ]);
            }}
            disabled={busy || importing}
            aria-haspopup="menu"
            title={session?.directory || t('session.bar.identityTitle')}
          >
            {session?.manifest.mode === 'catalog' ? <Database size={15} /> : <FolderOpen size={15} />}
            <span>{session?.manifest.name || t('session.bar.noSession')}</span>
            <ChevronDown size={12} />
          </button>
          {session && (
            <span
              className="session-count"
              data-tauri-drag-region={nativeTitlebar || undefined}
              // Cut off in a narrow window: the full count as a tooltip.
              onMouseEnter={(e) => {
                const count = e.currentTarget;
                count.title = count.scrollWidth > count.clientWidth ? (count.textContent ?? '') : '';
              }}
            >
              <span className="session-count-total">
                {t('session.bar.photos', {
                  count: imageList.length,
                  formatted: imageList.length.toLocaleString()
                })}
                {gridPicked > 0 && ` · ${t('session.bar.picked', { count: gridPicked })}`}
              </span>
              {gridMissing > 0 && (
                <span
                  className="session-count-offline"
                  role="img"
                  aria-label={t('offline.sessionCount', { count: gridMissing })}
                  title={t('offline.sessionCountTitle')}
                >
                  <span
                    className="session-count-status-text"
                    aria-hidden
                  >{` · ${t('offline.sessionCount', { count: gridMissing })}`}</span>
                </span>
              )}
              <SessionXmpStatus
                key={session.directory}
                directory={session.directory}
                count={session.xmp_pending}
                onChanged={() => refresh().catch(() => {})}
              />
            </span>
          )}
          <ActivityCentre />
        </div>
        <div className="session-bar-center" ref={setCenterSlot} />
        <div className="session-bar-end" data-tauri-drag-region={nativeTitlebar || undefined}>
          <button
            className="session-action"
            disabled={!session || importing}
            title={t('session.bar.ingestTitle', { context: session?.manifest.mode })}
            onClick={() => openIngest()}
          >
            <ArrowDownToLine size={14} />
            <span>{t('session.bar.ingest')}</span>
          </button>
          <button
            className={`session-action${hotFolder ? ' is-active' : ''}`}
            disabled={!session}
            aria-pressed={!!hotFolder}
            title={
              hotFolder?.missing
                ? t('session.bar.hotFolderMissingTitle', { folder: hotFolder.folder })
                : hotFolder
                  ? t('session.bar.hotFolderWatching', {
                      folder: hotFolder.folder,
                      count: hotFolder.imported
                    })
                  : t('session.bar.hotFolderTitle', { context: session?.manifest.mode })
            }
            onClick={() => void openHotFolder()}
          >
            <FolderSync size={14} />
            <span>
              {hotFolder?.missing
                ? t('session.bar.hotFolderMissing')
                : hotFolder
                  ? t('session.bar.hotFolderCount', { imported: hotFolder.imported })
                  : t('session.bar.hotFolder')}
            </span>
          </button>
          <button
            className={`session-action${tether ? ' is-active' : ''}`}
            disabled={!session}
            aria-pressed={tetherOpen}
            title={
              captureShortcut
                ? `${tetherTitle}\n${t('studio.workspace.withShortcut', {
                    label: t('settings.keybinds.actions.tether_capture'),
                    shortcut: captureShortcut
                  })}`
                : tetherTitle
            }
            onClick={() => setTetherOpen((open) => !open)}
          >
            <Camera size={14} />
            <span>{tether ? tether.camera.model : t('session.bar.tether')}</span>
          </button>
          <div className="session-bar-slot" ref={setEndSlot} />
          {windowControls}
        </div>
      </div>
      {/* Stays mounted while a camera is connected, so the Capture shortcut, capture
          reports and disconnects work with the panel closed. */}
      {(tetherOpen || tether) && session && (
        <TetherPanel
          hidden={!tetherOpen}
          directory={session.directory}
          jobName={session.manifest.name}
          status={tether}
          onStatus={setTether}
          onClose={() => setTetherOpen(false)}
        />
      )}
      {!session && imageList.length === 0 && roots.length === 0 && !selectedPhoto && (
        <div className="session-welcome">
          <RawtonicMark size={48} />
          <h1>{t('session.welcome.title')}</h1>
          <p>{t('session.welcome.body')}</p>
          <FirstStartToolsSide />
          <div className="session-welcome-modes">
            <button
              className="session-welcome-mode"
              aria-label={t('session.welcome.create')}
              aria-describedby="welcome-session-description"
              onClick={() => {
                setCatalog(false);
                setImportAfterCreate(false);
                setForm('create');
              }}
            >
              <FolderOpen size={24} aria-hidden />
              <strong>{t('session.create.session')}</strong>
              <span className="session-mode-purpose">{t('session.create.sessionHint')}</span>
              <span id="welcome-session-description" className="session-mode-description">
                {t('session.create.sessionDescription')}
              </span>
              <span className="session-mode-cta">
                {t('session.welcome.create')} <ArrowRight size={15} aria-hidden />
              </span>
            </button>
            <button
              className="session-welcome-mode"
              aria-label={t('session.welcome.createCatalog')}
              aria-describedby="welcome-catalog-description"
              onClick={() => {
                setCatalog(true);
                setImportAfterCreate(false);
                setForm('create');
              }}
            >
              <Database size={24} aria-hidden />
              <strong>{t('session.create.catalog')}</strong>
              <span className="session-mode-purpose">{t('session.create.catalogHint')}</span>
              <span id="welcome-catalog-description" className="session-mode-description">
                {t('session.create.catalogDescription')}
              </span>
              <span className="session-mode-cta">
                {t('session.welcome.createCatalog')} <ArrowRight size={15} aria-hidden />
              </span>
            </button>
          </div>
          <div className="session-welcome-existing">
            <button onClick={() => useUIStore.getState().setUI({ isSettingsOpen: true })}>
              {t('studio.workspace.preferences')}
            </button>
            <button className="session-action" onClick={() => void openSession()}>
              <FolderOpen size={16} aria-hidden />
              {t('session.welcome.open')}
            </button>
            <button className="session-welcome-import" onClick={startImport}>
              {t('session.welcome.importFrom')}
            </button>
          </div>
          <span>{t('session.welcome.tagline')}</span>
        </div>
      )}
      {fileDrag && session && !importing && !syncing && !transfer && (!form || form === 'ingest') && (
        <div className="session-drop-overlay" aria-hidden>
          <span>
            <ArrowDownToLine size={18} />
            {t('session.drop.overlay', { name: session.manifest.name })}
          </span>
        </div>
      )}
      {syncing && session && (
        <FolderSyncDialog
          directory={session.directory}
          folder={syncing.folder}
          onClose={() => setSyncing(null)}
          onApplied={(applied) => {
            // Moved, added and removed photographs: counts, folders, the
            // grid, Missing Photographs and Previous Import follow.
            void refresh().catch(() => {});
            window.dispatchEvent(new Event(OFFLINE_CHANGED));
            window.dispatchEvent(new CustomEvent(FOLDER_SYNC_APPLIED, { detail: applied }));
            window.dispatchEvent(new Event(IMPORTS_CHANGED));
          }}
        />
      )}
      {foldersOpen && session && (
        <SessionFoldersDialog
          directory={session.directory}
          onClose={() => setFoldersOpen(false)}
          onChanged={() => void refreshFolders(session.directory)}
        />
      )}
      {catalogExport && session && (
        <CatalogExportDialog
          directory={session.directory}
          name={session.manifest.name}
          selected={catalogExport.selected}
          shown={catalogExport.shown}
          onClose={() => setCatalogExport(null)}
          onOpen={async (directory) => {
            await switchLibraryAfterSaves(async () =>
              navigate(await invoke<SessionSummary>(Invokes.SessionOpen, { directory }))
            );
          }}
        />
      )}
      {addFolder && session && (
        <AddFolderDialog
          folder={addFolder.folder}
          directory={session.directory}
          catalog={session.manifest.mode === 'catalog'}
          onClose={() => setAddFolder(null)}
          onShow={() => {
            setAddFolder(null);
            void addFolder.show();
          }}
          onCopy={() => {
            // The verified copy import with the folder's photographs (G39 AF).
            setAddFolder(null);
            openIngest([addFolder.folder]);
          }}
          onAdd={(files) => {
            setAddFolder(null);
            void (async () => {
              // Listed in Folders and shown while its photographs come in.
              await addFolder.show();
              await runIngest(files, {
                adding: true,
                folder: null,
                album: null,
                separateJpeg: false,
                metadata: null,
                destination: addFolder.folder
              });
            })();
          }}
        />
      )}
      {catalogImport && session && (
        <CatalogImportDialog
          directory={session.directory}
          onClose={() => setCatalogImport(false)}
          onDone={showImportedCatalog}
        />
      )}
      {transfer && (
        <LibraryTransferDialog
          purpose={transfer}
          directory={session?.directory}
          name={session?.manifest.name}
          onClose={() => setTransfer(null)}
          onOpen={async (directory) => {
            await switchLibraryAfterSaves(async () =>
              navigate(await invoke<SessionSummary>(Invokes.SessionOpen, { directory }))
            );
          }}
        />
      )}
      <dialog
        ref={dialog}
        style={form === 'ingest' ? ingestSize.style : undefined}
        className={`session-dialog ${form === 'ingest' ? 'session-ingest-dialog' : ''}`}
        onCancel={(e) => {
          if (busy) e.preventDefault();
          else setForm(null);
        }}
        onClose={() => {
          setForm(null);
          setImportAfterCreate(false);
        }}
        aria-labelledby="session-dialog-title"
      >
        {form === 'ingest' &&
          !ingestSize.size.maximized &&
          INGEST_RESIZE_EDGES.map((edge) => (
            <div
              key={edge}
              aria-hidden
              className={`ingest-resize ingest-resize-${edge}`}
              onPointerDown={(e) => ingestSize.start(e, edge)}
            />
          ))}
        <div
          className="session-dialog-header"
          onDoubleClick={(e) => {
            if (form === 'ingest' && !(e.target as HTMLElement).closest('button')) ingestSize.toggle();
          }}
        >
          <div>
            <h2 id="session-dialog-title">
              {form === 'create'
                ? importAfterCreate
                  ? t('session.create.importTitle')
                  : t('session.create.title')
                : form === 'hotfolder'
                  ? t('session.hotFolder.title')
                  : form === 'import'
                    ? t('session.import.title')
                    : t('session.ingest.title')}
            </h2>
            <p>
              {form === 'create'
                ? importAfterCreate
                  ? t('session.create.importSubtitle')
                  : t('session.create.subtitle')
                : form === 'hotfolder'
                  ? t('session.hotFolder.subtitle')
                  : form === 'import'
                    ? t('session.import.subtitle')
                    : t('session.ingest.subtitle')}
            </p>
          </div>
          {form === 'ingest' && (
            <button
              type="button"
              className="session-icon-button"
              title={t(ingestSize.size.maximized ? 'session.dialogs.restore' : 'session.dialogs.maximize')}
              aria-label={t(ingestSize.size.maximized ? 'session.dialogs.restore' : 'session.dialogs.maximize')}
              onClick={ingestSize.toggle}
            >
              {ingestSize.size.maximized ? <Minimize2 size={19} /> : <Maximize2 size={19} />}
            </button>
          )}
          <button
            className="session-icon-button"
            aria-label={t('session.dialogs.close')}
            disabled={busy}
            onClick={() => setForm(null)}
          >
            <X size={19} />
          </button>
        </div>
        {form === 'import' ? (
          <form onSubmit={(e) => void runImport(e)}>
            <label className="session-field">
              {t('session.import.source')}
              <div className="session-backup">
                <input
                  aria-label={t('session.import.sourceAria')}
                  value={importSource}
                  placeholder={t('session.import.sourcePlaceholder')}
                  spellCheck={false}
                  required
                  onChange={(e) => {
                    setImportSource(e.target.value);
                    clearImportPreview();
                  }}
                />
                <button
                  type="button"
                  className="session-icon-button"
                  aria-label={t('session.import.chooseSource')}
                  onClick={() =>
                    void openDialog({
                      title: t('session.import.chooseSource'),
                      purpose: 'catalogImport',
                      multiple: false,
                      directory: false,
                      filters: [
                        {
                          name: t('session.import.filterName'),
                          extensions: ['lrcat', 'cosessiondb', 'cocatalog', 'cocatalogdb']
                        }
                      ]
                    }).then((value) => {
                      if (typeof value === 'string') {
                        setImportSource(value);
                        clearImportPreview();
                      }
                    })
                  }
                >
                  <FolderOpen size={16} />
                </button>
              </div>
            </label>
            {importPreview && (
              <div className="session-import-preview" role="status">
                <p>
                  <strong>{importPreview.name}</strong>
                  {t('session.import.preview', {
                    items: [
                      t('session.import.photos', { count: importPreview.photos }),
                      t('session.import.edited', { count: importPreview.edited }),
                      t('session.import.albums', { count: importPreview.albums }),
                      importPreview.copies ? t('session.import.copies', { count: importPreview.copies }) : null,
                      importPreview.keywords
                        ? t('session.import.keywordLibrary', { count: importPreview.keywords })
                        : null,
                      importPreview.notRead.keywordSynonyms
                        ? t('session.import.keywordSynonymsNotImported', {
                            count: importPreview.notRead.keywordSynonyms
                          })
                        : null,
                      importPreview.notRead.smartAlbums
                        ? t('session.import.smartAlbumsNotImported', {
                            count: importPreview.notRead.smartAlbums
                          })
                        : null
                    ]
                      .filter(Boolean)
                      .join(t('session.import.separator'))
                  })}
                </p>
                {KEYWORD_NOTES.some((field) => importPreview.notRead[field]?.length) && (
                  <ul className="session-import-keyword-notes">
                    {KEYWORD_NOTES.map((field) => {
                      const names = keywordNoteNames(importPreview.notRead, field);
                      if (!names.length) return null;
                      const line = (shown: string[]) =>
                        t(`session.import.${field}`, {
                          names: shown.join(', ') + (shown.length < names.length ? ', …' : '')
                        });
                      // At most ten names in the line; a longer list opens
                      // (also from the keyboard) to show all of them.
                      return (
                        <li key={field}>
                          {names.length > 10 ? (
                            <details>
                              <summary>{line(names.slice(0, 10))}</summary>
                              {names.join(', ')}
                            </details>
                          ) : (
                            line(names)
                          )}
                        </li>
                      );
                    })}
                  </ul>
                )}
                <ul>
                  {importPreview.roots.map((root) => (
                    <li key={root.folder}>
                      <span title={root.folder}>
                        {t('session.import.rootFound', {
                          folder: root.folder.split(/[\\/]/).slice(-2).join(pathSeparator(root.folder)),
                          found: root.found,
                          count: root.photos
                        })}
                      </span>
                      {root.found < root.photos && (
                        <input
                          aria-label={t('session.import.relinkAria', { folder: root.folder })}
                          placeholder={t('session.import.relinkPlaceholder')}
                          value={relinks[root.folder] ?? ''}
                          onChange={(e) => setRelinks({ ...relinks, [root.folder]: e.target.value })}
                          onBlur={() => void previewImport(true)}
                        />
                      )}
                    </li>
                  ))}
                </ul>
              </div>
            )}
            {error && (
              <p className="session-error" role="alert">
                {error}
              </p>
            )}
            <div className="session-dialog-footer">
              <button
                type="button"
                className="session-action"
                disabled={!importSource.trim() || busy}
                onClick={() => void previewImport()}
              >
                {t('session.import.check')}
              </button>
              <button type="submit" className="session-action session-primary" disabled={!importPreview || busy}>
                <Import size={16} />
                {t('session.import.submit', { name: session?.manifest.name ?? '' })}
              </button>
            </div>
          </form>
        ) : form === 'hotfolder' ? (
          <form onSubmit={(e) => void startHotFolder(e)}>
            <label className="session-field">
              {t('session.hotFolder.folder')}
              <div className="session-backup">
                <input
                  aria-label={t('session.hotFolder.folder')}
                  value={hotPath}
                  placeholder={t('session.hotFolder.folderPlaceholder')}
                  spellCheck={false}
                  required
                  onChange={(e) => setHotPath(e.target.value)}
                />
                <button
                  type="button"
                  className="session-icon-button"
                  aria-label={t('session.hotFolder.chooseFolder')}
                  onClick={() => void chooseFolder(setHotPath, t('session.hotFolder.chooseFolder'), 'hotFolder')}
                >
                  <FolderOpen size={16} />
                </button>
              </div>
            </label>
            <label className="session-ingest-album">
              <input
                type="checkbox"
                checked={includeSubfolders}
                onChange={(e) => setIncludeSubfolders(e.target.checked)}
              />
              {t('session.hotFolder.includeSubfolders')}
            </label>
            <NamingEditor
              mode="ingest"
              value={template}
              onChange={setTemplate}
              label={t('session.fields.filenameTemplate')}
              job={session?.manifest.name}
            />

            <NextCaptureFields
              value={nextCaptureForm}
              onChange={(patch) => setNextCaptureForm((current) => ({ ...current, ...patch }))}
              presets={presets}
              onMetadataSavingChange={setSavingCaptureMetadata}
            />
            <div className="session-copy-note">
              <Check size={16} />
              <span>
                <Trans
                  i18nKey="session.hotFolder.copyNote"
                  values={{ target: `${session?.manifest.name ?? ''} / Capture` }}
                  components={{ strong: <strong /> }}
                />
              </span>
            </div>
            {error && (
              <p className="session-error" role="alert">
                {error}
              </p>
            )}
            <div className="session-dialog-footer">
              {hotFolder ? (
                <button type="button" className="session-action" onClick={() => void stopHotFolder()}>
                  {t('session.hotFolder.stop')}
                </button>
              ) : (
                <span>{t('session.hotFolder.resumesOnOpen', { context: session?.manifest.mode })}</span>
              )}
              <button
                type="submit"
                className="session-action session-primary"
                disabled={savingCaptureMetadata || !hotPath.trim() || !validNamingTemplate(template, 'ingest')}
              >
                <FolderSync size={16} />
                {hotFolder ? t('session.hotFolder.switch') : t('session.hotFolder.start')}
              </button>
            </div>
          </form>
        ) : form === 'create' ? (
          <form onSubmit={(e) => void create(e)}>
            {!importAfterCreate && (
              <fieldset className="session-mode">
                <legend>{t('session.create.modeLabel')}</legend>
                <label>
                  <input type="radio" name="mode" checked={!catalog} onChange={() => setCatalog(false)} />
                  <span>
                    <strong>{t('session.create.session')}</strong>
                    <small>{t('session.create.sessionHint')}</small>
                  </span>
                </label>
                <label>
                  <input type="radio" name="mode" checked={catalog} onChange={() => setCatalog(true)} />
                  <span>
                    <strong>{t('session.create.catalog')}</strong>
                    <small>{t('session.create.catalogHint')}</small>
                  </span>
                </label>
              </fieldset>
            )}
            {addAfterLibrary && !session && (
              <p className="session-create-description" role="note">
                {t('session.create.addAfterLibrary')}
              </p>
            )}
            <p className="session-create-description">
              {catalog || importAfterCreate
                ? t('session.create.catalogDescription')
                : t('session.create.sessionDescription')}
            </p>
            <label className="session-field">
              {catalog || importAfterCreate ? t('session.create.catalogName') : t('session.create.name')}
              <input
                autoFocus
                required={!(catalog || importAfterCreate)}
                maxLength={160}
                value={name}
                onChange={(e) => setName(e.target.value)}
                pattern={'[^/\\\\:*?"<>|]+'}
                placeholder={
                  catalog || importAfterCreate
                    ? t('session.create.catalogPlaceholder')
                    : t('session.create.namePlaceholder', { date: localDateStamp() })
                }
              />
            </label>
            <label className="session-field">
              {t('session.create.location')}
              <button
                type="button"
                className="session-path"
                onClick={() => void chooseFolder(setParent, t('session.create.chooseParentTitle'), 'library')}
              >
                <FolderOpen size={17} />
                <span>{parent || t('session.create.chooseParent')}</span>
              </button>
            </label>
            <div className="session-folder-preview">
              <FolderOpen size={16} />
              <span>
                {name.trim() ||
                  (catalog || importAfterCreate
                    ? t('session.create.catalogPlaceholder')
                    : t('session.create.namePreview'))}
                {catalog || importAfterCreate ? '.catalog' : ''}
              </span>
              {catalog || importAfterCreate ? <code>Photos / Output</code> : <code>Capture / Selects / Output</code>}
            </div>
            {error && (
              <p className="session-error" role="alert">
                {error}
              </p>
            )}
            <div className="session-dialog-footer">
              <span>{t('session.create.originalsUntouched')}</span>
              {addAfterLibrary && !session && (
                <button type="button" className="session-action" disabled={busy} onClick={() => void openSession()}>
                  <FolderOpen size={16} aria-hidden />
                  {t('session.welcome.open')}
                </button>
              )}
              <button
                type="submit"
                className="session-action session-primary"
                disabled={busy || !libraryName(catalog || importAfterCreate) || !parent}
              >
                {busy ? <LoaderCircle size={16} className="animate-spin" /> : <FolderPlus size={16} />}
                {catalog || importAfterCreate ? t('session.create.createCatalog') : t('session.create.createSession')}
              </button>
            </div>
          </form>
        ) : (
          <form className="session-ingest-form" onSubmit={(e) => void ingest(e)}>
            {/* Lightroom's and Capture One's import layout: the thumbnails take
                the window and scroll by themselves; the settings stay in
                reach in a side column of collapsible sections. */}
            <div className="session-ingest-body">
              <section className="session-ingest-source">
                <div className="session-ingest-source-head">
                  <h3>{t('naming.source')}</h3>
                  <button type="button" className="session-action" onClick={() => void chooseSources(false)}>
                    <FolderOpen size={15} />
                    {t('session.ingest.addFiles')}
                  </button>
                  <button type="button" className="session-action" onClick={() => void chooseSources(true)}>
                    <FolderAdd size={15} />
                    {t('session.ingest.addFolder')}
                  </button>
                  {cards.length > 0 && (
                    <div className="session-ingest-cards" role="group" aria-label={t('session.ingest.cards')}>
                      {cards.map((card) => (
                        <button
                          key={card.mountPoint}
                          type="button"
                          className={`session-action${sourceCard?.mountPoint === card.mountPoint ? ' is-active' : ''}`}
                          aria-pressed={sourceCard?.mountPoint === card.mountPoint}
                          title={t('session.ingest.cardHint', { path: card.mountPoint })}
                          onClick={() => void addSources([card.mountPoint], true)}
                        >
                          <MemoryStick size={15} />
                          {card.name}
                        </button>
                      ))}
                    </div>
                  )}
                </div>
                {sources.length ? (
                  <IngestPreviewGrid
                    files={sources}
                    generation={scanGeneration}
                    selected={chosen}
                    onSelectedChange={setChosen}
                    ratings={ratings}
                    onRatingsChange={setRatings}
                    onOrderChange={setIngestOrder}
                  />
                ) : (
                  <div className="session-ingest-empty">
                    {scanning ? (
                      <>
                        <LoaderCircle size={16} className="animate-spin" />
                        {t('session.ingest.scanning')}
                      </>
                    ) : (
                      t('session.ingest.dropHint')
                    )}
                  </div>
                )}
              </section>
              <div className="session-ingest-settings" role="group" aria-label={t('session.ingest.settings')}>
                <details className="session-ingest-backup session-ingest-section" open>
                  <summary>
                    <h3>{t('naming.destination')}</h3>
                  </summary>
                  {modeChoice.showSwitch && (
                    <div className="session-ingest-mode" role="radiogroup" aria-label={t('session.ingest.modeLabel')}>
                      <label>
                        <input
                          type="radio"
                          name="ingest-mode"
                          checked={ingestMode === 'copy'}
                          onChange={() => setMode('copy')}
                        />
                        <span>{t('session.ingest.modeCopy', { destination: destinationLabel })}</span>
                      </label>
                      <label
                        className={modeChoice.canAdd ? undefined : 'is-disabled'}
                        title={modeChoice.canAdd ? undefined : t('session.ingest.addFromCard')}
                      >
                        <input
                          type="radio"
                          name="ingest-mode"
                          checked={ingestMode === 'add'}
                          disabled={!modeChoice.canAdd}
                          onChange={() => setMode('add')}
                        />
                        <span>{t('session.ingest.modeAdd')}</span>
                      </label>
                      {!modeChoice.canAdd && <small>{t('session.ingest.addFromCard')}</small>}
                    </div>
                  )}
                  {ingestMode === 'copy' ? (
                    <>
                      <div className="session-ingest-target">
                        <strong>{destinationLabel}</strong>
                        <code className="session-ingest-path" title={destinationPath}>
                          {destinationPath}
                        </code>
                        {session?.manifest.mode === 'catalog' && !target.folder && (
                          <small>{t('session.ingest.dateFolders')}</small>
                        )}
                        {destinationVolume && (
                          <small className="session-ingest-volume">
                            <HardDrive size={12} />
                            {t('session.ingest.onVolume', { name: destinationVolume })}
                          </small>
                        )}
                        {target.folder && (
                          <button
                            type="button"
                            className="session-link-button"
                            onClick={() => setTarget({ ...target, folder: null })}
                          >
                            {t('session.ingest.useCapture', {
                              folder: session ? sessionFolderPath(session, 'capture').split(/[\\/]/).pop() : 'Capture'
                            })}
                          </button>
                        )}
                        {target.album && (
                          <label className="session-ingest-album">
                            <input
                              type="checkbox"
                              checked={addToAlbum}
                              onChange={(e) => setAddToAlbum(e.target.checked)}
                            />
                            {t('session.ingest.addToAlbum', { name: target.album.name })}
                          </label>
                        )}
                      </div>
                      <label className="session-field">
                        <span>
                          {t('session.ingest.secondCopy')}{' '}
                          <span className="session-optional">{t('session.ingest.optional')}</span>
                        </span>
                        <div className="session-backup">
                          <button
                            type="button"
                            className="session-path"
                            onClick={() =>
                              void chooseFolder(setBackup, t('session.ingest.chooseSecondCopyTitle'), 'backup')
                            }
                          >
                            <FolderOpen size={17} />
                            <span>{backup || t('session.ingest.chooseBackup')}</span>
                          </button>
                          {backup && (
                            <button
                              type="button"
                              className="session-icon-button"
                              aria-label={t('session.ingest.removeBackup')}
                              onClick={() => setBackup(null)}
                            >
                              <X size={16} />
                            </button>
                          )}
                        </div>
                      </label>
                    </>
                  ) : (
                    target.album && (
                      <label className="session-ingest-album">
                        <input type="checkbox" checked={addToAlbum} onChange={(e) => setAddToAlbum(e.target.checked)} />
                        {t('session.ingest.addToAlbum', { name: target.album.name })}
                      </label>
                    )
                  )}
                  {pairsChosen && (
                    <label className="session-ingest-album">
                      <input
                        type="checkbox"
                        checked={separateJpeg}
                        onChange={(e) => setSeparateJpeg(e.target.checked)}
                      />
                      {t('session.ingest.separateJpeg')}
                    </label>
                  )}
                  {sourceCard && ingestMode === 'copy' && (
                    <label className="session-ingest-album" title={t('session.ingest.ejectAfterHint')}>
                      <input
                        type="checkbox"
                        checked={ejectAfter}
                        onChange={(e) => {
                          setEjectAfter(e.target.checked);
                          try {
                            window.localStorage?.setItem(EJECT_AFTER_KEY, e.target.checked ? '1' : '0');
                          } catch {
                            // Not kept; it still applies to this import.
                          }
                        }}
                      />
                      {t('session.ingest.ejectAfter', { name: sourceCard.name })}
                    </label>
                  )}
                </details>
                {ingestMode === 'copy' && (
                  <details className="session-ingest-naming session-ingest-section" open>
                    <summary>
                      <h3>{t('naming.title')}</h3>
                    </summary>
                    <NamingEditor
                      mode="ingest"
                      value={template}
                      onChange={setTemplate}
                      label={t('session.fields.filenameTemplate')}
                      original={fallbackOriginal ?? sources[0]?.path}
                      extension={fallbackOriginal?.slice(fallbackOriginal.lastIndexOf('.') + 1)?.toLowerCase() || 'jpg'}
                      job={session?.manifest.name}
                      total={chosen.size}
                      sequenceStart={sequenceStart}
                      onSequenceStartChange={setSequenceStart}
                      preview={namePreview?.key === previewKey ? namePreview.result : null}
                      previewPending={previewPending}
                    />
                  </details>
                )}
                <IngestMetadata
                  collapsible
                  adding={ingestMode === 'add'}
                  value={importMetadata}
                  onChange={setImportMetadata}
                >
                  <label className="session-field">
                    <span>{t('studio.metadata.keywords.title')}</span>
                    <KeywordInput
                      value={importKeywords}
                      keywords={knownImportKeywords}
                      title={t('studio.metadata.keywords.hierarchyHint')}
                      onChange={(event) => setImportKeywords(event.target.value)}
                    />
                  </label>
                </IngestMetadata>
                <div className="session-copy-note">
                  <Check size={16} />
                  <span>
                    {ingestMode === 'add' ? (
                      t('session.ingest.addNote')
                    ) : (
                      <Trans
                        i18nKey="session.ingest.copyNote"
                        values={{
                          target: destinationLabel
                        }}
                        components={{ strong: <strong /> }}
                      />
                    )}
                  </span>
                </div>
                {error && (
                  <p className="session-error" role="alert">
                    {error}
                  </p>
                )}
              </div>
            </div>
            <div className="session-dialog-footer">
              <span>{t('session.ingest.keepEditing')}</span>
              <button
                type="submit"
                className="session-action session-primary"
                disabled={
                  !chosen.size ||
                  scanning ||
                  (ingestMode === 'copy' &&
                    (!validNamingTemplate(template, 'ingest') || !validSequenceStart(sequenceStart)))
                }
              >
                <ArrowDownToLine size={16} />
                {!chosen.size
                  ? t('session.ingest.submitNone')
                  : ingestMode === 'add'
                    ? t('session.ingest.submitAdd', { count: chosen.size })
                    : t('session.ingest.submit', { count: chosen.size })}
              </button>
            </div>
          </form>
        )}
      </dialog>
    </>
  );
}
