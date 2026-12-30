import { useEffect, useCallback } from 'react';
import { create } from 'zustand';
import { invoke } from '@tauri-apps/api/core';
import debounce from 'lodash.debounce';
import {
  Adjustments,
  COPYABLE_ADJUSTMENT_KEYS,
  ADJUSTMENT_GROUPS,
  initialAdjustmentsFor,
  sameAdjustmentValue,
  withAiDenoiseVersion,
  withBwVersion,
  withColourVersions,
  withDetailVersions,
  withWhiteBalanceVersions,
  withVibranceVersion,
  withGrainVersion,
  withLumaNoiseVersion,
  withLutVersion,
  withManualCaVersion,
  withPortableWhites,
  withSharpenVersion
} from '../utils/adjustments';
import { Folder, Invokes, Preset } from '../components/ui/AppProperties';
import { frameDrawnMasks } from '../utils/maskGeometry';
import { presetToSave } from '../utils/settingsClipboard';
import { libraryChanges, onPresetsBeforeFlush, savePresets, setPresetsUnread } from '../store/libraryFiles';

/** The settings a preset takes from `current`: the copyable keys (masks and
 * geometry only when asked), for a tool preset only those that differ from
 * `defaults`. The sharpening response is left out here: it goes along only
 * with sharpening values (`withSharpenVersion`), never on its own, so an
 * exposure preset never switches a photo's sharpening. */
export function collectPresetAdjustments(
  current: Partial<Adjustments>,
  defaults: Partial<Adjustments>,
  {
    includeMasks,
    includeCropTransform,
    presetType,
    isRaw = false
  }: {
    includeMasks: boolean;
    includeCropTransform: boolean;
    presetType: 'tool' | 'style';
    /** `current` is a RAW file's recipe (Blacks carried as their amount). */
    isRaw?: boolean;
  }
): Partial<Adjustments> {
  const GEOMETRY_KEYS = ADJUSTMENT_GROUPS.geometry.flatMap((group) => group.keys);
  const MASK_KEYS = ADJUSTMENT_GROUPS.masks.flatMap((group) => group.keys);
  const presetAdjustments: Partial<Adjustments> = {};
  for (const key of COPYABLE_ADJUSTMENT_KEYS) {
    if (!includeMasks && MASK_KEYS.includes(key)) continue;
    if (!includeCropTransform && GEOMETRY_KEYS.includes(key)) continue;
    if (
      key === 'perspectiveFocalLength' ||
      key === 'sharpenVersion' ||
      key === 'lumaNoiseVersion' ||
      key === 'grainVersion' ||
      key === 'clarityVersion' ||
      key === 'temperatureVersion' ||
      key === 'tintVersion' ||
      key === 'vibranceVersion' ||
      key === 'structureVersion' ||
      key === 'dehazeVersion' ||
      key === 'bwVersion' ||
      key === 'hslVersion' ||
      key === 'colorGradingVersion'
    )
      continue;
    if (!Object.prototype.hasOwnProperty.call(current, key)) continue;
    const currentValue = current[key as keyof Adjustments];
    if (presetType === 'tool' && sameAdjustmentValue(currentValue, defaults[key as keyof Adjustments])) continue;
    presetAdjustments[key] = currentValue;
  }
  // A saved LUT keeps its reading, also the new-edit default a tool preset
  // leaves out above.
  const versioned = withManualCaVersion(
    withColourVersions(
      withBwVersion(
        withVibranceVersion(
          withDetailVersions(
            withGrainVersion(
              withLumaNoiseVersion(
                withWhiteBalanceVersions(
                  withSharpenVersion(
                    withPortableWhites(withLutVersion(presetAdjustments, current), current, isRaw),
                    current
                  ),
                  current
                ),
                current
              ),
              current
            ),
            current
          ),
          current
        ),
        current
      ),
      current
    ),
    current
  );
  // Film grain's Colour goes with its grain even at its default (missing = 0),
  // so applying the preset does not keep another photo's Colour.
  const grainSaved = ['grainAmount', 'grainSize', 'grainRoughness'].some((key) => key in versioned);
  if (grainSaved && (versioned.grainVersion ?? 0) >= 3 && versioned.grainColor == null) {
    versioned.grainColor = current.grainColor ?? 0;
  }
  return presetToSave(versioned);
}

export enum PresetListType {
  Folder = 'folder',
  Preset = 'preset'
}

export interface UserPreset {
  folder?: Folder;
  id?: string | undefined;
  name?: string | undefined;
  preset?: Preset;
}

export interface PresetImportFailure {
  fileName: string;
  error: string;
}

// Settings a Lightroom preset or Capture One style set that the import did
// not translate (codes from the converters, see `PresetImportUntranslated`).
export interface PresetImportUntranslated {
  fileName: string;
  settings: Array<string>;
  profile?: string;
}

export interface PresetImportResult {
  presets: Array<UserPreset>;
  failures: Array<PresetImportFailure>;
  untranslated?: Array<PresetImportUntranslated>;
}

function arrayMove<T>(array: T[], from: number, to: number): T[] {
  const newArray = array.slice();
  const [item] = newArray.splice(from, 1);
  newArray.splice(to, 0, item);
  return newArray;
}

/** `isRaw`: the open photo's defaults decide what "changed" means for presets
 * that keep only changed settings (RAWs have their own detail defaults). */
type PresetsUpdate = Array<UserPreset> | ((current: Array<UserPreset>) => Array<UserPreset>);

/** Whether the shared list changed since presets.json was last read. */
let changedSinceRead = false;
let readRequest: Promise<void> | null = null;
/** presets.json has been read: until then nothing is written, so a failed
 * read never lets the list replace the file (nor overwrite another program's
 * repaired file until the next start). */
let fileRead = false;

/** One preset list for every user of `usePresets` (the Develop tool, the
 * Library's context menu, the inherited panel), so a change shows everywhere. */
export const usePresetStore = create<{
  presets: Array<UserPreset>;
  isLoading: boolean;
  setPresets(update: PresetsUpdate): void;
  setIsLoading(loading: boolean): void;
}>((set) => ({
  presets: [],
  isLoading: true,
  setPresets: (update) => {
    changedSinceRead = true;
    setPresetsUnread(!fileRead);
    set((state) => ({ presets: typeof update === 'function' ? update(state.presets) : update }));
  },
  setIsLoading: (isLoading) => set({ isLoading })
}));

/**
 * One debounced write of the shared list for every user of `usePresets`: a
 * second user's own timer could write an older list after a newer one. The
 * backend saves the file off the main thread; `presetSaves` sends the saves
 * in order, and quitting (or closing the tool) sends a change still waiting
 * here and waits for the queue.
 */
const sendPresets = debounce((presetsToSave: Array<UserPreset>) => {
  // A list changed before the file was read is not written (a failed read
  // must never let the list replace the file). The change is kept, not
  // dropped: quitting sends this debounce first and asks about it.
  if (!fileRead) return;
  savePresets(presetsToSave).catch((err) => console.error('Failed to save presets:', err));
}, 500);
// Quitting and closing the tool write the list the debounce still holds.
onPresetsBeforeFlush(() => sendPresets.flush());

const itemId = (item: UserPreset) => item.preset?.id ?? item.folder?.id;

/** Reads presets.json into the shared list, once per run: every user of the
 * list (Develop's tools, the Library's menus) waits for the same read, and
 * the list is the truth afterwards; a failed read is tried again on the next
 * use. A list changed before the file was read keeps its changes, takes the
 * read items it lacks and is written again. */
export function loadPresetLibrary(): Promise<void> {
  if (!readRequest) {
    readRequest = invoke<Array<UserPreset> | null>(Invokes.LoadPresets).then(
      (loaded) => {
        const read = Array.isArray(loaded) ? loaded : [];
        fileRead = true;
        setPresetsUnread(false);
        if (!changedSinceRead) {
          usePresetStore.setState({ presets: read, isLoading: false });
          return;
        }
        const current = usePresetStore.getState().presets;
        const ids = new Set(current.map(itemId));
        const merged = [...read.filter((item) => !ids.has(itemId(item))), ...current];
        changedSinceRead = false;
        usePresetStore.setState({ presets: merged, isLoading: false });
        sendPresets(merged);
      },
      (error) => {
        // Read again on the next use; changes stay in the list until then.
        // Nothing is written over the file that could not be read: those
        // changes are reported to quitting, Save & Relaunch and the library
        // switch instead (`unwrittenPresets`), as a failed save is.
        console.error('Failed to load presets:', error);
        readRequest = null;
        setPresetsUnread(changedSinceRead);
        usePresetStore.setState({ isLoading: false });
      }
    );
  }
  return readRequest;
}

/** For tests: a new run, with nothing read yet. */
export function resetPresetLibrary() {
  sendPresets.cancel();
  readRequest = null;
  changedSinceRead = false;
  fileRead = false;
  setPresetsUnread(false);
  usePresetStore.setState({ presets: [], isLoading: true });
}

/** `photoWidth` × `photoHeight`: the open photo's own size, recorded with
 * the drawn masks a preset takes along (`frameDrawnMasks`).
 * `currentAdjustments` is read when a preset is saved: a subscription
 * re-rendered the panel on every edit commit, ~10 per slider drag. */
export function usePresets(
  currentAdjustments: () => Adjustments,
  isRaw = false,
  photoWidth?: number,
  photoHeight?: number
) {
  // Drawn masks a preset takes along keep the frame of the photo they were
  // drawn on, so other photos place them on the same part of themselves.
  const framed = (adjustments: Partial<Adjustments>, current: Adjustments): Partial<Adjustments> =>
    adjustments.masks
      ? {
          ...adjustments,
          masks: frameDrawnMasks(presetToSave(adjustments).masks!, current, photoWidth, photoHeight)
        }
      : adjustments;
  const defaults = initialAdjustmentsFor(isRaw);
  const presets = usePresetStore((s) => s.presets);
  const isLoading = usePresetStore((s) => s.isLoading);
  const setPresets = usePresetStore((s) => s.setPresets);
  const setIsLoading = usePresetStore((s) => s.setIsLoading);

  // A pending save is written when the tool closes (before quitting,
  // `presetSaves`' flush writes it too).
  useEffect(() => () => sendPresets.flush(), []);

  // Read from disk once: later users share the list, which may hold changes
  // not written yet (a reload would put the older file over them).
  useEffect(() => {
    void loadPresetLibrary();
  }, []);

  const addPreset = (
    name: string,
    folderId: string | null = null,
    includeMasks: boolean = false,
    includeCropTransform: boolean = false,
    presetType: 'tool' | 'style' = 'style'
  ) => {
    const current = currentAdjustments();

    const presetAdjustments = collectPresetAdjustments(current, defaults, {
      includeMasks,
      includeCropTransform,
      presetType,
      isRaw
    });

    const newPresetData: Preset = {
      adjustments: framed(
        withLumaNoiseVersion(withSharpenVersion(withAiDenoiseVersion(presetAdjustments, current), current), current),
        current
      ),
      id: crypto.randomUUID(),
      name,
      includeMasks,
      includeCropTransform,
      presetType
    };

    let updatedPresets: Array<UserPreset>;
    if (folderId) {
      updatedPresets = presets.map((item: UserPreset) => {
        if (item.folder && item.folder.id === folderId) {
          return {
            folder: {
              ...item.folder,
              children: [...item.folder.children, newPresetData]
            }
          };
        }
        return item;
      });
    } else {
      updatedPresets = [...presets, { preset: newPresetData }];
    }

    setPresets(updatedPresets);
    sendPresets(updatedPresets);
    return newPresetData;
  };

  /** A tool's own preset (the preset menu in its header): `adjustments` as
   * taken from that tool, kept in the folder named `folderName` (the tool's
   * name), which is made when there is none; `toolKeys` keeps the tool's
   * parameters for later updates. */
  const addToolPreset = (name: string, adjustments: Partial<Adjustments>, folderName: string, toolKeys: string[]) => {
    const preset: Preset = {
      adjustments: presetToSave(adjustments),
      toolKeys,
      id: crypto.randomUUID(),
      name,
      includeMasks: false,
      includeCropTransform: false,
      presetType: 'tool'
    };
    const current = usePresetStore.getState().presets;
    const folderIndex = current.findIndex((item) => item.folder?.name === folderName);
    let updatedPresets: Array<UserPreset>;
    if (folderIndex >= 0) {
      updatedPresets = current.map((item, index) =>
        index === folderIndex && item.folder
          ? { folder: { ...item.folder, children: [...item.folder.children, preset] } }
          : item
      );
    } else {
      // Folders come before the presets at the top level (as `addFolder`).
      const folder = { folder: { id: crypto.randomUUID(), name: folderName, automatic: true, children: [preset] } };
      const firstPreset = current.findIndex((item) => item.preset);
      updatedPresets = [...current];
      updatedPresets.splice(firstPreset === -1 ? current.length : firstPreset, 0, folder);
    }
    setPresets(updatedPresets);
    sendPresets(updatedPresets);
    return preset;
  };

  const addFolder = (name: string) => {
    const newFolder = {
      folder: {
        id: crypto.randomUUID(),
        name,
        children: []
      }
    };

    setPresets((currentPresets: Array<UserPreset>) => {
      const updatedPresets = [...currentPresets];
      const firstPresetIndex = updatedPresets.findIndex((p: UserPreset) => p.preset);

      if (firstPresetIndex === -1) {
        updatedPresets.push(newFolder);
      } else {
        updatedPresets.splice(firstPresetIndex, 0, newFolder);
      }

      sendPresets(updatedPresets);
      return updatedPresets;
    });
  };

  const deleteItem = (id: string) => {
    let updatedPresets = presets.filter((item: UserPreset) => item.preset?.id !== id && item.folder?.id !== id);
    updatedPresets = updatedPresets.map((item: UserPreset) => {
      if (item.folder) {
        return {
          folder: {
            ...item.folder,
            children: item.folder.children.filter((child: Preset) => child.id !== id)
          }
        };
      }
      return item;
    });
    setPresets(updatedPresets);
    sendPresets(updatedPresets);
  };

  const renameItem = (id: string | null, newName: string) => {
    const updatedPresets = presets.map((item: UserPreset) => {
      if (item.preset?.id === id) {
        return { preset: { ...item.preset, name: newName } };
      }
      if (item.folder?.id === id) {
        return { folder: { ...item.folder, name: newName } };
      }
      if (item.folder) {
        return {
          folder: {
            ...item.folder,
            children: item.folder.children.map((child: Preset) =>
              child.id === id ? { ...child, name: newName } : child
            )
          }
        };
      }
      return item;
    });
    setPresets(updatedPresets);
    sendPresets(updatedPresets);
  };

  /** `scoped`: the settings to keep instead, for a preset of one tool's
   * menu (`toolKeys`), which keeps its tool's parameters only. */
  const overwritePreset = (id: string | null, scoped?: Partial<Adjustments>) => {
    let existingPreset: Preset | null = null;

    for (const item of presets) {
      if (item.preset?.id === id) {
        existingPreset = item.preset;
        break;
      }
      if (item.folder) {
        const found = item.folder.children.find((p: Preset) => p.id === id);
        if (found) {
          existingPreset = found;
          break;
        }
      }
    }

    if (!existingPreset) return null;

    const GEOMETRY_KEYS = ADJUSTMENT_GROUPS.geometry.flatMap((group) => group.keys);

    const includeMasks =
      existingPreset.includeMasks ??
      (existingPreset.adjustments?.masks && existingPreset.adjustments.masks.length > 0) ??
      false;
    const includeCropTransform =
      existingPreset.includeCropTransform ??
      GEOMETRY_KEYS.some((key) => existingPreset.adjustments?.[key] !== undefined) ??
      false;
    // (Only built-ins are adaptive; they are never updated.)
    const presetType = existingPreset.presetType === 'tool' ? 'tool' : 'style';
    const current = currentAdjustments();

    const presetAdjustments =
      scoped ??
      collectPresetAdjustments(current, defaults, {
        includeMasks,
        includeCropTransform,
        presetType,
        isRaw
      });

    let updatedPreset: Preset | null = null;
    const updatedPresets = presets.map((item: UserPreset) => {
      if (item.preset?.id === id) {
        updatedPreset = {
          ...item.preset,
          adjustments: framed(
            withLumaNoiseVersion(
              withSharpenVersion(withAiDenoiseVersion(presetAdjustments, current), current),
              current
            ),
            current
          ),
          includeMasks,
          includeCropTransform,
          presetType
        };
        return { preset: updatedPreset };
      }
      if (item.folder) {
        let found = false;
        const newChildren = item.folder.children.map((child: Preset) => {
          if (child.id === id) {
            found = true;
            updatedPreset = {
              ...child,
              adjustments: framed(
                withLumaNoiseVersion(
                  withSharpenVersion(withAiDenoiseVersion(presetAdjustments, current), current),
                  current
                ),
                current
              ),
              includeMasks,
              includeCropTransform,
              presetType
            };
            return updatedPreset;
          }
          return child;
        });
        if (found) {
          return { folder: { ...item.folder, children: newChildren } };
        }
      }
      return item;
    });

    setPresets(updatedPresets);
    sendPresets(updatedPresets);
    return updatedPreset;
  };

  const duplicatePreset = useCallback(
    (presetId: string | null) => {
      let presetToDuplicate: Preset | null = null;
      let sourceFolderId = null;

      for (const item of presets) {
        if (item.preset?.id === presetId) {
          presetToDuplicate = item.preset;
          break;
        }
        if (item.folder) {
          const found = item.folder.children.find((p: Preset) => p.id === presetId);
          if (found) {
            presetToDuplicate = found;
            sourceFolderId = item.folder.id;
            break;
          }
        }
      }

      if (!presetToDuplicate) {
        return null;
      }

      const newPreset: Preset = {
        adjustments: presetToSave(structuredClone(presetToDuplicate.adjustments)),
        id: crypto.randomUUID(),
        name: `${presetToDuplicate.name} Copy`,
        includeMasks: presetToDuplicate.includeMasks,
        includeCropTransform: presetToDuplicate.includeCropTransform,
        presetType: presetToDuplicate.presetType || 'style',
        ...(presetToDuplicate.toolKeys ? { toolKeys: [...presetToDuplicate.toolKeys] } : {})
      };

      let updatedPresets;
      if (sourceFolderId) {
        updatedPresets = presets.map((item: UserPreset) => {
          if (item.folder?.id === sourceFolderId) {
            const originalIndex = item.folder.children.findIndex((p: Preset) => p.id === presetId);
            const newChildren = [...item.folder.children];
            newChildren.splice(originalIndex + 1, 0, newPreset);
            return { folder: { ...item.folder, children: newChildren } };
          }
          return item;
        });
      } else {
        const originalIndex = presets.findIndex((item: UserPreset) => item.preset?.id === presetId);
        updatedPresets = [...presets];
        updatedPresets.splice(originalIndex + 1, 0, { preset: newPreset });
      }

      setPresets(updatedPresets);
      sendPresets(updatedPresets);
      return newPreset;
    },
    [presets]
  );

  const movePreset = useCallback(
    (presetId: string, targetFolderId: string | null, overId: string | null = null) => {
      let presetToMove: Preset | null = null;
      let sourceFolderId = null;

      for (const item of presets) {
        if (item.preset?.id === presetId) {
          presetToMove = item.preset;
          break;
        }
        if (item.folder) {
          const found = item.folder.children.find((p: Preset) => p.id === presetId);
          if (found) {
            presetToMove = found;
            sourceFolderId = item.folder.id;
            break;
          }
        }
      }

      if (!presetToMove) {
        return;
      }

      let updatedPresets = [...presets];

      if (sourceFolderId) {
        updatedPresets = updatedPresets.map((item: UserPreset) =>
          item.folder?.id === sourceFolderId
            ? { folder: { ...item.folder, children: item.folder.children.filter((p: Preset) => p.id !== presetId) } }
            : item
        );
      } else {
        updatedPresets = updatedPresets.filter((item: UserPreset) => item.preset?.id !== presetId);
      }

      if (targetFolderId) {
        updatedPresets = updatedPresets.map((item: UserPreset) => {
          if (item.folder?.id === targetFolderId) {
            const newChildren = [...item.folder.children];
            if (overId) {
              const overIndex = newChildren.findIndex((p) => p.id === overId);
              if (overIndex !== -1) {
                newChildren.splice(overIndex, 0, presetToMove!);
              } else {
                newChildren.push(presetToMove!);
              }
            } else {
              newChildren.push(presetToMove!);
            }
            return { folder: { ...item.folder, children: newChildren } };
          }
          return item;
        });
      } else {
        if (overId) {
          const overIndex = updatedPresets.findIndex(
            (item) => item.preset?.id === overId || item.folder?.id === overId
          );
          if (overIndex !== -1) {
            updatedPresets.splice(overIndex, 0, { preset: presetToMove });
          } else {
            updatedPresets.push({ preset: presetToMove });
          }
        } else {
          updatedPresets.push({ preset: presetToMove });
        }
      }

      setPresets(updatedPresets);
      sendPresets(updatedPresets);
    },
    [presets]
  );

  const reorderItems = useCallback((activeId: string, overId: string) => {
    setPresets((currentPresets: Array<UserPreset>) => {
      const getIndex = (arr: Array<UserPreset>, id: string) =>
        arr.findIndex((item: UserPreset) => item.preset?.id === id || item.folder?.id === id || item?.id === id);

      const activeRootIndex = getIndex(currentPresets, activeId);
      const overRootIndex = getIndex(currentPresets, overId);

      if (activeRootIndex !== -1 && overRootIndex !== -1) {
        const newPresets: Array<UserPreset> = arrayMove(currentPresets, activeRootIndex, overRootIndex);
        sendPresets(newPresets);
        return newPresets;
      }

      for (const item of currentPresets) {
        if (item.folder) {
          const activeChildIndex = getIndex(item.folder.children, activeId);
          const overChildIndex = getIndex(item.folder.children, overId);

          if (activeChildIndex !== -1 && overChildIndex !== -1) {
            const newPresets = currentPresets.map((p: UserPreset) => {
              if (p.folder?.id === item.folder?.id) {
                return {
                  folder: {
                    ...p?.folder,
                    // p.folder is set: its id matched the folder that holds both children.
                    children: arrayMove(p.folder?.children as Preset[], activeChildIndex, overChildIndex)
                  }
                };
              }
              return p;
            });
            sendPresets(newPresets);
            return newPresets;
          }
        }
      }

      return currentPresets;
    });
  }, []);

  const sortAllPresetsAlphabetically = useCallback(() => {
    setPresets((currentPresets) => {
      const newPresets: Array<UserPreset> = JSON.parse(JSON.stringify(currentPresets));
      const sortOptions: Intl.CollatorOptions = { numeric: true, sensitivity: 'base' };

      newPresets.forEach((item: UserPreset) => {
        if (item.folder && item.folder.children) {
          item.folder.children.sort((a: Preset, b: Preset) => a.name.localeCompare(b.name, undefined, sortOptions));
        }
      });

      // The filters keep only folder or preset items; backend folders always have a name.
      const folders = newPresets.filter((item: UserPreset) => item.folder) as Array<{
        folder: Folder & { name: string };
      }>;
      const rootPresets = newPresets.filter((item: UserPreset) => item.preset) as Array<{ preset: Preset }>;

      folders.sort((a, b) => a.folder.name.localeCompare(b.folder.name, undefined, sortOptions));
      rootPresets.sort((a, b) => a.preset.name.localeCompare(b.preset.name, undefined, sortOptions));

      const sortedPresets = [...folders, ...rootPresets];

      sendPresets(sortedPresets);
      return sortedPresets;
    });
  }, []);

  // Imports go through the library's queue (`importPresets`): they are
  // written in the order of the other changes, and quitting waits for one
  // still reading its files instead of losing it.
  const importPresets = useCallback(async <T>(command: Invokes, args: Record<string, unknown>): Promise<T> => {
    setIsLoading(true);
    try {
      return await libraryChanges.enqueue(() => invoke<T>(command, args), 'Preset import');
    } finally {
      setIsLoading(false);
    }
  }, []);

  const importPresetsFromFile = useCallback(
    async (filePath: string) => {
      try {
        const updatedPresetList = await importPresets<Array<UserPreset>>(Invokes.HandleImportPresetsFromFile, {
          filePath
        });
        setPresets(updatedPresetList);
        return updatedPresetList;
      } catch (error) {
        console.error('Failed to import presets from file:', error);
        throw error;
      }
    },
    [importPresets, setPresets]
  );

  const importLegacyPresetsFromFile = useCallback(
    async (filePath: string) => {
      try {
        const updatedPresetList = await importPresets<Array<UserPreset>>(Invokes.HandleImportLegacyPresetsFromFile, {
          filePath
        });
        setPresets(updatedPresetList);
        return updatedPresetList;
      } catch (error) {
        console.error('Failed to import legacy presets from file:', error);
        throw error;
      }
    },
    [importPresets, setPresets]
  );

  const importPresetsFromFiles = useCallback(
    async (filePaths: Array<string>): Promise<PresetImportResult> => {
      try {
        const result = await importPresets<PresetImportResult>(Invokes.HandleImportPresetsFromFiles, { filePaths });
        setPresets(result.presets);
        return result;
      } catch (error) {
        console.error('Failed to import presets from files:', error);
        throw error;
      }
    },
    [importPresets, setPresets]
  );

  const exportPresetsToFile = useCallback(async (presetsToExport: Array<UserPreset>, filePath: string) => {
    try {
      await invoke(Invokes.HandleExportPresetsToFile, { presetsToExport, filePath });
    } catch (error) {
      console.error('Failed to export presets to file:', error);
      throw error;
    }
  }, []);

  return {
    addFolder,
    addPreset,
    addToolPreset,
    deleteItem,
    duplicatePreset,
    exportPresetsToFile,
    importPresetsFromFile,
    importPresetsFromFiles,
    importLegacyPresetsFromFile,
    isLoading,
    movePreset,
    overwritePreset,
    presets,
    refreshPresets: loadPresetLibrary,
    renameItem,
    reorderItems,
    sortAllPresetsAlphabetically
  };
}
