import { create } from 'zustand';
import { Progress } from '../components/ui/AppProperties';
import { ExportState, Status } from '../components/ui/ExportImportProperties';

export interface ExternalEditSession {
  source: string;
  output: string;
  format: string;
  jpegQuality: number;
}

/** Mirrors `rawtonic_export::queue::Job`. */
export interface ExportJob {
  id: string;
  label: string;
  state: 'queued' | 'running' | 'done' | 'failed' | 'cancelled' | 'interrupted' | 'paused';
  createdAt: string;
  total: number;
  done: number;
  failed: number;
  /** Of `done` ("If a file exists"): not exported because the file existed
   * or was unchanged; previous exports replaced; exported under a numbered
   * name because the file at the name was not the photo's own export. */
  skipped?: number;
  replaced?: number;
  keptBoth?: number;
  /** The photos that did not export and the reasons (export_queue.rs). */
  failures: ExportFailure[];
  /** The files written above their JPEG size limit. */
  sizeLimitMisses?: SizeLimitMiss[];
  /** Why the job itself could not run, independent of the photo counts. */
  error?: string | null;
  /** An Edit With render: never resumed (Edit With is chosen again). */
  editWith?: boolean;
}

/** A written file above its "Limit file size" even at the lowest quality
 * (`rawtonic_export::size_limit::SizeLimitNotice`). */
export interface SizeLimitMiss {
  file: string;
  limitBytes: number;
  bytes: number;
}

export interface ExportFailure {
  path: string;
  error: string;
}

/** Mirrors `rawtonic_export::queue::Item`: one photo of an export job. */
export interface ExportItem {
  index: number;
  path: string;
  state: 'pending' | 'running' | 'done' | 'failed';
  output: string | null;
  error: string | null;
  attempts: number;
  /** How its file ended when it was not simply written ("If a file exists"). */
  outcome?: ExportOutcome | null;
  /** Its files that stayed above the JPEG size limit at the lowest quality; the smallest file was written. */
  sizeLimitMisses?: SizeLimitMiss[];
  /** When its last attempt started and ended (Unix ms). */
  startedMs: number | null;
  finishedMs: number | null;
}

/** Mirrors `rawtonic_export::existing_files::Outcome`. */
export type ExportOutcome = 'written' | 'skippedExists' | 'skippedUnchanged' | 'replaced' | 'keptBoth' | 'keptOriginal';

/** What a photo in progress is doing (`export_queue::Stage`). */
export type ExportStage = 'loading' | 'denoising' | 'selecting' | 'rendering' | 'masks';

/** A photo as the queue panel shows it, with its live stage. */
export interface ExportItemLive extends ExportItem {
  stage?: ExportStage | null;
  /** How far the stage is (0 … 1): AI Denoise tiles. */
  fraction?: number | null;
  /** `exportEventSeq` of the event that last changed this photo. */
  seq?: number;
}

let exportEventSeq = 0;
/** Bumped by every `export-item-progress`; a read of a job's photos notes
 * it first, so photos an event changed meanwhile keep the event's state. */
export const currentExportEventSeq = () => exportEventSeq;
/** Events for jobs whose photos are not read yet, merged by the first read. */
const unreadExportEvents = new Map<string, Map<number, ExportItemLive>>();
let exportReadSeq = 0;
/** A number for each read of a job's photos, in the order they are asked. */
export const nextExportRead = () => ++exportReadSeq;
/** Per job, the read whose reply was applied last: replies of older reads
 * that arrive later are dropped. */
const appliedExportReads = new Map<string, number>();

/** `export-item-progress`: a photo of a job changed. */
export interface ExportItemProgress {
  job: string;
  item: ExportItem;
  stage: ExportStage | null;
  fraction: number | null;
}

/** `export_queue_jobs` and `export-queue-changed` (export_queue::Snapshot). */
export interface ExportQueueSnapshot {
  jobs: ExportJob[];
  /** Waiting exports do not start until Start queue, an export or a resume. */
  held: boolean;
  /** The jobs that render for Edit With (`ExportJob.editWith`). */
  editWith?: string[];
}

export interface AiTask {
  id: string;
  type: string;
  /** Requests running under this id: the same component (copied settings
   * keep its id) may compute on two photos at once. */
  count: number;
}

/** Why an AI mask computing for a photo takes longer (G74/BRK3): it waits
 * for memory to start, runs the slower plan that fits in less memory, or is
 * the model's first run on this computer, which builds its GPU kernels
 * (`firstUse`, AIMF1). */
export type AiMaskMode = 'waitingMemory' | 'slow' | 'firstUse';

/** The AI masks whose computation can wait for memory: Subject, Sky and an
 * Object click or box (OBJW1). */
export type AiMaskModeKind = 'subject' | 'sky' | 'object';

/** The key of a photo's Subject, Sky or Object masks in `aiMaskModes`. */
export const aiMaskModeKey = (kind: AiMaskModeKind, path: string) => JSON.stringify([kind, path]);

interface ProcessState {
  exportState: ExportState;
  /** The persistent export queue (running, waiting and resumable jobs). */
  exportQueue: ExportJob[];
  exportQueueHeld: boolean;
  /** Photos of the jobs the queue panel has shown or that ran, by job id. */
  exportItems: Record<string, ExportItemLive[]>;
  /** Jobs asked to pause that still finish their photos in progress. */
  exportPausing: string[];
  isIndexing: boolean;
  indexingProgress: Progress;
  thumbnails: Record<string, string>;
  imageErrors: Record<string, string>;
  mediumThumbnails: Record<string, string>;
  /** Quick tiles after a batch edit (`quick_tiles.rs`), as data URLs: what
   * the Library grid shows in place of `thumbnails` until the exact tile of
   * the new recipe comes, and nothing else reads. */
  quickThumbnails: Record<string, string>;
  thumbnailProgress: Progress;
  aiModelDownloadStatus: string | null;
  copiedFilePaths: Array<string>;
  isCopied: boolean;
  isPasted: boolean;
  startupLibraryReady: boolean;
  initialFileToOpen: string | null;
  /** A library the launch named (folder or its files): opened like the recent list. */
  libraryToOpen: string | null;
  externalEditSession: ExternalEditSession | null;
  activeAiTasks: Record<string, AiTask>;
  /** By `aiMaskModeKey`: Subject or Sky masks that wait for memory or run
   * the slower low-memory plan. */
  aiMaskModes: Record<string, AiMaskMode>;

  setProcess: (state: Partial<ProcessState> | ((state: ProcessState) => Partial<ProcessState>)) => void;
  setExportState: (updater: Partial<ExportState> | ((state: ExportState) => Partial<ExportState>)) => void;
  registerAiTask: (id: string, type: string) => void;
  unregisterAiTask: (id: string) => void;
  isAiTaskRunning: (id: string) => boolean;
  setAiMaskMode: (key: string, mode: AiMaskMode | null) => void;
  /** `since`: `currentExportEventSeq()` when the read was asked for;
   * `read`: its `nextExportRead()`. */
  setExportItems: (job: string, items: ExportItem[], since?: number, read?: number) => void;
  applyExportItemProgress: (progress: ExportItemProgress) => void;
  setExportQueue: (snapshot: ExportQueueSnapshot) => void;
}

let exportTimeout: ReturnType<typeof setTimeout>;
let copyTimeout: ReturnType<typeof setTimeout>;
let pasteTimeout: ReturnType<typeof setTimeout>;

export const useProcessStore = create<ProcessState>((set, get) => ({
  exportState: { errorMessage: '', progress: { current: 0, total: 0 }, status: Status.Idle },
  exportQueue: [],
  exportQueueHeld: false,
  exportItems: {},
  exportPausing: [],
  isIndexing: false,
  indexingProgress: { current: 0, total: 0 },
  thumbnails: {},
  imageErrors: {},
  mediumThumbnails: {},
  quickThumbnails: {},
  thumbnailProgress: { current: 0, total: 0 },
  aiModelDownloadStatus: null,
  copiedFilePaths: [],
  isCopied: false,
  isPasted: false,
  startupLibraryReady: false,
  initialFileToOpen: null,
  libraryToOpen: null,
  externalEditSession: null,
  activeAiTasks: {},
  aiMaskModes: {},

  setProcess: (updater) => {
    set((prev) => {
      const nextState = typeof updater === 'function' ? updater(prev) : updater;
      return { ...prev, ...nextState };
    });

    const state = get();
    if (state.isCopied) {
      clearTimeout(copyTimeout);
      copyTimeout = setTimeout(() => set({ isCopied: false }), 1000);
    }
    if (state.isPasted) {
      clearTimeout(pasteTimeout);
      pasteTimeout = setTimeout(() => set({ isPasted: false }), 1000);
    }
  },

  setExportState: (updater) => {
    set((prev) => ({
      exportState: { ...prev.exportState, ...(typeof updater === 'function' ? updater(prev.exportState) : updater) }
    }));

    const status = get().exportState.status;

    clearTimeout(exportTimeout);

    if ([Status.Success, Status.Error, Status.Cancelled].includes(status)) {
      exportTimeout = setTimeout(() => {
        set((prev) => ({
          exportState: {
            ...prev.exportState,
            status: Status.Idle,
            denoising: [],
            selecting: [],
            errorMessage: '',
            progress: { current: 0, total: 0 }
          }
        }));
      }, 5000);
    }
  },

  registerAiTask: (id, type) =>
    set((state) => ({
      activeAiTasks: { ...state.activeAiTasks, [id]: { id, type, count: (state.activeAiTasks[id]?.count ?? 0) + 1 } }
    })),

  // The task ends with the last request under its id.
  unregisterAiTask: (id) =>
    set((state) => {
      const next = { ...state.activeAiTasks };
      const task = next[id];
      if (task && task.count > 1) next[id] = { ...task, count: task.count - 1 };
      else delete next[id];
      return { activeAiTasks: next };
    }),

  isAiTaskRunning: (id) => !!get().activeAiTasks[id],

  setAiMaskMode: (key, mode) =>
    set((state) => {
      if ((state.aiMaskModes[key] ?? null) === mode) return {};
      const next = { ...state.aiMaskModes };
      if (mode) next[key] = mode;
      else delete next[key];
      return { aiMaskModes: next };
    }),

  // A reply can arrive after events that changed its photos: those keep the
  // event's state. Live stages survive a reload (the queue does not keep them).
  setExportItems: (job, items, since = exportEventSeq, read = nextExportRead()) =>
    set((state) => {
      if (read < (appliedExportReads.get(job) ?? 0)) return {};
      appliedExportReads.set(job, read);
      const live = new Map((state.exportItems[job] ?? []).map((item) => [item.index, item]));
      for (const [index, item] of unreadExportEvents.get(job) ?? []) live.set(index, item);
      unreadExportEvents.delete(job);
      return {
        exportItems: {
          ...state.exportItems,
          [job]: items.map((item) => {
            const old = live.get(item.index);
            if (old?.seq != null && old.seq > since) return old;
            return item.state === 'running' && old?.state === 'running'
              ? { ...item, stage: old.stage, fraction: old.fraction, seq: old.seq }
              : item;
          })
        }
      };
    }),

  applyExportItemProgress: ({ job, item, stage, fraction }) =>
    set((state) => {
      const items = state.exportItems[job];
      const live = { ...item, stage, fraction, seq: ++exportEventSeq };
      // Jobs whose photos were not read keep the event for their first read.
      if (!items) {
        const unread = unreadExportEvents.get(job) ?? new Map<number, ExportItemLive>();
        unreadExportEvents.set(job, unread.set(item.index, live));
        return {};
      }
      const next = items.slice();
      const at = next.findIndex((other) => other.index === item.index);
      if (at < 0) next.push(live);
      else next[at] = live;
      return { exportItems: { ...state.exportItems, [job]: next } };
    }),

  setExportQueue: ({ jobs: listed, held, editWith = [] }) =>
    set((state) => {
      const jobs = listed.map((job) => (editWith.includes(job.id) ? { ...job, editWith: true } : job));
      const ids = new Set(jobs.map((job) => job.id));
      const running = new Set(jobs.filter((job) => job.state === 'running').map((job) => job.id));
      // Removed jobs drop their photos.
      const exportItems = Object.fromEntries(Object.entries(state.exportItems).filter(([id]) => ids.has(id)));
      for (const id of unreadExportEvents.keys()) if (!ids.has(id)) unreadExportEvents.delete(id);
      for (const id of appliedExportReads.keys()) if (!ids.has(id)) appliedExportReads.delete(id);
      return {
        exportQueue: jobs,
        exportQueueHeld: held,
        exportItems,
        exportPausing: state.exportPausing.filter((id) => running.has(id))
      };
    })
}));
