// The editor's mirror of the recipe's photo-wide version keys
// (`recipe_versions::PHOTO_VERSION_KEYS`, written to
// crates/engine/tests/fixtures/version-keys.json by its Rust test): a new
// edit writes every key the engine's new edit writes, at the same version,
// and a never-edited RAW's saved recipe without the keys renders the same
// pinned versions as its export (VKEY1, docs/RECIPE_SCHEMA.md "Version keys").
import { describe, expect, it } from 'vitest';
import versionKeys from '../../crates/engine/tests/fixtures/version-keys.json';
import {
  KEYLESS_EDIT_AUTO_CA_VERSION,
  KEYLESS_EDIT_CAMERA_CA_VERSION,
  KEYLESS_EDIT_CAMERA_GEOMETRY_VERSION,
  KEYLESS_EDIT_COLOR_NOISE_VERSION,
  KEYLESS_EDIT_FRINGE_VERSION,
  initialAdjustmentsFor,
  type Adjustments
} from './adjustments';
import { applyNeverEditedDefaults, cameraLensRequest, savedCameraVersions, savedSourceFrame } from './neverEdited';

type Entry = { key: string; current: number; newEdit: 'all' | 'raw' | 'withSwitch'; keylessEdit: number };
const photo = versionKeys.photo as Entry[];
const entry = (key: string): Entry => photo.find((e) => e.key === key) as Entry;

describe('version keys', () => {
  it('a new edit writes every photo-wide key the engine writes, at its version', () => {
    for (const isRaw of [true, false]) {
      const recipe = initialAdjustmentsFor(isRaw) as unknown as Record<string, unknown>;
      for (const { key, current, newEdit } of photo) {
        const wanted = newEdit === 'all' || (newEdit === 'raw' && isRaw) ? current : undefined;
        expect([key, isRaw, recipe[key]]).toEqual([key, isRaw, wanted]);
      }
      const written = Object.keys(recipe).filter((key) => key.endsWith('Version'));
      const listed = new Set([...photo.map((e) => e.key), ...versionKeys.parts]);
      expect(written.filter((key) => !listed.has(key))).toEqual([]);
    }
  });

  it("the editor's pins equal the engine's", () => {
    expect(entry('fringeVersion').keylessEdit).toBe(KEYLESS_EDIT_FRINGE_VERSION);
    expect(entry('colorNoiseVersion').keylessEdit).toBe(KEYLESS_EDIT_COLOR_NOISE_VERSION);
    expect(entry('autoCaVersion').keylessEdit).toBe(KEYLESS_EDIT_AUTO_CA_VERSION);
    expect(entry('cameraCaVersion').keylessEdit).toBe(KEYLESS_EDIT_CAMERA_CA_VERSION);
    expect(entry('cameraGeometryVersion').keylessEdit).toBe(KEYLESS_EDIT_CAMERA_GEOMETRY_VERSION);
  });

  it("a batch edit's saved recipe without the keys opens with the pinned lens passes", () => {
    const saved = { exposure: 0.5 };
    // As get_camera_lens_profile answers the request for it
    // (`cameraLensRequest`, which asks at the pinned camera versions
    // `savedCameraVersions` gives below): the export default's settings.
    const camera = {
      settings: {
        lensCorrectionMode: 'camera',
        lensDistortionParams: {} as Adjustments['lensDistortionParams'],
        cameraCaVersion: entry('cameraCaVersion').keylessEdit,
        cameraGeometryVersion: entry('cameraGeometryVersion').keylessEdit
      } as Partial<Adjustments>
    };
    const recipe = applyNeverEditedDefaults({ exposure: 0.5 } as Adjustments, saved, true, camera);
    expect(recipe.fringeVersion).toBe(entry('fringeVersion').keylessEdit);
    expect(recipe.autoCaVersion).toBe(entry('autoCaVersion').keylessEdit);
    expect(recipe.cameraCaVersion).toBe(entry('cameraCaVersion').keylessEdit);
    expect(recipe.cameraGeometryVersion).toBe(entry('cameraGeometryVersion').keylessEdit);
    expect(savedSourceFrame(saved)).toBe(entry('sourceFrameVersion').keylessEdit);
    // A new recipe reads the camera's data at the current versions; a saved
    // one at its own keys, never below the pin (embedded_lens::never_edited_versions).
    expect(savedCameraVersions(null)).toEqual({
      caVersion: entry('cameraCaVersion').current,
      geometryVersion: entry('cameraGeometryVersion').current
    });
    expect(savedCameraVersions({ exposure: 0.5, cameraCaVersion: 0, cameraGeometryVersion: 10 })).toEqual({
      caVersion: entry('cameraCaVersion').keylessEdit,
      geometryVersion: entry('cameraGeometryVersion').keylessEdit
    });
    // The request Develop sends opens this recipe's lens data exactly at the
    // pinned versions (get_camera_lens_profile's caVersion/geometryVersion),
    // never the current ones: else opening a batch edit's RAW would read the
    // wrong camera versions while this test's mock still answered with the pins.
    expect(cameraLensRequest('/job/IMG_1.CR3', { exposure: 0.5 })).toMatchObject({
      caVersion: entry('cameraCaVersion').keylessEdit,
      geometryVersion: entry('cameraGeometryVersion').keylessEdit
    });
  });
});
