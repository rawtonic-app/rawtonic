import { expect, it } from 'vitest';
import {
  AUTO_CA_VERSION,
  CAMERA_CA_VERSION,
  CAMERA_GEOMETRY_VERSION,
  FRINGE_VERSION,
  INITIAL_ADJUSTMENTS,
  KEYLESS_EDIT_FRINGE_VERSION,
  SOURCE_FRAME_VERSION,
  type Adjustments
} from './adjustments';
import { cameraLensRequest, newSaved, savedSourceFrame, withNeverEditedDefaults } from './neverEdited';

it('gives a never-edited RAW its defaults but keeps versions its recipe states', async () => {
  // As get_camera_lens_profile answers a never-edited request
  // (`embedded_lens::never_edited_lens`): the export default's settings.
  const camera = async () => ({
    settings: {
      lensCorrectionMode: 'camera',
      lensDistortionParams: { k1: 0.1 } as unknown as Adjustments['lensDistortionParams'],
      cameraCaVersion: CAMERA_CA_VERSION,
      cameraGeometryVersion: CAMERA_GEOMETRY_VERSION
    } as Partial<Adjustments>
  });
  const fresh = await withNeverEditedDefaults({ ...INITIAL_ADJUSTMENTS }, null, true, camera);
  expect([fresh.fringeVersion, fresh.autoCaVersion, fresh.lensCorrectionMode]).toEqual([
    FRINGE_VERSION,
    AUTO_CA_VERSION,
    'camera'
  ]);
  expect(fresh.cameraGeometryVersion).toBe(CAMERA_GEOMETRY_VERSION);
  // Pasted with the processing versions (no lens mode): those stay.
  const saved = { exposure: 1, fringeVersion: 0, autoCaVersion: 1 };
  const pasted = await withNeverEditedDefaults(
    { ...INITIAL_ADJUSTMENTS, ...saved } as Adjustments,
    saved,
    true,
    camera
  );
  expect([pasted.fringeVersion, pasted.autoCaVersion]).toEqual([0, 1]);
  expect(pasted.lensCorrectionMode).toBe('camera');
});

it('keeps the edge-fringe pass before version 7 for a batch edit without the key', async () => {
  const batch = { exposure: 1 };
  const opened = await withNeverEditedDefaults(
    { ...INITIAL_ADJUSTMENTS, ...batch } as Adjustments,
    batch,
    true,
    async () => null
  );
  expect(opened.fringeVersion).toBe(KEYLESS_EDIT_FRINGE_VERSION);
  // A Reset (empty recipe) is a new edit.
  const reset = await withNeverEditedDefaults({ ...INITIAL_ADJUSTMENTS }, {}, true, async () => null);
  expect(reset.fringeVersion).toBe(FRINGE_VERSION);
});

it('asks for the camera lens data of the frame a saved recipe develops', () => {
  // Never edited, or a Reset of a never-edited photo: the newest frame.
  expect(savedSourceFrame(null)).toBe(SOURCE_FRAME_VERSION);
  expect(savedSourceFrame({})).toBe(SOURCE_FRAME_VERSION);
  expect(savedSourceFrame({ is_null: true })).toBe(SOURCE_FRAME_VERSION);
  // A Reset keeps the edited photo's frame.
  expect(savedSourceFrame({ sourceFrameVersion: 0 })).toBe(0);
  expect(savedSourceFrame({ sourceFrameVersion: 1, exposure: 1 })).toBe(1);
  // An edit from before the key (a batch paste without a lens mode, too):
  // the first frame, as source_frame::requested.
  expect(savedSourceFrame({ exposure: 1 })).toBe(0);
});

it('counts a Library Reset read from a library (its colour label written in) as new', () => {
  // The library writes the photo's colour label into each recipe it reads
  // (crates/catalog `apply_editor_metadata`); a Reset's recipe stays new.
  expect(newSaved({ colorLabel: '' })).toBe(true);
  expect(newSaved({ colorLabel: 'Red', sourceFrameVersion: 0 })).toBe(true);
  expect(newSaved({ colorLabel: '', exposure: 0.5 } as Partial<Adjustments>)).toBe(false);
});

it('starts a never-edited RAW without camera data on the lensfun default its export uses', async () => {
  // As get_camera_lens_profile answers a never-edited request
  // (`embedded_lens::never_edited_lens`, an EOS R CR3 with an exactly named
  // lens): the export default's settings with their stamp.
  const params = { k1: 0.01, model: 0 } as unknown as Adjustments['lensDistortionParams'];
  const lensfun = {
    lensCorrectionMode: 'auto',
    lensMaker: 'Canon',
    lensModel: 'Canon RF 24-105mm F4L IS USM',
    lensDistortionParams: params,
    lensProfileFor: '["auto","Canon","Canon RF 24-105mm F4L IS USM",{"k1":0.01}]'
  } as Partial<Adjustments>;
  const opened = await withNeverEditedDefaults({ ...INITIAL_ADJUSTMENTS }, null, true, async () => ({
    settings: lensfun
  }));
  expect(opened).toMatchObject(lensfun);
  // Not the camera's data: no camera versions.
  expect(opened.cameraCaVersion).toBe(INITIAL_ADJUSTMENTS.cameraCaVersion);
  expect(opened.cameraGeometryVersion).toBe(INITIAL_ADJUSTMENTS.cameraGeometryVersion);
  // The request asks for it; the Lens tool's own camera-data query does not.
  expect(cameraLensRequest('/job/IMG_1.CR3', null)).toMatchObject({ neverEdited: true });
});

it('takes the camera versions the export default read, not the ones it asked for', async () => {
  // A disconnected RAF whose previews hold geometry 10 (review round 2).
  const params = { k1: 0.01 } as unknown as Adjustments['lensDistortionParams'];
  const settings = {
    lensCorrectionMode: 'camera',
    lensDistortionParams: params,
    cameraCaVersion: CAMERA_CA_VERSION,
    cameraGeometryVersion: 10
  } as Partial<Adjustments>;
  const opened = await withNeverEditedDefaults({ ...INITIAL_ADJUSTMENTS }, null, true, async () => ({
    settings
  }));
  expect(opened).toMatchObject(settings);
});
