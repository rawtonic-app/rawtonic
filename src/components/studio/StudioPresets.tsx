import { useEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent, type PointerEvent } from 'react';
import { openDialog, saveDialog } from '../../utils/fileDialog';
import {
  ArrowDownAZ,
  Check,
  ChevronRight,
  FolderInput,
  FolderPlus,
  LayoutGrid,
  Plus,
  Sparkles,
  Star
} from 'lucide-react';
import { notify } from '../../activity/notify';
import { useTranslation } from 'react-i18next';
import { panelsShowReady, useEditorStore } from '../../store/useEditorStore';
import { useLibraryStore } from '../../store/useLibraryStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { openPasteTarget, useEditorActions } from '../../hooks/useEditorActions';
import { usePresets, type UserPreset } from '../../hooks/usePresets';
import { useContextMenu } from '../../context/ContextMenuContext';
import type { Preset } from '../ui/AppProperties';
import { ToolGroup } from './StudioDevelop';
import { amountLayers, blendPreset } from '../../utils/presetAmount';
import { loadBuiltinPresets, presetName, useBuiltinPresets } from '../../utils/builtinPresets';
import {
  initialAdjustmentsFor,
  normalizeLoadedAdjustments,
  promoteLookReading,
  withPresetVersions,
  type Adjustments
} from '../../utils/adjustments';
import { expressPastedSettings } from '../../utils/pastedVersions';
import { appliedStyleOf, revertStyle, withStyleAmount } from '../../utils/appliedStyle';
import { presetPreview, presetValues, toolPresetToSave } from './toolPresets';
import { presetDefaultItems } from './developDefaultsMenus';
import { noteTool } from '../contribute/usageStats';
import { contentKey, holdPresetThumbnails, usePresetThumbnails, type PresetTile } from './presetThumbnails';

type Entry = { folder: { id: string; name: string; builtin?: boolean } | null; presets: Preset[] };

const BUILTIN_FOLDER = 'builtin';
const FAVORITES_FOLDER = 'favorites';
const NO_FAVORITES: string[] = [];

/** Root presets first (as one unnamed group), then folders in their order. */
/** Rawtonic's own styles (`builtins`, names as shown) follow in their own
 * read-only folder; its tool presets are in the tools' preset menus. */
export function groupPresets(
  items: UserPreset[],
  query = '',
  builtins: { folderName: string; presets: Preset[]; nameOf(preset: Preset): string } | null = null,
  favorites: { folderName: string; ids: string[] } | null = null
): Entry[] {
  const needle = query.trim().toLowerCase();
  const match = (preset: Preset) =>
    (builtins && preset.builtin ? builtins.nameOf(preset) : preset.name).toLowerCase().includes(needle);
  const root: Preset[] = [];
  const folders: Entry[] = [];
  for (const item of items) {
    if (item.preset) {
      if (match(item.preset)) root.push(item.preset);
    } else if (item.folder) {
      const presets = item.folder.children.filter(match);
      if (presets.length || (!query.trim() && !item.folder.automatic))
        folders.push({ folder: { id: item.folder.id ?? '', name: item.folder.name ?? '' }, presets });
    }
  }
  if (builtins?.presets.length) {
    const presets = builtins.presets.filter((preset) => listedBuiltin(preset) && match(preset));
    if (presets.length || !needle)
      folders.push({ folder: { id: BUILTIN_FOLDER, name: builtins.folderName, builtin: true }, presets });
  }
  const groups = root.length ? [{ folder: null, presets: root }, ...folders] : folders;
  // Lightroom's Favorites: the starred presets (also built-in styles) on
  // top, in the order they were starred; one that is gone is left out.
  if (favorites?.ids.length) {
    const shown = new Map(groups.flatMap((group) => group.presets.map((preset) => [preset.id, preset] as const)));
    const presets = favorites.ids.flatMap((id) => shown.get(id) ?? []);
    if (presets.length)
      return [{ folder: { id: FAVORITES_FOLDER, name: favorites.folderName, builtin: true }, presets }, ...groups];
  }
  return groups;
}

/** Styles replace one another and a click on the applied one removes it;
 * presets of one tool's settings add to the photo's settings. */
const isStyle = (preset: Preset) => preset.presetType !== 'tool' && preset.presetType !== 'adaptive';
/** Built-ins the panel lists: styles and adaptive presets (tool presets
 * are in their tools' menus). */
const listedBuiltin = (preset: Preset) => preset.presetType === 'style' || preset.presetType === 'adaptive';

/** The photographs a click applies to: the selection (Capture One), else the open photo. */
function applyTargets() {
  const open = useEditorStore.getState().selectedImage?.path;
  const selected = useLibraryStore.getState().multiSelectedPaths;
  return selected.length > 1 ? selected : open ? [open] : [];
}

/** The open photo with `preset` as its hover preview and grid tile show it:
 * a style in place of the applied one (the applied one as it is), a tool
 * preset over the current settings. Null for a preset that needs the RAW
 * developed again (or new detections). */
export function presetPreviewOf(
  preset: Preset,
  current: Adjustments,
  image: { path: string; isRaw?: boolean }
): Adjustments | null {
  // An imported file whose settings are not an object: nothing to show.
  if (typeof preset.adjustments !== 'object' || preset.adjustments === null) return null;
  if (isStyle(preset) && appliedStyleOf(current)?.id === preset.id) return current;
  const reverted = isStyle(preset) ? revertStyle(current) : null;
  const base = reverted?.removed ? normalizeLoadedAdjustments(reverted.recipe, Boolean(image.isRaw)) : reverted?.recipe;
  return presetPreview(
    current,
    preset.adjustments,
    Boolean(image.isRaw),
    base && { base, style: true },
    openPasteTarget(image.path, base ?? current, Boolean(base))
  );
}

/** A preset's version for its cached tiles: its settings' content. */
const presetVersions = new WeakMap<object, string>();
function presetVersion(preset: Preset): string {
  const adjustments = preset.adjustments as unknown;
  // An imported file may hold anything: only objects are weak-map keys.
  if (typeof adjustments !== 'object' || adjustments === null) return contentKey(adjustments ?? null);
  let version = presetVersions.get(adjustments);
  if (!version) {
    version = contentKey(preset.adjustments);
    presetVersions.set(adjustments, version);
  }
  return version;
}

function NewPresetForm({
  folders,
  onSave,
  onCancel
}: {
  folders: { id: string; name: string }[];
  onSave(options: { name: string; folderId: string | null; style: boolean; crop: boolean; masks: boolean }): void;
  onCancel(): void;
}) {
  const { t } = useTranslation();
  const [name, setName] = useState('');
  const [folderId, setFolderId] = useState('');
  const [style, setStyle] = useState(false);
  const [crop, setCrop] = useState(false);
  const [masks, setMasks] = useState(false);
  const save = () => name.trim() && onSave({ name: name.trim(), folderId: folderId || null, style, crop, masks });
  return (
    <form
      className="studio-preset-form"
      aria-label={t('studio.presets.newPreset')}
      onSubmit={(e) => {
        e.preventDefault();
        save();
      }}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === 'Escape') {
          e.preventDefault();
          onCancel();
        }
      }}
    >
      <input
        className="studio-metadata-input"
        aria-label={t('studio.presets.form.nameAria')}
        placeholder={t('studio.presets.form.namePlaceholder')}
        autoFocus
        value={name}
        onChange={(e) => setName(e.target.value)}
      />
      <label className="studio-check">
        <input type="checkbox" checked={!style} onChange={(e) => setStyle(!e.target.checked)} />
        {t('studio.presets.form.onlyChanged')}
      </label>
      <label className="studio-check">
        <input type="checkbox" checked={crop} onChange={(e) => setCrop(e.target.checked)} />
        {t('studio.presets.form.crop')}
      </label>
      <label className="studio-check">
        <input type="checkbox" checked={masks} onChange={(e) => setMasks(e.target.checked)} />
        {t('studio.presets.form.masks')}
      </label>
      {folders.length > 0 && (
        <select
          aria-label={t('studio.presets.form.folderAria')}
          value={folderId}
          onChange={(e) => setFolderId(e.target.value)}
        >
          <option value="">{t('studio.presets.noFolder')}</option>
          {folders.map((folder) => (
            <option key={folder.id} value={folder.id}>
              {folder.name}
            </option>
          ))}
        </select>
      )}
      <div className="studio-preset-form-actions">
        <button type="button" onClick={onCancel}>
          {t('studio.presets.cancel')}
        </button>
        <button type="submit" disabled={!name.trim()}>
          {t('studio.presets.form.save')}
        </button>
      </div>
    </form>
  );
}

/** Lightroom's Presets panel / Capture One's Styles and Presets: presets by
 * folder, a click applies one to the open photo or the selection, "+" saves
 * the current settings, the context menu renames, updates or deletes. */
const currentAdjustments = () => useEditorStore.getState().adjustments;

export default function StudioPresets() {
  const { t } = useTranslation();
  const selectedImage = useEditorStore((s) => s.selectedImage);
  const selectionSize = useLibraryStore((s) => s.multiSelectedPaths.length);
  const { applyAdjustmentsToPaths, setAdjustments } = useEditorActions();
  const {
    presets,
    addPreset,
    deleteItem,
    renameItem,
    overwritePreset,
    duplicatePreset,
    importPresetsFromFiles,
    exportPresetsToFile,
    addFolder,
    movePreset,
    sortAllPresetsAlphabetically,
    isLoading
  } = usePresets(currentAdjustments, Boolean(selectedImage?.isRaw), selectedImage?.width, selectedImage?.height);
  const newPresetButton = useRef<HTMLButtonElement>(null);
  const newFolderButton = useRef<HTMLButtonElement>(null);
  // Lightroom's and Capture One's preview: hovering a preset shows the open
  // photo with it in the viewer, without applying it.
  const hoverTimer = useRef<number | null>(null);
  const previewing = useRef(false);
  const endPreview = () => {
    if (hoverTimer.current) window.clearTimeout(hoverTimer.current);
    hoverTimer.current = null;
    if (previewing.current) {
      previewing.current = false;
      useEditorStore.getState().setEditor({ previewOverride: null });
    }
  };
  const startPreview = (preset: Preset) => {
    if (hoverTimer.current) window.clearTimeout(hoverTimer.current);
    hoverTimer.current = window.setTimeout(() => {
      const { selectedImage: image, adjustments: current, setEditor } = useEditorStore.getState();
      if (!image?.isReady) return;
      // A style shows in place of the applied one; the applied one as it is.
      if (isStyle(preset) && appliedStyleOf(current)?.id === preset.id) return endPreview();
      const previewed = presetPreviewOf(preset, current, image);
      if (!previewed) return endPreview();
      previewing.current = true;
      setEditor({ previewOverride: previewed });
    }, 120);
  };
  useEffect(() => endPreview, []);
  // Lightroom's Amount of a tool preset just applied to the open photo, with
  // the settings it had before (a style's is in the photo's recipe).
  const [amount, setAmount] = useState<{
    path: string;
    preset: Preset;
    base: Record<string, unknown>;
    /** What the preset's versions were decided on when it was applied (`openPasteTarget`). */
    target: { recipe: Partial<Adjustments>; isNew: boolean };
    value: number;
    /** The preset's layers Amount 0 hid (`amountLayers`): shown again above 0. */
    hidden?: Set<string>;
  } | null>(null);
  const { showContextMenu } = useContextMenu();
  const [query, setQuery] = useState('');
  const [creating, setCreating] = useState(false);
  const [renaming, setRenaming] = useState<string | null>(null);
  // The group whose entry of a preset is renamed: a favourite shows twice
  // (Favorites and its own group), and only the entry clicked is edited.
  const [renamingIn, setRenamingIn] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<Preset | null>(null);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  // The open photo's last applied style (`appliedStyle` in its recipe).
  const appliedStyle = useEditorStore((s) => appliedStyleOf(s.adjustments));
  // Rawtonic's own presets, unless hidden in Preferences.
  const showBuiltins = useSettingsStore((s) => s.appSettings?.showBuiltinPresets !== false);
  const builtins = useBuiltinPresets((s) => s.presets);
  const builtinStyles = builtins.filter(listedBuiltin).length;
  useEffect(() => {
    void loadBuiltinPresets();
  }, []);
  const favoriteIds = useSettingsStore((s) => s.appSettings?.favoritePresets) ?? NO_FAVORITES;
  const toggleFavorite = (preset: Preset) => {
    const { appSettings, handleSettingsChange } = useSettingsStore.getState();
    if (!appSettings) return;
    const ids = appSettings.favoritePresets ?? [];
    void handleSettingsChange({
      ...appSettings,
      favoritePresets: ids.includes(preset.id) ? ids.filter((id) => id !== preset.id) : [...ids, preset.id]
    });
  };
  const groups = useMemo(
    () =>
      groupPresets(
        presets,
        query,
        showBuiltins
          ? {
              folderName: t('studio.presets.builtinFolder'),
              presets: builtins,
              nameOf: (preset) => presetName(t, preset)
            }
          : null,
        { folderName: t('studio.presets.favorites'), ids: favoriteIds }
      ),
    [presets, query, showBuiltins, builtins, t, favoriteIds]
  );
  const folders = groups.flatMap((group) => (group.folder && !group.folder.builtin ? [group.folder] : []));
  const count = presets.reduce((n, item) => n + (item.preset ? 1 : (item.folder?.children.length ?? 0)), 0);
  const ready = Boolean(selectedImage?.isReady);
  const stylePreset = useMemo(() => {
    if (!appliedStyle) return null;
    const own = presets.flatMap((item) => (item.preset ? [item.preset] : (item.folder?.children ?? [])));
    return [...own, ...builtins].find((preset) => preset.id === appliedStyle.id) ?? null;
  }, [appliedStyle, presets, builtins]);
  // Controls keep their look while the next photograph loads.
  const panelsReady = useEditorStore(panelsShowReady);
  // A pointer held on Amount: preset tiles wait until it comes up (anywhere).
  const holdTiles = (e: PointerEvent<HTMLInputElement>) => {
    if (e.button !== 0) return;
    const release = holdPresetThumbnails();
    const end = () => {
      window.removeEventListener('pointerup', end, true);
      window.removeEventListener('pointercancel', end, true);
      window.removeEventListener('blur', end);
      release();
    };
    window.addEventListener('pointerup', end, true);
    window.addEventListener('pointercancel', end, true);
    window.addEventListener('blur', end);
  };
  // List (default) or a grid of the open photo with each preset; remembered.
  const layout = useSettingsStore((s) => (s.appSettings?.presetLayout === 'grid' ? 'grid' : 'list'));
  const setLayout = (next: 'list' | 'grid') => {
    const { appSettings, handleSettingsChange } = useSettingsStore.getState();
    if (appSettings) void handleSettingsChange({ ...appSettings, presetLayout: next });
  };
  const [panelOpen, setPanelOpen] = useState(false);
  const imagePath = selectedImage?.path;
  const imageIsRaw = Boolean(selectedImage?.isRaw);
  const gridTiles = useMemo<PresetTile[]>(() => {
    const tiles = new Map<string, PresetTile>();
    for (const group of groups) {
      if (group.folder && !query.trim() && collapsed.has(group.folder.id)) continue;
      for (const preset of group.presets)
        if (!tiles.has(preset.id))
          tiles.set(preset.id, {
            key: preset.id,
            version: presetVersion(preset),
            previewOf: (recipe) =>
              imagePath ? presetPreviewOf(preset, recipe, { path: imagePath, isRaw: imageIsRaw }) : null
          });
    }
    return [...tiles.values()];
  }, [groups, query, collapsed, imagePath, imageIsRaw]);
  // Every rendered cell (a favourite has two): the observer watches each.
  const cellsKey = groups
    .flatMap((group) =>
      group.folder && !query.trim() && collapsed.has(group.folder.id)
        ? []
        : group.presets.map((preset) => `${group.folder?.id ?? ''}/${preset.id}`)
    )
    .join('|');
  const thumbnails = usePresetThumbnails(
    layout === 'grid' && panelOpen,
    imagePath,
    gridTiles,
    `${cellsKey}#${renaming ?? ''}`
  );

  const apply = (preset: Preset) => {
    endPreview();
    const targets = applyTargets();
    if (!targets.length || !ready) return;
    const open = selectedImage?.path;
    const values = withPresetVersions(structuredClone(preset.adjustments));
    if (isStyle(preset)) {
      // The open photo decides, as its list shows: the applied style comes
      // off every photo it is the last applied style of; another style
      // replaces each photo's own last one.
      setAmount(null);
      const remove = appliedStyleOf(currentAdjustments())?.id === preset.id;
      applyAdjustmentsToPaths(remove ? {} : values, targets, { style: { id: preset.id, remove } });
      if (!remove) noteTool('presets');
      return;
    }
    setAmount(
      targets.length === 1 && targets[0] === open && open
        ? {
            path: open,
            preset,
            base: structuredClone(currentAdjustments()) as unknown as Record<string, unknown>,
            target: openPasteTarget(open, currentAdjustments()),
            value: 100
          }
        : null
    );
    applyAdjustmentsToPaths(values, targets);
    noteTool('presets');
  };
  // A style's Amount (in its record): each of its settings still the
  // style's blended from the photo without it; settings the user changed
  // since stay the user's.
  const changeStyleAmount = (value: number) => {
    const current = currentAdjustments();
    const style = appliedStyleOf(current);
    if (!style || !stylePreset || stylePreset.id !== style.id) return;
    // Blended from the editor's values where the photo had none before.
    const { recipe: without, removed } = revertStyle(current);
    // In this photo's responses, as applying the style wrote them (pastedVersions.ts).
    const values = expressPastedSettings(presetValues(stylePreset.adjustments), {
      recipe: without,
      isRaw: Boolean(selectedImage?.isRaw),
      replaceLayers: false,
      mergeGroups: true
    });
    const base = removed ? normalizeLoadedAdjustments(without, Boolean(selectedImage?.isRaw)) : without;
    // A slider inside a group the photo has only partly (an HSL colour, a
    // grading range) blends from its default.
    const defaults = initialAdjustmentsFor(Boolean(selectedImage?.isRaw));
    // On the photo without the style with its old look's reading moved where
    // that renders alike, as applying the style does (`pastedOpen`).
    setAdjustments(() => withStyleAmount(current, promoteLookReading(base), values, value, defaults));
  };
  const changeAmount = (value: number) => {
    if (!amount || amount.path !== selectedImage?.path) return;
    let hidden = amount.hidden;
    const values = expressPastedSettings(presetValues(amount.preset.adjustments), {
      ...amount.target,
      isRaw: Boolean(selectedImage?.isRaw),
      replaceLayers: false
    });
    // The preset's layers stay on the photo as applying it joined them,
    // with their detections; Amount scales each one's settings from
    // neutral (Lightroom's adaptive Amount). The photo's other settings and
    // layers stay as they are now (edits made since the preset included).
    const presetLayers = values.masks;
    delete values.masks;
    const layers = presetLayers
      ? amountLayers(currentAdjustments().masks, presetLayers, value / 100, amount.hidden)
      : null;
    if (layers) hidden = layers.hidden;
    setAmount({ ...amount, value, hidden });
    const blended = blendPreset(amount.base, values as unknown as Record<string, unknown>, value / 100);
    setAdjustments(
      (current) => ({ ...current, ...blended, ...(layers ? { masks: layers.layers } : {}) }) as typeof current
    );
  };
  const exportPreset = async (preset: Preset) => {
    const path = await saveDialog({
      title: t('studio.presets.exportTitle', { name: preset.name }),
      purpose: 'presets',
      defaultPath: `${preset.name}.rrpreset`,
      filters: [{ name: t('studio.presets.fileType'), extensions: ['rrpreset'] }]
    });
    if (typeof path !== 'string') return;
    try {
      await exportPresetsToFile([{ preset }], path);
      notify.success(t('studio.presets.toasts.exported', { name: preset.name }));
    } catch (error) {
      notify.error(t('studio.presets.toasts.exportFailed', { error: String(error) }));
    }
  };
  const menu = (e: MouseEvent, preset: Preset, groupKey: string) => {
    e.preventDefault();
    endPreview();
    // Built-ins are read-only; they can be a develop default.
    if (preset.builtin) {
      // An adaptive preset is AI layers only, which a default never holds.
      if (preset.presetType === 'adaptive') return;
      showContextMenu(e.clientX, e.clientY, presetDefaultItems(preset, presetName(t, preset)).slice(1));
      return;
    }
    showContextMenu(e.clientX, e.clientY, [
      {
        label: t('studio.presets.menu.rename'),
        onClick: () => {
          setRenamingIn(groupKey);
          setRenaming(preset.id);
        }
      },
      {
        label: t('studio.presets.menu.update'),
        disabled: !ready,
        onClick: () =>
          overwritePreset(
            preset.id,
            preset.toolKeys
              ? toolPresetToSave(currentAdjustments(), preset.toolKeys, Boolean(selectedImage?.isRaw))
              : undefined
          )
      },
      { label: t('studio.presets.menu.duplicate'), onClick: () => duplicatePreset(preset.id) },
      {
        label: t('studio.presets.menu.moveTo'),
        disabled: folders.length === 0,
        submenu: [
          { label: t('studio.presets.noFolder'), onClick: () => movePreset(preset.id, null) },
          ...folders.map((folder) => ({ label: folder.name, onClick: () => movePreset(preset.id, folder.id) }))
        ]
      },
      { label: t('studio.presets.menu.export'), onClick: () => void exportPreset(preset) },
      { label: t('studio.presets.menu.delete'), onClick: () => setDeleting(preset) },
      ...presetDefaultItems(preset, presetName(t, preset))
    ]);
  };
  // Lightroom's preset groups / Capture One's style folders.
  const [folderNaming, setFolderNaming] = useState(false);
  const [deletingFolder, setDeletingFolder] = useState<{ id: string; name: string; size: number } | null>(null);
  const folderMenu = (e: MouseEvent, folder: { id: string; name: string }, size: number) => {
    e.preventDefault();
    const item = presets.find((p) => p.folder?.id === folder.id);
    showContextMenu(e.clientX, e.clientY, [
      { label: t('studio.presets.menu.rename'), onClick: () => setRenaming(folder.id) },
      {
        label: t('studio.presets.menu.export'),
        disabled: !item,
        onClick: async () => {
          const path = await saveDialog({
            title: t('studio.presets.exportTitle', { name: folder.name }),
            purpose: 'presets',
            defaultPath: `${folder.name}.rrpreset`,
            filters: [{ name: t('studio.presets.fileType'), extensions: ['rrpreset'] }]
          });
          if (typeof path !== 'string' || !item) return;
          try {
            await exportPresetsToFile([item], path);
            notify.success(t('studio.presets.toasts.exported', { name: folder.name }));
          } catch (error) {
            notify.error(t('studio.presets.toasts.exportFailed', { error: String(error) }));
          }
        }
      },
      { label: t('studio.presets.menu.delete'), onClick: () => setDeletingFolder({ ...folder, size }) }
    ]);
  };
  // Lightroom presets (.xmp, .lrtemplate), Capture One styles (.costyle,
  // translated into Rawtonic's tools) and Rawtonic's own files.
  const importFiles = async () => {
    const chosen = await openDialog({
      multiple: true,
      title: t('studio.presets.importTitle'),
      purpose: 'presets',
      filters: [
        {
          name: t('studio.presets.importFilter'),
          extensions: ['rrpreset', 'xmp', 'lrtemplate', 'costyle']
        }
      ]
    });
    const paths = Array.isArray(chosen) ? chosen : chosen ? [chosen] : [];
    if (!paths.length) return;
    try {
      const { failures, untranslated = [] } = await importPresetsFromFiles(paths);
      const imported = paths.length - failures.length;
      if (failures.length)
        notify.warn(
          t('studio.presets.toasts.importedWithFailures', {
            imported,
            failed: failures.length,
            files: failures.map((f) => f.fileName).join(', ')
          })
        );
      else notify.success(t('studio.presets.toasts.imported', { count: imported }));
      // What the translation left out, per file, so a look that comes over
      // only partly is not mistaken for a faithful one.
      const omitted = untranslated
        .map((file) => ({
          ...file,
          settings: file.settings.filter((code) => code !== 'shadowsBeyondReach')
        }))
        .filter(({ settings }) => settings.length > 0);
      if (omitted.length)
        notify.info(
          t('studio.presets.toasts.untranslated', {
            files: omitted
              .map(
                ({ fileName, settings, profile }) =>
                  `${fileName}: ${settings
                    .map((code) =>
                      code === 'profile' && profile
                        ? t('studio.presets.untranslated.profileNamed', { name: profile })
                        : t(`studio.presets.untranslated.${code}`, { defaultValue: code })
                    )
                    .join(', ')}`
              )
              .join(' · ')
          }),
          { autoClose: 12000 }
        );
      const limitedShadows = untranslated.filter(({ settings }) => settings.includes('shadowsBeyondReach'));
      if (limitedShadows.length)
        notify.info(
          limitedShadows
            .map(({ fileName }) => `${fileName}: ${t('studio.presets.untranslated.shadowsBeyondReach')}`)
            .join(' · '),
          { autoClose: 12000 }
        );
    } catch (error) {
      notify.error(t('studio.presets.toasts.importFailed', { error: String(error) }));
    }
  };
  const renameKeys = (e: KeyboardEvent<HTMLInputElement>, preset: Preset) => {
    e.stopPropagation();
    if (e.key === 'Enter') {
      const name = e.currentTarget.value.trim();
      if (name && name !== preset.name) renameItem(preset.id, name);
      setRenaming(null);
    } else if (e.key === 'Escape') setRenaming(null);
  };

  const presetEntry = (preset: Preset, key: string, tile: boolean) => {
    if (renaming === preset.id && renamingIn === key)
      return (
        <input
          key={preset.id}
          className="studio-metadata-input"
          aria-label={t('studio.presets.renameAria', { name: preset.name })}
          defaultValue={preset.name}
          autoFocus
          onKeyDown={(e) => renameKeys(e, preset)}
          onBlur={() => setRenaming(null)}
        />
      );
    const applied = isStyle(preset) && appliedStyle?.id === preset.id;
    const hint = applied
      ? t('studio.presets.appliedStyle')
      : preset.builtin
        ? t('studio.presets.appliesBuiltin')
        : preset.presetType === 'tool'
          ? t('studio.presets.appliesSaved')
          : t('studio.presets.appliesAll');
    const name = presetName(t, preset);
    const favourite = favoriteIds.includes(preset.id);
    const thumbnail = tile ? thumbnails.get(preset.id) : undefined;
    return (
      <div
        key={preset.id}
        className={tile ? 'studio-preset-cell' : 'studio-preset-row'}
        data-preset-tile={tile ? preset.id : undefined}
      >
        <button
          className={`${tile ? 'studio-preset-tile' : `studio-preset ${key ? 'is-nested' : ''}`} ${applied ? 'is-applied' : ''}`}
          disabled={!panelsReady}
          aria-pressed={isStyle(preset) ? applied : undefined}
          aria-label={tile ? name : undefined}
          title={tile ? `${name}\n${hint}` : hint}
          onClick={() => apply(preset)}
          onContextMenu={(e) => menu(e, preset, key)}
          onMouseEnter={() => startPreview(preset)}
          onMouseLeave={endPreview}
        >
          {tile && (
            <span
              className={`studio-preset-thumb ${thumbnail === false ? 'is-unavailable' : ''}`}
              title={thumbnail === false ? t('studio.presets.noThumbnail') : undefined}
            >
              {thumbnail ? <img src={thumbnail} alt="" draggable={false} /> : null}
            </span>
          )}
          {tile ? (
            <span className="studio-preset-tile-name">
              {isStyle(preset) && <Sparkles size={10} aria-label={t('studio.presets.style')} />}
              <span>{name}</span>
            </span>
          ) : (
            <>
              {isStyle(preset) && <Sparkles size={10} aria-label={t('studio.presets.style')} />}
              <span>{name}</span>
            </>
          )}
          {applied && <Check size={11} className="studio-preset-applied-mark" data-applied-mark aria-hidden />}
        </button>
        {/* Lightroom's favourites: shown on hover, always once on. */}
        <button
          type="button"
          className={`studio-preset-star ${favourite ? 'is-on' : ''}`}
          aria-pressed={favourite}
          aria-label={t(favourite ? 'studio.presets.favoriteRemove' : 'studio.presets.favoriteAdd')}
          title={t(favourite ? 'studio.presets.favoriteRemove' : 'studio.presets.favoriteAdd')}
          onClick={() => toggleFavorite(preset)}
        >
          <Star size={11} fill={favourite ? 'currentColor' : 'none'} />
        </button>
      </div>
    );
  };

  return (
    <ToolGroup
      title="Styles & presets"
      label={t('studio.presets.title')}
      open={false}
      onOpenChange={setPanelOpen}
      actions={
        <>
          {/* On (pressed, so it stays in the header at rest): thumbnails of
              the open photo; off: the list (default). */}
          <button
            type="button"
            title={t('studio.presets.showGrid')}
            aria-label={t('studio.presets.showGrid')}
            aria-pressed={layout === 'grid'}
            onClick={(e) => {
              e.preventDefault();
              const details = e.currentTarget.closest('details');
              if (details) details.open = true;
              setLayout(layout === 'grid' ? 'list' : 'grid');
            }}
          >
            <LayoutGrid size={12} />
          </button>
          <button
            type="button"
            title={t('studio.presets.importButtonTitle')}
            aria-label={t('studio.presets.importButton')}
            onClick={(e) => {
              e.preventDefault();
              void importFiles();
            }}
          >
            <FolderInput size={12} />
          </button>
          <button
            type="button"
            title={t('studio.presets.newFolderTitle')}
            aria-label={t('studio.presets.newFolder')}
            ref={newFolderButton}
            onClick={(e) => {
              e.preventDefault();
              const details = e.currentTarget.closest('details');
              if (details) details.open = true;
              setFolderNaming(true);
            }}
          >
            <FolderPlus size={12} />
          </button>
          <button
            type="button"
            title={t('studio.presets.sortTitle')}
            aria-label={t('studio.presets.sort')}
            disabled={count === 0}
            onClick={(e) => {
              e.preventDefault();
              sortAllPresetsAlphabetically();
            }}
          >
            <ArrowDownAZ size={12} />
          </button>
          <button
            type="button"
            title={t('studio.presets.newPresetTitle')}
            aria-label={t('studio.presets.newPreset')}
            ref={newPresetButton}
            disabled={!panelsReady}
            onClick={(e) => {
              e.preventDefault();
              const details = e.currentTarget.closest('details');
              if (details) details.open = true;
              setCreating(true);
            }}
          >
            <Plus size={12} />
          </button>
        </>
      }
    >
      {creating && (
        <NewPresetForm
          folders={folders}
          onCancel={() => {
            setCreating(false);
            newPresetButton.current?.focus();
          }}
          onSave={({ name, folderId, style, crop, masks }) => {
            addPreset(name, folderId, masks, crop, style ? 'style' : 'tool');
            setCreating(false);
          }}
        />
      )}
      {folderNaming && (
        <input
          className="studio-metadata-input"
          aria-label={t('studio.presets.folderName')}
          placeholder={t('studio.presets.folderName')}
          autoFocus
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === 'Enter') {
              const name = e.currentTarget.value.trim();
              if (name) addFolder(name);
              setFolderNaming(false);
            } else if (e.key === 'Escape') {
              e.preventDefault();
              setFolderNaming(false);
              newFolderButton.current?.focus();
            }
          }}
          onBlur={() => setFolderNaming(false)}
        />
      )}
      {deletingFolder && (
        <div
          className="studio-inline studio-preset-confirm"
          role="alertdialog"
          aria-label={t('studio.presets.deleteFolder')}
        >
          <span>
            {deletingFolder.size
              ? t('studio.presets.deleteFolderWithPresets', {
                  name: deletingFolder.name,
                  count: deletingFolder.size
                })
              : t('studio.presets.deleteConfirm', { name: deletingFolder.name })}
          </span>
          <span>
            <button onClick={() => setDeletingFolder(null)}>{t('studio.presets.cancel')}</button>
            <button
              onClick={() => {
                deleteItem(deletingFolder.id);
                setDeletingFolder(null);
              }}
            >
              {t('studio.presets.delete')}
            </button>
          </span>
        </div>
      )}
      {deleting && (
        <div
          className="studio-inline studio-preset-confirm"
          role="alertdialog"
          aria-label={t('studio.presets.deletePreset')}
        >
          <span>{t('studio.presets.deleteConfirm', { name: deleting.name })}</span>
          <span>
            <button onClick={() => setDeleting(null)}>{t('studio.presets.cancel')}</button>
            <button
              onClick={() => {
                deleteItem(deleting.id);
                setDeleting(null);
              }}
            >
              {t('studio.presets.delete')}
            </button>
          </span>
        </div>
      )}
      {count + (showBuiltins ? builtinStyles : 0) > 10 && (
        <input
          className="studio-metadata-input studio-preset-search"
          aria-label={t('studio.presets.find')}
          placeholder={t('studio.presets.find')}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => e.stopPropagation()}
        />
      )}
      {selectionSize > 1 && count + (showBuiltins ? builtinStyles : 0) > 0 && (
        <p className="studio-metadata-note">{t('studio.presets.appliesToSelection', { count: selectionSize })}</p>
      )}
      {/* One Amount row, always in its place (Lightroom): greyed out until a
          preset is applied to the open photo, so applying one never moves
          the list under the pointer. */}
      {!(amount && amount.path === selectedImage?.path) && !(appliedStyle && stylePreset) && (
        <label className="studio-preset-amount is-idle" title={t('studio.presets.amountIdleHint')}>
          <span>{t('studio.presets.amountIdle')}</span>
          <input
            className="adjustment-track"
            type="range"
            min={0}
            max={100}
            aria-label={t('studio.presets.amount')}
            value={100}
            disabled
            readOnly
          />
          <output>–</output>
        </label>
      )}
      {!(amount && amount.path === selectedImage?.path) && appliedStyle && stylePreset && (
        <label className="studio-preset-amount">
          <span>{presetName(t, stylePreset)}</span>
          <input
            className="adjustment-track"
            type="range"
            min={0}
            max={100}
            step={1}
            aria-label={t('studio.presets.amount')}
            value={appliedStyle.amount}
            disabled={!panelsReady}
            onPointerDown={holdTiles}
            onChange={(e) => changeStyleAmount(Number(e.target.value))}
            onKeyDown={(e) => e.stopPropagation()}
          />
          <output>{appliedStyle.amount}%</output>
        </label>
      )}
      {amount && amount.path === selectedImage?.path && (
        <label className="studio-preset-amount">
          <span>{presetName(t, amount.preset)}</span>
          <input
            className="adjustment-track"
            type="range"
            min={0}
            max={100}
            step={1}
            aria-label={t('studio.presets.amount')}
            value={amount.value}
            onPointerDown={holdTiles}
            onChange={(e) => changeAmount(Number(e.target.value))}
            onKeyDown={(e) => e.stopPropagation()}
          />
          <output>{amount.value}%</output>
        </label>
      )}
      <div className="studio-presets" role="list">
        {!isLoading && count === 0 && !creating && !query.trim() && (
          <div role="listitem">
            <p className="studio-help">{t('studio.presets.empty')}</p>
          </div>
        )}
        {groups.map((group) => {
          const key = group.folder?.id ?? '';
          const open = !group.folder || query.trim() !== '' || !collapsed.has(key);
          return (
            <div
              key={key}
              role="listitem"
              className={key === FAVORITES_FOLDER ? 'studio-preset-group-favorites' : undefined}
            >
              {group.folder && renaming === group.folder.id ? (
                <input
                  className="studio-metadata-input"
                  aria-label={t('studio.presets.renameAria', { name: group.folder.name })}
                  defaultValue={group.folder.name}
                  autoFocus
                  onKeyDown={(e) => {
                    e.stopPropagation();
                    if (e.key === 'Enter') {
                      const name = e.currentTarget.value.trim();
                      if (name && group.folder && name !== group.folder.name) renameItem(group.folder.id, name);
                      setRenaming(null);
                    } else if (e.key === 'Escape') setRenaming(null);
                  }}
                  onBlur={() => setRenaming(null)}
                />
              ) : (
                group.folder && (
                  <button
                    className={`studio-preset-folder ${open ? 'is-open' : ''}`}
                    aria-expanded={open}
                    onContextMenu={(e) =>
                      group.folder?.builtin
                        ? e.preventDefault()
                        : group.folder && folderMenu(e, group.folder, group.presets.length)
                    }
                    onClick={() =>
                      setCollapsed((previous) => {
                        const next = new Set(previous);
                        if (next.has(key)) next.delete(key);
                        else next.add(key);
                        return next;
                      })
                    }
                  >
                    <ChevronRight size={11} />
                    {group.folder.name}
                    <small>{group.presets.length}</small>
                  </button>
                )
              )}
              {open && layout === 'list' && group.presets.map((preset) => presetEntry(preset, key, false))}
              {open && layout === 'grid' && group.presets.length > 0 && (
                <div className="studio-preset-tiles">
                  {group.presets.map((preset) => presetEntry(preset, key, true))}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </ToolGroup>
  );
}
