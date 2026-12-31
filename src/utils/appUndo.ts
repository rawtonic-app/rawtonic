import { flushSliderDraft } from './sliderDraft';
import i18n from 'i18next';
import { invoke } from '@tauri-apps/api/core';
import { createElement } from 'react';
import { Invokes } from '../components/ui/AppProperties';
import { create } from 'zustand';
import { notify } from '../activity/notify';
import { debouncedSetHistory, useEditorStore } from '../store/useEditorStore';
import { useLibraryStore } from '../store/useLibraryStore';
import { useUIStore } from '../store/useUIStore';
import { type Adjustments } from './adjustments';
import { movedPath, type PathMove } from './pathKeyedState';
import { invokeInOrder } from './catalogWrites';
import { FILE_OPERATIONS_CHANGED, catalogChanged, xmpMetadataRead } from './catalogEvents';
import { sortStoredTags } from '../hooks/useLibraryActions';
import { photoWorkPending, reservePhotoWrites } from './photoWrites';
import { registerWaitingFileActions } from './quit';
import { writeCaptureTimes, type PlannedChange } from './captureTime';
import { markLoadedRecipe } from './shownNotEdited';
import { editUndoOrder, nextUndoOrder, onNewEdit } from './undoOrder';
import { registerWrittenSteps, travelKeptHistory } from './photoHistory';
import { refreshStacks, type StackChange } from '../store/useStackStore';
import { copyOf, sourceFileName, sourceOf } from '../entities/photo/photoRef';
import { pathKey } from './pathKey';

export type CullingValue = { kind: 'rating' | 'flag'; value: number } | { kind: 'color'; value: string | null };
export interface CullingChange {
  path: string;
  assetId?: string | null;
  directory?: string | null;
  before: CullingValue;
  after: CullingValue;
}
const changedValue = ({ before, after }: CullingChange) => before.kind !== after.kind || before.value !== after.value;
/** Top-level recipe values of one photo (`set_recipe_values`); `null`
 * removes a key. */
export interface RecipeValues {
  path: string;
  values: Record<string, unknown>;
}
interface RecipeChange {
  path: string;
  before: Record<string, unknown>;
  after: Record<string, unknown>;
}
/** One photo's whole recipe before and after a batch edit (paste, sync,
 * reset, styles, lens correction: `RecipeChange` in edits.rs). */
export interface RecipeSnapshot {
  path: string;
  before: unknown;
  after: unknown;
}
/** How a travelled recipe step reaches the open photograph: its editor
 * entry for the step gets `order`; with `skipOpen` its editor travelled the
 * step itself (a linked entry), so it is not loaded again. */
export interface RecipeShown {
  order: number;
  skipOpen: boolean;
  direction: 'undo' | 'redo';
}
/** Writes recipe values and returns each written photo's values before
 * (registered by useEditorActions, which knows the open photo's saves). */
type RecipeWriter = (values: RecipeValues[], shown?: RecipeShown) => Promise<RecipeValues[]>;
/** Writes whole recipes back; resolves with the photos written. */
type RecipeReplacer = (recipes: { path: string; adjustments: unknown }[], shown: RecipeShown) => Promise<string[]>;
let recipeWriter: RecipeWriter | null = null;
let recipeReplacer: RecipeReplacer | null = null;
export function registerRecipeWriter(writer: RecipeWriter, replacer?: RecipeReplacer) {
  recipeWriter = writer;
  recipeReplacer = replacer ?? null;
}
/** What a keyword write did to one photograph (`KeywordChange` in
 * file_management/edits.rs): stored tags gained and lost. */
export interface KeywordChange {
  path: string;
  added: string[];
  removed: string[];
}
/** What a change did to the keywords without photographs (`DeclaredChange`
 * in rawtonic_catalog). */
export interface DeclaredChange {
  added: string[];
  removed: string[];
}
/** The edit's name in the Edit menu (`undoHistory.keyword*`) and the
 * keyword it names (`Undo Add Keyword 'Dogs'`). */
export interface KeywordLabel {
  kind: 'add' | 'remove' | 'rename' | 'merge' | 'move' | 'convert' | 'delete' | 'new' | 'deleteUnused';
  keyword?: string;
}
export type BatchLabel =
  | 'matchLight'
  | 'paste'
  | 'sync'
  | 'reset'
  | 'style'
  | 'lensCorrection'
  | 'apply'
  | 'auto'
  | 'importEdits'
  | 'sourceGeometry'
  | 'negativeLevels';
interface Step {
  order: number;
  action:
    | CullingValue['kind']
    | 'recipes'
    | 'xmp'
    | 'captureTime'
    | 'stacks'
    | 'catalogImport'
    | 'keywords'
    | 'libraryRemoval';
  changes: CullingChange[];
  /** A batch recipe change (series match): one step for all its photos. */
  recipes?: RecipeChange[];
  /** A capture-time correction: the changes that take it back (undo) or
   * do it again (redo), and the library it was written to. */
  captureTime?: { library: string; undo: PlannedChange[]; redo: PlannedChange[] };
  /** A stack command (Group, Unstack, Auto-Stack, …): the stacks it
   * touched before and after, put back by `stacks_restore`. */
  stacks?: { library: string; change: StackChange };
  /** Remove from Library (RFL1): the photographs each library removed,
   * put back or removed again by `library_set_removed`. */
  libraryRemoval?: LibraryRemovalStep[];
  /** A batch edit of whole recipes (paste, sync, reset, …). */
  snapshots?: RecipeSnapshot[];
  /** Import from Catalog: the metadata it replaced, put back by
   * `library_import_catalog_travel` (the replaced edits travel in each
   * photograph's history). */
  catalogImport?: { library: string; receipts: XmpReceipt[] };
  label?: BatchLabel;
  /** A keyword edit (add or remove on photographs, or a Keyword List
   * operation): what each photograph's keywords gained and lost and which
   * keywords without photographs it made or deleted, put back by
   * `restore_keywords` and `session_keywords_declared_apply`. */
  keywords?: {
    library: string | null;
    changes: KeywordChange[];
    declared: DeclaredChange;
    label: KeywordLabel;
    /** The Library's keyword filter before and after the edit (a rename
     * moves the filter on the keyword with it), followed by Undo and Redo
     * while the person has not changed it since. */
    filter?: { before: string[]; after: string[] };
  };
  /** Use XMP: the photos it was asked for and what undoes each reading. */
  xmp?: { paths: string[]; receipts: XmpReceipt[] };
  directory: string | null;
}
/** Opaque to the webview: what puts a photo's metadata back after Use XMP
 * (`XmpUndo` in rawtonic_catalog), handed back to `session_xmp_undo`. */
export type XmpReceipt = Record<string, unknown>;
/** What resolving XMP sidecars or undoing Use XMP did (`XmpReport` in
 * src-tauri/src/xmp_review.rs), by photo path. */
export interface XmpReport {
  done: string[];
  offline: string[];
  /** Changed again meanwhile: still to review. */
  conflicts: string[];
  failed: { path: string; reason: string }[];
  /** Use XMP: what undoes it. Its undo: the readings not undone. */
  undo: XmpReceipt[];
  /** Use XMP: the photos read, one per `undo` receipt. */
  read: string[];
}
interface FileStep {
  order: number;
  kind: string;
  id?: string;
}
interface FileSummary {
  id: string;
  kind?: string;
  moves?: PathMove[];
}
interface FileHandlers {
  undo(): void | Promise<void>;
  redo(): void | Promise<void>;
}
let fileHandlers: FileHandlers | null = null;
interface CatalogUndoState {
  past: Step[];
  future: Step[];
  busy: boolean;
  filesPast: FileStep[];
  filesFuture: FileStep[];
  /** New branches suppress unknown native redo entries; newly undone tracked files remain eligible. */
  fileRedoBlocked: boolean;
  fileUndoEmpty: boolean;
}
export const useCatalogUndoStore = create<CatalogUndoState>(() => ({
  past: [],
  future: [],
  busy: false,
  filesPast: [],
  filesFuture: [],
  fileRedoBlocked: false,
  fileUndoEmpty: false
}));
const currentTargets = new WeakMap<Step, readonly string[]>();
const failureTokens = new WeakMap<Step, symbol>();
const failureNoticeId = (direction: 'undo' | 'redo', step: Step) => `culling-${direction}-${step.order}`;
interface PendingWork {
  lane: 'catalog' | 'file';
  /** Its work has begun (it is no longer waiting for earlier work). */
  started?: boolean;
  paths?: readonly string[];
  done: Promise<unknown>;
  /** A catalog step that has started: it gives its writes to the photos'
   * write queues (utils/photoWrites) before its first wait, so they order a
   * later batch write behind them. */
  submitted?: boolean;
}
const pendingWork = new Set<PendingWork>();
function overlaps(left?: readonly string[], right?: readonly string[]) {
  if (!left || !right) return true; // Unknown journal targets require serialization.
  const physical = (path: string) => sourceOf(path).replaceAll('\\', '/').replace(/\/$/, '');
  return left.some((a) =>
    right.some((b) => {
      const x = physical(a),
        y = physical(b);
      return x === y || x.startsWith(`${y}/`) || y.startsWith(`${x}/`);
    })
  );
}
let branch = 0;
let fileTravelBranch: number | null = null;
const pendingCatalog = new Set<number>();
let completedMoves: { order: number; moves: Map<string, string> }[] = [];
export interface CatalogActionContext {
  resolvePaths(paths: readonly string[]): string[];
}
function recordMoves(moves: PathMove[]) {
  if (!moves.length) return;
  const mapped = new Map<string, string>();
  for (const { from, to } of moves) {
    const source = sourceOf(from);
    const destination = sourceOf(to);
    if (source !== destination) mapped.set(source, destination);
  }
  if (!mapped.size) return;
  // Receipts keep their native identity; dependency targets follow later moves.
  const remap = (paths: readonly string[]) => paths.map((path) => movedPath(path, mapped));
  const { past, future } = useCatalogUndoStore.getState();
  for (const step of [...past, ...future]) {
    const paths = currentTargets.get(step);
    if (paths) currentTargets.set(step, remap(paths));
  }
  for (const job of pendingWork) if (job.paths) job.paths = remap(job.paths);
  if (pendingCatalog.size) completedMoves.push({ order: nextUndoOrder(), moves: mapped });
}
function pruneMoves() {
  let oldest = Infinity;
  for (const order of pendingCatalog) oldest = Math.min(oldest, order);
  completedMoves = completedMoves.filter((move) => move.order > oldest);
}

registerWaitingFileActions(() => [...pendingWork].filter((job) => job.lane === 'file' && !job.started).length);

function enqueue<T>(
  work: (job: PendingWork) => Promise<T>,
  lane: 'catalog' | 'file' = 'file',
  paths?: readonly string[],
  /** Not waiting for a catalog step already started: the photos' write
   * queues order this one's writes behind its. One still waiting reserves
   * this one's photographs (a read of their recipes waits for it). */
  passSubmitted = false
): Promise<T> {
  // Writes to the same paths stay in input order. Independent metadata can
  // pass a long move; file commands remain serialized with prior work.
  const dependencies = new Set<PendingWork>();
  let affected = paths;
  // A→B followed by B→C also conflicts with a write still naming A. Only
  // earlier jobs participate, so later files waiting for this write cannot cycle.
  let added: boolean;
  do {
    added = false;
    for (const job of pendingWork) {
      if (
        dependencies.has(job) ||
        (passSubmitted && job.submitted) ||
        (lane !== 'file' && !overlaps(affected, job.paths))
      )
        continue;
      dependencies.add(job);
      if (job.lane === 'file') affected = affected && job.paths ? [...affected, ...job.paths] : undefined;
      added = true;
    }
  } while (added);
  const job: PendingWork = { lane, paths, done: Promise.resolve() };
  // Nothing to wait for: it starts at once, so its writes join the photos'
  // write queues before anything given after it (utils/photoWrites).
  const start = () => {
    job.started = true;
    const started = work(job);
    if (lane === 'catalog') job.submitted = true;
    return started;
  };
  const run =
    dependencies.size > 0
      ? Promise.all([...dependencies].map((job) => job.done)).then(start)
      : new Promise<T>((resolve) => resolve(start()));
  job.done = run.catch(() => undefined);
  if (passSubmitted && dependencies.size > 0 && paths) reservePhotoWrites([...paths], run);
  pendingWork.add(job);
  void job.done.then(() => pendingWork.delete(job));
  // A catalog step waits for earlier work before it writes: an export,
  // quit or library switch waits for it too.
  if (lane === 'catalog') photoWorkPending(run);
  return run;
}

/** Start one catalog step at input time, before waiting for the disk. Native
 * receipts name the actual old values and only the photos committed. */
export function catalogAction(
  action: CullingValue['kind'],
  work: (context: CatalogActionContext) => Promise<CullingChange[]>,
  paths?: readonly string[]
): Promise<void> {
  debouncedSetHistory.flush();
  branch++;
  const editor = useEditorStore.getState();
  // A catalog edit branches the same way as a Develop edit.
  editor.setEditor({
    history: editor.history.slice(0, editor.historyIndex + 1)
  });
  const step: Step = {
    order: nextUndoOrder(),
    action,
    changes: [],
    directory: useLibraryStore.getState().sessionDirectory
  };
  if (paths) currentTargets.set(step, [...paths]);
  pendingCatalog.add(step.order);
  useCatalogUndoStore.setState((s) => ({
    past: [...s.past, step].slice(-100),
    future: [],
    filesFuture: [],
    fileRedoBlocked: true
  }));
  return enqueue(
    async () => {
      try {
        step.changes = (
          (await work({
            resolvePaths: (paths) => {
              let resolved = [...paths];
              for (const move of completedMoves)
                if (move.order > step.order) resolved = resolved.map((path) => movedPath(path, move.moves));
              return resolved;
            }
          })) ?? []
        ).filter(changedValue);
      } catch (error) {
        // A partly saved batch is still one undo step for the saved photos.
        step.changes = (error as { culling?: CullingChange[] } | null)?.culling?.filter(changedValue) ?? [];
        throw error;
      } finally {
        currentTargets.set(
          step,
          step.changes.map((change) => change.path)
        );
        pendingCatalog.delete(step.order);
        pruneMoves();
        useCatalogUndoStore.setState((s) =>
          s.past.includes(step)
            ? {
                past: step.changes.length ? [...s.past] : s.past.filter((item) => item !== step)
              }
            : {}
        );
      }
    },
    'catalog',
    paths
  );
}

/** Writes per-photo recipe values (series match) as one undoable step for
 * all photos written. Resolves with the photos written. */
export function recipeAction(values: RecipeValues[]): Promise<string[]> {
  debouncedSetHistory.flush();
  branch++;
  const editor = useEditorStore.getState();
  editor.setEditor({
    history: editor.history.slice(0, editor.historyIndex + 1)
  });
  const step: Step = {
    order: nextUndoOrder(),
    action: 'recipes',
    changes: [],
    recipes: [],
    directory: useLibraryStore.getState().sessionDirectory
  };
  const paths = values.map((value) => value.path);
  currentTargets.set(step, paths);
  useCatalogUndoStore.setState((s) => ({
    past: [...s.past, step].slice(-100),
    future: [],
    filesFuture: [],
    fileRedoBlocked: true
  }));
  return enqueue(
    async () => {
      try {
        const before = recipeWriter
          ? await recipeWriter(values, {
              order: step.order,
              skipOpen: false,
              direction: 'redo'
            })
          : [];
        step.recipes = before.map(({ path, values: old }) => ({
          path,
          before: old,
          after: values.find((value) => value.path === path)?.values ?? {}
        }));
        return step.recipes.map((change) => change.path);
      } finally {
        currentTargets.set(
          step,
          step.recipes!.map((change) => change.path)
        );
        if (!step.recipes!.length)
          useCatalogUndoStore.setState((s) => ({
            past: s.past.filter((item) => item !== step)
          }));
      }
    },
    'catalog',
    paths
  );
}

/** Writes a capture-time correction (Shift Capture Time) to `library` as
 * one undoable step for all its photos. Resolves with what was written;
 * a conflict writes nothing and makes no step. */
export async function captureTimeAction(library: string, changes: PlannedChange[]) {
  debouncedSetHistory.flush();
  const paths = changes.map((change) => change.path);
  const applied = await enqueue(() => writeCaptureTimes(library, changes), 'catalog', paths);
  if (applied.conflicts.length || !applied.undo.length) return applied;
  branch++;
  const editor = useEditorStore.getState();
  editor.setEditor({
    history: editor.history.slice(0, editor.historyIndex + 1)
  });
  const step: Step = {
    order: nextUndoOrder(),
    action: 'captureTime',
    changes: [],
    captureTime: { library, undo: applied.undo, redo: changes },
    directory: useLibraryStore.getState().sessionDirectory
  };
  currentTargets.set(step, paths);
  useCatalogUndoStore.setState((s) => ({
    past: [...s.past, step].slice(-100),
    future: [],
    filesFuture: [],
    fileRedoBlocked: true
  }));
  return applied;
}

/** The photographs one library removed (`LibraryRemovalStep` in
 * src-tauri/src/library_removal.rs). */
export interface LibraryRemovalStep {
  library: string;
  removed: string[];
}

/** Records a Remove from Library already written as one undoable step
 * (nothing when it removed nothing). */
export function libraryRemovalAction(steps: LibraryRemovalStep[], paths: string[]) {
  if (!steps.some((s) => s.removed.length > 0)) return;
  debouncedSetHistory.flush();
  branch++;
  const editor = useEditorStore.getState();
  editor.setEditor({
    history: editor.history.slice(0, editor.historyIndex + 1)
  });
  const step: Step = {
    order: nextUndoOrder(),
    action: 'libraryRemoval',
    changes: [],
    libraryRemoval: steps,
    directory: useLibraryStore.getState().sessionDirectory
  };
  currentTargets.set(step, paths);
  useCatalogUndoStore.setState((s) => ({
    past: [...s.past, step].slice(-100),
    future: [],
    filesFuture: [],
    fileRedoBlocked: true
  }));
}

/** Moves the open photo and the selection off photos that left the list
 * (useFileOperations registers it): Redo of Remove from Library does what
 * the removal did. */
let removalFollower: ((paths: string[]) => void) | null = null;
let removalRefresh: (() => Promise<void>) | null = null;
export function registerLibraryRemovalFollower(follow: (paths: string[]) => void, refresh?: () => Promise<void>) {
  removalFollower = follow;
  removalRefresh = refresh ?? null;
  return () => {
    if (removalFollower === follow) {
      removalFollower = null;
      removalRefresh = null;
    }
  };
}

/** After Remove from Library or its Undo/Redo: the library's views list
 * what it holds now (App.tsx lists the shown photographs again; searches,
 * albums and counts follow the file-operation event). */
export function libraryRemovalSettled(libraries: string[]) {
  if (typeof window === 'undefined') return;
  for (const library of new Set(libraries)) xmpMetadataRead(library);
  window.dispatchEvent(new Event(FILE_OPERATIONS_CHANGED));
}

/** Records a stack command already written to `library` as one undoable
 * step (nothing when it changed nothing). */
export function stackAction(library: string, change: StackChange, paths: string[]) {
  if (JSON.stringify(change.before) === JSON.stringify(change.after)) return;
  debouncedSetHistory.flush();
  branch++;
  const editor = useEditorStore.getState();
  editor.setEditor({
    history: editor.history.slice(0, editor.historyIndex + 1)
  });
  const step: Step = {
    order: nextUndoOrder(),
    action: 'stacks',
    changes: [],
    stacks: { library, change },
    directory: useLibraryStore.getState().sessionDirectory
  };
  currentTargets.set(step, paths);
  useCatalogUndoStore.setState((s) => ({
    past: [...s.past, step].slice(-100),
    future: [],
    filesFuture: [],
    fileRedoBlocked: true
  }));
}

/** What a keyword edit's work reports as it writes: the photographs'
 * changes and the keywords without photographs it made or deleted. Called
 * after each write, so a partly saved edit is still one step for what saved. */
export type KeywordRecorder = (done: {
  changes?: KeywordChange[];
  declared?: DeclaredChange;
  filter?: { before: string[]; after: string[] };
}) => void;
/** The changes a failed keyword write names (`SaveFailure.keywords`). */
export const savedKeywordChanges = (error: unknown): KeywordChange[] =>
  (error as { keywords?: KeywordChange[] } | null)?.keywords ?? [];

/** Runs a keyword edit as one undoable step named by `label` (Undo Add
 * Keyword 'Dogs', Undo Merge Keywords). The step is on the stack at input
 * time and goes when it changed nothing. `work` writes through
 * `record`; its rejection is the caller's, the step keeps what saved. */
export function keywordAction(
  label: KeywordLabel,
  work: (record: KeywordRecorder) => Promise<void>,
  paths: readonly string[] = []
): Promise<void> {
  debouncedSetHistory.flush();
  branch++;
  const editor = useEditorStore.getState();
  editor.setEditor({
    history: editor.history.slice(0, editor.historyIndex + 1)
  });
  const library = useLibraryStore.getState().sessionDirectory;
  const step: Step = {
    order: nextUndoOrder(),
    action: 'keywords',
    changes: [],
    keywords: { library, changes: [], declared: { added: [], removed: [] }, label },
    directory: library
  };
  currentTargets.set(step, [...paths]);
  pendingCatalog.add(step.order);
  useCatalogUndoStore.setState((s) => ({
    past: [...s.past, step].slice(-100),
    future: [],
    filesFuture: [],
    fileRedoBlocked: true
  }));
  const record: KeywordRecorder = ({ changes, declared, filter }) => {
    const keywords = step.keywords!;
    if (filter) keywords.filter = filter;
    // One photograph written twice (several keywords typed at once) keeps
    // one change that holds both.
    for (const change of changes ?? []) {
      const own = keywords.changes.find((item) => item.path === change.path);
      if (!own) keywords.changes.push({ ...change });
      else {
        own.added = [...own.added.filter((tag) => !change.removed.includes(tag)), ...change.added];
        own.removed = [...own.removed.filter((tag) => !change.added.includes(tag)), ...change.removed];
      }
    }
    if (declared) {
      keywords.declared.added = [...keywords.declared.added, ...declared.added];
      keywords.declared.removed = [...keywords.declared.removed, ...declared.removed];
    }
  };
  return enqueue(
    async () => {
      try {
        await work(record);
      } finally {
        const { changes, declared } = step.keywords!;
        currentTargets.set(
          step,
          changes.map((change) => change.path)
        );
        pendingCatalog.delete(step.order);
        pruneMoves();
        const changed = changes.some((c) => c.added.length || c.removed.length) || !isNoDeclaredChange(declared);
        useCatalogUndoStore.setState((s) =>
          s.past.includes(step) ? { past: changed ? [...s.past] : s.past.filter((item) => item !== step) } : {}
        );
      }
    },
    'catalog',
    paths.length ? paths : undefined
  );
}
const isNoDeclaredChange = (change: DeclaredChange) => !change.added.length && !change.removed.length;

/** Records an Import from Catalog already written to `library` as one
 * undoable step for the metadata it replaced (nothing when it replaced
 * none): Undo puts every photograph's rating, label, flag, keywords and
 * text back, Redo applies the imported ones again. */
export function catalogImportAction(library: string, receipts: XmpReceipt[]) {
  if (!receipts.length) return;
  debouncedSetHistory.flush();
  branch++;
  const editor = useEditorStore.getState();
  editor.setEditor({
    history: editor.history.slice(0, editor.historyIndex + 1)
  });
  const step: Step = {
    order: nextUndoOrder(),
    action: 'catalogImport',
    changes: [],
    catalogImport: { library, receipts },
    directory: library
  };
  // No targets: its travel waits for every earlier write (receipts name
  // photographs by id, not path).
  useCatalogUndoStore.setState((s) => ({
    past: [...s.past, step].slice(-100),
    future: [],
    filesFuture: [],
    fileRedoBlocked: true
  }));
}

/** Records the edits a repeated Lightroom or Capture One import already
 * wrote (those still exactly as the last import left them, brought up to
 * date) as one undoable step: Undo writes each photo's recipe from before
 * the import back, Redo the imported one (nothing when it changed none). */
export function importedRecipesAction(changes: RecipeSnapshot[], label: BatchLabel = 'importEdits') {
  if (!changes.length) return;
  debouncedSetHistory.flush();
  branch++;
  const editor = useEditorStore.getState();
  editor.setEditor({
    history: editor.history.slice(0, editor.historyIndex + 1)
  });
  const step: Step = {
    order: nextUndoOrder(),
    action: 'recipes',
    changes: [],
    snapshots: changes,
    label,
    directory: useLibraryStore.getState().sessionDirectory
  };
  currentTargets.set(
    step,
    changes.map((change) => change.path)
  );
  useCatalogUndoStore.setState((s) => ({
    past: [...s.past, step].slice(-100),
    future: [],
    filesFuture: [],
    fileRedoBlocked: true
  }));
}

/** Runs a batch recipe edit of `paths` (paste, sync, reset, …) as one
 * undoable step for every photo it wrote, as Lightroom's Undo of a Sync.
 * `order`: the open photograph's own editor entry for the same edit (both
 * travel together). `work` submits its writes to the photographs' write
 * queues (tagged with the step's order) once earlier steps for them are done.
 * Resolves with the photos not written. */
export function recipeBatchAction(
  label: BatchLabel,
  work: (order: number) => Promise<{ failed: string[]; changes: RecipeSnapshot[] }>,
  paths: readonly string[],
  order?: number,
  primary?: RecipeSnapshot
): Promise<string[]> {
  debouncedSetHistory.flush();
  branch++;
  // A new step branches: the open photograph's redo goes too.
  const editor = useEditorStore.getState();
  if (order === undefined && editor.historyIndex < editor.history.length - 1)
    editor.setEditor({
      history: editor.history.slice(0, editor.historyIndex + 1)
    });
  const step: Step = {
    order: order ?? nextUndoOrder(),
    action: 'recipes',
    changes: [],
    snapshots: primary ? [primary] : [],
    label,
    directory: useLibraryStore.getState().sessionDirectory
  };
  currentTargets.set(step, [...paths]);
  useCatalogUndoStore.setState((s) => ({
    past: [...s.past, step].slice(-100),
    future: [],
    filesFuture: [],
    fileRedoBlocked: true
  }));
  return enqueue(
    async () => {
      try {
        const { failed, changes } = await work(step.order);
        step.snapshots = primary ? [...changes, primary] : changes;
        return failed;
      } finally {
        currentTargets.set(
          step,
          step.snapshots!.map((change) => change.path)
        );
        // A step that wrote nothing but has its editor entry stays: the open
        // photograph's part travels with it.
        if (!step.snapshots!.length && order === undefined)
          useCatalogUndoStore.setState((s) => ({
            past: s.past.filter((item) => item !== step)
          }));
      }
    },
    'catalog',
    paths,
    true
  );
}

/** Complete a partial Edit All step without branching. Reserve the retry's
 * targets before starting so Undo waits for their receipts too. */
export function retryRecipeBatch(
  order: number,
  paths: string[],
  work: (order: number) => Promise<{ failed: string[]; changes: RecipeSnapshot[] }>
) {
  const step = useCatalogUndoStore.getState().past.find((item) => item.order === order);
  if (step) currentTargets.set(step, [...new Set([...(currentTargets.get(step) ?? []), ...paths])]);
  return enqueue(
    async () => {
      const { failed, changes } = await work(order);
      step?.snapshots?.push(...changes);
      return failed;
    },
    'catalog',
    paths,
    true
  );
}

/** Use XMP of the session bar's XMP status: the sidecars of `paths` that
 * another program changed are read into the library (rating, label, flag,
 * keywords, text and IPTC; never the edit) as one undo step for every photo
 * read. Its write joins the photos' write queues (`invokeInOrder`). Keep
 * library writes only sidecars, so it is no undo step. */
export function xmpReadAction(directory: string, paths: string[]): Promise<XmpReport> {
  debouncedSetHistory.flush();
  branch++;
  const editor = useEditorStore.getState();
  editor.setEditor({
    history: editor.history.slice(0, editor.historyIndex + 1)
  });
  const step: Step = {
    order: nextUndoOrder(),
    action: 'xmp',
    changes: [],
    xmp: { paths: [...paths], receipts: [] },
    directory
  };
  currentTargets.set(step, [...paths]);
  useCatalogUndoStore.setState((s) => ({
    past: [...s.past, step].slice(-100),
    future: [],
    filesFuture: [],
    fileRedoBlocked: true
  }));
  return enqueue(
    async () => {
      try {
        const report = await readXmp(directory, paths);
        step.xmp!.receipts = report.undo;
        return report;
      } finally {
        if (!step.xmp!.receipts.length)
          useCatalogUndoStore.setState((s) => ({
            past: s.past.filter((item) => item !== step)
          }));
        xmpMetadataRead(directory);
      }
    },
    'catalog',
    paths
  );
}
function readXmp(directory: string, paths: string[]) {
  return invokeInOrder<XmpReport>(Invokes.SessionXmpResolve, { directory, paths, keep: 'xmp' }, 'useXmp');
}
/** Why the photos of a report were not read or put back, for a notice. */
function xmpFailures(report: XmpReport) {
  return report.failed.map(({ path, reason }) => `${path.split(/[\\/]/).pop()}: ${reason}`).join('; ');
}
/** Undo puts each photo's metadata back (unless it was edited since);
 * redo reads the sidecars again. Photos that travelled move to the other
 * side as one step; those that did not (edited since, offline, a failed
 * write) stay where they were, to try again, and a notice says why. */
async function travelXmp(step: Step, direction: 'undo' | 'redo', startedOnBranch: number) {
  const from = direction === 'undo' ? 'past' : 'future';
  const to = direction === 'undo' ? 'future' : 'past';
  const xmp = step.xmp!;
  const directory = step.directory ?? '';
  const part = (paths: string[], receipts: XmpReceipt[]): Step => {
    const split = { ...step, xmp: { paths, receipts } };
    currentTargets.set(split, paths);
    return split;
  };
  try {
    await enqueue(
      async () => {
        if (!useCatalogUndoStore.getState()[from].includes(step)) return;
        let moved: Step | null = null;
        let left: Step | null = null;
        let failure = '';
        try {
          if (direction === 'undo') {
            const report = await invokeInOrder<XmpReport>(
              Invokes.SessionXmpUndo,
              { directory, steps: xmp.receipts, paths: xmp.paths },
              'useXmpUndo'
            );
            // Undone ones are redone by reading their sidecars again.
            if (report.done.length) moved = part(report.done, []);
            if (report.undo.length) {
              left = part(
                report.failed.map(({ path }) => path),
                report.undo
              );
              failure = xmpFailures(report);
            }
          } else {
            const report = await readXmp(directory, xmp.paths);
            if (report.read.length) moved = part(report.read, report.undo);
            // Offline or failed before reading: kept to redo. Photos whose
            // sidecar is no longer changed elsewhere have nothing to read.
            const unread = [...report.offline, ...report.failed.map(({ path }) => path)].filter(
              (path) => !report.read.includes(path)
            );
            if (unread.length) {
              left = part(unread, []);
              failure = [
                xmpFailures({ ...report, failed: report.failed.filter(({ path }) => !report.read.includes(path)) }),
                ...report.offline.map(
                  (path) => `${path.split(/[\\/]/).pop()}: ${i18n.t('session.xmp.reason.offline', { count: 1 })}`
                )
              ]
                .filter(Boolean)
                .join('; ');
            }
          }
        } finally {
          xmpMetadataRead(directory);
        }
        useCatalogUndoStore.setState((s) => ({
          [from]: s[from].flatMap((item) => (item === step ? (left ? [left] : []) : [item])),
          [to]: moved && branch === startedOnBranch ? [...s[to], moved] : s[to]
        }));
        if (failure) throw new Error(failure);
      },
      'catalog',
      xmp.paths
    );
  } catch (error) {
    const detail = String((error as { message?: string })?.message ?? error);
    notify.error(
      direction === 'undo'
        ? i18n.t('studio.library.fileOperations.undoFailed', { error: detail })
        : i18n.t('studio.library.fileOperations.redoFailed', { error: detail })
    );
  }
}

/** The batch steps (still to undo) that wrote `path`, oldest first, with
 * the recipe each wrote there; `written`: leaving out those (that had
 * written it when its History was kept), undefined: none. */
export function recipeStepsSince(
  path: string,
  written: ReadonlySet<number> | undefined
): { order: number; after: unknown }[] {
  if (written === undefined) return [];
  return useCatalogUndoStore.getState().past.flatMap((step) => {
    const change = step.snapshots?.find((item) => item.path === path);
    return !written.has(step.order) && change ? [{ order: step.order, after: change.after }] : [];
  });
}
registerWrittenSteps((path) =>
  useCatalogUndoStore
    .getState()
    .past.filter((step) => step.snapshots?.some((item) => item.path === path))
    .map((step) => step.order)
);

/** The file journal stays native; these small markers order its successful
 * commands with metadata in this window. Native history predating the window
 * is reached only after the tracked newer steps. */
export function registerFileUndoHandlers(handlers: FileHandlers) {
  fileHandlers = handlers;
  useCatalogUndoStore.setState({});
  return () => {
    if (fileHandlers === handlers) fileHandlers = null;
  };
}
export const undoBranchId = () => fileTravelBranch ?? branch;
export function fileOperationTravel(
  direction: 'undo' | 'redo',
  summary: FileSummary | null | undefined,
  startedOnBranch = branch
) {
  recordMoves(summary?.moves ?? []);
  const from = direction === 'undo' ? 'filesPast' : 'filesFuture';
  const to = direction === 'undo' ? 'filesFuture' : 'filesPast';
  useCatalogUndoStore.setState((s) => {
    if (!summary)
      return {
        [from]: [],
        ...(direction === 'undo' ? { fileUndoEmpty: true } : { fileRedoBlocked: true })
      };
    const found = s[from].at(-1);
    const step: FileStep =
      found && (!found.id || found.id === summary.id)
        ? { ...found, id: summary.id, kind: summary.kind ?? found.kind }
        : { order: 0, id: summary.id, kind: summary.kind ?? 'file' };
    return {
      [from]: found ? s[from].slice(0, -1) : [],
      [to]: startedOnBranch === branch ? [...s[to], step] : s[to],
      past: [...s.past],
      future: [...s.future],
      fileUndoEmpty: false,
      fileRedoBlocked: s.fileRedoBlocked
    };
  });
}
export function clearFileUndoHistory() {
  useCatalogUndoStore.setState({
    filesPast: [],
    filesFuture: [],
    fileUndoEmpty: true,
    fileRedoBlocked: true
  });
}
/** The Redo lists a file action clears at input time. */
interface RedoSnapshot {
  filesFuture: FileStep[];
  future: Step[];
  fileRedoBlocked: boolean;
  fileUndoEmpty: boolean;
}
/** What one run of queued file actions took away: the native journal keeps
 * its Redo list when a run is refused or rolled back, so the lists come
 * back — but only for a run whose every action was refused, and only once.
 * A run shares one snapshot, because a second refusal must give back the
 * lists the first action cleared, not the already-cleared ones it saw. */
interface FileRedoRun {
  snapshot: RedoSnapshot;
  /** Counts the histories: another library's lists are not these. */
  generation: number;
  /** `branch` before the run's first step and how many steps it took: a
   * step that branched in between (a catalog edit, a new library) makes
   * the snapshot stale. */
  branch: number;
  steps: number;
  failed: number;
  open: number;
  /** By photograph: its History before a run action cut its redo part, and
   * the cut itself. One entry per photograph, since the open one can change
   * between the actions (switching photographs does not branch). */
  editorHistory: Map<string, { before: Adjustments[]; cut: Adjustments[] }>;
}
let fileRedoRun: FileRedoRun | null = null;
/** Joins the run of queued file actions (or opens one) and returns it. */
function joinFileRedoRun(branchBefore: number, historyBefore: Adjustments[], historyCut: Adjustments[] | null) {
  const previous = fileRedoRun;
  // Only the run whose own steps are the only ones since it began: anything
  // else that branched meanwhile (a rating, another edit) took the Redo
  // lists with it, so its snapshot is not what a refusal gives back.
  const run: FileRedoRun =
    previous &&
    previous.open > 0 &&
    previous.generation === historyGeneration &&
    branchBefore === previous.branch + previous.steps
      ? previous
      : {
          snapshot: (({ filesFuture, future, fileRedoBlocked, fileUndoEmpty }) => ({
            filesFuture,
            future,
            fileRedoBlocked,
            fileUndoEmpty
          }))(useCatalogUndoStore.getState()),
          generation: historyGeneration,
          branch: branchBefore,
          steps: 0,
          failed: 0,
          open: 0,
          editorHistory: new Map()
        };
  fileRedoRun = run;
  run.steps++;
  run.open++;
  const open = useEditorStore.getState().selectedImage?.path;
  if (historyCut && open) run.editorHistory.set(open, { before: historyBefore, cut: historyCut });
  return run;
}
/** An action of the run is over. The last one hands back what the run took
 * when every action of it was refused; one that committed cleared the
 * native journal's Redo list for real and keeps the lists empty. */
function leaveFileRedoRun(run: FileRedoRun, failed: boolean) {
  if (failed) run.failed++;
  run.open--;
  if (run.open > 0) return;
  if (fileRedoRun === run) fileRedoRun = null;
  if (run.failed < run.steps) return;
  if (run.generation !== historyGeneration || branch !== run.branch + run.steps) return;
  useCatalogUndoStore.setState(run.snapshot);
  const now = useEditorStore.getState();
  const open = now.selectedImage?.path;
  const cut = open ? run.editorHistory.get(open) : undefined;
  if (cut && now.history === cut.cut) now.setEditor({ history: cut.before });
}
export function fileAction<T>(
  work: () => Promise<T>,
  kind = 'file',
  didChange?: (result: T) => boolean,
  movesForResult?: (result: T) => PathMove[],
  paths?: readonly string[]
): Promise<T> {
  debouncedSetHistory.flush();
  const branchBefore = branch;
  branch++;
  const actionBranch = branch;
  const editor = useEditorStore.getState();
  const historyBefore = editor.history;
  let historyCut: typeof editor.history | null = null;
  if (editor.historyIndex < editor.history.length - 1) {
    historyCut = editor.history.slice(0, editor.historyIndex + 1);
    editor.setEditor({ history: historyCut });
  }
  // What a failed action gives back (the native journal keeps its Redo
  // list when a run is refused or rolled back): the Redo lists and the open
  // photo's redo history, unless something else happened meanwhile. Queued
  // actions share one run, so a second refusal gives back the lists the
  // first one cleared instead of the snapshot it took of them.
  const run = joinFileRedoRun(branchBefore, historyBefore, historyCut);
  const step: FileStep = { order: nextUndoOrder(), kind };
  useCatalogUndoStore.setState((s) => ({
    filesPast: [...s.filesPast, step],
    filesFuture: [],
    future: [],
    fileRedoBlocked: true,
    fileUndoEmpty: false
  }));
  return enqueue(
    async () => {
      let committed = false;
      // A refusal or a fully rolled-back run throws; a native success may
      // have cleared the journal's Redo list even when nothing changed.
      let failed = true;
      try {
        const result = await work();
        failed = false;
        committed = didChange
          ? didChange(result)
          : Array.isArray(result)
            ? result.length > 0
            : !!result && (result as { items?: number }).items !== 0;
        const summary = result as FileSummary | null;
        if (summary && !Array.isArray(summary)) {
          step.id = summary.id;
          step.kind = summary.kind ?? kind;
        }
        if (committed) recordMoves(movesForResult ? movesForResult(result) : (summary?.moves ?? []));
        return result;
      } finally {
        useCatalogUndoStore.setState((s) =>
          !s.filesPast.includes(step)
            ? {}
            : {
                filesPast: committed ? [...s.filesPast] : s.filesPast.filter((item) => item !== step),
                ...(committed ? { fileRedoBlocked: actionBranch !== branch } : {})
              }
        );
        leaveFileRedoRun(run, failed);
      }
    },
    'file',
    paths
  );
}
function catalogStep(direction: 'undo' | 'redo') {
  return (direction === 'undo' ? useCatalogUndoStore.getState().past : useCatalogUndoStore.getState().future).at(-1);
}
function fileStep(direction: 'undo' | 'redo') {
  return (
    direction === 'undo' ? useCatalogUndoStore.getState().filesPast : useCatalogUndoStore.getState().filesFuture
  ).at(-1);
}
/** Whether the open photograph's next History entry in `direction` is its
 * own part of the batch recipe step `step` (the same undo order). */
function linkedEdit(step: Step, direction: 'undo' | 'redo') {
  if (!step.recipes && !step.snapshots) return false;
  const e = useEditorStore.getState();
  if (!e.selectedImage?.isReady) return false;
  const index = direction === 'undo' ? e.historyIndex : e.historyIndex + 1;
  if (direction === 'undo' ? index < 1 : index >= e.history.length) return false;
  return editUndoOrder(e.history, index) === step.order;
}
function candidate(direction: 'undo' | 'redo'): 'catalog' | 'edit' | 'file' | null {
  const state = useCatalogUndoStore.getState();
  if (state.busy) return null;
  const step = catalogStep(direction);
  const file = fileStep(direction);
  const inDevelop = useUIStore.getState().activeView === 'editor';
  const newerFirst = direction === 'undo';
  const comesFirst = (order: number, otherOrder: number) => (newerFirst ? order > otherOrder : order < otherOrder);
  let target: 'catalog' | 'edit' | 'file' | null = step ? 'catalog' : null;
  let order = step?.order;
  if (inDevelop) {
    const e = useEditorStore.getState();
    if (e.selectedImage?.isReady && e.historyPending && !newerFirst) return null;
    const index = newerFirst ? e.historyIndex : e.historyIndex + 1;
    const hasEdit = e.selectedImage?.isReady && (newerFirst ? e.historyPending || index > 0 : index < e.history.length);
    if (hasEdit) {
      const editOrder = e.historyPending ? Infinity : editUndoOrder(e.history, index);
      // A linked batch step and its open-photo entry share an order.
      if (order === undefined || !comesFirst(order, editOrder)) {
        target = 'edit';
        order = editOrder;
      }
    }
  }
  if (file && (order === undefined || comesFirst(file.order, order))) return 'file';
  // Library also reaches native history predating this window, after all
  // tracked steps. That history has no position in Develop’s edit history.
  if (!target && !inDevelop && fileHandlers && (newerFirst ? !state.fileUndoEmpty : !state.fileRedoBlocked))
    return 'file';
  return target;
}
export const nonRecipeUndoAvailable = (direction: 'undo' | 'redo') => {
  const target = candidate(direction);
  return target === 'catalog' || target === 'file';
};
export const canUndo = () => candidate('undo') !== null;
export const canRedo = () => candidate('redo') !== null;
function batchLabel(label: BatchLabel | undefined) {
  switch (label) {
    case 'paste':
      return i18n.t('undoHistory.paste');
    case 'sync':
      return i18n.t('undoHistory.sync');
    case 'reset':
      return i18n.t('undoHistory.reset');
    case 'style':
      return i18n.t('undoHistory.style');
    case 'lensCorrection':
      return i18n.t('undoHistory.lensCorrection');
    case 'apply':
      return i18n.t('undoHistory.apply');
    case 'auto':
      return i18n.t('contextMenus.editor.autoAdjust');
    case 'importEdits':
      return i18n.t('undoHistory.importEdits');
    case 'sourceGeometry':
      return i18n.t('undoHistory.sourceGeometry');
    default:
      return i18n.t('undoHistory.matchLight');
  }
}
function keywordLabel({ kind, keyword = '' }: KeywordLabel) {
  switch (kind) {
    case 'add':
      return i18n.t('undoHistory.keywordAdd', { keyword });
    case 'remove':
      return i18n.t('undoHistory.keywordRemove', { keyword });
    case 'rename':
      return i18n.t('undoHistory.keywordRename');
    case 'merge':
      return i18n.t('undoHistory.keywordMerge');
    case 'move':
      return i18n.t('undoHistory.keywordMove');
    case 'convert':
      return i18n.t('undoHistory.keywordConvert');
    case 'delete':
      return i18n.t('undoHistory.keywordDelete');
    case 'new':
      return i18n.t('undoHistory.keywordNew');
    case 'deleteUnused':
      return i18n.t('undoHistory.keywordDeleteUnused');
  }
}
function actionLabel(direction: 'undo' | 'redo') {
  const kind = candidate(direction);
  if (kind === 'edit') {
    const step = catalogStep(direction);
    return step && linkedEdit(step, direction) ? batchLabel(step.label) : i18n.t('undoHistory.edit');
  }
  if (kind === 'file') {
    const action = fileStep(direction)?.kind.toLowerCase() ?? '';
    if (action.includes('move')) return i18n.t('undoHistory.move');
    if (action.includes('rename')) return i18n.t('undoHistory.rename');
    if (action.includes('trash')) return i18n.t('undoHistory.trash');
    return i18n.t('undoHistory.file');
  }
  if (kind === 'catalog') {
    const action = catalogStep(direction)!.action;
    if (action === 'rating') return i18n.t('undoHistory.rating');
    if (action === 'flag') return i18n.t('undoHistory.flag');
    if (action === 'color') return i18n.t('undoHistory.color');
    if (action === 'recipes') return batchLabel(catalogStep(direction)!.label);
    if (action === 'xmp') return i18n.t('undoHistory.useXmp');
    if (action === 'captureTime') return i18n.t('undoHistory.captureTime');
    if (action === 'stacks') return i18n.t('undoHistory.stacks');
    if (action === 'libraryRemoval') return i18n.t('undoHistory.libraryRemoval');
    if (action === 'catalogImport') return i18n.t('undoHistory.catalogImport');
    if (action === 'keywords') {
      return keywordLabel(catalogStep(direction)!.keywords!.label);
    }
    return null;
  }
  return null;
}
export function getUndoLabel(): string {
  const action = actionLabel('undo');
  return action ? i18n.t('undoHistory.undoAction', { action }) : i18n.t('contextMenus.editor.undo');
}
export function getRedoLabel(): string {
  const action = actionLabel('redo');
  return action ? i18n.t('undoHistory.redoAction', { action }) : i18n.t('contextMenus.editor.redo');
}

function noticeText(action: string, changes: CullingChange[], limit = 1) {
  const name = changes
    .slice(0, limit)
    .map(({ path }) => sourceFileName(path))
    .join(', ');
  return changes.length > limit
    ? i18n.t('undoHistory.noticeMany', {
        action,
        name,
        remaining: changes.length - limit
      })
    : i18n.t('undoHistory.notice', { action, name });
}
/** Viewers identify the shown photo; the grid uses its loaded folder list. */
function notifyOtherPhotos(action: string, changes: CullingChange[]) {
  const ui = useUIStore.getState();
  const library = useLibraryStore.getState();
  const shown = new Set(
    ui.activeView === 'editor'
      ? [useEditorStore.getState().selectedImage?.path]
      : ui.libraryLoupe || ui.isFullScreen
        ? [library.libraryActivePath]
        : library.imageList.map((image) => image.path)
  );
  const offscreen = changes.filter(
    ({ path, after }) =>
      !shown.has(path) &&
      !(
        after.kind === 'flag' &&
        [...shown].some((visible) => visible !== undefined && visible !== null && sourceOf(visible) === sourceOf(path))
      )
  );
  if (offscreen.length) notify.info(noticeText(action, offscreen), { autoClose: 3000 });
}
function sameCullingTarget(left: CullingChange, right: CullingChange) {
  if (left.before.kind !== right.before.kind) return false;
  if (left.assetId && right.assetId)
    return (
      left.assetId === right.assetId && left.directory === right.directory && copyOf(left.path) === copyOf(right.path)
    );
  return left.path === right.path;
}
/** A partial restore travels only its acknowledged targets. Failed targets
 * remain in place, so retry cannot undo anything older or lose saved redo. */
function splitRestored(step: Step, restored: CullingChange[], direction: 'undo' | 'redo', startedOnBranch: number) {
  const done = step.changes.filter((change) => restored.some((receipt) => sameCullingTarget(change, receipt)));
  if (!done.length) return step;
  failureTokens.delete(step);
  const remaining = step.changes.filter((change) => !done.includes(change));
  const failed = remaining.length ? { ...step, changes: remaining } : null;
  const saved = { ...step, changes: done };
  const paths = currentTargets.get(step);
  if (paths) {
    if (failed)
      currentTargets.set(
        failed,
        paths.filter((_, index) => !done.includes(step.changes[index]))
      );
    currentTargets.set(
      saved,
      paths.filter((_, index) => done.includes(step.changes[index]))
    );
  }
  const from = direction === 'undo' ? 'past' : 'future';
  const to = direction === 'undo' ? 'future' : 'past';
  useCatalogUndoStore.setState((state) => ({
    [from]: state[from].flatMap((item) => (item === step ? (failed ? [failed] : []) : [item])),
    [to]: branch === startedOnBranch ? [...state[to], saved] : state[to]
  }));
  return failed;
}

/** Updates culling indicators only. In particular, Undo never selects a photo
 * or requests auto-advance, and labels preserve unrelated keyword tags. */
export function showCullingChanges(changes: CullingChange[]) {
  useLibraryStore.getState().setLibrary((state) => {
    let imageRatings = state.imageRatings;
    let imageFlags = state.imageFlags;
    const colors = new Map<string, string | null>();
    // The backend names the library's path (`\\?\C:\…` on Windows); the
    // ratings and labels go to the photo as the view lists it.
    const listed = new Map(state.imageList.map((image) => [pathKey(image.path), image.path]));
    for (const { path: stored, after } of changes) {
      const path = listed.get(pathKey(stored)) ?? stored;
      if (after.kind === 'rating') {
        if (imageRatings === state.imageRatings) imageRatings = { ...imageRatings };
        imageRatings[path] = after.value;
      }
      if (after.kind === 'flag') {
        if (imageFlags === state.imageFlags) imageFlags = { ...imageFlags };
        imageFlags[pathKey(path)] = after.value;
      }
      if (after.kind === 'color') colors.set(path, after.value);
    }
    const imageList = colors.size
      ? state.imageList.map((image) => {
          if (!colors.has(image.path)) return image;
          const tags = (image.tags ?? []).filter((tag) => !tag.startsWith('color:'));
          const color = colors.get(image.path);
          if (color) tags.push(`color:${color}`);
          return { ...image, tags };
        })
      : state.imageList;
    return { imageRatings, imageFlags, imageList };
  });
}

async function travel(direction: 'undo' | 'redo', fallback?: () => void | Promise<void>): Promise<void> {
  // Settle an older draft before capturing the undo branch, also in Library.
  flushSliderDraft();
  debouncedSetHistory.flush();
  const target = candidate(direction);
  const top = catalogStep(direction);
  // One step for every photo of a batch edit: the open photograph's own
  // entry and the others' recipes travel together.
  const linked = (target === 'edit' || target === 'catalog') && !!top && linkedEdit(top, direction);
  if (target === 'edit' && !linked) {
    useEditorStore.getState()[direction]();
    return;
  }
  if (linked) {
    // ReplaceRecipes owns this save, including a restore to no recipe.
    // The editor must not follow it with a materialized copy of the defaults.
    const editor = useEditorStore.getState();
    if (top.snapshots?.some(({ path }) => path === editor.selectedImage?.path))
      markLoadedRecipe(editor.history[editor.historyIndex + (direction === 'undo' ? -1 : 1)]);
    useEditorStore.getState()[direction]();
    useCatalogUndoStore.setState({ busy: true });
    try {
      await travelRecipes(top, direction, branch, true);
    } finally {
      useCatalogUndoStore.setState({ busy: false });
    }
    return;
  }
  const inLibrary = useUIStore.getState().activeView !== 'editor';
  const handler = fallback ?? fileHandlers?.[direction];
  if (!target) {
    if (
      inLibrary &&
      !useCatalogUndoStore.getState().busy &&
      !(direction === 'redo' && useCatalogUndoStore.getState().fileRedoBlocked)
    )
      await handler?.();
    return;
  }
  if (target === 'file') {
    if (!handler) return;
    const step = fileStep(direction);
    const requestedOnBranch = branch;
    const from = direction === 'undo' ? 'filesPast' : 'filesFuture';
    useCatalogUndoStore.setState({ busy: true });
    try {
      await enqueue(async () => {
        if (!step || useCatalogUndoStore.getState()[from].includes(step)) {
          const previous = fileTravelBranch;
          fileTravelBranch = requestedOnBranch;
          try {
            await handler();
          } finally {
            fileTravelBranch = previous;
          }
        }
      });
    } finally {
      useCatalogUndoStore.setState({ busy: false });
    }
    return;
  }
  const startedOnBranch = branch;
  const from = direction === 'undo' ? 'past' : 'future';
  const to = direction === 'undo' ? 'future' : 'past';
  const step = useCatalogUndoStore.getState()[from].at(-1)!;
  const label = direction === 'undo' ? getUndoLabel() : getRedoLabel();
  useCatalogUndoStore.setState({ busy: true });
  if (step.xmp) {
    try {
      await travelXmp(step, direction, startedOnBranch);
    } finally {
      useCatalogUndoStore.setState({ busy: false });
    }
    return;
  }
  if (step.catalogImport) {
    try {
      await travelCatalogImport(step, direction, startedOnBranch);
    } finally {
      useCatalogUndoStore.setState({ busy: false });
    }
    return;
  }
  if (step.keywords) {
    try {
      await travelKeywords(step, direction, startedOnBranch);
    } finally {
      useCatalogUndoStore.setState({ busy: false });
    }
    return;
  }
  if (step.libraryRemoval) {
    try {
      await travelLibraryRemoval(step, direction, startedOnBranch);
    } finally {
      useCatalogUndoStore.setState({ busy: false });
    }
    return;
  }
  if (step.stacks) {
    try {
      await travelStacks(step, direction, startedOnBranch);
    } finally {
      useCatalogUndoStore.setState({ busy: false });
    }
    return;
  }
  if (step.captureTime) {
    try {
      await travelCaptureTime(step, direction, startedOnBranch);
    } finally {
      useCatalogUndoStore.setState({ busy: false });
    }
    return;
  }
  if (step.recipes || step.snapshots) {
    try {
      await travelRecipes(step, direction, startedOnBranch);
    } finally {
      useCatalogUndoStore.setState({ busy: false });
    }
    return;
  }
  try {
    await enqueue(
      async () => {
        if (!step.changes.length || !useCatalogUndoStore.getState()[from].includes(step)) return;
        const values = step.changes.map(({ path, assetId, directory, before, after }) => ({
          path,
          ...(assetId ? { assetId, directory } : {}),
          value: direction === 'undo' ? before : after
        }));
        try {
          const changed = await invokeInOrder<CullingChange[]>(Invokes.RestoreCulling, {
            values,
            directory: step.directory
          });
          if (useLibraryStore.getState().sessionDirectory === step.directory) {
            showCullingChanges(changed);
            notifyOtherPhotos(label, changed);
          }
        } catch (error) {
          if (useLibraryStore.getState().sessionDirectory === step.directory) {
            const restored = (error as { culling?: CullingChange[] } | null)?.culling ?? [];
            showCullingChanges(restored);
            notifyOtherPhotos(label, restored);
          }
          throw error;
        }
        failureTokens.delete(step);
        notify.dismiss(failureNoticeId(direction, step));
        if (useCatalogUndoStore.getState()[from].includes(step))
          useCatalogUndoStore.setState((s) => ({
            [from]: s[from].filter((item) => item !== step),
            [to]: branch === startedOnBranch ? [...s[to], step] : s[to]
          }));
      },
      'catalog',
      currentTargets.get(step)
    );
  } catch (error) {
    if (!useCatalogUndoStore.getState()[from].includes(step)) return;
    const failed = splitRestored(
      step,
      (error as { culling?: CullingChange[] } | null)?.culling ?? [],
      direction,
      startedOnBranch
    );
    const detail = String((error as { message?: string })?.message ?? error);
    const message =
      direction === 'undo'
        ? i18n.t('studio.library.fileOperations.undoFailed', { error: detail })
        : i18n.t('studio.library.fileOperations.redoFailed', { error: detail });
    if (!failed) {
      notify.error(message);
      return;
    }
    const failure = Symbol();
    failureTokens.set(failed, failure);
    const toastId = failureNoticeId(direction, failed);
    const content = ({ closeToast }: { closeToast: () => void }) =>
      createElement(
        'div',
        { className: 'space-y-2' },
        createElement('p', null, noticeText(message, failed.changes, 3)),
        createElement(
          'button',
          {
            type: 'button',
            className: 'underline',
            onClick: () => {
              const state = useCatalogUndoStore.getState();
              if (state.busy) return;
              // Only this explicit click discards the still-failed targets. A
              // stale notice cannot discard a retried step or another library.
              if (state[from].includes(failed) && failureTokens.get(failed) === failure) {
                useCatalogUndoStore.setState({
                  [from]: state[from].filter((item) => item !== failed)
                });
                failureTokens.delete(failed);
              }
              closeToast();
            }
          },
          i18n.t('undoHistory.skipFailed')
        )
      );
    if (notify.isActive(toastId)) notify.update(toastId, { render: content });
    else notify.error(content, { toastId, autoClose: false });
  } finally {
    useCatalogUndoStore.setState({ busy: false });
  }
}
/** Undo/redo of a recipe step: writes every photo's values back (or again).
 * Writing is idempotent, so a partly failed step stays in place to retry. */
async function travelRecipes(step: Step, direction: 'undo' | 'redo', startedOnBranch: number, skipOpen = false) {
  const from = direction === 'undo' ? 'past' : 'future';
  const to = direction === 'undo' ? 'future' : 'past';
  const shown = { order: step.order, skipOpen, direction };
  try {
    await enqueue(
      async () => {
        if (!useCatalogUndoStore.getState()[from].includes(step)) return;
        let missing: boolean;
        if (step.snapshots) {
          const recipes = step.snapshots.map(({ path, before, after }) => ({
            path,
            adjustments: direction === 'undo' ? before : after
          }));
          if (recipes.length) {
            const written = recipeReplacer ? await recipeReplacer(recipes, shown) : [];
            missing = written.length < recipes.length;
          } else missing = false;
        } else {
          const values = (step.recipes ?? []).map(({ path, before, after }) => ({
            path,
            values: direction === 'undo' ? before : after
          }));
          if (!values.length) return;
          const written = recipeWriter ? await recipeWriter(values, shown) : [];
          missing = written.length < values.length;
        }
        // Photographs not open keep a History that follows the step.
        const open = useEditorStore.getState().selectedImage?.path;
        for (const { path } of step.snapshots ?? step.recipes ?? [])
          if (path !== open) travelKeptHistory(path, step.order, direction);
        if (missing) throw new Error(i18n.t('undoHistory.recipesNotAll'));
        if (useCatalogUndoStore.getState()[from].includes(step))
          useCatalogUndoStore.setState((s) => ({
            [from]: s[from].filter((item) => item !== step),
            [to]: branch === startedOnBranch ? [...s[to], step] : s[to]
          }));
      },
      'catalog',
      currentTargets.get(step)
    );
  } catch (error) {
    const detail = String((error as { message?: string })?.message ?? error);
    notify.error(
      direction === 'undo'
        ? i18n.t('studio.library.fileOperations.undoFailed', { error: detail })
        : i18n.t('studio.library.fileOperations.redoFailed', { error: detail })
    );
  }
}
/** The listed photographs' tags after `changes` (or, with `undo`, before
 * them), so the grid shows them without another listing. */
export function showKeywordChanges(changes: KeywordChange[], undo: boolean) {
  const by = new Map(changes.map((change) => [change.path, change]));
  if (!by.size) return;
  useLibraryStore.getState().setLibrary((state) => ({
    imageList: state.imageList.map((image) => {
      const change = by.get(image.path);
      if (!change) return image;
      const [gone, back] = undo ? [change.added, change.removed] : [change.removed, change.added];
      const tags = (image.tags ?? []).filter((tag) => !gone.includes(tag));
      for (const tag of back) if (!tags.includes(tag)) tags.push(tag);
      return { ...image, tags: sortStoredTags(tags) };
    })
  }));
}

/** The Library's keyword filter goes where the edit took it (Redo) or took
 * it from (Undo), unless the person changed it since. */
function followKeywordFilter(step: Step, direction: 'undo' | 'redo') {
  const filter = step.keywords?.filter;
  if (!filter) return;
  const library = useLibraryStore.getState();
  const metadata = library.filterCriteria.metadata ?? {};
  const [now, next] = direction === 'undo' ? [filter.after, filter.before] : [filter.before, filter.after];
  if (JSON.stringify(metadata.keyword ?? []) !== JSON.stringify(now)) return;
  library.setFilterCriteria({ metadata: { ...metadata, keyword: next } });
}

/** Undo/redo of a keyword edit: the keywords each photograph gained and
 * lost go back (or again), as do the keywords made without photographs. A
 * keyword changed on a photograph since stays as it is. */
async function travelKeywords(step: Step, direction: 'undo' | 'redo', startedOnBranch: number) {
  const from = direction === 'undo' ? 'past' : 'future';
  const to = direction === 'undo' ? 'future' : 'past';
  const { library, changes, declared } = step.keywords!;
  const undoing = direction === 'undo';
  try {
    await enqueue(
      async () => {
        if (!useCatalogUndoStore.getState()[from].includes(step)) return;
        if (changes.length) {
          try {
            await invokeInOrder(Invokes.RestoreKeywords, { changes, undo: undoing }, 'keyword');
            showKeywordChanges(changes, undoing);
          } catch (e) {
            const failed = (e as { failed?: string[] } | null)?.failed ?? changes.map((change) => change.path);
            showKeywordChanges(
              changes.filter((change) => !failed.includes(change.path)),
              undoing
            );
            throw e;
          }
        }
        if (library && !isNoDeclaredChange(declared)) {
          await invoke(Invokes.SessionKeywordsDeclaredApply, {
            directory: library,
            remove: undoing ? declared.added : declared.removed,
            add: undoing ? declared.removed : declared.added
          });
          catalogChanged();
        }
        followKeywordFilter(step, direction);
        if (useCatalogUndoStore.getState()[from].includes(step))
          useCatalogUndoStore.setState((s) => ({
            [from]: s[from].filter((item) => item !== step),
            [to]: branch === startedOnBranch ? [...s[to], step] : s[to]
          }));
      },
      'catalog',
      currentTargets.get(step)
    );
  } catch (error) {
    const detail = String((error as { message?: string })?.message ?? error);
    notify.error(
      undoing
        ? i18n.t('studio.library.fileOperations.undoFailed', { error: detail })
        : i18n.t('studio.library.fileOperations.redoFailed', { error: detail })
    );
  }
}

/** Undo/redo of Remove from Library: the photographs come back to their
 * libraries' views, or leave them again; their files were never touched. */
async function travelLibraryRemoval(step: Step, direction: 'undo' | 'redo', startedOnBranch: number) {
  const from = direction === 'undo' ? 'past' : 'future';
  const to = direction === 'undo' ? 'future' : 'past';
  const steps = step.libraryRemoval!;
  try {
    await enqueue(
      async () => {
        if (!useCatalogUndoStore.getState()[from].includes(step)) return;
        for (const { library, removed } of steps) {
          await invokeInOrder(Invokes.LibrarySetRemoved, { library, ids: removed, removed: direction === 'redo' });
        }
        if (direction === 'redo') removalFollower?.([...(currentTargets.get(step) ?? [])]);
        if (useCatalogUndoStore.getState()[from].includes(step))
          useCatalogUndoStore.setState((s) => ({
            [from]: s[from].filter((item) => item !== step),
            [to]: branch === startedOnBranch ? [...s[to], step] : s[to]
          }));
      },
      'catalog',
      currentTargets.get(step)
    );
  } catch (error) {
    const detail = String((error as { message?: string })?.message ?? error);
    notify.error(
      direction === 'undo'
        ? i18n.t('studio.library.fileOperations.undoFailed', { error: detail })
        : i18n.t('studio.library.fileOperations.redoFailed', { error: detail })
    );
  } finally {
    libraryRemovalSettled(steps.map((s) => s.library));
    // The Folders panel's counts follow (it does not listen to the events).
    await removalRefresh?.().catch(() => {});
  }
}

/** Undo/redo of a stack command: its stacks as they were or became. */
async function travelStacks(step: Step, direction: 'undo' | 'redo', startedOnBranch: number) {
  const from = direction === 'undo' ? 'past' : 'future';
  const to = direction === 'undo' ? 'future' : 'past';
  const { library, change } = step.stacks!;
  try {
    await enqueue(
      async () => {
        if (!useCatalogUndoStore.getState()[from].includes(step)) return;
        await invokeInOrder(Invokes.StacksRestore, { library, change, undo: direction === 'undo' });
        if (useCatalogUndoStore.getState()[from].includes(step))
          useCatalogUndoStore.setState((s) => ({
            [from]: s[from].filter((item) => item !== step),
            [to]: branch === startedOnBranch ? [...s[to], step] : s[to]
          }));
      },
      'catalog',
      currentTargets.get(step)
    );
  } catch (error) {
    const detail = String((error as { message?: string })?.message ?? error);
    notify.error(
      direction === 'undo'
        ? i18n.t('studio.library.fileOperations.undoFailed', { error: detail })
        : i18n.t('studio.library.fileOperations.redoFailed', { error: detail })
    );
  } finally {
    await refreshStacks(library);
  }
}

/** Undo/redo of an import's metadata: all its photos or none (a photo
 * changed since refuses it and the step stays to look at again). */
async function travelCatalogImport(step: Step, direction: 'undo' | 'redo', startedOnBranch: number) {
  const from = direction === 'undo' ? 'past' : 'future';
  const to = direction === 'undo' ? 'future' : 'past';
  const { library, receipts } = step.catalogImport!;
  try {
    await enqueue(
      async () => {
        if (!useCatalogUndoStore.getState()[from].includes(step)) return;
        try {
          await invokeInOrder(Invokes.LibraryImportCatalogTravel, {
            target: library,
            steps: receipts,
            undo: direction === 'undo'
          });
        } finally {
          xmpMetadataRead(library);
        }
        if (useCatalogUndoStore.getState()[from].includes(step))
          useCatalogUndoStore.setState((s) => ({
            [from]: s[from].filter((item) => item !== step),
            [to]: branch === startedOnBranch ? [...s[to], step] : s[to]
          }));
      },
      'catalog',
      currentTargets.get(step)
    );
  } catch (error) {
    const detail = String((error as { message?: string })?.message ?? error);
    notify.error(
      direction === 'undo'
        ? i18n.t('studio.library.fileOperations.undoFailed', { error: detail })
        : i18n.t('studio.library.fileOperations.redoFailed', { error: detail })
    );
  }
}

/** Undo/redo of a capture-time correction: all its photos or none (a
 * photo corrected since conflicts and the step stays to look at again). */
async function travelCaptureTime(step: Step, direction: 'undo' | 'redo', startedOnBranch: number) {
  const from = direction === 'undo' ? 'past' : 'future';
  const to = direction === 'undo' ? 'future' : 'past';
  const { library, undo: back, redo: again } = step.captureTime!;
  try {
    await enqueue(
      async () => {
        if (!useCatalogUndoStore.getState()[from].includes(step)) return;
        const applied = await writeCaptureTimes(library, direction === 'undo' ? back : again);
        if (applied.conflicts.length)
          throw new Error(i18n.t('captureTime.conflict', { count: applied.conflicts.length }));
        if (applied.failed.length)
          notify.warning(i18n.t('captureTime.sidecarsFailed', { count: applied.failed.length }));
        if (useCatalogUndoStore.getState()[from].includes(step))
          useCatalogUndoStore.setState((s) => ({
            [from]: s[from].filter((item) => item !== step),
            [to]: branch === startedOnBranch ? [...s[to], step] : s[to]
          }));
      },
      'catalog',
      currentTargets.get(step)
    );
  } catch (error) {
    const detail = String((error as { message?: string })?.message ?? error);
    notify.error(
      direction === 'undo'
        ? i18n.t('studio.library.fileOperations.undoFailed', { error: detail })
        : i18n.t('studio.library.fileOperations.redoFailed', { error: detail })
    );
  }
}
export const undo = (fallback?: () => void | Promise<void>) => travel('undo', fallback);
export const redo = (fallback?: () => void | Promise<void>) => travel('redo', fallback);

onNewEdit(() => {
  branch++;
  useCatalogUndoStore.setState({
    future: [],
    filesFuture: [],
    fileRedoBlocked: true
  });
});
/** The open library that moved (Move the whole session, or its undo/redo)
 * and opens again at its new place: the same library, so its history stays
 * when the open directory changes from it next. */
let relocatedFrom: string | null = null;
/** Counts the histories: a new one starts when another library opens. */
let historyGeneration = 0;

/** A session folder moved from `from` to `to` (Move the whole session, or
 * its undo/redo): the undo history follows it — its photographs, the
 * library a step names and the paths later work waits for are at the new
 * place. Steps keep their identity (travels in flight hold them). When it
 * is the open library, opening it there (`keep`) keeps the history; `keep`
 * false (the reopening failed) lets a later switch clear it again. */
export function followLibraryMove(from: string, to: string, keep = true) {
  if (!keep) {
    if (relocatedFrom === from) relocatedFrom = null;
    return;
  }
  if (useLibraryStore.getState().sessionDirectory === from) relocatedFrom = from;
  if (from === to) return;
  const moves = new Map([[from, to]]);
  const at = (path: string) => movedPath(path, moves);
  const { past, future } = useCatalogUndoStore.getState();
  for (const step of [...past, ...future]) {
    if (step.directory) step.directory = at(step.directory);
    for (const change of step.changes) {
      change.path = at(change.path);
      if (change.directory) change.directory = at(change.directory);
    }
    for (const change of step.recipes ?? []) change.path = at(change.path);
    for (const item of step.snapshots ?? []) item.path = at(item.path);
    if (step.captureTime) {
      step.captureTime.library = at(step.captureTime.library);
      for (const change of [...step.captureTime.undo, ...step.captureTime.redo]) change.path = at(change.path);
    }
    if (step.xmp) step.xmp.paths = step.xmp.paths.map(at);
    if (step.stacks) step.stacks.library = at(step.stacks.library);
    for (const removal of step.libraryRemoval ?? []) removal.library = at(removal.library);
    if (step.keywords) {
      if (step.keywords.library) step.keywords.library = at(step.keywords.library);
      for (const change of step.keywords.changes) change.path = at(change.path);
    }
    if (step.catalogImport) step.catalogImport.library = at(step.catalogImport.library);
    const paths = currentTargets.get(step);
    if (paths) currentTargets.set(step, paths.map(at));
  }
  for (const job of pendingWork) if (job.paths) job.paths = job.paths.map(at);
  useCatalogUndoStore.setState((s) => ({ past: [...s.past], future: [...s.future] }));
}

// Histories belong to one open library. A stale response cannot add steps to
// the next library; catalogAction retains the identity of its placeholder.
// The open library reopened at its new place after it moved is the same one.
useLibraryStore.subscribe((s, previous) => {
  if (s.sessionDirectory === previous.sessionDirectory) return;
  const relocated = relocatedFrom !== null && previous.sessionDirectory === relocatedFrom;
  relocatedFrom = null;
  if (!relocated) historyGeneration++;
  if (!relocated)
    useCatalogUndoStore.setState({
      past: [],
      future: [],
      filesPast: [],
      filesFuture: [],
      fileRedoBlocked: false,
      fileUndoEmpty: false
    });
});
