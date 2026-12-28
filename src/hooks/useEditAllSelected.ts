import { useEffect, useRef } from 'react';
import i18n from 'i18next';
import { notify } from '../activity/notify';
import debounce from 'lodash.debounce';
import { invoke } from '@tauri-apps/api/core';
import { Invokes } from '../components/ui/AppProperties';
import { registerGroupHistory, useEditorStore } from '../store/useEditorStore';
import { useMultiViewStore } from '../store/useMultiViewStore';
import { isRawPhoto } from '../store/useLibraryStore';
import { useSettingsStore } from '../store/useSettingsStore';
import { redo, undo, useCatalogUndoStore } from '../utils/appUndo';
import { unreadableEdits } from '../utils/unreadableEdits';
import { withFrameSize } from '../utils/frameSize';
import { editUndoOrder, nextUndoOrder } from '../utils/undoOrder';
import { isUneditedTransition } from '../utils/shownNotEdited';
import {
  type EditAllStep,
  applyingRecipeBatch,
  beforeBatch,
  debouncedSetHistory,
  onRecipeWritten,
  registerRecipeFlush,
  useEditorActions
} from './useEditorActions';
import { changedCopyableKeys } from '../utils/multiView';
import { samePhotograph, withoutDetections } from '../utils/settingsClipboard';
import { frameDrawnMasks } from '../utils/maskGeometry';
import { globalImageCache } from '../utils/ImageLRUCache';
import { registerLibrarySwitchReset, registerRetryAfterAsking } from '../utils/quit';
import {
  sameAdjustmentValue,
  withLutSelection,
  onlyLookReadingMoved,
  LUT_SELECTION_KEYS,
  withBwVersion,
  withColourVersions,
  withDetailVersions,
  withWhiteBalanceVersions,
  withVibranceVersion,
  withGrainVersion,
  withLumaNoiseVersion,
  withAiDenoiseVersion,
  withSharpenVersion,
  withPortableWhites,
  type Adjustments
} from '../utils/adjustments';

/** How long edits of the primary gather before they are written to the
 * other photographs (a slider drag writes once it pauses or ends). */
export const EDIT_ALL_SETTLE_MS = 250;

/** Shortest time between two live updates sent to the other cells (one
 * display frame); native cells are developed between the primary's
 * frames, Linux browser cells one browser view at a time. */
export const EDIT_ALL_LIVE_MS = 16;

/** The changes the other cells show live: everything but drawn masks, which
 * are framed for each photograph when written. Null: nothing to show. */
export function livePatch(changes: Partial<Adjustments>): Partial<Adjustments> | null {
  const { masks: _masks, ...rest } = changes;
  return Object.keys(rest).length > 0 ? rest : null;
}

/** Profiling builds log when a live patch reached the backend and when
 * the other recipes are written (`[PERF]` in the app log): the multi
 * view's edit → cell measurement. */
function reportLive(sentAt: number, patch: boolean) {
  if (import.meta.env.VITE_RAWTONIC_PERF !== '1') return;
  const record = { stage: 'edit_all_live', patch, sent_epoch_ms: sentAt, epoch_ms: Date.now() };
  void invoke(Invokes.FrontendLog, { level: 'info', message: `[PERF] ${JSON.stringify(record)}` })?.catch(() => {});
}
function reportWritten(startedAt: number, count: number) {
  if (import.meta.env.VITE_RAWTONIC_PERF !== '1') return;
  const record = { stage: 'edit_all_written', count, started_epoch_ms: startedAt, epoch_ms: Date.now() };
  void invoke(Invokes.FrontendLog, { level: 'info', message: `[PERF] ${JSON.stringify(record)}` })?.catch(() => {});
}

/** The Edit-all run that last sent a live patch (a run that ends clears it
 * only when no newer run has sent its own). */
let liveOwner = 0;
let liveRuns = 0;

type ApplyToOthers = ReturnType<typeof useEditorActions>['applyAdjustmentsToPaths'];

/** Writes not settled yet, of every run. */
const writing = new Set<Promise<unknown>>();
/** Runs' gathered edits, written at once by a recipe flush. */
const gathered = new Set<() => void>();

interface FailedWrite {
  order: number;
  from: string;
  /** Per photograph not saved: the settings still not written to it. */
  unsaved: Map<string, Partial<Adjustments>>;
  apply: ApplyToOthers;
}
/**
 * Edit-all writes that failed, of every run (also one switched off since).
 * Never sent again by themselves: they are shown with the photographs not
 * saved and Try again (`noticeFailed`), and those photographs count as not
 * saved (an export stops, a library switch or quit asks) until the user
 * tries again (the notice, or Retry when switching library), newer saved
 * writes supersede their settings, or a library switch discards them.
 */
const failedWrites = new Map<number, FailedWrite>();
let failures = 0;
const noticeId = (id: number) => `edit-all-not-saved-${id}`;

/** The photographs whose edit-all write failed and was not tried again. */
export function editAllNotSaved(): string[] {
  return [...new Set([...failedWrites.values()].flatMap((failed) => [...failed.unsaved.keys()]))];
}

function forget(id: number) {
  failedWrites.delete(id);
  notify.dismiss(noticeId(id));
}

// Undo also cancels retries for targets this step never wrote.
useCatalogUndoStore.subscribe((state, previous) => {
  const undone = state.future.at(-1);
  if (!undone || undone === previous.future.at(-1)) return;
  for (const [id, failed] of failedWrites) if (failed.order === undone.order) forget(id);
});

/** Sends a failed write again, to the photographs not saved, with the
 * settings each still lacks. */
function tryAgain(id: number) {
  const failed = failedWrites.get(id);
  if (!failed) return [];
  forget(id);
  // Photographs still lacking the same settings go in one write.
  const groups = new Map<string, { changes: Partial<Adjustments>; paths: string[] }>();
  for (const [path, changes] of failed.unsaved) {
    const key = JSON.stringify(changes);
    groups.set(key, { changes, paths: [...(groups.get(key)?.paths ?? []), path] });
  }
  return [...groups.values()].map(({ changes, paths }) =>
    writeToOthers(failed.apply, changes, paths, failed.from, { order: failed.order, retry: true })
  );
}

/** Tries every failed write again; resolves once they settled. */
export async function tryEditAllAgain(): Promise<void> {
  await Promise.all([...failedWrites.keys()].flatMap(tryAgain));
}

/** Shows that `failed` could not be saved under Needs attention, with Try
 * again: the same settings again, to the photographs not saved only. */
function noticeFailed(id: number, failed: FailedWrite) {
  const paths = [...failed.unsaved.keys()];
  const names = paths.map((path) => path.split(/[\\/]/).pop() ?? path);
  const listed = names.slice(0, 5).join(', ') + (names.length > 5 ? ` (+${names.length - 5})` : '');
  notify.error(i18n.t('studio.multiView.editAllNotSaved', { names: listed }), {
    toastId: noticeId(id),
    source: 'write',
    paths,
    actions: [{ label: i18n.t('studio.multiView.editAllTryAgain'), settles: true, run: () => tryAgain(id) }]
  });
}

/** A processing version (`sharpenVersion`, …): it says how the settings
 * written with it render, so it stays with those still to be written. */
const isVersionKey = (key: string) => key.endsWith('Version');

/** Settings written since (a later edit-all write, a paste, the photo's own
 * edit saved) supersede a failed write's for that photograph: Try again
 * never writes older values over them. The processing versions stay while
 * a setting they belong with is still to be written. */
onRecipeWritten((path, keys) => {
  for (const [id, failed] of failedWrites) {
    const changes = failed.unsaved.get(path);
    if (!changes) continue;
    // A LUT choice written since supersedes the failed one whole, its
    // reading too (which belongs with that LUT, not with other settings).
    const lutWritten = keys?.some((key) => (LUT_SELECTION_KEYS as readonly string[]).includes(key)) ?? false;
    const superseded = (key: string) =>
      lutWritten && (LUT_SELECTION_KEYS as readonly string[]).includes(key)
        ? true
        : !isVersionKey(key) && keys!.includes(key);
    const rest = keys ? Object.fromEntries(Object.entries(changes).filter(([key]) => !superseded(key))) : {};
    if (Object.keys(rest).some((key) => !isVersionKey(key))) failed.unsaved.set(path, rest);
    else failed.unsaved.delete(path);
    if (failed.unsaved.size === 0) forget(id);
    else noticeFailed(id, failed);
  }
});

/** Writes `changes` from `from` to `others`; what fails is shown and kept
 * as not saved (`failedWrites`). */
function writeToOthers(
  apply: ApplyToOthers,
  changes: Partial<Adjustments>,
  others: string[],
  from: string,
  editAll: EditAllStep
) {
  const done = apply(changes, others, {
    pasteFrom: from,
    replaceLayers: true,
    quiet: true,
    editAll
  });
  if (!done) return null;
  const settled = done.then((notWritten) => {
    const paths = others.filter((path) => notWritten.includes(path));
    if (paths.length === 0) return;
    const id = ++failures;
    const failed = { order: editAll.order, from, unsaved: new Map(paths.map((path) => [path, changes])), apply };
    failedWrites.set(id, failed);
    noticeFailed(id, failed);
  });
  writing.add(settled);
  void settled.then(() => writing.delete(settled));
  return done;
}

// Exporting, quitting or switching library (`flushRecipeSaves`): what the
// runs gathered is written now, into the library it was made in, and every
// write in flight is waited for. The photographs whose write failed are
// named as not saved (an export stops; a switch asks Retry, Discard or
// Cancel, utils/quit.ts); they are sent again only by Try again.
registerRecipeFlush(async () => {
  gathered.forEach((write) => write());
  while (writing.size > 0) await Promise.all(writing);
  return editAllNotSaved();
});
// Retry when switching library is the user's: they are sent again.
registerRetryAfterAsking(tryEditAllAgain);
// Past a switch's barrier they were saved or discarded.
registerLibrarySwitchReset(() => {
  [...failedWrites.keys()].forEach(forget);
  return () => {};
});

/** Follow exactly the same steps as the keys. A failed write leaves its
 * step in place: stop there, as well as on a switch or a new edit. */
async function travelToEntry(target: Adjustments) {
  const { selectedImage, history } = useEditorStore.getState();
  const index = history.indexOf(target);
  if (index < 0) return;
  while (true) {
    const editor = useEditorStore.getState();
    const catalog = useCatalogUndoStore.getState();
    if (editor.selectedImage !== selectedImage || editor.history !== history || catalog.busy || editor.historyPending)
      return;
    if (editor.historyIndex === index) return;
    const back = editor.historyIndex > index;
    const stack = back ? 'past' : 'future';
    const files = back ? 'filesPast' : 'filesFuture';
    await (back ? undo() : redo());
    const next = useCatalogUndoStore.getState();
    if (
      useEditorStore.getState().historyIndex === editor.historyIndex &&
      next[stack].at(-1) === catalog[stack].at(-1) &&
      next[files].at(-1) === catalog[files].at(-1)
    )
      return;
  }
}

/**
 * "Edit all selected" in the multi view (Capture One's Edit All Selected
 * Variants, Lightroom's Auto Sync): while `enabled`, each edit of the open
 * (primary) photograph is applied to the other `selection` photographs as
 * pasting adjustments does: the same values of the copyable keys it changed,
 * drawn masks framed for each photograph. The primary keeps its own undo
 * history entry, linked to the snapshots returned by the batch write.
 */
export function useEditAllSelected(enabled: boolean, selection: string[]) {
  const { applyAdjustmentsToPaths } = useEditorActions();
  const selectionRef = useRef(selection);
  selectionRef.current = selection;
  const applyRef = useRef(applyAdjustmentsToPaths);
  applyRef.current = applyAdjustmentsToPaths;

  useEffect(() => {
    if (!enabled) return;
    const unregisterHistory = registerGroupHistory(travelToEntry);
    const run = ++liveRuns;
    let pending: Partial<Adjustments> = {};
    // The photographs selected while the pending edits were made: they get
    // them even when the selection changes before they are written.
    let targets = new Set<string>();
    // Written to the others but not confirmed yet: still shown live.
    let inflight: Partial<Adjustments> = {};
    let writes = 0;
    let lastWrite: Promise<unknown> | null = null;
    // A library switch is past its barrier: edits made now belong to the
    // library being left and are not written into the next one.
    let switching = false;
    let primaryBefore: Adjustments | null = null;
    let source: { path: string; adjustments: Adjustments; width: number; height: number } | null = null;
    // Live: while the primary is edited the other cells follow, developed
    // natively between the primary's frames (multi_view.rs live_step).
    let sent = 'null';
    let lastSentAt = -Infinity;
    let liveTimer: ReturnType<typeof setTimeout> | null = null;
    const sendLiveNow = () => {
      liveTimer = null;
      lastSentAt = performance.now();
      const others = selectionRef.current.filter((path) => path !== source?.path);
      // The cells develop the values with the primary's sharpening response
      // (inferred after drawn masks are left out of the live patch).
      const shown = others.length > 0 ? livePatch({ ...inflight, ...pending }) : null;
      const patch = shown
        ? withColourVersions(
            withBwVersion(
              withVibranceVersion(
                withDetailVersions(
                  withGrainVersion(
                    withLumaNoiseVersion(
                      withWhiteBalanceVersions(
                        withSharpenVersion(
                          withPortableWhites(shown, source?.adjustments, Boolean(source && isRawPhoto(source.path))),
                          source?.adjustments
                        ),
                        source?.adjustments
                      ),
                      source?.adjustments
                    ),
                    source?.adjustments
                  ),
                  source?.adjustments
                ),
                source?.adjustments
              ),
              source?.adjustments
            ),
            source?.adjustments
          )
        : null;
      const key = JSON.stringify(patch);
      if (key === sent) return;
      sent = key;
      if (patch) liveOwner = run;
      const sentAt = Date.now();
      // Only the photographs the edit goes to (not a pinned reference).
      void invoke(Invokes.SetMultiViewLive, { patch, paths: patch ? others : null })
        ?.then(() => {
          reportLive(sentAt, patch !== null);
          // Linux: the browser cells ask for their frames with it now
          // (native cells follow it in the preview worker).
          if (useSettingsStore.getState().osPlatform === 'linux') useMultiViewStore.getState().liveSent();
        })
        .catch(() => {});
    };
    const sendLive = () => {
      if (liveTimer !== null) return;
      const wait = EDIT_ALL_LIVE_MS - (performance.now() - lastSentAt);
      if (wait <= 0) sendLiveNow();
      else liveTimer = setTimeout(sendLiveNow, wait);
    };
    const write = (order?: number) => {
      if (switching) {
        console.warn('Dropped Edit all selected changes made while the library was switched.');
        pending = {};
        targets = new Set();
        return;
      }
      const changes = pending;
      const from = source;
      const before = primaryBefore;
      primaryBefore = null;
      const others = [...targets].filter((path) => path !== from?.path);
      pending = {};
      targets = new Set();
      if (!from || Object.keys(changes).length === 0) return;
      if (others.length === 0) return;
      const shownBefore = inflight;
      inflight = { ...inflight, ...changes };
      if (changes.masks) {
        changes.masks = frameDrawnMasks(changes.masks, from.adjustments, from.width, from.height);
      }
      const thisWrite = ++writes;
      const writeStarted = Date.now();
      // Written at the switch to another primary (see below): that one may
      // be one of the others, still opening.
      // The others get the primary's layers, with their AI detections made
      // on each of them (never the primary's bitmaps).
      const done = writeToOthers(
        applyRef.current,
        withColourVersions(
          withBwVersion(
            withVibranceVersion(
              withDetailVersions(
                withGrainVersion(
                  withLumaNoiseVersion(
                    withWhiteBalanceVersions(
                      withSharpenVersion(
                        withAiDenoiseVersion(
                          withPortableWhites(changes, from.adjustments, isRawPhoto(from.path)),
                          from.adjustments
                        ),
                        from.adjustments
                      ),
                      from.adjustments
                    ),
                    from.adjustments
                  ),
                  from.adjustments
                ),
                from.adjustments
              ),
              from.adjustments
            ),
            from.adjustments
          ),
          from.adjustments
        ),
        others,
        from.path,
        {
          order: order ?? nextUndoOrder(),
          primary: unreadableEdits(from.path)
            ? undefined
            : { path: from.path, before, after: withFrameSize(from.adjustments, from.width, from.height) }
        }
      );
      if (!done) {
        // Nothing was written: the cells show their recipes again.
        if (thisWrite === writes) inflight = shownBefore;
        sendLive();
        return;
      }
      lastWrite = done;
      void done.then(() => {
        reportWritten(writeStarted, others.length);
        // Written: the others show it from their recipes now.
        if (thisWrite === writes) inflight = {};
        useMultiViewStore.getState().recipesSaved();
        sendLive();
      });
    };
    // A pause during a held drag is not a history boundary. Keep showing
    // the live patch until the editor commits its single step.
    const flush = debounce(() => {
      const { historyPending, isSliderDragging } = useEditorStore.getState();
      if (!historyPending && !isSliderDragging) write();
    }, EDIT_ALL_SETTLE_MS);
    const writeGathered = () => {
      if (!targets.size) return;
      debouncedSetHistory.flush();
      flush.cancel();
      write();
    };
    gathered.add(writeGathered);
    // Past the barrier: written or discarded; nothing gathered from now
    // until the switch ends is written into the next library.
    const unregisterReset = registerLibrarySwitchReset(() => {
      switching = true;
      flush.cancel();
      pending = {};
      targets = new Set();
      return () => {
        switching = false;
      };
    });
    const unsubscribe = useEditorStore.subscribe((state, previous) => {
      if (switching) return;
      // Another primary: what the last one gathered is written now, before
      // the new one's loader reads its recipe (it may be one of the others).
      if (state.selectedImage?.path !== previous.selectedImage?.path) writeGathered();
      if (
        targets.size &&
        source &&
        state.history !== previous.history &&
        state.history[state.historyIndex] === state.adjustments &&
        editUndoOrder(state.history, state.historyIndex) !== editUndoOrder(previous.history, previous.historyIndex)
      ) {
        source.adjustments = state.adjustments;
        flush.cancel();
        write(editUndoOrder(state.history, state.historyIndex) || undefined);
      }
      if (state.adjustments === previous.adjustments || applyingRecipeBatch()) return;
      // Undo and redo already travel the batch, even if the selection changed.
      if (state.historyIndex !== previous.historyIndex || isUneditedTransition(previous.adjustments, state.adjustments))
        return;
      const image = state.selectedImage;
      // Only edits: not a photograph being opened or its recipe arriving,
      // nor the loader adapting the recipe as it updates the photograph
      // (the full decode's size changing the default aspect ratio).
      if (
        !image?.isReady ||
        !previous.selectedImage?.isReady ||
        previous.selectedImage.path !== image.path ||
        image !== previous.selectedImage
      ) {
        return;
      }
      // A LUT choice goes whole: its reading (which a new edit has already,
      // so the diff may leave it out) with its file, and a reading changed
      // on its own only with the primary's LUT. A reading moved with an edit
      // of another setting (`promoteLookReading`, or that edit's undo) is no
      // LUT choice: the others move their own looks by the same rule. A
      // reading changed alone is a LUT chosen again (review r2 of LOOKGR2).
      const diff = changedCopyableKeys(previous.adjustments, state.adjustments);
      const withAnotherSetting = Object.keys(diff).some((key) => !key.startsWith('lut'));
      if (withAnotherSetting && onlyLookReadingMoved(previous.adjustments, state.adjustments)) delete diff.lutVersion;
      const changed = withLutSelection(diff, state.adjustments);
      // A setting the primary no longer has (As Shot over a custom white
      // balance) is taken away from the others too: `null` reaches them.
      for (const key of Object.keys(changed) as (keyof Adjustments)[]) {
        if (changed[key] === undefined) (changed as Record<string, unknown>)[key] = null;
      }
      // An AI detection on the primary is no edit of it: the other
      // photographs detect their own (sent, it would make them wait again,
      // and back). Its virtual copies share its pixels and take it.
      if (
        changed.masks &&
        sameAdjustmentValue(withoutDetections(previous.adjustments.masks), withoutDetections(state.adjustments.masks))
      ) {
        delete changed.masks;
        const copies = selectionRef.current.filter((path) => path !== image.path && samePhotograph(path, image.path));
        if (copies.length > 0) {
          copies.forEach((path) => globalImageCache.delete(path));
          // Framed by the primary, as every sync is (legacy unframed shapes).
          const masks = frameDrawnMasks(state.adjustments.masks, state.adjustments, image.width, image.height);
          // Its layers' Whites and Blacks as the amount they render, as every sync carries them.
          void applyRef.current(withPortableWhites({ masks }, state.adjustments, isRawPhoto(image.path)), copies, {
            pasteFrom: image.path,
            replaceLayers: true,
            undoStep: false
          });
        }
      }
      if (Object.keys(changed).length === 0) return;
      if (source && source.path !== image.path) writeGathered();
      if (!targets.size) primaryBefore = beforeBatch(image.path, previous.adjustments);
      source = { path: image.path, adjustments: state.adjustments, width: image.width, height: image.height };
      pending = { ...pending, ...changed };
      selectionRef.current.forEach((path) => {
        if (path === image.path) return;
        targets.add(path);
        // Opened before the write, it must read its recipe, not a cached one.
        globalImageCache.delete(path);
      });
      // Reset pushes before setting adjustments. Relight pushes afterwards
      // (handled above). Both share the editor entry's order with the batch.
      const order = editUndoOrder(state.history, state.historyIndex);
      if (order && state.history[state.historyIndex] === state.adjustments) {
        flush.cancel();
        write(order);
      } else flush();
      sendLive();
    });
    return () => {
      // Switching it off keeps what was already done (for the photographs
      // selected when it was done; what fails is kept for the next flush).
      writeGathered();
      unregisterHistory();
      unsubscribe();
      flush.cancel();
      gathered.delete(writeGathered);
      unregisterReset();
      if (liveTimer !== null) clearTimeout(liveTimer);
      // The live patch goes once the last write is in (else the cells would
      // show the old recipes for a moment), unless a newer run took over.
      const finish = () => {
        if (liveOwner !== run || sent === 'null') return;
        liveOwner = 0;
        void invoke(Invokes.SetMultiViewLive, { patch: null })
          ?.then(() => {
            if (useSettingsStore.getState().osPlatform === 'linux') useMultiViewStore.getState().liveSent();
          })
          .catch(() => {});
      };
      if (lastWrite) void lastWrite.finally(finish);
      else finish();
    };
  }, [enabled]);
}
