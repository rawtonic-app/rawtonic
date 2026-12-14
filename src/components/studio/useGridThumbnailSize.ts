import { useState } from 'react';
import { deferSettingsSave, useSettingsStore } from '../../store/useSettingsStore';

export const GRID_THUMBNAIL_SIZE = { min: 150, max: 320, default: 205 } as const;
const SAVE_DELAY_MS = 300;

function normalizeSize(value: unknown): number {
  const { min, max, default: fallback } = GRID_THUMBNAIL_SIZE;
  return typeof value === 'number' && Number.isFinite(value)
    ? Math.max(min, Math.min(max, Math.round(value)))
    : fallback;
}

export function useGridThumbnailSize(): [number, (value: number) => void] {
  const storedSize = useSettingsStore((state) => state.appSettings?.gridThumbnailSize);
  const [pendingSize, setPendingSize] = useState<number>();

  function setSizeFromUser(value: number) {
    if (!useSettingsStore.getState().appSettings) return;
    const size = normalizeSize(value);
    setPendingSize(size);
    deferSettingsSave(
      () => {
        const { appSettings, handleSettingsChange } = useSettingsStore.getState();
        if (appSettings && normalizeSize(appSettings.gridThumbnailSize) !== size) {
          void handleSettingsChange({ ...appSettings, gridThumbnailSize: size });
        }
        setPendingSize(undefined);
      },
      SAVE_DELAY_MS,
      'gridThumbnailSize'
    );
  }

  return [pendingSize ?? normalizeSize(storedSize), setSizeFromUser];
}
