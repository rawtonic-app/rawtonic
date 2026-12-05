import { EyeToggle } from './EyeToggle';
import { swallowDragClick } from '../../utils/swallowClick';
import { Fragment, useEffect, useRef, useState, type MouseEvent, type PointerEvent as ReactPointerEvent } from 'react';
import { useTranslation } from 'react-i18next';
import {
  ArrowDown,
  ArrowUp,
  Copy,
  Eraser,
  Eye,
  EyeOff,
  FlipHorizontal2,
  Layers,
  PenLine,
  Plus,
  Sparkles,
  Trash2
} from 'lucide-react';
import { useEditorStore } from '../../store/useEditorStore';
import { useProcessStore } from '../../store/useProcessStore';
import { aiMaskModeOf, computingLabelKey } from '../../utils/aiMaskMode';
import { useUIStore } from '../../store/useUIStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { useEditorActions } from '../../hooks/useEditorActions';
import { openMaskingTools, pointAtMaskingTools } from '../../hooks/useAiMasking';
import { useContextMenu } from '../../context/ContextMenuContext';
import { formatKeyCode, shortcutHint } from '../../utils/keyboardUtils';
import { OPTION_SEPARATOR, Panel } from '../ui/AppProperties';
import type { MaskContainer } from '../../utils/adjustments';
import type { MaskKind } from '../../utils/maskKinds';
import StudioLayerControls from './StudioLayerControls';
import StudioMaskComponents, { StudioMaskComponentSettings, maskComponentLabel } from './StudioMaskComponents';
import { MASK_KIND_GROUPS, MASK_KIND_ICONS, componentIcon, maskKindMenu } from './maskKindMenu';
import { useStudioTools } from './useStudioTools';
import { createDragGhost } from './dragGhost';
import MaskThumb from './MaskThumb';
import { useMaskThumbnailStore, useMaskThumbnailUpdates } from '../../hooks/useMaskThumbnails';
import { soloAfterSelect, toggleLayerSolo } from '../../utils/layerSolo';
import {
  AUTO_MASK_VERSION,
  canUpgradeAutoMask,
  layerAutoMaskVersions,
  upgradeLayerAutoMask
} from '../../utils/autoMaskUpgrade';
import { MAX_RENDERED_LAYERS, keepWithinLayerLimit, unrenderedLayerIds } from '../../utils/layerLimit';
import { warnIfCopyRenders, warnIfShowingRenders } from './layerLimitToast';

/** Drop target id of the Background row in the layer list. */
const BACKGROUND_ROW = 'background';

/** The radial's option (Capture One's Draw Mask Inside): which side a new
 * radial covers, kept in the settings. */
function useRadialInside() {
  const appSettings = useSettingsStore((s) => s.appSettings);
  const handleSettingsChange = useSettingsStore((s) => s.handleSettingsChange);
  const inside = appSettings?.radialDrawInside !== false;
  const toggle = () => appSettings && handleSettingsChange({ ...appSettings, radialDrawInside: !inside });
  return { inside, toggle };
}

/** The radial's right-click menu (the new-layer grid's tile and the viewer
 * bar's Radial tool). */
export function useRadialOptionsMenu() {
  const { t } = useTranslation();
  const { showContextMenu } = useContextMenu();
  const { inside, toggle } = useRadialInside();
  return (e: MouseEvent) => {
    e.preventDefault();
    showContextMenu(e.clientX, e.clientY, [
      {
        label: t('studio.develop.layers.drawMaskInside'),
        checked: inside,
        toggle: true,
        onClick: toggle
      }
    ]);
  };
}

/** The "+" in the Layers & masks header (Capture One's new layer, with
 * Lightroom's grouped Create New Mask menu): a new layer of any kind. */
export function NewLayerButton() {
  const { t } = useTranslation();
  const { addLayer, ready } = useStudioTools();
  const { showContextMenu } = useContextMenu();
  return (
    <button
      type="button"
      className="studio-layer-new"
      aria-label={t('studio.develop.layers.new')}
      aria-haspopup="menu"
      title={t('studio.develop.layers.newTitle')}
      disabled={!ready}
      // Pointing at it starts Subject and Sky in the background, so the
      // automatic selections are ready when picked.
      onPointerEnter={() => pointAtMaskingTools()}
      onClick={(e) => {
        e.preventDefault();
        openMaskingTools();
        const rect = e.currentTarget.getBoundingClientRect();
        showContextMenu(
          rect.left,
          rect.bottom + 2,
          maskKindMenu(t, (kind) => addLayer(kind))
        );
      }}
    >
      <Plus size={13} />
    </button>
  );
}

/** What a one-click new-layer button of a kind shows and does: the grid's
 * tiles and the quick row above the layer list share it, and both create
 * the layer with `addLayer`, as the "+" menu does. */
function useNewLayerButtons() {
  const { t } = useTranslation();
  const { addLayer, ready } = useStudioTools();
  const radialMenu = useRadialOptionsMenu();
  const { inside } = useRadialInside();
  const keybinds = useSettingsStore((s) => s.appSettings?.keybinds);
  const osPlatform = useSettingsStore((s) => s.osPlatform);
  // Subject and Background have keys of their own (mask_subject, mask_background).
  const titleOf = (kind: MaskKind) => {
    if (kind === 'radial')
      return inside ? t('studio.develop.layers.newRadialInside') : t('studio.develop.layers.newRadialOutside');
    const title = t(`studio.develop.layers.newKind.${kind}`);
    const key = kind === 'subject' || kind === 'background' ? shortcutHint(`mask_${kind}`, keybinds, osPlatform) : null;
    return key ? `${title} (${key})` : title;
  };
  return (kind: MaskKind) => ({
    type: 'button' as const,
    disabled: !ready,
    'aria-label': t(`studio.develop.layers.newKind.${kind}`),
    title: titleOf(kind),
    onClick: () => addLayer(kind),
    onContextMenu: kind === 'radial' ? radialMenu : undefined
  });
}

/** One click, one new layer of any kind: a row of icon buttons above the
 * layer list, in the new-layer grid's groups and order, so every kind stays
 * one click away once layers exist (Lightroom's Create New Mask needs two
 * there, Capture One's buttons cover only a few kinds; notes:
 * parity-gaps/G29-layers.md 2026-10-25). Each button's tooltip names the
 * layer it makes. */
function QuickLayerBar() {
  const { t } = useTranslation();
  const buttonProps = useNewLayerButtons();
  return (
    <div className="studio-layer-quick" role="toolbar" aria-label={t('studio.develop.layers.quickAria')}>
      {MASK_KIND_GROUPS.map(({ group, kinds }, index) => (
        <Fragment key={group}>
          {index > 0 && <span className="studio-layer-quick-separator" aria-hidden="true" />}
          <div
            className="studio-layer-quick-group"
            // Pointing at the selections starts Subject and Sky in the
            // background, as the grid and the "+" do.
            onPointerEnter={group === 'select' ? () => pointAtMaskingTools() : undefined}
            onFocus={group === 'select' ? () => pointAtMaskingTools() : undefined}
          >
            {kinds.map((kind) => {
              const Icon = MASK_KIND_ICONS[kind];
              return (
                <button key={kind} className="studio-layer-quick-button" {...buttonProps(kind)}>
                  <Icon size={14} aria-hidden="true" />
                </button>
              );
            })}
          </div>
        </Fragment>
      ))}
    </div>
  );
}

/** With no layers yet: every kind as a tile, in three captioned groups
 * (Lightroom's Create New Mask grid). */
function NewLayerGrid() {
  const { t } = useTranslation();
  const buttonProps = useNewLayerButtons();
  // Short names: the group caption says "Range".
  const label = (kind: MaskKind) => t(`studio.develop.layers.kindButtons.${kind}`);
  return (
    <div className="studio-layer-grid" role="group" aria-label={t('studio.develop.layers.new')}>
      {MASK_KIND_GROUPS.map(({ group, kinds }) => (
        <div
          key={group}
          className="studio-layer-grid-group"
          role="group"
          aria-labelledby={`studio-layer-grid-${group}`}
          // Pointing at the selections starts Subject and Sky in the
          // background (instant Subject/Background/Sky).
          onPointerEnter={group === 'select' ? () => pointAtMaskingTools() : undefined}
          onFocus={group === 'select' ? () => pointAtMaskingTools() : undefined}
        >
          <p className="studio-layer-grid-caption" id={`studio-layer-grid-${group}`}>
            {t(`studio.develop.layers.groups.${group}`)}
          </p>
          <div className="studio-layer-grid-tiles">
            {kinds.map((kind) => {
              const Icon = MASK_KIND_ICONS[kind];
              return (
                <button key={kind} className="studio-layer-tile" {...buttonProps(kind)}>
                  <Icon size={16} aria-hidden="true" />
                  <span>{label(kind)}</span>
                </button>
              );
            })}
          </div>
        </div>
      ))}
    </div>
  );
}

/**
 * The Layers & masks tool's body: Capture One's layer list (top = applied
 * last, Background at the bottom) with Lightroom's components nested under
 * the selected layer; with no layers, the new-layer grid. Below a divider the
 * selection's settings: the selected component's, then the layer's.
 */
/** Pixels a layer drag scrolls the list per frame with the pointer at `y`:
 * within 20 px of its top or bottom edge (or past it), towards that edge. */
export function layerListEdgeStep(list: { top: number; bottom: number }, y: number): number {
  if (y < list.top + 20) return -8;
  if (y > list.bottom - 20) return 8;
  return 0;
}

export default function StudioLayers({
  compact = false
}: {
  /** Among the other tools (the Adjust tab): no layers yet shows one line
   * instead of the New layer grid, which the header's + still opens. */
  compact?: boolean;
}) {
  const { t } = useTranslation();
  const masks = useEditorStore((s) => s.adjustments.masks);
  // Older recipes may hold more rendered layers than the engine applies.
  const unrenderedIds = unrenderedLayerIds(masks);
  const setEditor = useEditorStore((s) => s.setEditor);
  const layerSolo = useEditorStore((s) => s.layerSolo);
  const { setAdjustments } = useEditorActions();
  const keybinds = useSettingsStore((s) => s.appSettings?.keybinds);
  const osPlatform = useSettingsStore((s) => s.osPlatform);
  const soloKey = shortcutHint('toggle_layer_solo', keybinds, osPlatform);
  const altKey = formatKeyCode('alt', osPlatform);
  const { showContextMenu } = useContextMenu();
  const { layer, paintOnLayer, toggleInvert } = useStudioTools();
  const [renaming, setRenaming] = useState<string | null>(null);
  useMaskThumbnailUpdates();
  const thumbnails = useMaskThumbnailStore((s) => s.layers);
  const aiTasks = useProcessStore((s) => s.activeAiTasks);
  const aiMaskModes = useProcessStore((s) => s.aiMaskModes);
  const photoPath = useEditorStore((s) => s.selectedImage?.path);
  // A layer whose Subject or Sky waits for memory or computes in the slower
  // low-memory plan says so on its row (G74/BRK3).
  const slowReason = (mask: MaskContainer) => {
    const mode = mask.subMasks
      .filter((sub) => Boolean(aiTasks[sub.id]))
      .map((sub) => aiMaskModeOf(sub.type, photoPath, aiMaskModes))
      .find(Boolean);
    return mode ? t(computingLabelKey(mode)) : null;
  };
  const [layerDrag, setLayerDrag] = useState<{
    id: string;
    target: string | null;
    above: boolean;
  } | null>(null);
  // The list scrolls within its own height, so the selected layer's
  // settings below it stay in reach with many layers (notes:
  // reference/wp7-use-test-c1-lr.md finding 3); the selection stays in view.
  const listRef = useRef<HTMLDivElement>(null);
  const selectedId = layer?.id ?? null;
  useEffect(() => {
    if (!selectedId) return;
    const rows = listRef.current?.querySelectorAll<HTMLElement>('[data-layer-row]') ?? [];
    [...rows].find((row) => row.dataset.layerRow === selectedId)?.scrollIntoView?.({ block: 'nearest' });
  }, [selectedId]);

  const selectLayer = (mask: MaskContainer) => {
    setEditor({
      activeMaskContainerId: mask.id,
      activeMaskId: mask.subMasks[0]?.id || null,
      focusedMaskComponentId: null,
      isWbPickerActive: false,
      filmBasePicking: false,
      layerSolo: soloAfterSelect(layerSolo, mask.id)
    });
    useUIStore.getState().setPanel(Panel.Masks);
  };
  // Lightroom's Duplicate and Duplicate and Invert: a copy above the layer,
  // with new ids for it and its components.
  const duplicateLayer = (menuTarget: MaskContainer, invert: boolean) => {
    // The layer as it is now: a menu kept open may outlive its layer.
    const target = useEditorStore.getState().adjustments.masks.find((m) => m.id === menuTarget.id);
    if (!target || warnIfCopyRenders(target.id)) return;
    const copy = {
      ...structuredClone(target),
      id: crypto.randomUUID(),
      name: t('studio.develop.layers.copyName', { name: target.name }),
      invert: invert ? !target.invert : target.invert
    };
    copy.subMasks = copy.subMasks.map((sub) => ({ ...sub, id: crypto.randomUUID() }));
    setAdjustments((prev) => {
      const at = prev.masks.findIndex((m) => m.id === target.id);
      if (at < 0) return prev;
      return keepWithinLayerLimit(prev, {
        ...prev,
        masks: [...prev.masks.slice(0, at + 1), copy, ...prev.masks.slice(at + 1)]
      });
    });
    setEditor({
      activeMaskContainerId: copy.id,
      activeMaskId: copy.subMasks[0]?.id ?? null,
      focusedMaskComponentId: null
    });
    useUIStore.getState().setPanel(Panel.Masks);
  };
  const renameLayer = (id: string, name: string) => {
    setRenaming(null);
    const trimmed = name.trim();
    if (!trimmed) return;
    setAdjustments((prev) => ({
      ...prev,
      masks: prev.masks.map((m) => (m.id === id ? { ...m, name: trimmed } : m))
    }));
  };
  const deleteLayer = (id: string) => {
    setAdjustments((prev) => ({ ...prev, masks: prev.masks.filter((m) => m.id !== id) }));
    setEditor({
      activeMaskContainerId: null,
      activeMaskId: null,
      ...(layerSolo?.layerId === id ? { layerSolo: null } : {})
    });
  };
  // Solo is a view (never in the recipe): the eye's Option/Alt-click, the
  // menu or H shows the layer alone; the same again shows every layer.
  const soloLayer = (target: MaskContainer) => setEditor({ layerSolo: toggleLayerSolo(layerSolo, target.id) });
  // D6: older Auto Mask strokes (Lightroom imports) keep their version until
  // asked; one step re-renders them with the current method.
  const upgradeAutoMask = (target: MaskContainer) =>
    setAdjustments((prev) => ({
      ...prev,
      masks: prev.masks.map((m) => (m.id === target.id ? upgradeLayerAutoMask(m) : m))
    }));
  // Layers apply in list order from the bottom (Background) up, as in
  // Photoshop: the top row is applied last. `masks` is in application order.
  const reorderLayers = (order: string[]) =>
    setAdjustments((prev) => {
      const byId = new Map(prev.masks.map((m) => [m.id, m]));
      const next = order.flatMap((id) => byId.get(id) ?? []);
      return next.length === prev.masks.length ? { ...prev, masks: next } : prev;
    });
  const moveLayer = (id: string, step: number) => {
    const order = masks.map((m) => m.id);
    const at = order.indexOf(id);
    const to = at + step;
    if (at < 0 || to < 0 || to >= order.length) return;
    order.splice(at, 1);
    order.splice(to, 0, id);
    reorderLayers(order);
  };
  const layerMenu = (e: MouseEvent, target: MaskContainer) => {
    e.preventDefault();
    const autoMaskVersions = layerAutoMaskVersions(target);
    showContextMenu(e.clientX, e.clientY, [
      {
        label: soloKey ? `${t('studio.develop.layers.menu.solo')} (${soloKey})` : t('studio.develop.layers.menu.solo'),
        checked: layerSolo?.layerId === target.id && !layerSolo.componentId,
        toggle: true,
        onClick: () => soloLayer(target)
      },
      { type: OPTION_SEPARATOR },
      {
        label: t('editor.masks.settings.invertMask'),
        checked: !!target.invert,
        toggle: true,
        onClick: () => toggleInvert(target)
      },
      {
        label: t('studio.develop.layers.menu.drawMask'),
        icon: PenLine,
        onClick: () => paintOnLayer(target, true)
      },
      {
        label: t('studio.develop.layers.menu.eraseMask'),
        icon: Eraser,
        onClick: () => paintOnLayer(target, false)
      },
      { type: OPTION_SEPARATOR },
      {
        label: t('studio.develop.layers.menu.rename'),
        icon: PenLine,
        onClick: () => setRenaming(target.id)
      },
      {
        label: t('studio.develop.layers.menu.duplicate'),
        icon: Copy,
        onClick: () => duplicateLayer(target, false)
      },
      {
        label: t('studio.develop.layers.menu.duplicateInvert'),
        icon: FlipHorizontal2,
        onClick: () => duplicateLayer(target, true)
      },
      // Only on layers with older Auto Mask strokes, naming their versions.
      ...(canUpgradeAutoMask(target)
        ? [
            {
              label: t('studio.develop.layers.menu.upgradeAutoMask', {
                from: autoMaskVersions.filter((v) => v < AUTO_MASK_VERSION).join(', '),
                to: AUTO_MASK_VERSION
              }),
              icon: Sparkles,
              onClick: () => upgradeAutoMask(target)
            }
          ]
        : []),
      { type: OPTION_SEPARATOR },
      {
        label: t('studio.develop.layers.menu.moveUp'),
        icon: ArrowUp,
        disabled: masks.at(-1)?.id === target.id,
        onClick: () => moveLayer(target.id, 1)
      },
      {
        label: t('studio.develop.layers.menu.moveDown'),
        icon: ArrowDown,
        disabled: masks[0]?.id === target.id,
        onClick: () => moveLayer(target.id, -1)
      },
      { type: OPTION_SEPARATOR },
      {
        label: t('studio.develop.layers.delete', { name: target.name }),
        icon: Trash2,
        isDestructive: true,
        onClick: () => deleteLayer(target.id)
      }
    ]);
  };
  const pressLayer = (e: ReactPointerEvent<HTMLElement>, mask: MaskContainer) => {
    if (e.button !== 0 || (e.target as Element).closest('button:not(:first-child), input')) return;
    const start = { x: e.clientX, y: e.clientY };
    let ghost: ReturnType<typeof createDragGhost> | null = null;
    let drop: { target: string | null; above: boolean } = {
      target: null,
      above: true
    };
    const rowAt = (x: number, y: number) => {
      const row = document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-layer-row]');
      if (!row?.dataset.layerRow) return { target: null, above: true };
      const rect = row.getBoundingClientRect();
      return {
        target: row.dataset.layerRow,
        above: !rect.height || y < rect.top + rect.height / 2
      };
    };
    // Held near the list's ends, the drag scrolls it to rows out of view,
    // frame by frame until the pointer leaves the edge or the drag ends.
    let pointer = start;
    let scrollFrame = 0;
    const edgeScroll = () => {
      scrollFrame = 0;
      const list = listRef.current;
      if (!ghost || !list) return;
      const step = layerListEdgeStep(list.getBoundingClientRect(), pointer.y);
      if (!step) return;
      list.scrollTop += step;
      drop = rowAt(pointer.x, pointer.y);
      setLayerDrag({ id: mask.id, ...drop });
      scrollFrame = requestAnimationFrame(edgeScroll);
    };
    const move = (ev: PointerEvent) => {
      if (!ghost) {
        if (Math.hypot(ev.clientX - start.x, ev.clientY - start.y) < 5) return;
        ghost = createDragGhost({ label: mask.name, kind: 'layer' });
      }
      pointer = { x: ev.clientX, y: ev.clientY };
      ghost.move(ev.clientX, ev.clientY);
      drop = rowAt(ev.clientX, ev.clientY);
      setLayerDrag({ id: mask.id, ...drop });
      if (!scrollFrame) scrollFrame = requestAnimationFrame(edgeScroll);
    };
    const end = (ev: PointerEvent) => {
      document.removeEventListener('pointermove', move, true);
      document.removeEventListener('pointerup', end, true);
      document.removeEventListener('pointercancel', end, true);
      cancelAnimationFrame(scrollFrame);
      scrollFrame = 0;
      if (!ghost) return;
      ghost.remove();
      setLayerDrag(null);
      // The press ended a drag, not a click that selects the layer.
      swallowDragClick();
      if (ev.type !== 'pointerup' || !drop.target || drop.target === mask.id) return;
      // Rows show the top layer first: work in display order.
      const shown = masks
        .map((m) => m.id)
        .reverse()
        .filter((id) => id !== mask.id);
      if (drop.target === BACKGROUND_ROW) shown.push(mask.id);
      else {
        const at = shown.indexOf(drop.target);
        shown.splice(drop.above ? at : at + 1, 0, mask.id);
      }
      reorderLayers(shown.reverse());
    };
    document.addEventListener('pointermove', move, true);
    document.addEventListener('pointerup', end, true);
    document.addEventListener('pointercancel', end, true);
  };

  if (masks.length === 0)
    return compact ? (
      <>
        <QuickLayerBar />
        <p className="studio-help">{t('studio.develop.layers.noneYet')}</p>
      </>
    ) : (
      <NewLayerGrid />
    );

  const soloed = layerSolo && masks.find((m) => m.id === layerSolo.layerId);
  const soloedComponent = soloed && soloed.subMasks.find((sub) => sub.id === layerSolo.componentId);
  const soloName = soloed
    ? soloedComponent
      ? `${soloed.name} · ${maskComponentLabel(t, soloedComponent, Boolean(soloed.invert))}`
      : soloed.name
    : '';
  return (
    <>
      <QuickLayerBar />
      {soloed && (
        <button
          type="button"
          className="studio-layer-solo-note"
          title={soloKey ? `${t('studio.develop.layers.soloEnd')} (${soloKey})` : t('studio.develop.layers.soloEnd')}
          onClick={() => setEditor({ layerSolo: null })}
        >
          <Eye size={12} aria-hidden="true" />
          <span>{t('studio.develop.layers.soloShowing', { name: soloName })}</span>
          <span className="studio-layer-solo-end">{t('studio.develop.layers.soloEnd')}</span>
        </button>
      )}
      <div ref={listRef} className="studio-layer-list" role="list" aria-label={t('studio.develop.layers.listAria')}>
        {[...masks].reverse().map((mask) => {
          const selected = layer?.id === mask.id;
          const unrendered = unrenderedIds.has(mask.id);
          const Icon = componentIcon(mask.subMasks[0]) ?? Layers;
          return (
            <Fragment key={mask.id}>
              <div
                role="listitem"
                data-layer-row={mask.id}
                className={`studio-layer ${selected ? 'is-selected' : ''} ${mask.visible ? '' : 'is-hidden'} ${
                  layerSolo ? (layerSolo.layerId === mask.id ? 'is-solo' : 'is-solo-muted') : ''
                } ${layerDrag?.id === mask.id ? 'is-dragged' : ''} ${
                  layerDrag?.target === mask.id && layerDrag.id !== mask.id
                    ? layerDrag.above
                      ? 'is-drop-before'
                      : 'is-drop-after'
                    : ''
                }`}
                title={t('studio.develop.layers.dragOrder')}
                onContextMenu={(e) => layerMenu(e, mask)}
                onPointerDown={(e) => pressLayer(e, mask)}
              >
                <button
                  className="studio-layer-name"
                  aria-label={t('studio.develop.layers.select', { name: mask.name })}
                  aria-current={selected ? 'true' : undefined}
                  onClick={() => selectLayer(mask)}
                  onDoubleClick={() => setRenaming(mask.id)}
                >
                  <MaskThumb
                    kind="layer"
                    url={thumbnails[mask.id]}
                    icon={Icon}
                    busy={mask.subMasks.some((sub) => Boolean(aiTasks[sub.id]))}
                  />
                  {mask.visible && layerSolo && layerSolo.layerId !== mask.id && (
                    <EyeOff className="studio-solo-muted-indicator" size={11} aria-hidden="true" />
                  )}
                  {renaming !== mask.id && <span className="studio-layer-label">{mask.name}</span>}
                  {slowReason(mask) && (
                    <span className="studio-mask-busy" title={slowReason(mask) ?? undefined}>
                      · {slowReason(mask)}
                    </span>
                  )}
                  {unrendered && (
                    <span
                      className="studio-layer-unrendered"
                      title={t('studio.develop.layers.notRenderedTitle', { limit: MAX_RENDERED_LAYERS })}
                    >
                      {t('studio.develop.layers.notRendered')}
                    </span>
                  )}
                </button>
                {renaming === mask.id && (
                  <input
                    autoFocus
                    aria-label={t('studio.develop.layers.nameOf', { name: mask.name })}
                    defaultValue={mask.name}
                    onPointerDown={(e) => e.stopPropagation()}
                    onBlur={(e) => renameLayer(mask.id, e.currentTarget.value)}
                    onKeyDown={(e) => {
                      e.stopPropagation();
                      if (e.key === 'Enter') renameLayer(mask.id, e.currentTarget.value);
                      if (e.key === 'Escape') setRenaming(null);
                    }}
                  />
                )}
                <EyeToggle
                  on={mask.visible}
                  className="studio-row-icon studio-layer-eye"
                  aria-label={t('studio.develop.layers.toggle', { name: mask.name })}
                  title={t('studio.develop.layers.eyeTitle', { alt: altKey })}
                  onClick={(e) => {
                    if (e.altKey) {
                      soloLayer(mask);
                      return;
                    }
                    // Showing a layer again counts against the rendered limit.
                    if (warnIfShowingRenders(mask.id)) return;
                    setAdjustments((prev) =>
                      keepWithinLayerLimit(prev, {
                        ...prev,
                        masks: prev.masks.map((m) => (m.id === mask.id ? { ...m, visible: !m.visible } : m))
                      })
                    );
                  }}
                />
                <button
                  className="studio-row-icon studio-row-delete"
                  aria-label={t('studio.develop.layers.delete', { name: mask.name })}
                  onClick={() => deleteLayer(mask.id)}
                >
                  <Trash2 size={12} />
                </button>
              </div>
              {selected && <StudioMaskComponents />}
            </Fragment>
          );
        })}
        <div role="listitem" className="studio-layer-background-item">
          <button
            className={`studio-layer studio-layer-background ${!layer ? 'is-selected' : ''} ${
              layerDrag && layerDrag.target === BACKGROUND_ROW ? 'is-drop-before' : ''
            }`}
            data-layer-row={BACKGROUND_ROW}
            aria-current={!layer ? 'true' : undefined}
            onClick={() => setEditor({ activeMaskContainerId: null, activeMaskId: null, layerSolo: null })}
          >
            <span className="studio-mask-thumb is-layer is-plain" aria-hidden="true">
              <Layers size={13} />
            </span>
            <span className="studio-layer-label">{t('studio.develop.layers.background')}</span>
            <span className="studio-layer-note">{t('studio.develop.layers.image')}</span>
          </button>
        </div>
      </div>
      {layer && (
        <div className="studio-layer-settings">
          <StudioMaskComponentSettings />
          <div className="studio-layer-settings-part" role="group" aria-label={layer.name}>
            <p className="studio-layer-settings-caption" aria-hidden="true">
              {layer.name}
            </p>
            <StudioLayerControls />
          </div>
        </div>
      )}
    </>
  );
}
