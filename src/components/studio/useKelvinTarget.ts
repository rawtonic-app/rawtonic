import { useEffect } from 'react';
import { settingsSavesSettled, useSettingsStore } from '../../store/useSettingsStore';
import { fetchAsShot } from '../../utils/whiteBalance';
import { kelvinKey, setKelvinTarget } from './sliderKeyState';

/**
 * Reads the open RAW's As Shot Kelvin balance while Develop is open, whichever
 * tab shows, so Slider Keys (T, Tint) know what the white balance tool would
 * show. Stored with the inputs it was read for (`kelvinKey`); null when the
 * photo has no absolute white balance or the read failed (the relative sliders).
 */
export function useKelvinTarget(
  path: string | undefined,
  isRaw: boolean | undefined,
  { renderVersion, cameraProfile, toneMapper }: { renderVersion?: number; cameraProfile?: string; toneMapper?: string }
) {
  // Preferences can render every RAW with another tone mapper (it decides
  // whether a camera profile solves the photo), and the backend reads the
  // saved Preferences: read again on a written save, as the white balance tool.
  const override = useSettingsStore((s) =>
    s.appSettings?.tonemapperOverrideEnabled ? (s.appSettings.defaultRawTonemapper ?? 'agx') : null
  );
  const settingsWrites = useSettingsStore((s) => s.settingsWrites);
  useEffect(() => {
    if (!path || !isRaw) return;
    let current = true;
    const key = kelvinKey({ renderVersion, cameraProfile, toneMapper }, override);
    void settingsSavesSettled()
      .then(() => fetchAsShot(path, { renderVersion, cameraProfile, toneMapper }))
      .then((balance) => current && setKelvinTarget(path, key, balance))
      .catch(() => current && setKelvinTarget(path, key, null));
    return () => {
      current = false;
    };
  }, [path, isRaw, renderVersion, cameraProfile, toneMapper, override, settingsWrites]);
}
