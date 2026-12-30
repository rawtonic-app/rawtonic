import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useTranslation } from 'react-i18next';
import { useEffect, useMemo, useRef, useState, type PointerEvent } from 'react';
import { updateAdjustments } from '../../../hooks/useEditorActions';
import { useEditorStore } from '../../../store/useEditorStore';
import type { AiPatch, Spot } from '../../../utils/adjustments';
import { Invokes } from '../../ui/AppProperties';
import { Mask, SubMaskMode } from '../right/Masks';
import { useProcessStore } from '../../../store/useProcessStore';
import { isAiTaskCancelled, isPhotoChanged, toastAiError } from '../../../utils/aiErrors';
import { errorMessage } from '../../../shared/ipc/errors';
import { notify } from '../../../activity/notify';
import { getTransformAdjustments } from '../../../hooks/useAiMasking';
import { createSubMask } from '../../../utils/maskUtils';
import {
  frameGeometry,
  sameFrameGeometry,
  spotAsShown,
  needsDrawnWarp,
  shapeFrame,
  type SizedFrame
} from '../../../utils/maskGeometry';
import { warpedRemoval, fillRemoval, removalArea, removalPatch, type SpotPlan } from '../../../utils/spotFill';
import { withoutSpotItems } from '../../../utils/spotItems';
import { findAnotherSource, resetTurnedDown, resetTurnedDownForPhoto } from '../../../utils/spotSource';
import { buildComboMap, normalizeCombo } from '../../../utils/keyboardUtils';
import { useSettingsStore } from '../../../store/useSettingsStore';
import { useUIStore } from '../../../store/useUIStore';
import { uiHoldsShortcuts } from '../../../hooks/useKeyboardShortcuts';

import { brushCursorOutlines } from './brushCursor';
import { isContextClick } from './brushGesture';
import { bracketStep } from '../../../utils/bracketKeys';

/** Whether `e` is the key bound to Find another source (`spot_new_source`). */
function isNewSourceKey(e: KeyboardEvent): boolean {
  const { appSettings, osPlatform } = useSettingsStore.getState();
  const key = normalizeCombo(e, osPlatform).join('+');
  return Boolean(key) && Boolean(buildComboMap(appSettings?.keybinds).get(key)?.includes('spot_new_source'));
}

interface Props {
  /** The displayed photograph's box in the viewer's (zoomed) content. */
  rect: { left: number; top: number; width: number; height: number };
  /** Mask-frame pixels at the box's top left, and box pixels per mask pixel. */
  cropX: number;
  cropY: number;
  scale: number;
  /** The viewer's zoom, so handles keep their size on screen. */
  zoom: number;
}

/** Keep keyboard sizing useful at the slider limits too. */
function resizedBrush(size: number, grow: boolean) {
  return Math.min(
    1000,
    Math.max(2, grow ? Math.max(size + 1, Math.round(size * 1.15)) : Math.min(size - 1, Math.round(size / 1.15)))
  );
}

const EMPTY_SPOTS: Spot[] = [];
type ShownSpot = Spot & { sourceRadius?: number; sourcePoints?: Point[] };
function sourceOf(spot: ShownSpot) {
  const dx = spot.sourceX - spot.x,
    dy = spot.sourceY - spot.y;
  return {
    ...spot,
    x: spot.sourceX,
    y: spot.sourceY,
    radius: spot.sourceRadius ?? spot.radius,
    points: spot.sourcePoints ?? spot.points?.map((p) => ({ x: p.x + dx, y: p.y + dy }))
  };
}

type Point = { x: number; y: number };

/** What a Detect objects selection does: a new removal, or adding to or
 * subtracting from the selected one (Shift and Alt, as in the masks). */
type SelectOp = 'new' | 'add' | 'subtract';

type Drag =
  | { kind: 'target' | 'source'; id: string; startX: number; startY: number; spot: Spot }
  | { kind: 'radius'; id: string; spot: Spot }
  | { kind: 'paint'; points: Point[] }
  | { kind: 'box'; start: Point; end: Point; op: SelectOp }
  | { kind: 'erase'; start: Point; end: Point }
  | { kind: 'objectStroke'; points: Point[]; op: SelectOp };

/** Screen pixels within which a press on a circle's rim resizes it. */
const RIM = 6;

/** Screen radius of the pin marking an object removed by a click. */
const PIN = 8;

/** Outline opacity of a hidden spot or removal: still there to select. */
const HIDDEN_OPACITY = 0.4;

/** Screen pixels a press must travel to draw a box rather than click. */
const BOX_MIN = 5;

/** A removal made by this tool (an AI patch named Remove): a painted area
 * (brush stroke or circle), or an object selected by a click or box. */
type Removal =
  | { patch: AiPatch; kind: 'area'; points: Point[]; radius: number }
  | { patch: AiPatch; kind: 'object'; start: Point; end: Point };

/** The removals among the recipe's AI patches; painted areas where the
 * photo shows them `now` (a stroke painted before a turn stays on its spot). */
function removalsOf(aiPatches: AiPatch[] | undefined, now?: SizedFrame): Removal[] {
  return (aiPatches ?? []).flatMap((patch): Removal[] => {
    if (patch.name !== 'Remove') return [];
    const sub = patch.subMasks[0];
    if (sub?.type === Mask.QuickEraser) {
      const p = sub.parameters as { startX?: number; startY?: number; endX?: number; endY?: number };
      if (p.startX === undefined || p.startY === undefined || p.endX === undefined || p.endY === undefined) return [];
      return [{ patch, kind: 'object', start: { x: p.startX, y: p.startY }, end: { x: p.endX, y: p.endY } }];
    }
    const area = removalArea(patch, now);
    return area ? [{ patch, kind: 'area', ...area }] : [];
  });
}

/** Whether an object removal was made by a click (a point, not a box). */
const isClick = (start: Point, end: Point) => Math.abs(start.x - end.x) < 1e-6 && Math.abs(start.y - end.y) < 1e-6;

/** Where an object removal's pin sits: the click, or the box's centre. */
const pinOf = (start: Point, end: Point) =>
  isClick(start, end) ? start : { x: (start.x + end.x) / 2, y: (start.y + end.y) / 2 };

/** The prompt for the object mask model from a loose stroke over an
 * object: the box around the painted area (the stroke grown by the brush
 * radius), or a click where the stroke barely moved. */
export function strokePrompt(points: Point[], radius: number): { start: Point; end: Point } {
  const travelled = points.reduce(
    (sum, p, i) => (i ? sum + Math.hypot(p.x - points[i - 1].x, p.y - points[i - 1].y) : 0),
    0
  );
  if (travelled < radius * 0.5) return { start: points[0], end: points[0] };
  const xs = points.map((p) => p.x);
  const ys = points.map((p) => p.y);
  return {
    start: { x: Math.max(0, Math.min(...xs) - radius), y: Math.max(0, Math.min(...ys) - radius) },
    end: { x: Math.max(...xs) + radius, y: Math.max(...ys) + radius }
  };
}

/** Colour of a selection being made: new, added (green) or subtracted (red). */
const OP_COLOUR: Record<SelectOp, string> = { new: '#f0c060', add: '#7fd18b', subtract: '#ef7f7f' };

/** Whether a spot is a brush stroke rather than a circle. */
const isStroke = (spot: Spot): spot is Spot & { points: Point[] } => (spot.points?.length ?? 0) >= 2;

/** Distance from (x, y) to the polyline `points`. */
function distanceToPath(x: number, y: number, points: Point[]) {
  let best = Infinity;
  for (let i = 1; i < points.length; i++) {
    const a = points[i - 1];
    const b = points[i];
    const vx = b.x - a.x;
    const vy = b.y - a.y;
    const length2 = vx * vx + vy * vy;
    const t = length2 > 0 ? Math.min(1, Math.max(0, ((x - a.x) * vx + (y - a.y) * vy) / length2)) : 0;
    best = Math.min(best, Math.hypot(x - a.x - t * vx, y - a.y - t * vy));
  }
  return best;
}

/** Whether the segment a–b meets the box lo–hi (Liang–Barsky clipping). */
function segmentMeetsBox(a: Point, b: Point, lo: Point, hi: Point) {
  let t0 = 0;
  let t1 = 1;
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  for (const [p, q] of [
    [-dx, a.x - lo.x],
    [dx, hi.x - a.x],
    [-dy, a.y - lo.y],
    [dy, hi.y - a.y]
  ]) {
    if (p === 0) {
      if (q < 0) return false;
    } else if (p < 0) t0 = Math.max(t0, q / p);
    else t1 = Math.min(t1, q / p);
    if (t0 > t1) return false;
  }
  return true;
}

/** Distance from the path `points` (one point or a polyline) to the box
 * lo–hi: 0 where they meet. */
export function pathToBox(points: Point[], lo: Point, hi: Point) {
  const toBox = (p: Point) => Math.hypot(Math.max(lo.x - p.x, 0, p.x - hi.x), Math.max(lo.y - p.y, 0, p.y - hi.y));
  const segments = points.length > 1 ? points.slice(1).map((b, i) => [points[i], b]) : [[points[0], points[0]]];
  if (segments.some(([a, b]) => segmentMeetsBox(a, b, lo, hi))) return 0;
  const corners = [lo, hi, { x: lo.x, y: hi.y }, { x: hi.x, y: lo.y }];
  return Math.min(
    ...points.map(toBox),
    ...(points.length > 1 ? corners.map((c) => distanceToPath(c.x, c.y, points)) : [])
  );
}

/** Distance from (x, y) to a spot's area edge-in: negative inside. */
function distanceToSpot(x: number, y: number, spot: Spot, dx = 0, dy = 0) {
  if (isStroke(spot)) return distanceToPath(x - dx, y - dy, spot.points) - spot.radius;
  return Math.hypot(x - dx - spot.x, y - dy - spot.y) - spot.radius;
}

/**
 * Spot removal on the photograph (Lightroom's Healing, Capture One's Heal
 * and Clone): a click places a spot with an automatically chosen source,
 * a drag paints a brush stroke (Lightroom's heal strokes) that copies from
 * one automatically chosen offset; the spot or its source can be dragged, a
 * circle's rim resizes it, Delete removes the selected spot and [ ] change
 * its size. As in Lightroom, Alt-click deletes a spot or removal and an
 * Alt-drag deletes every one the box reaches; a right-click selects the
 * one under it for the tool's settings popover. Changes reach the recipe when a drag ends, because the backend
 * heals the full-resolution base image.
 *
 * Remove fills the area with the local inpainting model; with Detect
 * objects (Lightroom's object-aware Remove) a click on an object or a box
 * drawn around it selects it with the object mask model, and the selection,
 * grown a little to take its edge along, is filled. Removals are AI patches,
 * so exports carry the generated-content marking. A large hole on macOS is
 * filled with Moebius, which takes a few seconds (and downloads its model
 * the first time): the overlay shows its progress with Cancel (or Escape).
 */
/** A running removal's progress: its model's download, then the network's runs. */
type FillProgress = { taskId: string; download?: number; phase?: 'preparing'; done?: number; total?: number };

export default function SpotOverlay({ rect, cropX, cropY, scale, zoom }: Props) {
  const { t } = useTranslation();
  const recipeSpots = useEditorStore((s) => s.adjustments.spots) ?? EMPTY_SPOTS;
  // Lightroom's imported spots have no id, and no place, until they are
  // placed in the open photo: till then they are neither shown nor taken.
  // Writes go to the recipe's own list, which keeps them.
  const spots = useMemo(() => recipeSpots.filter((s) => s.id), [recipeSpots]);
  const aiPatches = useEditorStore((s) => s.adjustments.aiPatches);
  const crop = useEditorStore((s) => s.adjustments.crop);
  const frameKey = useEditorStore((s) =>
    JSON.stringify(shapeFrame(s.adjustments, s.selectedImage?.width, s.selectedImage?.height))
  );
  const now = useMemo<SizedFrame | undefined>(() => (frameKey ? JSON.parse(frameKey) : undefined), [frameKey]);
  const activeSpotId = useEditorStore((s) => s.activeSpotId);
  // Another photograph: the sources turned down belong to the old one.
  const photoPath = useEditorStore((s) => s.selectedImage?.path);
  useEffect(() => {
    if (photoPath) resetTurnedDownForPhoto(photoPath);
  }, [photoPath]);
  const settings = useEditorStore((s) => s.spotSettings);
  const visualize = useEditorStore((s) => s.spotVisualize);
  // Find Dust's spots before Apply (StudioFindDust), drawn dashed in amber.
  const dustPreview = useEditorStore((s) => s.dustPreview);
  const [view, setView] = useState<string | null>(null);
  const [draft, setDraft] = useState<Spot | null>(null);
  // The spot under the pointer while no button is down (Lightroom marks it
  // and shows its source, so you see what a click will select).
  const [hoverId, setHoverId] = useState<string | null>(null);
  const [pointer, setPointer] = useState<Point | null>(null);
  // The settings closed: the ring leaves with them and returns with the next move.
  useEffect(
    () =>
      useEditorStore.subscribe((state, previous) => {
        if (previous.toolPopoverOpen && !state.toolPopoverOpen) {
          setHoverId(null);
          setPointer(null);
        }
      }),
    []
  );
  const [stroke, setStroke] = useState<Point[] | null>(null);
  // Spots and removals being placed (a removal's fill takes about a second;
  // the brush keeps painting meanwhile).
  const [pending, setPending] = useState<{ key: string; x: number; y: number; radius: number; points?: Point[] }[]>([]);
  const addPending = (x: number, y: number, radius: number, points?: Point[]) => {
    const key = crypto.randomUUID();
    setPending((all) => [...all, { key, x, y, radius, points }]);
    return () => setPending((all) => all.filter((p) => p.key !== key));
  };
  // An object being drawn around (box) or being selected and removed.
  const [box, setBox] = useState<{ start: Point; end: Point } | null>(null);
  // A box being drawn with Alt: what it reaches is deleted.
  const [eraseBox, setEraseBox] = useState<{ start: Point; end: Point } | null>(null);
  const [pendingObject, setPendingObject] = useState<{ start: Point; end: Point; op: SelectOp } | null>(null);
  // A loose stroke over an object (Detect objects with the brush).
  const [objectStroke, setObjectStroke] = useState<{ points: Point[]; op: SelectOp } | null>(null);
  const detectObjects = settings.mode === 'remove' && Boolean(settings.detectObjects);
  const objectBrush = detectObjects && (settings.objectSelect ?? 'brush') === 'brush';
  const drag = useRef<Drag | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  // The removals being filled (task ids, newest last) and what the backend
  // reported of each; the newest one with a report is shown.
  const filling = useRef<string[]>([]);
  const [reports, setReports] = useState<FillProgress[]>([]);
  const report = (next: FillProgress) => setReports((all) => [...all.filter((r) => r.taskId !== next.taskId), next]);
  const progress =
    filling.current
      .toReversed()
      .map((id) => reports.find((r) => r.taskId === id))
      .find((r) => r !== undefined) ?? null;
  const cancelFill = (taskId: string) => {
    invoke(Invokes.CancelAiTask, { taskId }).catch(() => {});
  };

  const toBox = (x: number, y: number) => [(x - cropX) * scale, (y - cropY) * scale] as const;
  const toImage = (clientX: number, clientY: number) => {
    const b = ref.current!.getBoundingClientRect();
    return [
      ((clientX - b.left) / b.width) * (rect.width / scale) + cropX,
      ((clientY - b.top) / b.height) * (rect.height / scale) + cropY
    ] as const;
  };
  // Projection replies are display state only. Keep the last handles on
  // this photo until the replacement for the new recipe arrives.
  const request = useMemo(() => {
    const native =
      now &&
      spots.length &&
      (needsDrawnWarp('brush', { lines: spots }, now) ||
        (now.warp?.guidedPerspective as { enabled?: boolean })?.enabled ||
        now.warp?.transformAspect ||
        now.warp?.transformVertical ||
        now.warp?.transformHorizontal ||
        now.warp?.transformDistortion ||
        (now.warp?.lensDistortionEnabled && now.warp?.lensDistortionParams));
    const patches = (aiPatches ?? []).filter((p) => p.name === 'Remove');
    return { photoPath, now, spots, patches, native: !!native };
  }, [photoPath, now, spots, aiPatches]);
  const [last, setLast] = useState<{
    request: typeof request;
    spots: Map<string, ShownSpot>;
    failed: Set<string>;
    patches: AiPatch[];
  }>();
  useEffect(() => {
    let active = true;
    const patches = request.patches.map((p) => warpedRemoval(p, now) ?? p);
    if (!request.native && patches.every((p, i) => p === request.patches[i])) return;
    const placed =
      request.native && now
        ? invoke<(ShownSpot | null)[]>(Invokes.WarpDrawnShape, {
            kind: 'spots',
            params: spots,
            warp: { ...now.warp, ...now },
            width: now.width,
            height: now.height
          })
        : spots.map((s) => spotAsShown(s, now));
    Promise.all([placed, Promise.all(patches)])
      .then(([spots, patches]) => {
        if (!active) return;
        setLast((previous) => {
          const placed = new Map<string, ShownSpot>();
          const failed = new Set<string>();
          request.spots.forEach((spot, i) => {
            const projected = spots[i];
            if (!projected) failed.add(spot.id);
            const fallback =
              previous && previous.request.photoPath === request.photoPath ? previous.spots.get(spot.id) : undefined;
            placed.set(spot.id, projected ?? fallback ?? spotAsShown(spot, request.now));
          });
          return { request, spots: placed, failed, patches };
        });
      })
      .catch(console.error);
    return () => {
      active = false;
    };
  }, [request, now, spots]);
  const prior = last?.request.photoPath === photoPath ? last : undefined;
  const removals = removalsOf(
    request.patches.map((p) => {
      const sub = p.subMasks[0];
      return sub && needsDrawnWarp(sub.type, sub.parameters, now)
        ? (prior?.patches.find((v) => v.id === p.id) ?? p)
        : p;
    }),
    now
  );
  // Only a change of frame requires a reply before dragging. In the
  // current frame the engine contributes just the source outline.
  const locked = new Set<string>();
  const shown: ShownSpot[] = spots.map((s) => {
    if (!request.native || !now) return draft?.id === s.id ? draft : spotAsShown(s, now);
    const ready = prior?.request === request;
    const projected = prior?.spots.get(s.id);
    const failed = ready && prior.failed.has(s.id);
    const current =
      !s.frame || (sameFrameGeometry(frameGeometry(s.frame), now) && !needsDrawnWarp('brush', { lines: [s] }, now));
    if (failed || (!current && !ready)) locked.add(s.id);
    if (draft?.id === s.id) return draft;
    if (!current) return projected ?? spotAsShown(s, now);
    return ready && !failed && projected
      ? { ...s, sourcePoints: projected.sourcePoints, sourceRadius: projected.sourceRadius }
      : s;
  });
  // One screen pixel in mask pixels.
  const pixel = 1 / (scale * zoom);

  const commit = (spot: Spot) =>
    updateAdjustments((prev) => ({
      ...prev,
      spots: (prev.spots ?? []).map((s) => (s.id === spot.id ? spot : s))
    }));

  /** Fills `patch` (an AI patch named Remove) with the local inpainting
   * model and adds it to the recipe once filled (in place of the patch
   * `replaces`: a refined selection), so a removal is one undo step and a
   * failed one leaves the recipe as it was (exports with it are marked as
   * containing generated areas). `select` first runs the object mask model
   * and returns the patch with its selection. A refined removal gets a new
   * id: the preview sends a patch's pixels once per id, and undo brings the
   * old one back under its own. */
  const fillAndAdd = async (patch: AiPatch, select?: (patch: AiPatch) => Promise<AiPatch>, replaces?: string) => {
    const { selectedImage, adjustments: current } = useEditorStore.getState();
    // The fill starts from the photo without the removal it replaces.
    const adjustments = replaces
      ? { ...current, aiPatches: (current.aiPatches ?? []).filter((p) => p.id !== replaces) }
      : current;
    if (!selectedImage?.isReady) return;
    const path = selectedImage.path;
    const { registerAiTask, unregisterAiTask } = useProcessStore.getState();
    registerAiTask(patch.id, 'inpaint');
    filling.current = [...filling.current, patch.id];
    try {
      const definition = select ? await select(patch) : patch;
      if (useEditorStore.getState().selectedImage?.path !== path) return;
      const done = await fillRemoval(definition, adjustments, patch.id);
      if (!done) return;
      updateAdjustments((prev) => {
        const patches = prev.aiPatches ?? [];
        return {
          ...prev,
          aiPatches:
            replaces && patches.some((p) => p.id === replaces)
              ? patches.map((p) => (p.id === replaces ? done : p))
              : [...patches, done]
        };
      });
      useEditorStore.getState().setEditor({ activeSpotId: patch.id });
    } catch (error) {
      // Another photo opened while its object selection waited (for memory,
      // G74 OBJW1): the removal is dropped with that photo, not failed.
      if (isPhotoChanged(error)) {
        console.info('Remove dropped: the photo changed');
        return;
      }
      // A cancel is the user's choice, not a failure.
      if (isAiTaskCancelled(error)) console.info('Remove cancelled');
      else console.error('Remove failed:', error);
      toastAiError(error, `Remove failed: ${errorMessage(error)}`);
    } finally {
      unregisterAiTask(patch.id);
      filling.current = filling.current.filter((id) => id !== patch.id);
      setReports((all) => all.filter((r) => r.taskId !== patch.id));
    }
  };

  /** Lightroom's Remove: the circle or stroke is filled by the local
   * inpainting model. */
  const removeArea = async (x: number, y: number, points?: Point[]) => {
    const radius = settings.size;
    const done = addPending(x, y, radius, points);
    try {
      await fillAndAdd(removalPatch(points ?? [{ x, y }], radius));
    } finally {
      done();
    }
  };

  /** Lightroom's object-aware Remove: a click on an object (start = end), a
   * box around it or a loose stroke over it (its box) selects it with the
   * object mask model (the selection grown and feathered so the fill takes
   * its edge along), then the local inpainting model fills it. With `op`
   * add or subtract, the selection is added to or taken from the selected
   * object removal (a component of its own, as in the masks), which is
   * filled again from the original pixels. */
  const removeObject = async (start: Point, end: Point, op: SelectOp = 'new') => {
    const { selectedImage, adjustments, activeSpotId: activeId } = useEditorStore.getState();
    if (!selectedImage?.isReady) return;
    const target = op === 'new' ? undefined : adjustments.aiPatches?.find((p) => p.id === activeId);
    if (op !== 'new' && !target) return;
    const created = createSubMask(Mask.QuickEraser, { width: selectedImage.width, height: selectedImage.height });
    const selection = {
      ...created,
      name: 'Object',
      mode: op === 'subtract' ? SubMaskMode.Subtractive : SubMaskMode.Additive,
      parameters: { ...created.parameters, startX: start.x, startY: start.y, endX: end.x, endY: end.y }
    };
    setPendingObject({ start, end, op });
    try {
      await fillAndAdd(
        target
          ? { ...target, id: crypto.randomUUID(), isLoading: false }
          : {
              id: crypto.randomUUID(),
              name: 'Remove',
              isLoading: false,
              invert: false,
              patchData: null,
              prompt: '',
              visible: true,
              subMasks: []
            },
        async (patch) => {
          const { adjustments } = useEditorStore.getState();
          const mask = await invoke<Record<string, unknown>>(Invokes.GenerateAiSubjectMask, {
            jsAdjustments: getTransformAdjustments(adjustments),
            path: selectedImage.path,
            startPoint: [start.x, start.y],
            endPoint: [end.x, end.y],
            rotation: adjustments.rotation,
            flipHorizontal: adjustments.flipHorizontal,
            flipVertical: adjustments.flipVertical,
            orientationSteps: adjustments.orientationSteps,
            taskId: patch.id
          });
          return {
            ...patch,
            subMasks: [...patch.subMasks, { ...selection, parameters: { ...selection.parameters, ...mask } }]
          };
        },
        target?.id
      );
    } finally {
      setPendingObject(null);
    }
  };

  /** Places a circle at (x, y), or a brush stroke along `points`. */
  const place = async (x: number, y: number, points?: Point[]) => {
    if (settings.mode === 'remove') return removeArea(x, y, points);
    const { selectedImage, adjustments, setEditor } = useEditorStore.getState();
    if (!selectedImage?.isReady) return;
    const radius = settings.size;
    // Heal fills where the spot crosses strong edges, unless turned off (or
    // at opacity 0, where the spot changes nothing either way).
    const fillAcrossEdges = settings.mode === 'heal' && settings.fillAcrossEdges !== false && settings.opacity > 0;
    const done = addPending(x, y, radius, points);
    const path = selectedImage.path;
    try {
      const plan = await invoke<SpotPlan>(Invokes.FindSpotSource, {
        x,
        y,
        radius,
        points: points ?? null,
        jsAdjustments: adjustments,
        fillAcrossEdges
      });
      if (useEditorStore.getState().selectedImage?.path !== path) return;
      if (plan.fill)
        return await fillAndAdd(
          removalPatch(points ?? [{ x, y }], radius, { opacity: settings.opacity, feather: settings.feather }, now)
        );
      if (!plan.source) throw new Error('No source area fits around this spot');
      const [sourceX, sourceY] = plan.source;
      const spot: Spot = {
        id: crypto.randomUUID(),
        frame: now,
        mode: settings.mode === 'clone' ? 'clone' : 'heal',
        x,
        y,
        radius,
        sourceX,
        sourceY,
        feather: settings.feather,
        opacity: settings.opacity,
        visible: true,
        ...(points && { points })
      };
      updateAdjustments((prev) => ({ ...prev, spots: [...(prev.spots ?? []), spot] }));
      setEditor({ activeSpotId: spot.id });
    } catch (error) {
      console.error('Spot removal: no source found', error);
    } finally {
      done();
    }
  };

  // The selected spot first, then the others from the top.
  const ordered = [...shown].sort((a, b) => Number(b.id === activeSpotId) - Number(a.id === activeSpotId));

  /** The spot or removal under (x, y): a spot's area or rim, a painted
   * removal's area or an object removal's pin. */
  const itemAt = (x: number, y: number): string | undefined =>
    ordered.find((spot) => distanceToSpot(x, y, spot) <= (isStroke(spot) ? 0 : RIM * pixel))?.id ??
    removals.find((removal) => {
      if (removal.kind === 'object') {
        const pin = pinOf(removal.start, removal.end);
        return Math.hypot(x - pin.x, y - pin.y) <= (PIN + 2) * pixel;
      }
      return removal.points.length > 1
        ? distanceToPath(x, y, removal.points) < removal.radius
        : Math.hypot(x - removal.points[0].x, y - removal.points[0].y) < removal.radius;
    })?.patch.id;

  /** Deletes spots and removals (one undo step) and their selection. */
  const deleteItems = (ids: Set<string>) => {
    if (ids.size === 0) return;
    updateAdjustments((prev) => withoutSpotItems(prev, ids));
    const { activeSpotId: selected, setEditor } = useEditorStore.getState();
    if (selected && ids.has(selected)) setEditor({ activeSpotId: null });
  };

  /** The spots and removals an Alt-drag box from `a` to `b` reaches: a
   * circle or stroke (or painted removal) whose area it touches, an object
   * removal whose pin it holds. */
  const itemsIn = (a: Point, b: Point) => {
    const lo = { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y) };
    const hi = { x: Math.max(a.x, b.x), y: Math.max(a.y, b.y) };
    const touches = (points: Point[], radius: number) => pathToBox(points, lo, hi) < radius;
    return new Set([
      ...shown.filter((spot) => touches(isStroke(spot) ? spot.points : [spot], spot.radius)).map((spot) => spot.id),
      ...removals
        .filter((removal) =>
          removal.kind === 'object'
            ? pathToBox([pinOf(removal.start, removal.end)], lo, hi) === 0
            : touches(removal.points, removal.radius)
        )
        .map((removal) => removal.patch.id)
    ]);
  };

  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    const [x, y] = toImage(e.clientX, e.clientY);
    const { setEditor } = useEditorStore.getState();
    // A right-click selects what is under it; the press goes on to the
    // viewer, whose context menu is the tool's settings popover.
    if (isContextClick(e, useSettingsStore.getState().osPlatform)) {
      const id = itemAt(x, y);
      if (id) setEditor({ activeSpotId: id });
      return;
    }
    if (e.button !== 0) return;
    e.stopPropagation();
    // Shift or Alt with an object removal selected: the press refines its
    // selection (anywhere, also on pins).
    const refining =
      detectObjects &&
      (e.shiftKey || e.altKey) &&
      removals.some((r) => r.kind === 'object' && r.patch.id === activeSpotId);
    const capture = () => {
      try {
        e.currentTarget.setPointerCapture(e.pointerId);
      } catch {
        // Synthetic input without a tracked pointer: no capture.
      }
    };
    // Alt (unless it refines an object removal): a click deletes the spot
    // or removal under it, a drag (also one starting on a spot) deletes
    // what its box reaches; which of the two is decided on release.
    if (e.altKey && !refining) {
      capture();
      drag.current = { kind: 'erase', start: { x, y }, end: { x, y } };
      setEraseBox({ start: { x, y }, end: { x, y } });
      return;
    }
    for (const spot of ordered) {
      const toTarget = distanceToSpot(x, y, spot);
      const toSource = distanceToSpot(x, y, sourceOf(spot));
      const hit = (kind: 'target' | 'source' | 'radius') => {
        if (locked.has(spot.id)) return;
        const { sourcePoints: _path, sourceRadius: _radius, ...saved } = spot;
        const current = { ...saved, frame: now };
        capture();
        drag.current =
          kind === 'radius'
            ? { kind, id: spot.id, spot: current }
            : { kind, id: spot.id, startX: x, startY: y, spot: current };
        setEditor({ activeSpotId: spot.id });
        setDraft(current);
      };
      if (!isStroke(spot) && Math.abs(toTarget) <= RIM * pixel) return hit('radius');
      if (toTarget < 0) return hit('target');
      if (spot.id === activeSpotId && toSource < 0) return hit('source');
    }
    // A removal is selected (Delete removes it); it is not moved, since its
    // fill was made for that place. An object removal is hit at its pin.
    for (const removal of refining ? [] : removals) {
      if (removal.kind === 'object') {
        const pin = pinOf(removal.start, removal.end);
        if (Math.hypot(x - pin.x, y - pin.y) <= (PIN + 2) * pixel) {
          setEditor({ activeSpotId: removal.patch.id });
          return;
        }
        continue;
      }
      const distance =
        removal.points.length > 1
          ? distanceToPath(x, y, removal.points)
          : Math.hypot(x - removal.points[0].x, y - removal.points[0].y);
      if (distance < removal.radius) {
        setEditor({ activeSpotId: removal.patch.id });
        return;
      }
    }
    capture();
    // Detect objects: a click selects the object under it; a drag paints a
    // loose stroke over it or draws a box around it. Shift adds to the
    // selected object removal, Alt subtracts from it.
    if (detectObjects) {
      const op: SelectOp = refining ? (e.altKey ? 'subtract' : 'add') : 'new';
      if (objectBrush) {
        drag.current = { kind: 'objectStroke', points: [{ x, y }], op };
        setObjectStroke({ points: [{ x, y }], op });
      } else {
        drag.current = { kind: 'box', start: { x, y }, end: { x, y }, op };
        setBox({ start: { x, y }, end: { x, y } });
      }
      return;
    }
    // Empty photo: a click places a circle, a drag paints a stroke.
    drag.current = { kind: 'paint', points: [{ x, y }] };
    setStroke([{ x, y }]);
  };

  const onPointerMove = (e: PointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    const [x, y] = toImage(e.clientX, e.clientY);
    setPointer({ x, y });
    if (!d) {
      const id = itemAt(x, y) ?? null;
      if (id !== hoverId) setHoverId(id);
      return;
    }
    if (d.kind === 'box') {
      d.end = { x, y };
      setBox({ start: d.start, end: d.end });
    } else if (d.kind === 'erase') {
      d.end = { x, y };
      setEraseBox({ start: d.start, end: d.end });
    } else if (d.kind === 'objectStroke') {
      const last = d.points[d.points.length - 1];
      if (Math.hypot(x - last.x, y - last.y) >= Math.max(settings.size * 0.2, pixel)) {
        d.points = [...d.points, { x, y }];
        setObjectStroke({ points: d.points, op: d.op });
      }
    } else if (d.kind === 'paint') {
      const last = d.points[d.points.length - 1];
      // A point every fifth of the brush radius (and at least a screen pixel).
      if (Math.hypot(x - last.x, y - last.y) >= Math.max(settings.size * 0.2, pixel)) {
        d.points = [...d.points, { x, y }];
        setStroke(d.points);
      }
    } else if (d.kind === 'radius') {
      setDraft({ ...d.spot, radius: Math.max(2, Math.hypot(x - d.spot.x, y - d.spot.y)) });
    } else if (d.kind === 'target') {
      const dx = x - d.startX;
      const dy = y - d.startY;
      setDraft({
        ...d.spot,
        x: d.spot.x + dx,
        y: d.spot.y + dy,
        sourceX: d.spot.sourceX + (isStroke(d.spot) ? dx : 0),
        sourceY: d.spot.sourceY + (isStroke(d.spot) ? dy : 0),
        ...(d.spot.points && { points: d.spot.points.map((p) => ({ x: p.x + dx, y: p.y + dy })) })
      });
    } else {
      setDraft({
        ...d.spot,
        sourceX: d.spot.sourceX + x - d.startX,
        sourceY: d.spot.sourceY + y - d.startY
      });
    }
  };

  const onPointerUp = (e: PointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    drag.current = null;
    try {
      if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      // See setPointerCapture.
    }
    if (d?.kind === 'erase') {
      setEraseBox(null);
      // A cancelled press (the system took the pointer) deletes nothing.
      if (e.type === 'pointercancel') return;
      // Travelled less than a few screen pixels: a click on one.
      if (Math.hypot(d.end.x - d.start.x, d.end.y - d.start.y) < BOX_MIN * pixel) {
        const id = itemAt(d.start.x, d.start.y);
        if (id) deleteItems(new Set([id]));
      } else deleteItems(itemsIn(d.start, d.end));
      return;
    }
    if (d?.kind === 'box') {
      setBox(null);
      const { start, end } = d;
      // Travelled less than a few screen pixels: a click on the object.
      if (Math.hypot(end.x - start.x, end.y - start.y) < BOX_MIN * pixel) void removeObject(start, start, d.op);
      else
        void removeObject(
          { x: Math.min(start.x, end.x), y: Math.min(start.y, end.y) },
          { x: Math.max(start.x, end.x), y: Math.max(start.y, end.y) },
          d.op
        );
      return;
    }
    if (d?.kind === 'objectStroke') {
      setObjectStroke(null);
      const prompt = strokePrompt(d.points, settings.size);
      void removeObject(prompt.start, prompt.end, d.op);
      return;
    }
    if (d?.kind === 'paint') {
      setStroke(null);
      const first = d.points[0];
      const travelled = d.points.reduce(
        (sum, p, i) => (i ? sum + Math.hypot(p.x - d.points[i - 1].x, p.y - d.points[i - 1].y) : 0),
        0
      );
      // Shorter than half the brush radius: a click.
      if (travelled < settings.size * 0.5) void place(first.x, first.y);
      else void place(first.x, first.y, d.points);
      return;
    }
    if (d && draft && !locked.has(draft.id) && JSON.stringify(draft) !== JSON.stringify(d.spot)) {
      resetTurnedDown(draft.id);
      commit(draft);
    }
    setDraft(null);
  };

  // Visualize Spots: the backend's band-pass view of the displayed photo
  // (with its spots and patches), refreshed when the spots, the AI patches
  // (a removal or a heal spot's fill added, hidden or deleted) or the
  // sensitivity change. Patches by id and visibility: their pixels are large
  // and a changed fill gets a new id.
  const spotsKey = JSON.stringify([
    photoPath,
    now,
    crop,
    // The unplaced ones too: the backend's view renders them.
    recipeSpots,
    (aiPatches ?? []).map((p) => [p.id, p.visible !== false])
  ]);
  useEffect(() => {
    if (!visualize?.on) {
      setView(null);
      return;
    }
    let url: string | null = null;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      const { adjustments } = useEditorStore.getState();
      invoke<ArrayBuffer>(Invokes.VisualizeSpots, {
        sensitivity: visualize.sensitivity,
        maxEdge: 2400,
        jsAdjustments: adjustments
      })
        .then((bytes) => {
          if (cancelled) return;
          url = URL.createObjectURL(new Blob([bytes], { type: 'image/jpeg' }));
          setView(url);
        })
        .catch((error) => console.error('Visualize spots failed:', error));
    }, 120);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
      if (url) URL.revokeObjectURL(url);
    };
  }, [visualize?.on, visualize?.sensitivity, spotsKey]);

  // Progress of the running removal: the model's download (any file of it
  // while the removal waits) and the network's runs.
  useEffect(() => {
    const unlisten = [
      listen<{ taskId: string | null; done: number; total: number; phase?: 'preparing' }>(
        'ai-fill-progress',
        ({ payload }) => {
          if (payload.taskId && filling.current.includes(payload.taskId))
            report({ taskId: payload.taskId, done: payload.done, total: payload.total, phase: payload.phase });
        }
      ),
      listen<{ received: number; total: number; batchReceived?: number; batchTotal?: number }>(
        'ai-model-download-progress',
        ({ payload }) => {
          // A download serves the newest removal waiting for it; a model of
          // several files reports its progress over all of them.
          const id = filling.current.at(-1);
          const received = payload.batchReceived ?? payload.received;
          const total = payload.batchTotal ?? payload.total;
          if (id && total > 0) {
            const percent = Math.min(100, Math.floor((received / total) * 100));
            setReports((all) => {
              const previous = all.find((r) => r.taskId === id);
              // A second removal may be waiting for the same initialization.
              // Keep its preparation phase through downloads too.
              const download = percent >= 100 && previous?.phase === 'preparing' ? undefined : percent;
              return [...all.filter((r) => r.taskId !== id), { ...previous, taskId: id, download }];
            });
          }
        }
      ),
      // Moebius could not be used for a large hole: MI-GAN filled it, and
      // the user is told why the fill is weaker.
      // The GPU took too long per network run: large holes use the fast
      // method for the rest of the session (inpainting::MOEBIUS_TOO_SLOW).
      listen<{ taskId: string | null; reason: 'download' | 'unavailable' | 'tooSlow' }>(
        'ai-fill-notice',
        ({ payload }) => {
          if (payload.reason === 'tooSlow') {
            notify.info(t('spotRemoval.largeHoleTooSlow'));
            return;
          }
          if (!payload.taskId || !filling.current.includes(payload.taskId)) return;
          notify.warn(
            t(payload.reason === 'download' ? 'spotRemoval.fallbackDownload' : 'spotRemoval.fallbackUnavailable'),
            { toastId: `ai-fill-notice-${payload.reason}` }
          );
        }
      )
    ].map((p) => p.catch(() => null));
    return () => unlisten.forEach((p) => p.then((stop) => stop?.()));
  }, [t]);

  // Delete removes the selected spot; / finds it another source; [ and ]
  // resize it (or the next one); Escape cancels the removals being filled,
  // else deselects.
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      if (target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable)) return;
      // Behind Preferences (also while a shortcut is being recorded), a
      // dialog or a modal the photo keys do nothing, as everywhere else.
      if (uiHoldsShortcuts(useUIStore.getState())) return;
      const { activeSpotId: id, spotSettings, setEditor, adjustments } = useEditorStore.getState();
      if ((e.key === 'Delete' || e.key === 'Backspace') && id) {
        e.preventDefault();
        e.stopImmediatePropagation();
        updateAdjustments((prev) => ({
          ...prev,
          spots: (prev.spots ?? []).filter((s) => s.id !== id),
          aiPatches: (prev.aiPatches ?? []).filter((p) => p.id !== id)
        }));
        resetTurnedDown(id);
        setEditor({ activeSpotId: null });
      } else if (id && isNewSourceKey(e)) {
        // Lightroom's Refresh (`/` by default, a key of its own in
        // Preferences): another automatic source for the selected spot,
        // matched like every tool keybind (on the key it produces).
        e.preventDefault();
        e.stopImmediatePropagation();
        void findAnotherSource(id);
      } else if (bracketStep(e)) {
        e.preventDefault();
        e.stopImmediatePropagation();
        const larger = bracketStep(e)! > 0;
        const factor = larger ? 1.15 : 1 / 1.15;
        const spot = adjustments.spots?.find((s) => s.id === id);
        if (spot) commit({ ...spot, radius: Math.max(2, spot.radius * factor) });
        else setEditor({ spotSettings: { ...spotSettings, size: resizedBrush(spotSettings.size, larger) } });
      } else if (e.key === 'Escape' && filling.current.length) {
        e.preventDefault();
        e.stopImmediatePropagation();
        filling.current.forEach(cancelFill);
      } else if (e.key === 'Escape' && id) {
        e.preventDefault();
        e.stopImmediatePropagation();
        setEditor({ activeSpotId: null });
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, []);

  // Size is a radius in mask pixels; the viewer applies zoom outside this box.
  const hoveredItem = pointer && !drag.current ? itemAt(pointer.x, pointer.y) : undefined;
  const hoveredSpot = shown.find((spot) => spot.id === hoveredItem);
  const rim =
    pointer &&
    hoveredSpot &&
    !isStroke(hoveredSpot) &&
    Math.abs(distanceToSpot(pointer.x, pointer.y, hoveredSpot)) <= RIM * pixel;
  const dragKind = drag.current?.kind;
  const editingSpot = dragKind === 'target' || dragKind === 'source' || dragKind === 'radius';
  const showBrush =
    pointer &&
    !hoveredItem &&
    (!dragKind || dragKind === 'paint' || dragKind === 'objectStroke') &&
    (!detectObjects || objectBrush) &&
    settings.size * scale * zoom >= 2;
  const cursor = editingSpot
    ? dragKind === 'radius'
      ? 'nwse-resize'
      : 'move'
    : hoveredItem
      ? rim
        ? 'nwse-resize'
        : 'move'
      : showBrush
        ? 'none'
        : 'crosshair';

  const line = 1.5 * pixel * scale;
  const circle = (key: string, x: number, y: number, r: number, cls: string, dashed = false, bold = false) => {
    const [bx, by] = toBox(x, y);
    // A hovered ring is drawn heavier, so the state reads without colour.
    const width = bold ? line * 2 : line;
    return (
      <g key={key} className={cls}>
        <circle cx={bx} cy={by} r={r * scale} fill="none" stroke="rgba(0,0,0,0.6)" strokeWidth={width * 2.4} />
        <circle
          cx={bx}
          cy={by}
          r={r * scale}
          fill="none"
          stroke="currentColor"
          strokeWidth={width}
          strokeDasharray={dashed ? `${4 * line} ${3 * line}` : undefined}
        />
      </g>
    );
  };

  // A box drawn around an object, in mask pixels.
  const rectangle = (key: string, a: Point, b: Point, dashed: boolean) => {
    const [ax, ay] = toBox(Math.min(a.x, b.x), Math.min(a.y, b.y));
    const [bx, by] = toBox(Math.max(a.x, b.x), Math.max(a.y, b.y));
    return (
      <g key={key} className="spot-object-box" fill="none">
        <rect x={ax} y={ay} width={bx - ax} height={by - ay} stroke="rgba(0,0,0,0.6)" strokeWidth={line * 2.4} />
        <rect
          x={ax}
          y={ay}
          width={bx - ax}
          height={by - ay}
          stroke="currentColor"
          strokeWidth={line}
          strokeDasharray={dashed ? `${4 * line} ${3 * line}` : undefined}
        />
      </g>
    );
  };

  // The pin of an object removal (Lightroom marks removals with pins).
  const pin = (key: string, at: Point, active: boolean) => {
    const [px, py] = toBox(at.x, at.y);
    const r = PIN * pixel * scale;
    return (
      <g key={key} className="spot-object-pin">
        <circle cx={px} cy={py} r={r} fill="rgba(0,0,0,0.45)" stroke="rgba(0,0,0,0.6)" strokeWidth={line * 2.4} />
        <circle cx={px} cy={py} r={r} fill="none" stroke="currentColor" strokeWidth={line} />
        <circle cx={px} cy={py} r={r * (active ? 0.45 : 0.3)} fill="currentColor" />
      </g>
    );
  };

  // A brush stroke: its area as a translucent band with an outline.
  const strokeArea = (key: string, points: Point[], r: number, cls: string, dx = 0, dy = 0, dashed = false) => {
    const d = points
      .map((p, i) => {
        const [bx, by] = toBox(p.x + dx, p.y + dy);
        return `${i ? 'L' : 'M'}${bx} ${by}`;
      })
      .join(' ');
    const width = 2 * r * scale;
    return (
      <g key={key} className={cls} strokeLinecap="round" strokeLinejoin="round" fill="none">
        <path d={d} stroke="rgba(0,0,0,0.6)" strokeWidth={width + line * 2.4} strokeOpacity={dashed ? 0.25 : 0.5} />
        <path d={d} stroke="currentColor" strokeWidth={width} strokeOpacity={dashed ? 0.12 : 0.28} />
        <path
          d={d}
          stroke="currentColor"
          strokeWidth={line}
          strokeDasharray={dashed ? `${4 * line} ${3 * line}` : undefined}
        />
      </g>
    );
  };

  return (
    <div
      ref={ref}
      aria-label={
        detectObjects
          ? objectBrush
            ? 'Remove objects: click an object or brush over it'
            : 'Remove objects: click an object or drag a box around it'
          : 'Spot removal: click a spot or drag a stroke to heal it'
      }
      data-testid="spot-overlay"
      style={{
        position: 'absolute',
        left: rect.left,
        top: rect.top,
        width: rect.width,
        height: rect.height,
        zIndex: 6,
        cursor,
        touchAction: 'none'
      }}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      onPointerLeave={() => {
        // Onto the settings opened by a right-click: the ring (or the spot
        // right-clicked) stays as it was and shows size and feather changes.
        if (useEditorStore.getState().toolPopoverOpen) return;
        setHoverId(null);
        setPointer(null);
      }}
      onPointerEnter={onPointerMove}
    >
      {view && (
        <img
          src={view}
          alt=""
          aria-hidden
          draggable={false}
          style={{ position: 'absolute', inset: 0, width: '100%', height: '100%', pointerEvents: 'none' }}
        />
      )}
      <svg
        width={rect.width}
        height={rect.height}
        style={{ position: 'absolute', inset: 0, overflow: 'visible', pointerEvents: 'none' }}
      >
        {showBrush && pointer && (
          <g data-testid="spot-brush-cursor" transform={`translate(${toBox(pointer.x, pointer.y).join(' ')})`}>
            {brushCursorOutlines(
              settings.size * scale,
              settings.mode === 'remove' ? undefined : settings.size * scale * (1 - settings.feather / 100)
            ).map(({ radius, stroke, strokeWidth }, i) => (
              <circle key={i} r={radius} fill="none" stroke={stroke} strokeWidth={strokeWidth / zoom} />
            ))}
            <circle r={1.5 / zoom} fill="white" stroke="rgba(0, 0, 0, 0.45)" strokeWidth={1 / zoom} />
          </g>
        )}
        {shown.map((spot) => {
          const active = spot.id === activeSpotId;
          // Hovered: drawn with its source like the selected one, in white.
          const hovered = !active && spot.id === hoverId && !drag.current;
          const withSource = active || hovered;
          const style = { color: active ? 'var(--studio-accent, #9cc2e0)' : '#fff' };
          const opacity = spot.visible === false ? HIDDEN_OPACITY : undefined;
          const marks = { 'data-spot': spot.id, 'data-hovered': hovered ? 'true' : undefined };
          const source = sourceOf(spot);
          if (isStroke(spot)) {
            return (
              <g key={spot.id} style={style} opacity={opacity} {...marks}>
                {strokeArea(`${spot.id}-t`, spot.points, spot.radius, 'spot-target')}
                {withSource && strokeArea(`${spot.id}-s`, source.points!, source.radius, 'spot-source', 0, 0, true)}
              </g>
            );
          }
          const [tx, ty] = toBox(spot.x, spot.y);
          const [sx, sy] = toBox(spot.sourceX, spot.sourceY);
          const length = Math.hypot(sx - tx, sy - ty);
          const r = spot.radius * scale;
          // The connecting line runs between the two rims.
          const ux = length > 0 ? (sx - tx) / length : 0;
          const uy = length > 0 ? (sy - ty) / length : 0;
          return (
            <g key={spot.id} style={style} opacity={opacity} {...marks}>
              {withSource && length > r + source.radius * scale && (
                <line
                  x1={tx + ux * r}
                  y1={ty + uy * r}
                  x2={sx - ux * source.radius * scale}
                  y2={sy - uy * source.radius * scale}
                  stroke="currentColor"
                  strokeWidth={line}
                />
              )}
              {circle(`${spot.id}-t`, spot.x, spot.y, spot.radius, 'spot-target', false, hovered)}
              {withSource && circle(`${spot.id}-s`, spot.sourceX, spot.sourceY, source.radius, 'spot-source', true)}
            </g>
          );
        })}
        {removals.map((removal) => {
          const { patch } = removal;
          const active = patch.id === activeSpotId;
          const color = patch.isLoading ? '#f0c060' : active ? 'var(--studio-accent, #9cc2e0)' : '#fff';
          const opacity = patch.visible === false ? HIDDEN_OPACITY : undefined;
          if (removal.kind === 'object') {
            const { start, end } = removal;
            return (
              <g key={patch.id} style={{ color }} opacity={opacity} data-testid="remove-object">
                {active && !isClick(start, end) && rectangle(`${patch.id}-b`, start, end, true)}
                {pin(`${patch.id}-p`, pinOf(start, end), active)}
              </g>
            );
          }
          const { points, radius } = removal;
          return (
            <g key={patch.id} style={{ color }} opacity={opacity} data-testid="remove-area">
              {points.length > 1
                ? strokeArea(`${patch.id}-r`, points, radius, 'spot-remove', 0, 0, true)
                : circle(`${patch.id}-r`, points[0].x, points[0].y, radius, 'spot-remove', true)}
            </g>
          );
        })}
        {dustPreview?.spots.map((d, i) => (
          <g key={`dust-${i}`} style={{ color: '#f0c060' }} data-testid="dust-preview">
            {circle(`dust-${i}`, d.x, d.y, d.radius, 'spot-dust', true)}
          </g>
        ))}
        {box && <g style={{ color: '#fff' }}>{rectangle('drawing-box', box.start, box.end, false)}</g>}
        {eraseBox && (
          <g style={{ color: OP_COLOUR.subtract }} data-testid="spot-erase-box">
            {rectangle('erase-box', eraseBox.start, eraseBox.end, true)}
          </g>
        )}
        {objectStroke && objectStroke.points.length > 1 && (
          <g style={{ color: OP_COLOUR[objectStroke.op] }} data-testid="remove-object-stroke">
            {strokeArea('object-stroke', objectStroke.points, settings.size, 'spot-painting')}
          </g>
        )}
        {pendingObject && (
          <g style={{ color: OP_COLOUR[pendingObject.op] }} data-testid="remove-object-pending">
            {isClick(pendingObject.start, pendingObject.end)
              ? pin('pending-object', pendingObject.start, false)
              : rectangle('pending-object', pendingObject.start, pendingObject.end, true)}
          </g>
        )}
        {stroke && stroke.length > 1 && (
          <g style={{ color: '#fff' }}>{strokeArea('painting', stroke, settings.size, 'spot-painting')}</g>
        )}
        {pending.map((p) => (
          <g key={p.key} style={{ color: '#fff' }}>
            {p.points
              ? strokeArea(`pending-${p.key}`, p.points, p.radius, 'spot-pending', 0, 0, true)
              : circle(`pending-${p.key}`, p.x, p.y, p.radius, 'spot-pending', true)}
          </g>
        ))}
      </svg>
      {progress && (
        <div
          data-testid="remove-progress"
          role="status"
          onPointerDown={(e) => e.stopPropagation()}
          style={{
            position: 'absolute',
            left: '50%',
            bottom: 16,
            transform: 'translateX(-50%)',
            display: 'flex',
            alignItems: 'center',
            gap: 10,
            padding: '6px 8px 6px 12px',
            borderRadius: 6,
            background: 'rgba(20, 20, 20, 0.85)',
            color: '#eee',
            fontSize: 12,
            cursor: 'default',
            maxWidth: 'calc(100% - 32px)',
            whiteSpace: 'normal'
          }}
        >
          <span>
            {progress.download !== undefined
              ? t('spotRemoval.downloadingModel', { percent: progress.download })
              : progress.phase === 'preparing'
                ? t('spotRemoval.preparingGpu')
                : t('spotRemoval.filling', { done: progress.done ?? 0, total: progress.total ?? 0 })}
          </span>
          <button
            type="button"
            onClick={() => cancelFill(progress.taskId)}
            style={{
              flexShrink: 0,
              padding: '2px 8px',
              borderRadius: 4,
              border: '1px solid rgba(255,255,255,0.3)',
              background: 'transparent',
              color: 'inherit',
              cursor: 'pointer'
            }}
          >
            {t('spotRemoval.cancel')}
          </button>
        </div>
      )}
    </div>
  );
}
