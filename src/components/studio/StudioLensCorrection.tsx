import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useTranslation } from 'react-i18next';
import { panelsShowReady, useEditorStore } from '../../store/useEditorStore';
import { isCurrentEditorImage, useEditorActions } from '../../hooks/useEditorActions';
import {
  CAMERA_CA_VERSION,
  CAMERA_GEOMETRY_VERSION,
  DIFFRACTION_VERSION,
  INITIAL_ADJUSTMENTS,
  autoCaOn,
  type Adjustments
} from '../../utils/adjustments';
import { Invokes } from '../ui/AppProperties';
import AdjustmentControl from './AdjustmentControl';
import { ToolGroup } from './StudioDevelop';

/** Every lens-profile setting back to "no profile". */
export const LENS_PROFILE_OFF: Partial<Adjustments> = {
  lensMaker: INITIAL_ADJUSTMENTS.lensMaker,
  lensModel: INITIAL_ADJUSTMENTS.lensModel,
  lensDistortionParams: INITIAL_ADJUSTMENTS.lensDistortionParams,
  lensCorrectionMode: INITIAL_ADJUSTMENTS.lensCorrectionMode,
  lensDistortionAmount: INITIAL_ADJUSTMENTS.lensDistortionAmount,
  lensVignetteAmount: INITIAL_ADJUSTMENTS.lensVignetteAmount,
  lensTcaAmount: INITIAL_ADJUSTMENTS.lensTcaAmount,
  lensDistortionEnabled: INITIAL_ADJUSTMENTS.lensDistortionEnabled,
  lensTcaEnabled: INITIAL_ADJUSTMENTS.lensTcaEnabled,
  lensVignetteEnabled: INITIAL_ADJUSTMENTS.lensVignetteEnabled
};

type Status = 'idle' | 'detecting' | 'not_found' | 'ambiguous';

/** `autodetect_lens`: the lens, or none and the lenses it could be. */
interface LensDetection {
  lens: [string, string] | null;
  candidates: [string, string][];
}

/** The camera's own correction data for a RAW (`get_camera_lens_profile`). */
interface CameraLensProfile {
  maker: string;
  params: Adjustments['lensDistortionParams'];
  vignetting: boolean;
}

/** Lightroom's Lens Corrections (Profile) / Capture One's Lens Correction:
 * profile corrections from the lens database, detected from the photo's EXIF
 * or chosen by maker and model, with amounts for distortion, vignetting and
 * chromatic aberration (0–200%). */
export default function StudioLensCorrection() {
  const { t } = useTranslation();
  const selectedImage = useEditorStore((s) => s.selectedImage);
  const adjustments = useEditorStore((s) => s.adjustments);
  const { setAdjustments } = useEditorActions();
  const setEditor = useEditorStore((s) => s.setEditor);
  const [makers, setMakers] = useState<string[]>([]);
  const [lenses, setLenses] = useState<string[]>([]);
  const [status, setStatus] = useState<Status>('idle');
  const [candidates, setCandidates] = useState<[string, string][]>([]);
  const [camera, setCamera] = useState<CameraLensProfile | null>(null);
  const cameraMode = adjustments.lensCorrectionMode === 'camera';
  // A polynomial correction an import wrote (Capture One's Generic profiles
  // with Distortion or Light Falloff above 0): no lens in the database, no
  // camera data.
  const importedMode =
    adjustments.lensCorrectionMode === 'manual' &&
    !adjustments.lensMaker &&
    !adjustments.lensModel &&
    adjustments.lensDistortionParams?.model === 0;
  // The imported correction switched off keeps its parameters and amount.
  const importedOff = importedMode && adjustments.lensDistortionEnabled === false;
  const enabled = cameraMode
    ? Boolean(adjustments.lensDistortionParams)
    : importedMode || Boolean(adjustments.lensMaker && adjustments.lensModel);
  // Keeps its look while the next photograph loads (the tools are inert).
  const ready = useEditorStore(panelsShowReady);
  const exif = selectedImage?.exif ?? {};

  useEffect(() => {
    invoke<string[]>(Invokes.GetLensfunMakers)
      .then((list) => setMakers(Array.isArray(list) ? list : []))
      .catch(() => setMakers([]));
  }, []);
  useEffect(() => {
    if (!adjustments.lensMaker) return setLenses([]);
    let current = true;
    invoke<string[]>(Invokes.GetLensfunLensesForMaker, {
      maker: adjustments.lensMaker
    })
      .then((list) => current && setLenses(Array.isArray(list) ? list : []))
      .catch(() => current && setLenses([]));
    return () => {
      current = false;
    };
  }, [adjustments.lensMaker]);
  useEffect(() => {
    setStatus('idle');
    setCandidates([]);
  }, [selectedImage?.path]);
  // The frame the open photo develops (an edit from before the key: the
  // first), whose camera data apply to it.
  const frame = adjustments.sourceFrameVersion ?? 0;
  useEffect(() => {
    setCamera(null);
    const path = selectedImage?.path;
    if (!path) return;
    let current = true;
    invoke<CameraLensProfile | null>(Invokes.GetCameraLensProfile, { path, frame })
      .then((profile) => current && setCamera(profile ?? null))
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [selectedImage?.path, frame]);
  const applyCamera = (profile: CameraLensProfile) =>
    setAdjustments((prev) => ({
      ...prev,
      lensMaker: null,
      lensModel: null,
      lensDistortionParams: profile.params,
      lensCorrectionMode: 'camera',
      lensDistortionEnabled: true,
      cameraCaVersion: CAMERA_CA_VERSION,
      cameraGeometryVersion: CAMERA_GEOMETRY_VERSION
    }));

  const params = (maker: string, model: string) =>
    invoke<Adjustments['lensDistortionParams']>(Invokes.GetLensDistortionParams, {
      maker,
      model,
      // The backend reads focal length, f-number, distance and crop factor
      // from it, as a save does.
      exif
    }).catch(() => null);

  const enable = async () => {
    // The camera's own data first (Capture One, in-camera JPEGs), then the
    // lens database.
    if (camera) return applyCamera(camera);
    if (!exif.Make || !(exif.LensModel || exif.Model)) return setStatus('not_found');
    // The detected lens belongs to the photograph it was detected for.
    const path = selectedImage?.path;
    if (!path) return;
    const stillOpen = () => {
      if (isCurrentEditorImage(path)) return true;
      setStatus('idle');
      return false;
    };
    setStatus('detecting');
    try {
      // The whole EXIF map: the lens's focal range and the maker note's lens
      // ID weigh in; an ambiguous lens is offered, not guessed.
      const found = await invoke<LensDetection | null>(Invokes.AutodetectLens, {
        maker: exif.Make,
        model: exif.LensModel ?? '',
        cameraModel: exif.Model ?? '',
        exif
      });
      if (!stillOpen()) return;
      if (!found?.lens) {
        const offered = found?.candidates ?? [];
        setCandidates(offered);
        return setStatus(offered.length ? 'ambiguous' : 'not_found');
      }
      const [maker, model] = found.lens;
      const distortion = await params(maker, model);
      if (!stillOpen()) return;
      setAdjustments((prev) => ({
        ...prev,
        lensMaker: maker,
        lensModel: model,
        lensDistortionParams: distortion,
        lensCorrectionMode: 'auto',
        lensDistortionEnabled: true
      }));
      setStatus('idle');
    } catch {
      if (stillOpen()) setStatus('not_found');
    }
  };
  // One of the lenses detection offered: chosen as by maker and model.
  const chooseCandidate = async (maker: string, model: string) => {
    const path = selectedImage?.path;
    if (!path) return;
    const distortion = await params(maker, model);
    if (!isCurrentEditorImage(path)) return;
    setAdjustments((prev) => ({
      ...prev,
      lensMaker: maker,
      lensModel: model,
      lensDistortionParams: distortion,
      lensCorrectionMode: 'manual',
      lensDistortionEnabled: true
    }));
    setCandidates([]);
    setStatus('idle');
  };
  const chooseMaker = (maker: string) =>
    setAdjustments((prev) => ({
      ...prev,
      lensMaker: maker || null,
      lensModel: null,
      lensDistortionParams: null,
      lensCorrectionMode: 'manual',
      // A replacement lens starts on, whatever the imported correction was.
      lensDistortionEnabled: true,
      lensVignetteEnabled: true
    }));
  const chooseModel = async (model: string) => {
    const maker = adjustments.lensMaker;
    const path = selectedImage?.path;
    if (!maker || !path) return;
    const distortion = model ? await params(maker, model) : null;
    if (!isCurrentEditorImage(path)) return;
    setAdjustments((prev) => ({
      ...prev,
      lensModel: model || null,
      lensDistortionParams: distortion,
      lensCorrectionMode: 'manual',
      lensDistortionEnabled: true
    }));
  };
  const amount = (
    label: string,
    key: 'lensDistortionAmount' | 'lensVignetteAmount' | 'lensTcaAmount',
    // The camera's data has no curve for this correction.
    unavailable = false
  ) => (
    <AdjustmentControl
      key={key}
      label={label}
      value={adjustments[key] ?? 100}
      min={0}
      max={200}
      step={1}
      defaultValue={100}
      unit="%"
      disabled={!ready || !enabled || importedOff || unavailable}
      peek
      onChange={(value) => setAdjustments((prev) => ({ ...prev, [key]: value }))}
      onInteraction={(active) => setEditor({ isSliderDragging: active })}
    />
  );

  return (
    <ToolGroup
      title="Lens correction"
      label={t('studio.lens.title')}
      onReset={() =>
        setAdjustments((prev) => ({
          ...prev,
          ...LENS_PROFILE_OFF,
          lensManualVignetteAmount: undefined,
          lensManualVignetteMidpoint: undefined,
          diffractionCorrection: undefined,
          diffractionVersion: undefined
        }))
      }
    >
      <label className="studio-check studio-lens-enable">
        <input
          type="checkbox"
          checked={enabled && !importedOff}
          disabled={!ready || status === 'detecting'}
          onChange={(e) => {
            // The imported correction is switched, not deleted: off keeps
            // it (and its amounts) for On to bring back exactly. Its
            // vignetting (Capture One's Light Falloff) switches with it.
            if (importedMode) {
              const on = e.target.checked;
              return setAdjustments((prev) => ({ ...prev, lensDistortionEnabled: on, lensVignetteEnabled: on }));
            }
            return e.target.checked ? void enable() : setAdjustments((prev) => ({ ...prev, ...LENS_PROFILE_OFF }));
          }}
        />
        {t('studio.lens.enable')}
      </label>
      {status === 'detecting' && <p className="studio-metadata-note">{t('studio.lens.lookingUp')}</p>}
      {status === 'not_found' && (
        <p className="studio-metadata-note">
          {exif.LensModel || exif.Model
            ? t('studio.lens.notFound', { lens: exif.LensModel || exif.Model })
            : t('studio.lens.notFoundPhoto')}
        </p>
      )}
      {status === 'ambiguous' && candidates.length > 0 && (
        <div className="studio-metadata-note">
          <p>{t('studio.lens.ambiguous')}</p>
          {candidates.map(([maker, model]) => (
            <button
              key={`${maker}\u0000${model}`}
              className="studio-text-button"
              disabled={!ready}
              onClick={() => void chooseCandidate(maker, model)}
            >
              {`${maker} ${model}`}
            </button>
          ))}
        </div>
      )}
      {importedMode ? (
        <div className="studio-metadata-field">
          <span>{t('studio.lens.profile')}</span>
          <span className="studio-lens-profile">
            {t('studio.lens.importedCorrection')}
            <button
              className="studio-text-button"
              title={t('studio.lens.useDatabaseTitle')}
              onClick={() => chooseMaker('')}
            >
              {t('studio.lens.useDatabase')}
            </button>
          </span>
        </div>
      ) : cameraMode && enabled ? (
        <div className="studio-metadata-field">
          <span>{t('studio.lens.profile')}</span>
          <span className="studio-lens-profile">
            {camera ? t('studio.lens.cameraDataOf', { maker: camera.maker }) : t('studio.lens.cameraData')}
            <button
              className="studio-text-button"
              title={t('studio.lens.useDatabaseTitle')}
              onClick={() => chooseMaker('')}
            >
              {t('studio.lens.useDatabase')}
            </button>
          </span>
        </div>
      ) : (
        <>
          <label className="studio-metadata-field">
            <span>{t('studio.lens.make')}</span>
            <select
              aria-label={t('studio.lens.aria.make')}
              value={adjustments.lensMaker ?? ''}
              disabled={!ready}
              onChange={(e) => chooseMaker(e.target.value)}
            >
              <option value="">{t('studio.lens.none')}</option>
              {makers.map((maker) => (
                <option key={maker} value={maker}>
                  {maker}
                </option>
              ))}
            </select>
          </label>
          <label className="studio-metadata-field">
            <span>{t('studio.lens.model')}</span>
            <select
              aria-label={t('studio.lens.aria.model')}
              value={adjustments.lensModel ?? ''}
              disabled={!ready || !adjustments.lensMaker}
              onChange={(e) => void chooseModel(e.target.value)}
            >
              <option value="">{adjustments.lensMaker ? t('studio.lens.chooseLens') : '—'}</option>
              {adjustments.lensModel && !lenses.includes(adjustments.lensModel) && (
                <option value={adjustments.lensModel}>{adjustments.lensModel}</option>
              )}
              {lenses.map((lens) => (
                <option key={lens} value={lens}>
                  {lens}
                </option>
              ))}
            </select>
          </label>
          {camera && (
            <button className="studio-text-button" onClick={() => applyCamera(camera)}>
              {t('studio.lens.useCameraData', { maker: camera.maker })}
            </button>
          )}
        </>
      )}
      {enabled && !adjustments.lensDistortionParams && (
        <p className="studio-metadata-note">{t('studio.lens.noFocalData')}</p>
      )}
      {amount(t('studio.lens.distortion'), 'lensDistortionAmount')}
      {amount(t('studio.lens.vignetting'), 'lensVignetteAmount', cameraMode && !camera?.vignetting)}
      {amount(t('studio.lens.chromaticShort'), 'lensTcaAmount', cameraMode)}
      <AdjustmentControl
        key="lensManualVignetteAmount"
        label={t('studio.lens.manualVignetting')}
        value={adjustments.lensManualVignetteAmount ?? 0}
        min={-100}
        max={100}
        step={1}
        defaultValue={0}
        disabled={!ready}
        peek
        onChange={(value) => setAdjustments((prev) => ({ ...prev, lensManualVignetteAmount: value || undefined }))}
        onInteraction={(active) => setEditor({ isSliderDragging: active })}
      />
      <AdjustmentControl
        key="lensManualVignetteMidpoint"
        label={t('studio.lens.manualVignettingMidpoint')}
        value={adjustments.lensManualVignetteMidpoint ?? 50}
        min={0}
        max={100}
        step={1}
        defaultValue={50}
        disabled={!ready || !adjustments.lensManualVignetteAmount}
        peek
        onChange={(value) =>
          setAdjustments((prev) => ({
            ...prev,
            lensManualVignetteMidpoint: value === 50 ? undefined : value
          }))
        }
        onInteraction={(active) => setEditor({ isSliderDragging: active })}
      />
      <label className="studio-check studio-lens-enable" title={t('studio.lens.diffractionTitle')}>
        <input
          type="checkbox"
          checked={!!adjustments.diffractionCorrection}
          disabled={!ready}
          onChange={(e) =>
            setAdjustments((prev) => ({
              ...prev,
              diffractionCorrection: e.target.checked || undefined,
              // The current lookup (diffraction.rs VERSION) for a new request.
              diffractionVersion: e.target.checked ? DIFFRACTION_VERSION : undefined
            }))
          }
        />
        {t('studio.lens.diffraction')}
      </label>
      <label className="studio-check studio-lens-enable" title={t('studio.lens.removeCaTitle')}>
        <input
          type="checkbox"
          aria-label={t('studio.lens.removeCa')}
          checked={autoCaOn(adjustments)}
          disabled={!ready}
          onChange={(e) => {
            const on = e.target.checked;
            setAdjustments((prev) => {
              // The switch is stored only where it differs from the recipe's
              // default (on for new RAW edits without lens CA data).
              const byDefault = autoCaOn({ ...prev, autoChromaticAberration: undefined });
              return { ...prev, autoChromaticAberration: on === byDefault ? undefined : on };
            });
          }}
        />
        {t('studio.lens.removeCa')}
      </label>
    </ToolGroup>
  );
}
