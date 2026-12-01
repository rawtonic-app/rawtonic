import { create } from 'zustand';
import { Panel } from '../components/ui/AppProperties';
import { useEditorStore } from '../store/useEditorStore';
import { useUIStore } from '../store/useUIStore';

/** Scopes limited to a layer (VSC1): which layer's mask the histogram and
 * the scopes count, each pixel as much as the mask covers it. By default
 * the layer selected while the layer tools are open; a click on its name
 * pins it, so the scopes keep describing it under other tools until it is
 * clicked again; "Whole photo" turns the limit off. View state of the
 * session, never in the recipe. */
interface ScopeLayerState {
  /** The pinned layer of a photo. */
  pinned: { path: string; id: string } | null;
  /** The scopes describe the whole photo whatever layer is selected. */
  wholePhoto: boolean;
  pin(path: string, id: string): void;
  unpin(): void;
  setWholePhoto(wholePhoto: boolean): void;
}

export const useScopeLayerStore = create<ScopeLayerState>((set) => ({
  pinned: null,
  wholePhoto: false,
  pin: (path, id) => set({ pinned: { path, id }, wholePhoto: false }),
  unpin: () => set({ pinned: null }),
  setWholePhoto: (wholePhoto) => set({ wholePhoto })
}));

export interface LayerRef {
  id: string;
  name: string;
}

type EditorPart = Pick<
  ReturnType<typeof useEditorStore.getState>,
  'selectedImage' | 'adjustments' | 'activeMaskContainerId'
>;

/** The layer selected in the layer tools, if they are open. */
export function selectedLayer(editor: EditorPart, activePanel: Panel | null | undefined): LayerRef | null {
  if (activePanel !== Panel.Masks) return null;
  const layer = (editor.adjustments?.masks ?? []).find((m) => m.id === editor.activeMaskContainerId);
  return layer ? { id: layer.id, name: layer.name } : null;
}

/** The pinned layer of the shown photo, if it still exists. */
export function pinnedLayer(editor: EditorPart, layer: Pick<ScopeLayerState, 'pinned'>): LayerRef | null {
  const path = editor.selectedImage?.path;
  if (!path || layer.pinned?.path !== path) return null;
  const found = (editor.adjustments?.masks ?? []).find((m) => m.id === layer.pinned?.id);
  return found ? { id: found.id, name: found.name } : null;
}

/** The layer the scopes count: none with "Whole photo", else the pinned
 * one, else the one selected in the layer tools. */
export function scopeLayerOf(
  editor: EditorPart,
  activePanel: Panel | null | undefined,
  layer: Pick<ScopeLayerState, 'pinned' | 'wholePhoto'>
): LayerRef | null {
  if (layer.wholePhoto) return null;
  return pinnedLayer(editor, layer) ?? selectedLayer(editor, activePanel);
}

/** What the layer chip shows: the layer a pin would keep or keeps (pinned
 * first), whether it is pinned, and the layer the scopes count now. */
export function useScopeLayer() {
  const selectedImage = useEditorStore((s) => s.selectedImage);
  const adjustments = useEditorStore((s) => s.adjustments);
  const activeMaskContainerId = useEditorStore((s) => s.activeMaskContainerId);
  const activePanel = useUIStore((s) => s.activePanel);
  const pinned = useScopeLayerStore((s) => s.pinned);
  const wholePhoto = useScopeLayerStore((s) => s.wholePhoto);
  const editor = { selectedImage, adjustments, activeMaskContainerId };
  const kept = pinnedLayer(editor, { pinned });
  return {
    candidate: kept ?? selectedLayer(editor, activePanel),
    pinned: kept !== null,
    wholePhoto,
    counted: scopeLayerOf(editor, activePanel, { pinned, wholePhoto })
  };
}
