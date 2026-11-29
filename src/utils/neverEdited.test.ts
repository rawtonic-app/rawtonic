import { expect, it } from 'vitest';
import {
  AUTO_CA_VERSION,
  CAMERA_GEOMETRY_VERSION,
  FRINGE_VERSION,
  INITIAL_ADJUSTMENTS,
  KEYLESS_EDIT_FRINGE_VERSION,
  SOURCE_FRAME_VERSION,
  type Adjustments
} from './adjustments';
import { newSaved, savedSourceFrame, withNeverEditedDefaults } from './neverEdited';

it('gives a never-edited RAW its defaults but keeps versions its recipe states', async () => {
  const camera = async () => ({ params: { k1: 0.1 } as unknown as Adjustments['lensDistortionParams'] });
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
