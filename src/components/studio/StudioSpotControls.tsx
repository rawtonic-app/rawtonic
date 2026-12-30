import { GEOMETRY_KEYS } from '../../utils/geometryKeys';
import { EyeToggle } from './EyeToggle';
import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useShallow } from 'zustand/react/shallow';
import { invoke } from '@tauri-apps/api/core';
import { ArrowLeftRight, Loader2, Trash2, Wand2 } from 'lucide-react';
import AdjustmentControl from './AdjustmentControl';
import { useEditorStore } from '../../store/useEditorStore';
import { useLibraryStore } from '../../store/useLibraryStore';
import { useProcessStore } from '../../store/useProcessStore';
import { syncDustToPaths, updateAdjustments } from '../../hooks/useEditorActions';
import { Invokes } from '../ui/AppProperties';
import { useSettingsStore } from '../../store/useSettingsStore';
import { shortcutHint } from '../../utils/keyboardUtils';
import type { Spot } from '../../utils/adjustments';
import {
  spotItems,
  withAllSpotItemsVisible,
  withoutAllSpotItems,
  withoutSpotItems,
  withSpotItemsVisible,
  type SpotItemKind
} from '../../utils/spotItems';
import { flipSpotItem } from '../../utils/spotFill';
import { findAnotherSource, resetTurnedDown } from '../../utils/spotSource';
import StudioRedEyeControls from './StudioRedEyeControls';
import { useStudioTools } from './useStudioTools';

type Settings = ReturnType<typeof useEditorStore.getState>['spotSettings'];

/** The settings new spots get at first (the panels' reset). */
export const resetSpotSettings = () =>
  useEditorStore.getState().setEditor({
    spotSettings: { mode: 'heal', size: 60, feather: 0, opacity: 100 }
  });

/** The spot tool in the Retouch tab, as Lightroom's Remove panel: the
 * settings stay visible (the right-click on the photo is a shortcut), a
 * button with the tool's key starts or ends the tool, and the list below
 * shows, hides and deletes what the tool made. */
export function StudioSpotPanel() {
  const { t } = useTranslation();
  const { activeTool, selectTool, ready } = useStudioTools();
  const keybinds = useSettingsStore((s) => s.appSettings?.keybinds);
  const osPlatform = useSettingsStore((s) => s.osPlatform);
  const key = shortcutHint('tool_spot', keybinds, osPlatform);
  const active = activeTool === 'spot';
  const label = t(active ? 'studio.spot.done' : 'studio.spot.start');
  return (
    <>
      <button
        type="button"
        className="studio-text-button"
        disabled={!ready}
        aria-pressed={active}
        onClick={() => selectTool('spot')}
      >
        {key ? t('studio.spot.withShortcut', { text: label, key }) : label}
      </button>
      <StudioSpotControls />
      <StudioFindDust />
      <StudioSpotList />
    </>
  );
}

type FoundDust = { spots: Array<Record<string, unknown>>; facesChecked: boolean };

/** File name of a path, for naming skipped photos. */
const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path;

/** Find Dust (Lightroom's Dust > Apply, our own detector:
 * crates/engine/src/dust.rs): previews the sensor dust found on flat areas
 * at the spot sensitivity (the slider changes it live), and Apply makes them
 * ordinary heal spots, listed and editable like placed ones, in one undo
 * step; running again never adds a spot twice. "Sync dust" gives the other
 * selected photos of the same camera the same spots at the same sensor
 * place (sync_dust_spots). */
export function StudioFindDust() {
  const { t } = useTranslation();
  const { startSpotTool } = useStudioTools();
  const mode = useEditorStore((s) => s.spotSettings.mode);
  const preview = useEditorStore((s) => s.dustPreview);
  const visualize = useEditorStore((s) => s.spotVisualize);
  const path = useEditorStore((s) => s.selectedImage?.path);
  const ready = useEditorStore((s) => Boolean(s.selectedImage?.isReady));
  // What the found spots depend on: the spots, the geometry and the crop.
  const placeKey = useEditorStore((s) => {
    const a = s.adjustments;
    return JSON.stringify([
      a.spots,
      a.aiPatches?.length,
      a.crop,
      ...GEOMETRY_KEYS.map((key) => a[key as keyof typeof a]),
      a.rotation,
      a.orientationSteps,
      a.flipHorizontal,
      a.flipVertical
    ]);
  });
  const dustSpots = useEditorStore((s) => (s.adjustments.spots ?? []).filter((spot) => spot.dust).length);
  const multiSelected = useLibraryStore((s) => s.multiSelectedPaths);
  const others = multiSelected.filter((p) => p !== path);
  const [message, setMessage] = useState<string | null>(null);
  const [syncing, setSyncing] = useState(false);
  const on = preview !== null;
  const setEditor = useEditorStore((s) => s.setEditor);

  // Remove and Red eye make no heal spots, and the preview is drawn by the
  // spot tool: switching to them or ending the tool ends it.
  const toolOn = useEditorStore((s) => s.isSpotToolActive);
  useEffect(() => {
    if (mode === 'remove' || mode === 'redEye' || !toolOn) setEditor({ dustPreview: null });
  }, [mode, toolOn, setEditor]);

  // Another photo: the preview and the last message belong to the old one.
  useEffect(() => {
    setMessage(null);
    return () => setEditor({ dustPreview: null });
  }, [path, setEditor]);

  // The preview, refreshed when the sensitivity, the spots or the geometry
  // change (the backend caches the analysis: a new sensitivity only filters).
  useEffect(() => {
    if (!on || !ready) return;
    let live = true;
    const timer = window.setTimeout(() => {
      const { adjustments } = useEditorStore.getState();
      invoke<FoundDust>(Invokes.FindDust, {
        sensitivity: visualize.sensitivity,
        apply: false,
        jsAdjustments: adjustments
      })
        .then((found) => {
          if (!live || useEditorStore.getState().dustPreview === null) return;
          setEditor({
            dustPreview: {
              spots: found.spots as Array<{ x: number; y: number; radius: number }>,
              facesChecked: found.facesChecked,
              busy: false
            }
          });
        })
        .catch((error) => {
          console.error('Find dust failed:', error);
          if (live) setEditor({ dustPreview: null });
        });
    }, 120);
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [on, ready, visualize.sensitivity, placeKey, path, setEditor]);

  if (mode === 'remove' || mode === 'redEye') return null;

  const start = () => {
    startSpotTool();
    setMessage(null);
    setEditor({ dustPreview: { spots: [], facesChecked: true, busy: true } });
  };
  const cancel = () => setEditor({ dustPreview: null });
  const apply = async () => {
    const { adjustments, spotSettings } = useEditorStore.getState();
    const at = path;
    try {
      const found = await invoke<FoundDust>(Invokes.FindDust, {
        sensitivity: visualize.sensitivity,
        apply: true,
        jsAdjustments: adjustments
      });
      if (useEditorStore.getState().selectedImage?.path !== at) return;
      const spots = found.spots.map((spot) => ({
        id: crypto.randomUUID(),
        mode: 'heal' as const,
        feather: spotSettings.feather,
        opacity: 100,
        ...(spot as {
          x: number;
          y: number;
          radius: number;
          sourceX: number;
          sourceY: number;
          dust: { x: number; y: number };
        }),
        visible: true
      }));
      // One undo step for the whole run.
      if (spots.length > 0) updateAdjustments((prev) => ({ ...prev, spots: [...(prev.spots ?? []), ...spots] }));
      setEditor({ dustPreview: null });
      setMessage(t('spotRemoval.dust.applied', { number: spots.length }));
    } catch (error) {
      console.error('Find dust failed:', error);
      setMessage(t('spotRemoval.dust.failed'));
    }
  };
  const sync = async () => {
    if (!path) return;
    setSyncing(true);
    try {
      const { failed, skipped } = await syncDustToPaths(path, others, useEditorStore.getState().adjustments);
      const done = others.length - failed.length - skipped.length;
      const parts = [t('spotRemoval.dust.synced', { number: Math.max(0, done) })];
      const named = (reason: string) =>
        skipped
          .filter((s) => s.reason === reason)
          .map((s) => fileName(s.path))
          .join(', ');
      if (named('otherCamera')) parts.push(t('spotRemoval.dust.skippedOtherCamera', { names: named('otherCamera') }));
      if (named('unknownCamera'))
        parts.push(t('spotRemoval.dust.skippedUnknownCamera', { names: named('unknownCamera') }));
      if (named('otherFrame')) parts.push(t('spotRemoval.dust.skippedOtherFrame', { names: named('otherFrame') }));
      setMessage(parts.join(' '));
    } catch (error) {
      console.error('Sync dust failed:', error);
      setMessage(t('spotRemoval.dust.failed'));
    } finally {
      setSyncing(false);
    }
  };

  return (
    <div className="studio-find-dust" data-testid="find-dust">
      {!on ? (
        // One wrapping row: Find dust and Sync dust stay two buttons with a
        // gap, also in a narrow panel (they ran together as one label).
        <div className="studio-inline studio-inline-wrap">
          <button
            type="button"
            className="studio-text-button"
            disabled={!ready}
            title={t('spotRemoval.dust.hint')}
            onClick={start}
          >
            {t('spotRemoval.dust.find')}
          </button>
          {dustSpots > 0 && others.length > 0 && (
            <button
              type="button"
              className="studio-text-button"
              disabled={syncing}
              title={t('spotRemoval.dust.syncHint')}
              onClick={() => void sync()}
            >
              {t('spotRemoval.dust.sync', { number: others.length })}
            </button>
          )}
        </div>
      ) : (
        <>
          <AdjustmentControl
            label={t('spotRemoval.sensitivity')}
            ariaLabel={t('spotRemoval.sensitivityAria')}
            value={visualize.sensitivity}
            min={0}
            max={100}
            defaultValue={50}
            onChange={(sensitivity) => setEditor({ spotVisualize: { ...visualize, sensitivity } })}
          />
          <p className="studio-hint" role="status">
            {preview.busy
              ? t('spotRemoval.dust.searching')
              : t('spotRemoval.dust.found', { number: preview.spots.length })}
            {!preview.busy && !preview.facesChecked && ` ${t('spotRemoval.dust.facesNotChecked')}`}
          </p>
          <div className="studio-inline">
            <button
              type="button"
              className="studio-text-button"
              disabled={preview.busy || preview.spots.length === 0}
              onClick={() => void apply()}
            >
              {t('spotRemoval.dust.apply')}
            </button>
            <button type="button" className="studio-text-button" onClick={cancel}>
              {t('spotRemoval.cancel')}
            </button>
          </div>
        </>
      )}
      {message && (
        <p className="studio-hint" role="status">
          {message}
        </p>
      )}
    </div>
  );
}

/** What the spot tool made (`spotItems`; Capture One's layer list for its
 * repair layers, but per spot, as Lightroom keeps them): a
 * click selects one on the photo, the arrows turn a heal spot into Remove's
 * fill of the same area and a fill the heal tool chose back into a heal, the
 * eye hides it in the photo and its exports, the bin deletes it; the header
 * does both for all of them. */
export function StudioSpotList() {
  const { t } = useTranslation();
  const { startSpotTool } = useStudioTools();
  const redEye = useEditorStore((s) => s.spotSettings.mode === 'redEye');
  // The item lists only: the photo's other values change on every edit.
  const { spots, aiPatches, redEyes } = useEditorStore(
    useShallow((s) => ({
      spots: s.adjustments.spots,
      aiPatches: s.adjustments.aiPatches,
      redEyes: s.adjustments.redEyes
    }))
  );
  const items = spotItems({ spots, aiPatches, redEyes }, redEye);
  const activeSpotId = useEditorStore((s) => s.activeSpotId);
  // Items being switched between heal and fill (an AI task under their id).
  const busy = useProcessStore((s) => s.activeAiTasks);
  const keybinds = useSettingsStore((s) => s.appSettings?.keybinds);
  const osPlatform = useSettingsStore((s) => s.osPlatform);
  const sourceKey = shortcutHint('spot_new_source', keybinds, osPlatform);
  if (items.length === 0) return null;
  // Lightroom's not yet placed have no id: counted and part of the header's
  // actions, but without a row, whose buttons would act on all of them.
  const rows = items.filter((item) => item.id);
  const anyShown = items.some((item) => item.visible);
  const numbers = new Map<SpotItemKind, number>();
  const select = (id: string) => {
    startSpotTool();
    useEditorStore.getState().setEditor({ activeSpotId: id });
  };
  const remove = (ids: Set<string>) => {
    ids.forEach(resetTurnedDown);
    updateAdjustments((prev) => withoutSpotItems(prev, ids));
    const { activeSpotId: selected, setEditor } = useEditorStore.getState();
    if (selected && ids.has(selected)) setEditor({ activeSpotId: null });
  };
  const show = (ids: Set<string>, visible: boolean) =>
    updateAdjustments((prev) => withSpotItemsVisible(prev, ids, visible));
  return (
    <div className="studio-spot-list">
      <div className="studio-spot-list-header">
        <span>{t('spotRemoval.list.count', { number: items.length })}</span>
        <EyeToggle
          on={anyShown}
          className="studio-row-icon"
          aria-label={t(anyShown ? 'spotRemoval.list.hideAll' : 'spotRemoval.list.showAll')}
          title={t(anyShown ? 'spotRemoval.list.hideAll' : 'spotRemoval.list.showAll')}
          onClick={() => updateAdjustments((prev) => withAllSpotItemsVisible(prev, redEye, !anyShown))}
        />
        <button
          type="button"
          className="studio-row-icon"
          aria-label={t('spotRemoval.list.deleteAll')}
          title={t('spotRemoval.list.deleteAll')}
          onClick={() => {
            rows.forEach((item) => resetTurnedDown(item.id));
            updateAdjustments((prev) => withoutAllSpotItems(prev, redEye));
            const { activeSpotId: selected, setEditor } = useEditorStore.getState();
            if (rows.some((item) => item.id === selected)) setEditor({ activeSpotId: null });
          }}
        >
          <Trash2 size={12} />
        </button>
      </div>
      <div className="studio-layer-list" role="list" aria-label={t('spotRemoval.list.aria')}>
        {rows.map((item) => {
          const number = (numbers.get(item.kind) ?? 0) + 1;
          numbers.set(item.kind, number);
          const kind =
            item.kind === 'red' || item.kind === 'pet'
              ? t(`spotRemoval.redEye.kinds.${item.kind}`)
              : t(`spotRemoval.modes.${item.kind}`);
          const name = t('spotRemoval.list.item', { kind, number });
          const selected = item.id === activeSpotId;
          return (
            <div
              key={item.id}
              role="listitem"
              className={`studio-layer ${selected ? 'is-selected' : ''} ${item.visible ? '' : 'is-hidden'}`}
            >
              <button
                type="button"
                className="studio-layer-name"
                aria-label={t('spotRemoval.list.select', { name })}
                aria-current={selected ? 'true' : undefined}
                onClick={() => select(item.id)}
              >
                <span className="studio-layer-label">{name}</span>
              </button>
              {(item.kind === 'heal' || item.kind === 'clone') && (
                <button
                  type="button"
                  className="studio-row-icon"
                  aria-label={t('spotRemoval.list.newSource', { name })}
                  title={
                    sourceKey
                      ? t('spotRemoval.list.newSourceHint', { key: sourceKey })
                      : t('spotRemoval.list.newSource', { name })
                  }
                  onClick={() => void findAnotherSource(item.id)}
                >
                  <Wand2 size={12} />
                </button>
              )}
              {(item.kind === 'heal' || item.kind === 'fill') &&
                (busy[item.id] ? (
                  <span
                    className="studio-row-icon"
                    role="status"
                    aria-label={t('spotRemoval.list.switching', { name })}
                  >
                    <Loader2 size={12} className="animate-spin" />
                  </span>
                ) : (
                  <button
                    type="button"
                    className="studio-row-icon"
                    aria-label={t(item.kind === 'heal' ? 'spotRemoval.list.useFill' : 'spotRemoval.list.useHeal', {
                      name
                    })}
                    title={t(item.kind === 'heal' ? 'spotRemoval.list.useFill' : 'spotRemoval.list.useHeal', { name })}
                    onClick={() => void flipSpotItem(item.id)}
                  >
                    <ArrowLeftRight size={12} />
                  </button>
                ))}
              <EyeToggle
                on={item.visible}
                className="studio-row-icon"
                aria-label={t('spotRemoval.list.toggle', { name })}
                aria-pressed={item.visible}
                onClick={() => show(new Set([item.id]), !item.visible)}
              />
              <button
                type="button"
                className="studio-row-icon studio-row-delete"
                aria-label={t('spotRemoval.list.delete', { name })}
                onClick={() => remove(new Set([item.id]))}
              >
                <Trash2 size={12} />
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** Spot removal settings (Lightroom's Remove tool): Remove (the area filled
 * by the local inpainting model, an AI patch), Heal or Clone, size, feather
 * and opacity. They apply to the selected spot and are what new spots get.
 * Remove's Detect objects (Lightroom's object-aware Remove) selects an
 * object by a click, a loose brush stroke over it or a box around it;
 * Shift adds to the selected removal and Alt subtracts from it. Red eye
 * places red eye and pet eye corrections (`StudioRedEyeControls`). */
export default function StudioSpotControls() {
  const { t } = useTranslation();
  const settings = useEditorStore((s) => s.spotSettings);
  const visualize = useEditorStore((s) => s.spotVisualize);
  const keybinds = useSettingsStore((s) => s.appSettings?.keybinds);
  const osPlatform = useSettingsStore((s) => s.osPlatform);
  const setVisualize = (patch: Partial<typeof visualize>) =>
    useEditorStore.getState().setEditor({ spotVisualize: { ...visualize, ...patch } });
  // Removals (the AI patches Remove made): shown unless all are hidden.
  const hasRemovals = useEditorStore((s) => Boolean(s.adjustments.aiPatches?.some((p) => p.name === 'Remove')));
  const removalsShown = useEditorStore((s) =>
    Boolean(s.adjustments.aiPatches?.some((p) => p.name === 'Remove' && p.visible !== false))
  );
  // Heal and clone spots have a source to find another one for.
  const selectedSpot = useEditorStore((s) =>
    s.adjustments.spots?.find((spot) => spot.id === s.activeSpotId && (spot.mode === 'heal' || spot.mode === 'clone'))
  );
  const activeSpot = useEditorStore((s) => s.adjustments.spots?.find((spot) => spot.id === s.activeSpotId));
  const redEye = settings.mode === 'redEye';
  const shown: Settings =
    activeSpot && !redEye
      ? {
          mode: activeSpot.mode,
          size: Math.round(activeSpot.radius),
          feather: activeSpot.feather,
          opacity: activeSpot.opacity
        }
      : settings;
  const detectObjects = shown.mode === 'remove' && Boolean(settings.detectObjects);
  const objectSelect = settings.objectSelect ?? 'brush';
  const objectsKey = shortcutHint('remove_objects', keybinds, osPlatform);
  const { startSpotTool } = useStudioTools();
  // The selected spot, removal or red eye correction (Delete removes it).
  const selectedId = useEditorStore((s) =>
    s.activeSpotId && spotItems(s.adjustments, redEye).some((item) => item.id === s.activeSpotId)
      ? s.activeSpotId
      : null
  );
  const newSourceKey = shortcutHint('spot_new_source', keybinds, osPlatform);
  const spotToolOn = useEditorStore((s) => s.isSpotToolActive);

  const set = (patch: Partial<Settings>) => {
    // Choosing a mode (or Detect objects) is choosing the tool, as in
    // Lightroom; the size and the other sliders only set what it does.
    if (patch.mode !== undefined || patch.detectObjects) startSpotTool();
    const { setEditor, spotSettings } = useEditorStore.getState();
    // Into or out of Red eye: the selection belongs to the other mode.
    const switching = patch.mode !== undefined && (patch.mode === 'redEye') !== (spotSettings.mode === 'redEye');
    setEditor({
      spotSettings: { ...spotSettings, ...patch },
      ...(switching && { activeSpotId: null })
    });
    if (!activeSpot || switching) return;
    // A spot stays heal or clone; Remove makes new removals only.
    const spotPatch: Partial<Spot> = {
      ...(patch.mode && patch.mode !== 'remove' && patch.mode !== 'redEye' && { mode: patch.mode }),
      ...(patch.size !== undefined && { radius: patch.size }),
      ...(patch.feather !== undefined && { feather: patch.feather }),
      ...(patch.opacity !== undefined && { opacity: patch.opacity })
    };
    updateAdjustments((prev) => ({
      ...prev,
      spots: (prev.spots ?? []).map((s) => (s.id === activeSpot.id ? { ...s, ...spotPatch } : s))
    }));
  };

  return (
    <div className="studio-spot-controls">
      <div className="studio-segments" role="radiogroup" aria-label={t('spotRemoval.mode')}>
        {(['remove', 'heal', 'clone', 'redEye'] as const).map((mode) => (
          <button
            key={mode}
            type="button"
            role="radio"
            aria-checked={shown.mode === mode}
            onClick={() => set({ mode })}
          >
            {t(`spotRemoval.modes.${mode}`)}
          </button>
        ))}
      </div>
      {redEye && <StudioRedEyeControls />}
      {shown.mode === 'heal' && !activeSpot && (
        <label className="studio-inline studio-check" title={t('spotRemoval.fillAcrossEdgesHint')}>
          <input
            type="checkbox"
            checked={settings.fillAcrossEdges !== false}
            onChange={(e) => set({ fillAcrossEdges: e.target.checked })}
          />
          {t('spotRemoval.fillAcrossEdges')}
        </label>
      )}
      {shown.mode === 'remove' && (
        <label
          className="studio-inline studio-check"
          title={
            objectsKey
              ? t('studio.spot.withShortcut', {
                  text: t('spotRemoval.detectObjectsHint'),
                  key: objectsKey
                })
              : t('spotRemoval.detectObjectsHint')
          }
        >
          <input type="checkbox" checked={detectObjects} onChange={(e) => set({ detectObjects: e.target.checked })} />
          {t('spotRemoval.detectObjects')}
        </label>
      )}
      {redEye ? null : detectObjects ? (
        <>
          <div className="studio-segments" role="radiogroup" aria-label={t('spotRemoval.objectSelect')}>
            {(['brush', 'box'] as const).map((way) => (
              <button
                key={way}
                type="button"
                role="radio"
                aria-checked={objectSelect === way}
                onClick={() => set({ objectSelect: way })}
              >
                {t(`spotRemoval.objectSelectModes.${way}`)}
              </button>
            ))}
          </div>
          {objectSelect === 'brush' && (
            <AdjustmentControl
              label={t('spotRemoval.size')}
              ariaLabel={t('spotRemoval.sizeAria')}
              value={shown.size}
              min={2}
              max={1000}
              step={1}
              defaultValue={60}
              unit=" px"
              onChange={(size) => set({ size })}
            />
          )}
          <p className="studio-hint">
            {t(objectSelect === 'brush' ? 'spotRemoval.detectObjectsHint' : 'spotRemoval.detectObjectsBoxHint')}{' '}
            {t('spotRemoval.detectObjectsRefineHint')}
          </p>
        </>
      ) : (
        <>
          <AdjustmentControl
            label={t('spotRemoval.size')}
            ariaLabel={t('spotRemoval.sizeAria')}
            value={shown.size}
            min={2}
            max={1000}
            step={1}
            defaultValue={60}
            unit=" px"
            onChange={(size) => set({ size })}
          />
          {shown.mode !== 'remove' && (
            <>
              <AdjustmentControl
                label={t('spotRemoval.feather')}
                ariaLabel={t('spotRemoval.featherAria')}
                value={shown.feather}
                min={0}
                max={100}
                defaultValue={0}
                onChange={(feather) => set({ feather })}
              />
              <AdjustmentControl
                label={t('spotRemoval.opacity')}
                ariaLabel={t('spotRemoval.opacityAria')}
                value={shown.opacity}
                min={0}
                max={100}
                defaultValue={100}
                onChange={(opacity) => set({ opacity })}
              />
            </>
          )}
        </>
      )}
      {(selectedId || (selectedSpot && !redEye && spotToolOn)) && (
        <div className="studio-inline studio-inline-wrap">
          {selectedId && (
            <button
              type="button"
              className="studio-text-button"
              title={t('spotRemoval.deleteSelectedHint')}
              onClick={() => {
                resetTurnedDown(selectedId);
                updateAdjustments((prev) => withoutSpotItems(prev, new Set([selectedId])));
                useEditorStore.getState().setEditor({ activeSpotId: null });
              }}
            >
              {t('spotRemoval.deleteSelected')}
            </button>
          )}
          {selectedSpot && !redEye && spotToolOn && (
            // Lightroom's Refresh (`/`, the spot list's button) next to the
            // settings: the right-click on the photograph with the tool opens
            // this panel, so the item is in the spot's menu there too.
            <button
              type="button"
              className="studio-text-button"
              title={t('spotRemoval.findAnotherSourceHint')}
              onClick={() => void findAnotherSource(selectedSpot.id)}
            >
              {newSourceKey
                ? t('studio.spot.withShortcut', { text: t('spotRemoval.findAnotherSource'), key: newSourceKey })
                : t('spotRemoval.findAnotherSource')}
            </button>
          )}
        </div>
      )}
      {!redEye && hasRemovals && (
        // The tool's eye: hides every removal in the
        // photo and its exports (the patches stay in the recipe).
        <label className="studio-inline studio-check">
          <input
            type="checkbox"
            checked={removalsShown}
            onChange={(e) => {
              const visible = e.target.checked;
              updateAdjustments((prev) => ({
                ...prev,
                aiPatches: (prev.aiPatches ?? []).map((p) => (p.name === 'Remove' ? { ...p, visible } : p))
              }));
            }}
          />
          {t('spotRemoval.showRemovals')}
        </label>
      )}
      {!redEye && (
        <label className="studio-inline studio-check">
          <input type="checkbox" checked={visualize.on} onChange={(e) => setVisualize({ on: e.target.checked })} />
          {t('spotRemoval.visualize')}
        </label>
      )}
      {!redEye && visualize.on && (
        <AdjustmentControl
          label={t('spotRemoval.sensitivity')}
          ariaLabel={t('spotRemoval.sensitivityAria')}
          value={visualize.sensitivity}
          min={0}
          max={100}
          defaultValue={50}
          onChange={(sensitivity) => setVisualize({ sensitivity })}
        />
      )}
    </div>
  );
}
