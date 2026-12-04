import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState, type ReactNode } from 'react';
import type { WhiteBalanceMode } from '../../utils/adjustments';
import {
  KELVIN_SCALE,
  WHITE_BALANCE_PRESETS,
  kelvinRecipe,
  shownBalance,
  type Balance
} from '../../utils/whiteBalance';
import { useTranslation } from 'react-i18next';
import { Invokes } from '../ui/AppProperties';
import { settingsSavesSettled, useSettingsStore } from '../../store/useSettingsStore';
import { KELVIN_KEYS } from './sliderFeel';
import AdjustmentControl from './AdjustmentControl';
import { setKelvinTarget } from './sliderKeyState';

export interface WhiteBalanceValues {
  whiteBalance?: WhiteBalanceMode;
  wbTemperature?: number;
  wbTint?: number;
}

/** The recipe's keys that decide which matrices solve its Kelvin balance
 * (`kelvinRecipe` in utils/whiteBalance.ts). */
interface KelvinRecipeValues {
  renderVersion?: number;
  cameraProfile?: string;
  toneMapper?: string;
}

/**
 * Absolute white balance of a RAW, as in Lightroom: As Shot, the light
 * presets or a custom Kelvin/tint, computed in camera space from the
 * camera's own calibration (camera_profile.rs). Files without one (JPEGs,
 * some 4-colour sensors) get `fallback`, the relative sliders.
 */
export default function StudioWhiteBalance({
  values,
  imagePath,
  disabled,
  onChange,
  onAuto,
  onInteraction,
  fallback,
  picker
}: {
  values: WhiteBalanceValues & KelvinRecipeValues;
  imagePath: string | undefined;
  disabled: boolean;
  onChange(patch: WhiteBalanceValues): void;
  onAuto(): void;
  onInteraction?(active: boolean): void;
  fallback?: ReactNode;
  /** The white balance picker, shown in the WB row beside the presets
   * (Lightroom and Capture One both keep it there). */
  picker?: ReactNode;
}) {
  const { t } = useTranslation();
  // The readout with the photo it belongs to: a new photo shows nothing until
  // its own arrives, a changed profile keeps the last value until then.
  const [readout, setReadout] = useState<{ path: string; balance: Balance | null } | null>(null);
  const asShot = readout && readout.path === imagePath ? readout.balance : null;
  const { renderVersion, cameraProfile, toneMapper } = values;
  // Preferences can render every RAW with another tone mapper, which decides
  // whether a camera profile renders (and so solves) the photo: re-read then.
  const toneMapperOverride = useSettingsStore((s) =>
    s.appSettings?.tonemapperOverrideEnabled ? (s.appSettings.defaultRawTonemapper ?? 'agx') : null
  );
  // The backend reads the saved Preferences: a save that failed leaves the
  // old override there until a later save writes it, so read again on every
  // written save (rare) as well as when the override changes.
  const settingsWrites = useSettingsStore((s) => s.settingsWrites);
  useEffect(() => {
    let current = true;
    if (!imagePath) return;
    // In the Kelvin of the matrices that solve the recipe's balance (a camera
    // profile's own from renderVersion 24), so the sliders start from the
    // value that renders As Shot.
    // The backend reads the saved Preferences: ask once a changed tone mapper
    // override is written.
    settingsSavesSettled()
      .then(() =>
        current
          ? invoke<Balance | null>(Invokes.WhiteBalanceInfo, {
              imagePath,
              recipe: kelvinRecipe({ renderVersion, cameraProfile, toneMapper })
            }).then((info) => current && setReadout({ path: imagePath, balance: info ?? null }))
          : undefined
      )
      .catch(() => current && setReadout({ path: imagePath, balance: null }));
    return () => {
      current = false;
    };
  }, [imagePath, renderVersion, cameraProfile, toneMapper, toneMapperOverride, settingsWrites]);
  // Slider Keys edit what this tool shows, also while another tab hides it.
  useEffect(() => {
    if (imagePath && readout?.path === imagePath) setKelvinTarget(imagePath, readout.balance);
  }, [imagePath, readout]);
  if (!asShot) return <>{fallback}</>;

  const mode = values.whiteBalance ?? 'asShot';
  const shown: Balance = shownBalance(values, asShot);
  const custom = (balance: Balance) =>
    onChange({
      whiteBalance: 'custom',
      wbTemperature: balance.temperature,
      wbTint: balance.tint
    });

  return (
    <>
      <div className="studio-inline">
        <label>
          <span>{t('studio.whiteBalance.short')}</span>
          <select
            aria-label={t('studio.whiteBalance.aria.mode')}
            value={mode}
            disabled={disabled}
            onChange={(e) => {
              const next = e.target.value as WhiteBalanceMode;
              if (next === 'auto') {
                // Lightroom's Auto: the balance found for this photo, kept.
                onAuto();
                return;
              }
              onChange(
                next === 'asShot'
                  ? {
                      whiteBalance: undefined,
                      wbTemperature: undefined,
                      wbTint: undefined
                    }
                  : next === 'custom'
                    ? { whiteBalance: 'custom' }
                    : {
                        whiteBalance: next,
                        wbTemperature: undefined,
                        wbTint: undefined
                      }
              );
            }}
          >
            <option value="asShot">{t('studio.whiteBalance.modes.asShot')}</option>
            <option value="auto">{t('studio.whiteBalance.modes.auto')}</option>
            {(Object.keys(WHITE_BALANCE_PRESETS) as (keyof typeof WHITE_BALANCE_PRESETS)[]).map((key) => (
              <option key={key} value={key}>
                {t(`studio.whiteBalance.modes.${key}`)}
              </option>
            ))}
            {mode === 'custom' && <option value="custom">{t('studio.whiteBalance.modes.custom')}</option>}
          </select>
        </label>
        {picker}
      </div>
      <AdjustmentControl
        label={t('studio.whiteBalance.temp')}
        ariaLabel={t('studio.whiteBalance.aria.temperature')}
        unit="K"
        value={shown.temperature}
        min={2000}
        max={50000}
        step={50}
        defaultValue={asShot.temperature}
        scale={KELVIN_SCALE}
        keys={KELVIN_KEYS}
        track="temperature"
        sliderKey="temperature"
        disabled={disabled}
        peek
        onChange={(temperature) => custom({ temperature, tint: shown.tint })}
        onInteraction={onInteraction}
      />
      <AdjustmentControl
        label={t('studio.whiteBalance.tint')}
        ariaLabel={t('studio.whiteBalance.aria.tint')}
        value={shown.tint}
        min={-150}
        max={150}
        step={1}
        defaultValue={asShot.tint}
        track="tint"
        sliderKey="tint"
        disabled={disabled}
        peek
        onChange={(tint) => custom({ temperature: shown.temperature, tint })}
        onInteraction={onInteraction}
      />
    </>
  );
}
