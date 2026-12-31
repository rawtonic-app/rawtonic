// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * Library › Import from Catalog… (G39): the work done in another Rawtonic
 * catalog — typically one made by Export as Catalog and taken to another
 * computer — comes back into the open catalog. Lightroom Classic's Import
 * from Another Catalog and Capture One's Import Catalog are the models.
 *
 * Photographs are matched by their asset id, else the SHA-256 of their
 * original, never by name. The review lists new photographs (added where
 * they are, or copied to a chosen folder) and changed ones, with one choice
 * for the run and one per photo: Replace edits and metadata (the default
 * for photos only the other catalog changed since their last common state;
 * the replaced edit is kept as a snapshot and a history step of the photo,
 * the replaced metadata comes back with Undo), Keep current (the default
 * for photos this catalog changed, alone or as well) or Import as virtual
 * copy. Each changed photo says which catalog changed it.
 * Unchanged photos are skipped and counted. The import runs in the
 * background with progress and Cancel in the activity centre.
 */
import { useEffect, useMemo, useRef, useState } from 'react';
import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { FolderOpen, X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import i18n, { type TFunction } from 'i18next';
import OperationError from '../ui/OperationError';
import { Invokes } from '../ui/AppProperties';
import { errorCode, errorMessage } from '../../shared/ipc/errors';
import { flushBeforeQuit, registerQuitFlush } from '../../utils/quit';
import { openDialog } from '../../utils/fileDialog';
import { useActivityStore } from '../../store/useActivityStore';
import { refreshStacks } from '../../store/useStackStore';
import { notify } from '../../activity/notify';
import { catalogImportAction, type XmpReceipt } from '../../utils/appUndo';
import { useLibraryStore } from '../../store/useLibraryStore';
import { useUIStore } from '../../store/useUIStore';
import { previousImport, SHOW_PREVIOUS_IMPORT } from '../../utils/folderSync';
import { type ImportEndView, importEndView, watchUserActivity } from '../../utils/importInteraction';
import { viewerShown } from '../../utils/viewerMode';

export type ImportChoice = 'replace' | 'keep' | 'virtualCopy';
/** What differs between the two catalogs for a changed photo. */
export type ImportChange =
  | 'edit'
  | 'copies'
  | 'copyFlags'
  | 'metadata'
  | 'captureTime'
  | 'eyes'
  | 'snapshots'
  | 'albums'
  | 'stacks'
  | 'provenance';
export interface IncomingPhoto {
  id: string;
  target: string | null;
  matchedBy: 'id' | 'sha256' | 'file' | null;
  status: 'new' | 'changed';
  changes: ImportChange[];
  /** Which catalog changed it since their last common state (the export or
   * the last import): `both` also when nothing records that state. */
  side: 'there' | 'here' | 'both' | null;
  path: string;
  available: boolean;
}
export interface CatalogReview {
  name: string;
  photos: IncomingPhoto[];
  new: number;
  changed: number;
  unchanged: number;
  leftOut: number;
}
export interface CatalogImportOptions {
  newPhotos: { mode: 'reference' } | { mode: 'copy'; folder: string };
  changed: ImportChoice | null;
  overrides: Record<string, ImportChoice>;
  includeNew: boolean;
  /** Name of the snapshot keeping an edit that Replace replaces. */
  beforeSnapshot: string;
  /** Name of the snapshot keeping the other catalog's edit Keep current leaves out. */
  keptSnapshot?: string;
}
interface PhotoMetadata {
  rating: number;
  label: string;
  flag: number;
  keywords: string[];
  title: string;
  description: string;
  creator: string;
  copyright: string;
  iptc?: Record<string, string>;
}
/** Metadata a side changed that the photo does not have now: `kept` says
 * whose it has ("here": Keep current, "there": Replace). */
interface SetAside {
  asset: string;
  name: string;
  kept: 'here' | 'there';
  here: PhotoMetadata;
  there: PhotoMetadata;
}
export interface CatalogImportReceipt {
  added: number;
  /** The import batch the new photographs form. */
  batch: number | null;
  /** Photographs already here whose edits or copies the import changed. */
  changedPaths: string[];
  replaced: number;
  virtualCopies: number;
  kept: number;
  albumsCreated: number;
  stacks?: number;
  unchanged: number;
  originalsCopied: number;
  offline: number;
  missingResources: number;
  leftOut: number;
  snapshotsKept?: number;
  setAside?: SetAside[];
  reportFile?: string | null;
  withoutOriginal?: number;
  /** What puts back the metadata Replace replaced (one undo step). */
  undo: XmpReceipt[];
}
interface Progress {
  phase: 'originals' | 'applying';
  done: number;
  total: number;
}

export const CATALOG_IMPORT_ACTIVITY = 'catalog-import';
const CHOICES: ImportChoice[] = ['replace', 'keep', 'virtualCopy'];

/** Runs the import with progress, Cancel and its result in the activity
 * centre; `onDone` brings what is shown of the open catalog up to date. */
export async function runCatalogImport(
  target: string,
  other: string,
  name: string,
  options: CatalogImportOptions,
  onDone: (receipt: CatalogImportReceipt, endView: ImportEndView) => Promise<void>
) {
  const t = i18n.t.bind(i18n);
  const id = useActivityStore.getState().start({
    id: CATALOG_IMPORT_ACTIVITY,
    source: 'import',
    title: t('session.catalogImport.running', { name }),
    cancel: () => {
      useActivityStore
        .getState()
        .update(CATALOG_IMPORT_ACTIVITY, { title: t('session.catalogImport.cancelling'), cancel: undefined });
      return invoke(Invokes.LibraryImportCatalogCancel);
    }
  });
  let stop: (() => void) | undefined;
  if (isTauri()) {
    stop = await listen<Progress>('catalog-import-progress', ({ payload }) => {
      useActivityStore.getState().update(id, {
        progress: { done: payload.done, total: payload.total },
        detail: t(payload.phase === 'originals' ? 'session.catalogImport.copying' : 'session.catalogImport.applying')
      });
    });
  }
  // The import runs in the background: what the user does meanwhile decides
  // whether the view may change at its end, as after an ingest.
  const shownView = useLibraryStore.getState().currentFolderPath;
  const activity = watchUserActivity();
  const run = invoke<CatalogImportReceipt>(Invokes.LibraryImportCatalog, { target, other, options });
  const unregister = registerQuitFlush(async () => {
    await run.catch(() => {});
    return [];
  });
  try {
    const receipt = await run;
    useActivityStore.getState().resolve(id);
    catalogImportAction(target, receipt.undo ?? []);
    const detail = [
      t('session.catalogImport.added', { count: receipt.added }),
      t('session.catalogImport.replaced', { count: receipt.replaced }),
      receipt.virtualCopies ? t('session.catalogImport.virtualCopies', { count: receipt.virtualCopies }) : '',
      receipt.stacks ? t('session.catalogImport.stacks', { count: receipt.stacks }) : '',
      receipt.kept ? t('session.catalogImport.kept', { count: receipt.kept }) : '',
      t('session.catalogImport.unchangedSkipped', { count: receipt.unchanged }),
      receipt.originalsCopied ? t('session.catalogExport.originalsCopied', { count: receipt.originalsCopied }) : '',
      receipt.offline ? t('session.catalogExport.offline', { count: receipt.offline }) : '',
      receipt.leftOut ? t('session.catalogExport.leftOut', { count: receipt.leftOut }) : '',
      receipt.withoutOriginal ? t('session.catalogImport.withoutOriginal', { count: receipt.withoutOriginal }) : '',
      receipt.snapshotsKept
        ? t('session.catalogImport.snapshotsKept', { count: receipt.snapshotsKept, name: options.keptSnapshot ?? '' })
        : '',
      ...(receipt.setAside ?? []).map((photo) => setAsideLine(photo, t)),
      receipt.setAside?.length && receipt.reportFile
        ? t('session.catalogImport.reportKept', { file: receipt.reportFile })
        : ''
    ]
      .filter(Boolean)
      .join('\n');
    const endView = importEndView({
      imported: receipt.added > 0,
      viewerShown: viewerShown(useUIStore.getState()),
      sameView: useLibraryStore.getState().currentFolderPath === shownView,
      acted: activity.acted()
    });
    const title = t('session.catalogImport.done', { name });
    const notice = { source: 'import' as const, toastId: CATALOG_IMPORT_ACTIVITY, detail };
    if (endView === 'offer') {
      // Show opens Previous Import only while that is this import's batch: a
      // hot folder's or tethered camera's capture since makes a newer one.
      const show = () => {
        void previousImport(target)
          .then(({ batch }) => {
            if (batch?.id === receipt.batch && useLibraryStore.getState().sessionDirectory === target)
              window.dispatchEvent(new Event(SHOW_PREVIOUS_IMPORT));
          })
          .catch(() => {});
      };
      const label = t('session.toasts.showImported');
      // One button for the toast and the Activity Centre; it settles
      // nothing, so the report stays.
      notify.success(
        <div>
          <span>{title}</span>{' '}
          <button type="button" onClick={show}>
            {label}
          </button>
        </div>,
        { ...notice, title, closeOnClick: false, autoClose: 8000 }
      );
    } else notify.success(title, notice);
    // The import is in the catalog by now: a failure to show it is its own.
    await onDone(receipt, endView).catch((e) => notify.error(String(e), { source: 'import' }));
    if (endView === 'show') window.dispatchEvent(new Event(SHOW_PREVIOUS_IMPORT));
    void refreshStacks(target);
  } catch (e) {
    useActivityStore.getState().resolve(id);
    if (errorCode(e) === 'cancelled') notify.info(t('session.catalogImport.cancelled', { name }), { source: 'import' });
    else notify.error(t('session.catalogImport.failed', { name }), { source: 'import', detail: errorMessage(e) });
  } finally {
    activity.stop();
    unregister();
    stop?.();
  }
}

const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path;

/** The fields of `a` that differ from `b`, as a short text ("3★ · Red · keywords: Bride"). */
function metadataText(a: PhotoMetadata, b: PhotoMetadata, t: TFunction) {
  const parts: string[] = [];
  if (a.rating !== b.rating) parts.push(a.rating ? `${a.rating}★` : t('session.catalogImport.metadata.noRating'));
  if (a.label !== b.label) parts.push(a.label || t('session.catalogImport.metadata.noLabel'));
  if (a.flag !== b.flag)
    parts.push(t(`session.catalogImport.metadata.flag${a.flag === 1 ? 'Pick' : a.flag === -1 ? 'Reject' : 'None'}`));
  if (a.keywords.join('\n') !== b.keywords.join('\n'))
    parts.push(t('session.catalogImport.metadata.keywords', { keywords: a.keywords.join(', ') || '–' }));
  const fields = (['title', 'description', 'creator', 'copyright'] as const).filter((field) => a[field] !== b[field]);
  if (JSON.stringify(a.iptc ?? {}) !== JSON.stringify(b.iptc ?? {})) parts.push('IPTC');
  return [
    ...parts,
    ...fields.map((field) => t(`session.catalogImport.metadata.${field}`, { value: a[field] || '–' }))
  ].join(' · ');
}

/** One photo's metadata set aside, for the result's details. */
function setAsideLine(photo: SetAside, t: TFunction) {
  const lost = photo.kept === 'here' ? photo.there : photo.here;
  const kept = photo.kept === 'here' ? photo.here : photo.there;
  return t(photo.kept === 'here' ? 'session.catalogImport.setAsideThere' : 'session.catalogImport.setAsideHere', {
    name: photo.name,
    lost: metadataText(lost, kept, t),
    kept: metadataText(kept, lost, t)
  });
}

/** The safe defaults: newer work here is never replaced unasked, so a photo
 * this catalog changed (alone or as well) is kept; the run's choice is for
 * those only the other catalog changed. */
const keepDefaults = (photos: IncomingPhoto[]): Record<string, ImportChoice> =>
  Object.fromEntries(
    photos.filter((p) => p.status === 'changed' && p.side !== 'there').map((p) => [p.id, 'keep' as const])
  );

interface Props {
  /** The open catalog. */
  directory: string;
  onClose(): void;
  onDone(receipt: CatalogImportReceipt, endView: ImportEndView): Promise<void>;
}

export default function CatalogImportDialog({ directory, onClose, onDone }: Props) {
  const { t } = useTranslation();
  const dialog = useRef<HTMLDialogElement>(null);
  const [other, setOther] = useState('');
  const [review, setReview] = useState<CatalogReview | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [includeNew, setIncludeNew] = useState(true);
  const [copyTo, setCopyTo] = useState<string | null>(null);
  const [copyMode, setCopyMode] = useState(false);
  const [runChoice, setRunChoice] = useState<ImportChoice>('replace');
  const [overrides, setOverrides] = useState<Record<string, ImportChoice>>({});
  const fresh = useMemo(() => review?.photos.filter((p) => p.status === 'new') ?? [], [review]);
  const changed = useMemo(() => review?.photos.filter((p) => p.status === 'changed') ?? [], [review]);

  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);

  async function chooseCatalog() {
    setError('');
    try {
      const chosen = await openDialog({ directory: true, multiple: false, title: t('session.catalogImport.choose') });
      if (typeof chosen !== 'string') return;
      setBusy(true);
      setOther(chosen);
      const found = await invoke<CatalogReview>(Invokes.LibraryImportCatalogReview, {
        target: directory,
        other: chosen
      });
      setReview(found);
      setOverrides(keepDefaults(found.photos));
    } catch (e) {
      setReview(null);
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function chooseCopyFolder() {
    try {
      const chosen = await openDialog({ directory: true, multiple: false, title: t('session.catalogImport.copyTo') });
      if (typeof chosen === 'string') {
        setCopyTo(chosen);
        setCopyMode(true);
      }
    } catch (e) {
      setError(String(e));
    }
  }

  async function start() {
    if (!review) return;
    setBusy(true);
    setError('');
    try {
      // The import writes edits and metadata: everything typed so far is saved first.
      const failures = await flushBeforeQuit();
      if (failures.length) throw new Error(t('session.transfer.unsaved', { files: failures.join(', ') }));
      const options: CatalogImportOptions = {
        newPhotos: copyMode && copyTo ? { mode: 'copy', folder: copyTo } : { mode: 'reference' },
        changed: runChoice,
        overrides,
        includeNew,
        beforeSnapshot: t('session.catalogImport.beforeSnapshot', { name: review.name }),
        keptSnapshot: t('session.catalogImport.keptSnapshot', { name: review.name })
      };
      void runCatalogImport(directory, other, review.name, options, onDone);
      onClose();
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  }

  const nothing = review !== null && (includeNew ? fresh.length : 0) + changed.length === 0;
  const changeNames = (photo: IncomingPhoto) =>
    photo.changes.map((change) => t(`session.catalogImport.change.${change}`)).join(', ');

  return (
    <dialog
      ref={dialog}
      className="session-dialog session-transfer-dialog catalog-import-dialog"
      aria-labelledby="catalog-import-title"
      onCancel={(event) => {
        if (busy) event.preventDefault();
        else onClose();
      }}
      onKeyDown={(event) => event.stopPropagation()}
    >
      <div className="session-dialog-header">
        <div>
          <h2 id="catalog-import-title">{t('session.catalogImport.title')}</h2>
          <p>{t('session.catalogImport.hint')}</p>
        </div>
        <button
          type="button"
          className="session-icon-button"
          aria-label={t('session.dialogs.close')}
          disabled={busy}
          onClick={onClose}
        >
          <X size={19} />
        </button>
      </div>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void start();
        }}
      >
        <label className="session-field">
          {t('session.catalogImport.source')}
          <button type="button" className="session-path" disabled={busy} onClick={() => void chooseCatalog()}>
            <FolderOpen size={16} />
            <span>{other || t('session.catalogImport.choose')}</span>
          </button>
        </label>
        {review && (
          <>
            <p className="session-create-description" role="status">
              {t('session.catalogImport.summary', {
                name: review.name,
                new: review.new,
                changed: review.changed,
                unchanged: review.unchanged
              })}
              {review.leftOut > 0 && <> {t('session.catalogExport.leftOut', { count: review.leftOut })}</>}
            </p>
            {fresh.length > 0 && (
              <fieldset className="session-field">
                <legend>{t('session.catalogImport.newPhotos', { count: fresh.length })}</legend>
                <label className="session-ingest-album">
                  <input
                    type="checkbox"
                    checked={includeNew}
                    disabled={busy}
                    onChange={(e) => setIncludeNew(e.target.checked)}
                  />
                  {t('session.catalogImport.includeNew')}
                </label>
                <label className="session-ingest-album">
                  <input
                    type="radio"
                    name="catalog-import-new"
                    checked={!copyMode}
                    disabled={busy || !includeNew}
                    onChange={() => setCopyMode(false)}
                  />
                  {t('session.catalogImport.addByReference')}
                </label>
                <label className="session-ingest-album">
                  <input
                    type="radio"
                    name="catalog-import-new"
                    checked={copyMode}
                    disabled={busy || !includeNew}
                    onChange={() => {
                      if (copyTo) setCopyMode(true);
                      else void chooseCopyFolder();
                    }}
                  />
                  {t('session.catalogImport.copyOriginals')}
                </label>
                {copyMode && copyTo && (
                  <button
                    type="button"
                    className="session-path"
                    disabled={busy}
                    onClick={() => void chooseCopyFolder()}
                  >
                    <FolderOpen size={16} />
                    <span>{copyTo}</span>
                  </button>
                )}
                <ul className="catalog-import-list">
                  {fresh.map((photo) => (
                    <li key={photo.id}>
                      <span title={photo.path}>{fileName(photo.path)}</span>
                      {!photo.available && <small>{t('session.catalogImport.offline')}</small>}
                    </li>
                  ))}
                </ul>
              </fieldset>
            )}
            {changed.length > 0 && (
              <fieldset className="session-field">
                <legend>{t('session.catalogImport.changedPhotos', { count: changed.length })}</legend>
                <label className="session-field">
                  {t('session.catalogImport.forChangedThere')}
                  <select
                    value={runChoice}
                    disabled={busy}
                    onChange={(e) => {
                      setRunChoice(e.target.value as ImportChoice);
                      setOverrides(keepDefaults(changed));
                    }}
                  >
                    {CHOICES.map((choice) => (
                      <option key={choice} value={choice}>
                        {t(`session.catalogImport.choice.${choice}`)}
                      </option>
                    ))}
                  </select>
                </label>
                <ul className="catalog-import-list">
                  {changed.map((photo) => (
                    <li key={photo.id}>
                      <span title={photo.path}>{fileName(photo.path)}</span>
                      <small>
                        {changeNames(photo)}
                        {photo.side ? ` · ${t(`session.catalogImport.side.${photo.side}`)}` : ''}
                      </small>
                      <select
                        aria-label={t('session.catalogImport.choiceFor', { name: fileName(photo.path) })}
                        value={overrides[photo.id] ?? runChoice}
                        disabled={busy}
                        onChange={(e) => setOverrides({ ...overrides, [photo.id]: e.target.value as ImportChoice })}
                      >
                        {CHOICES.map((choice) => (
                          <option key={choice} value={choice}>
                            {t(`session.catalogImport.choice.${choice}`)}
                          </option>
                        ))}
                      </select>
                    </li>
                  ))}
                </ul>
              </fieldset>
            )}
            {nothing && <p className="session-create-description">{t('session.catalogImport.nothing')}</p>}
          </>
        )}
        {error && (
          <p className="session-error" role="alert">
            <OperationError detail={error} />
          </p>
        )}
        <div className="session-dialog-footer">
          <span>{t('session.catalogImport.otherUnchanged')}</span>
          <button
            type="submit"
            className="session-action session-primary"
            disabled={!review || nothing || busy || (copyMode && !copyTo)}
          >
            {t('session.catalogImport.import')}
          </button>
        </div>
      </form>
    </dialog>
  );
}
