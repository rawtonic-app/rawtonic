import { describe, expect, it } from 'vitest';
import { blendPreset } from './presetAmount';
import {
  CURVE_VERSION,
  LONG_CURVE_VERSION,
  editedCurvesVersion,
  ADJUSTMENT_GROUPS,
  COLOR_NOISE_VERSION,
  KEYLESS_EDIT_COLOR_NOISE_VERSION,
  COPYABLE_ADJUSTMENT_KEYS,
  INITIAL_ADJUSTMENTS,
  NON_COPYABLE_ADJUSTMENT_KEYS,
  RAW_DETAIL_DEFAULTS,
  TONE_VERSION,
  KEYLESS_TONE_VERSION,
  CLARITY_VERSION,
  VIBRANCE_VERSION,
  withVibranceVersion,
  DEHAZE_VERSION,
  withDehazeVersion,
  layersUseDehaze,
  layersUseGrading,
  layersUseMixer,
  withPresetVersions,
  withColorGradingVersion,
  withHslVersion,
  layersUseVibrance,
  STRUCTURE_VERSION,
  withStructureVersion,
  layersUseStructure,
  layersUseWhiteBalance,
  withWhiteBalanceVersions,
  TEMPERATURE_VERSION,
  TINT_VERSION,
  FRINGE_VERSION,
  RENDER_VERSION,
  DEFRINGE_VERSION,
  BW_VERSION,
  COLOR_GRADING_VERSION,
  HSL_VERSION,
  SHARPEN_VERSION,
  LUMA_NOISE_VERSION,
  AI_DENOISE_VERSION,
  withAiDenoiseVersion,
  withDiffractionVersion,
  withLutVersion,
  withLutSelection,
  LUT_VERSION,
  withSharpenVersion,
  withLumaNoiseVersion,
  pastedAdjustments,
  PasteMode,
  AUTO_CA_VERSION,
  autoCaOn,
  colorNoiseMultiscale,
  initialAdjustmentsFor,
  normalizeLoadedAdjustments,
  sameAdjustmentValue,
  effectiveGrainStructure,
  withGrainStructure,
  withNewGrainStructure,
  promoteLookReading,
  onlyLookReadingMoved,
  withGrainVersion,
  withLegacyGrainVersion,
  GRAIN_VERSION,
  type Adjustments
} from './adjustments';
import settings from '../../src-tauri/src/app_settings.rs?raw';

describe('RAW detail defaults', () => {
  it('start new RAW photos with Lightroom capture sharpening and colour noise reduction', () => {
    const raw = initialAdjustmentsFor(true);
    expect(raw.sharpness).toBe(RAW_DETAIL_DEFAULTS.sharpness);
    expect(raw.colorNoiseReduction).toBe(RAW_DETAIL_DEFAULTS.colorNoiseReduction);
    expect(raw.lumaNoiseReduction).toBe(RAW_DETAIL_DEFAULTS.lumaNoiseReduction);
    const other = initialAdjustmentsFor(false);
    expect(other.sharpness).toBe(0);
    expect(other.colorNoiseReduction).toBe(0);
    expect(INITIAL_ADJUSTMENTS.sharpness).toBe(0);
  });

  it('fill only missing values of saved RAW recipes, keeping saved zeros', () => {
    const saved = { sharpness: 0, colorNoiseReduction: 0 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(saved, true).sharpness).toBe(0);
    expect(normalizeLoadedAdjustments(saved, true).colorNoiseReduction).toBe(0);
    const partial = { exposure: 0.5 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(partial, true).sharpness).toBe(40);
    expect(normalizeLoadedAdjustments(partial, false).sharpness).toBe(0);
  });

  it('keep the colour noise filter a saved recipe rendered with', () => {
    expect(COLOR_NOISE_VERSION).toBe(12);
    expect(initialAdjustmentsFor(true).colorNoiseVersion).toBe(COLOR_NOISE_VERSION);
    expect(initialAdjustmentsFor(false).colorNoiseVersion).toBe(COLOR_NOISE_VERSION);
    // Saved colour amount without a version: the earlier filter.
    const saved = { colorNoiseReduction: 25 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(saved, true).colorNoiseVersion).toBeUndefined();
    expect('colorNoiseVersion' in JSON.parse(JSON.stringify(normalizeLoadedAdjustments(saved, true)))).toBe(false);
    // Left to the RAW default: the current one, as the backend renders it.
    // A saved edit left to the RAW default keeps version 11; a new recipe
    // takes the current one.
    const partial = { exposure: 0.5 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(partial, true).colorNoiseVersion).toBe(KEYLESS_EDIT_COLOR_NOISE_VERSION);
    expect(normalizeLoadedAdjustments({} as Adjustments, true).colorNoiseVersion).toBe(COLOR_NOISE_VERSION);
    expect(normalizeLoadedAdjustments(partial, false).colorNoiseVersion).toBeUndefined();
    // Saved versions stay, also the earlier multi-scale tunings (2–11).
    const versioned = { colorNoiseReduction: 25, colorNoiseVersion: 2 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(versioned, true).colorNoiseVersion).toBe(2);
    const third = { colorNoiseReduction: 25, colorNoiseVersion: 3 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(third, true).colorNoiseVersion).toBe(3);
    const fourth = { colorNoiseReduction: 25, colorNoiseVersion: 4 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(fourth, true).colorNoiseVersion).toBe(4);
    const fifth = { colorNoiseReduction: 25, colorNoiseVersion: 5 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(fifth, true).colorNoiseVersion).toBe(5);
    const sixth = { colorNoiseReduction: 25, colorNoiseVersion: 6 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(sixth, true).colorNoiseVersion).toBe(6);
    const seventh = { colorNoiseReduction: 25, colorNoiseVersion: 7 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(seventh, true).colorNoiseVersion).toBe(7);
    const eighth = { colorNoiseReduction: 25, colorNoiseVersion: 8 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(eighth, true).colorNoiseVersion).toBe(8);
    const ninth = { colorNoiseReduction: 25, colorNoiseVersion: 9 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(ninth, true).colorNoiseVersion).toBe(9);
    const tenth = { colorNoiseReduction: 25, colorNoiseVersion: 10 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(tenth, true).colorNoiseVersion).toBe(10);
    const eleventh = { colorNoiseReduction: 25, colorNoiseVersion: 11 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(eleventh, true).colorNoiseVersion).toBe(11);
    const first = { colorNoiseReduction: 25, colorNoiseVersion: 1 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(first, true).colorNoiseVersion).toBe(1);
  });

  it('develop versions 2 to 12 on the same base image (multi-scale filter)', () => {
    expect(colorNoiseMultiscale({ colorNoiseVersion: 12 }, true)).toBe(true);
    expect(colorNoiseMultiscale({ colorNoiseVersion: 11 }, true)).toBe(true);
    expect(colorNoiseMultiscale({ colorNoiseVersion: 10 }, true)).toBe(true);
    expect(colorNoiseMultiscale({ colorNoiseVersion: 9 }, true)).toBe(true);
    expect(colorNoiseMultiscale({ colorNoiseVersion: 8 }, true)).toBe(true);
    expect(colorNoiseMultiscale({ colorNoiseVersion: 7 }, true)).toBe(true);
    expect(colorNoiseMultiscale({ colorNoiseVersion: 6 }, true)).toBe(true);
    expect(colorNoiseMultiscale({ colorNoiseVersion: 5 }, true)).toBe(true);
    expect(colorNoiseMultiscale({ colorNoiseVersion: 4 }, true)).toBe(true);
    expect(colorNoiseMultiscale({ colorNoiseVersion: 3 }, true)).toBe(true);
    expect(colorNoiseMultiscale({ colorNoiseVersion: 2 }, true)).toBe(true);
    expect(colorNoiseMultiscale({ colorNoiseVersion: 1 }, true)).toBe(false);
    expect(colorNoiseMultiscale({ colorNoiseReduction: 25 }, true)).toBe(false);
    expect(colorNoiseMultiscale({}, true)).toBe(true);
    expect(colorNoiseMultiscale({}, false)).toBe(false);
  });

  it('starts new edits on the current render version and keeps saved recipes on theirs', () => {
    expect(initialAdjustmentsFor(true).renderVersion).toBe(RENDER_VERSION);
    expect(initialAdjustmentsFor(false).renderVersion).toBe(RENDER_VERSION);
    const saved = { ...INITIAL_ADJUSTMENTS, exposure: 0.5 } as Adjustments;
    expect('renderVersion' in JSON.parse(JSON.stringify(normalizeLoadedAdjustments(saved, true)))).toBe(false);
    expect(
      'renderVersion' in JSON.parse(JSON.stringify(normalizeLoadedAdjustments({ exposure: 0.5 } as Adjustments, true)))
    ).toBe(false);
    expect(normalizeLoadedAdjustments({ ...saved, renderVersion: 2 }, false).renderVersion).toBe(2);
    expect(COPYABLE_ADJUSTMENT_KEYS).not.toContain('renderVersion');
    // Library Reset saves an empty recipe (loading stamps only its lens
    // lookup): it renders as a new edit, here as in the backend.
    expect(normalizeLoadedAdjustments({} as Adjustments, true).renderVersion).toBe(RENDER_VERSION);
    expect(
      normalizeLoadedAdjustments({ lensProfileFor: '["manual",null,null,null]' } as Adjustments, true).renderVersion
    ).toBe(RENDER_VERSION);
  });

  it('start new RAW edits with the edge-fringe pass and keep saved recipes without it', () => {
    expect(initialAdjustmentsFor(true).fringeVersion).toBe(FRINGE_VERSION);
    expect(initialAdjustmentsFor(false).fringeVersion).toBeUndefined();
    const saved = { ...INITIAL_ADJUSTMENTS, sharpness: 40 } as Adjustments;
    expect(normalizeLoadedAdjustments(saved, true).fringeVersion).toBeUndefined();
    expect('fringeVersion' in JSON.parse(JSON.stringify(normalizeLoadedAdjustments(saved, true)))).toBe(false);
    const versioned = { ...INITIAL_ADJUSTMENTS, fringeVersion: 1 } as Adjustments;
    expect(normalizeLoadedAdjustments(versioned, true).fringeVersion).toBe(1);
    // Version 5 is version 4 on the GPU, version 6 keeps 7 × 7 windows on
    // moderately noisy photos: new edits take 6, saved edits keep theirs.
    expect(FRINGE_VERSION).toBe(7);
    const fifth = { ...INITIAL_ADJUSTMENTS, fringeVersion: 5 } as Adjustments;
    expect(normalizeLoadedAdjustments(fifth, true).fringeVersion).toBe(5);
    const fourth = { ...INITIAL_ADJUSTMENTS, fringeVersion: 4 } as Adjustments;
    expect(normalizeLoadedAdjustments(fourth, true).fringeVersion).toBe(4);
  });

  it('keep the Defringe detector a saved recipe rendered with', () => {
    expect(initialAdjustmentsFor(true).defringeVersion).toBe(DEFRINGE_VERSION);
    expect(initialAdjustmentsFor(false).defringeVersion).toBe(DEFRINGE_VERSION);
    // A recipe without Defringe renders the same with either detector.
    const unused = { ...INITIAL_ADJUSTMENTS, sharpness: 40 } as Adjustments;
    expect(normalizeLoadedAdjustments(unused, true).defringeVersion).toBe(DEFRINGE_VERSION);
    // One that uses it keeps the earlier detector (missing key).
    const purple = { ...INITIAL_ADJUSTMENTS, defringePurpleAmount: 10 } as Adjustments;
    expect(normalizeLoadedAdjustments(purple, true).defringeVersion).toBeUndefined();
    expect('defringeVersion' in JSON.parse(JSON.stringify(normalizeLoadedAdjustments(purple, true)))).toBe(false);
    const layer = {
      ...INITIAL_ADJUSTMENTS,
      masks: [
        { id: 'm', name: 'm', visible: true, invert: false, opacity: 100, subMasks: [], adjustments: { defringe: 50 } }
      ]
    } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(layer, true).defringeVersion).toBeUndefined();
    expect(normalizeLoadedAdjustments({ ...purple, defringeVersion: 2 }, true).defringeVersion).toBe(2);
  });

  it('keep the B&W mix response a saved recipe rendered with', () => {
    expect(BW_VERSION).toBe(2);
    expect(initialAdjustmentsFor(true).bwVersion).toBe(BW_VERSION);
    expect(initialAdjustmentsFor(false).bwVersion).toBe(BW_VERSION);
    // A recipe in colour, or converted with every slider at 0, renders the
    // same with either response.
    const colour = {
      ...INITIAL_ADJUSTMENTS,
      grayMixer: { ...INITIAL_ADJUSTMENTS.grayMixer, blue: -40 }
    } as Adjustments;
    expect(normalizeLoadedAdjustments(colour, true).bwVersion).toBe(BW_VERSION);
    const neutral = { ...INITIAL_ADJUSTMENTS, blackAndWhite: true } as Adjustments;
    expect(normalizeLoadedAdjustments(neutral, true).bwVersion).toBe(BW_VERSION);
    // A converted recipe with a mix keeps the first response (missing key).
    const mixed = { ...colour, blackAndWhite: true } as Adjustments;
    expect(normalizeLoadedAdjustments(mixed, true).bwVersion).toBeUndefined();
    expect('bwVersion' in JSON.parse(JSON.stringify(normalizeLoadedAdjustments(mixed, true)))).toBe(false);
    expect(normalizeLoadedAdjustments({ ...mixed, bwVersion: 2 }, true).bwVersion).toBe(2);
    // A paste of the mix states the source's response (1 for the older edit).
    const pasted = pastedAdjustments(
      normalizeLoadedAdjustments(mixed, true),
      ['blackAndWhite', 'grayMixer', 'bwVersion'],
      PasteMode.Replace
    );
    expect(JSON.parse(JSON.stringify(pasted)).bwVersion).toBe(1);
    expect(pastedAdjustments({ ...mixed, bwVersion: 2 }, ['grayMixer', 'bwVersion'], PasteMode.Merge).bwVersion).toBe(
      2
    );
  });

  it('keep the colour grading response a saved recipe rendered with', () => {
    expect(COLOR_GRADING_VERSION).toBe(4);
    expect(initialAdjustmentsFor(true).colorGradingVersion).toBe(COLOR_GRADING_VERSION);
    expect(initialAdjustmentsFor(false).colorGradingVersion).toBe(COLOR_GRADING_VERSION);
    // Neutral wheels render the same with either response; Blending and
    // Balance alone render nothing.
    expect(normalizeLoadedAdjustments({ ...INITIAL_ADJUSTMENTS } as Adjustments, true).colorGradingVersion).toBe(
      COLOR_GRADING_VERSION
    );
    const balanced = {
      ...INITIAL_ADJUSTMENTS,
      colorGrading: { ...INITIAL_ADJUSTMENTS.colorGrading, blending: 80, balance: -40 }
    } as Adjustments;
    expect(normalizeLoadedAdjustments(balanced, true).colorGradingVersion).toBe(COLOR_GRADING_VERSION);
    // A recipe that graded, on the photo or a layer, keeps the first
    // response (missing key).
    const graded = {
      ...INITIAL_ADJUSTMENTS,
      colorGrading: { ...INITIAL_ADJUSTMENTS.colorGrading, shadows: { hue: 220, saturation: 30, luminance: 0 } }
    } as Adjustments;
    expect(normalizeLoadedAdjustments(graded, true).colorGradingVersion).toBeUndefined();
    const luminance = {
      ...INITIAL_ADJUSTMENTS,
      colorGrading: { ...INITIAL_ADJUSTMENTS.colorGrading, highlights: { hue: 0, saturation: 0, luminance: -20 } }
    } as Adjustments;
    expect(normalizeLoadedAdjustments(luminance, true).colorGradingVersion).toBeUndefined();
    const layerOnly = {
      masks: [{ adjustments: { colorGrading: { highlights: { hue: 40, saturation: 20, luminance: 0 } } } }]
    } as unknown as Adjustments;
    expect(
      normalizeLoadedAdjustments({ ...INITIAL_ADJUSTMENTS, ...layerOnly } as Adjustments, true).colorGradingVersion
    ).toBeUndefined();
    expect(normalizeLoadedAdjustments({ ...graded, colorGradingVersion: 2 }, true).colorGradingVersion).toBe(2);
    // A paste of the grading states the source's response (1 for the older edit).
    const pasted = pastedAdjustments(
      normalizeLoadedAdjustments(graded, true),
      ['colorGrading', 'colorGradingVersion'],
      PasteMode.Replace
    );
    expect(JSON.parse(JSON.stringify(pasted)).colorGradingVersion).toBe(1);
    expect(
      pastedAdjustments({ ...graded, colorGradingVersion: 2 }, ['colorGrading', 'colorGradingVersion'], PasteMode.Merge)
        .colorGradingVersion
    ).toBe(2);
    // Copied layers that grade carry the source's response; a layer-only
    // preset from before the key states version 1.
    expect(withColorGradingVersion(layerOnly, { colorGradingVersion: 2 }).colorGradingVersion).toBe(2);
    expect(withPresetVersions(layerOnly).colorGradingVersion).toBe(1);
    expect(layersUseGrading(layerOnly)).toBe(true);
    expect(layersUseGrading({ masks: [{ adjustments: { saturation: 50 } }] } as unknown as Adjustments)).toBe(false);
  });

  it('keep the colour mixer response a saved recipe rendered with', () => {
    expect(HSL_VERSION).toBe(3);
    expect(initialAdjustmentsFor(true).hslVersion).toBe(HSL_VERSION);
    expect(initialAdjustmentsFor(false).hslVersion).toBe(HSL_VERSION);
    // Every mixer slider at 0 renders the same with either response.
    expect(normalizeLoadedAdjustments({ ...INITIAL_ADJUSTMENTS } as Adjustments, true).hslVersion).toBe(HSL_VERSION);
    // A recipe that moved a mixer slider, on the photo or a layer, keeps the
    // first response (missing key).
    const moved = {
      ...INITIAL_ADJUSTMENTS,
      hsl: { ...INITIAL_ADJUSTMENTS.hsl, blues: { hue: 0, saturation: -30, luminance: 0 } }
    } as Adjustments;
    expect(normalizeLoadedAdjustments(moved, true).hslVersion).toBeUndefined();
    const layer = {
      ...INITIAL_ADJUSTMENTS,
      masks: [
        {
          id: 'm',
          name: 'm',
          visible: true,
          invert: false,
          opacity: 100,
          subMasks: [],
          adjustments: { hsl: { reds: { hue: 10 } } }
        }
      ]
    } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(layer, true).hslVersion).toBeUndefined();
    expect(normalizeLoadedAdjustments({ ...moved, hslVersion: 2 }, true).hslVersion).toBe(2);
    // A paste of the mixer states the source's response (1 for the older edit).
    const pasted = pastedAdjustments(normalizeLoadedAdjustments(moved, true), ['hsl', 'hslVersion'], PasteMode.Replace);
    expect(JSON.parse(JSON.stringify(pasted)).hslVersion).toBe(1);
    expect(pastedAdjustments({ ...moved, hslVersion: 2 }, ['hsl', 'hslVersion'], PasteMode.Merge).hslVersion).toBe(2);
    // Copied layers that use the mixer carry the source's response; a
    // layer-only preset from before the key states version 1.
    const layerOnly = { masks: [{ adjustments: { hsl: { blues: { saturation: -30 } } } }] } as unknown as Adjustments;
    expect(withHslVersion(layerOnly, { hslVersion: 2 }).hslVersion).toBe(2);
    expect(withPresetVersions(layerOnly).hslVersion).toBe(1);
    expect(layersUseMixer(layerOnly)).toBe(true);
    expect(layersUseMixer({ masks: [{ adjustments: { saturation: 50 } }] } as unknown as Adjustments)).toBe(false);
  });

  it('carry the AI Denoise version with a copied amount', () => {
    // The source's version goes along.
    expect(withAiDenoiseVersion({ aiDenoise: 60 }, { aiDenoiseVersion: 2 }).aiDenoiseVersion).toBe(2);
    // Presets and recipes from before the key: version 1 above 0, the current one at 0.
    expect(withAiDenoiseVersion({ aiDenoise: 60 }).aiDenoiseVersion).toBe(1);
    expect(withAiDenoiseVersion({ aiDenoise: 0 }).aiDenoiseVersion).toBe(AI_DENOISE_VERSION);
    expect(withAiDenoiseVersion({ aiDenoise: 60, aiDenoiseVersion: 3 }, { aiDenoiseVersion: 2 }).aiDenoiseVersion).toBe(
      3
    );
    // Nothing to carry without an amount.
    expect('aiDenoiseVersion' in withAiDenoiseVersion({ exposure: 1 } as Partial<Adjustments>)).toBe(false);
  });

  it('carry the AI Denoise quality with a copied amount', () => {
    // The source's quality goes along; without one it renders Full, so the
    // destination gets Full, never its own quality under the copied amount.
    expect(withAiDenoiseVersion({ aiDenoise: 60 }, { aiDenoiseQuality: 'fast' }).aiDenoiseQuality).toBe('fast');
    expect(withAiDenoiseVersion({ aiDenoise: 60 }).aiDenoiseQuality).toBe('full');
    expect(withAiDenoiseVersion({ aiDenoise: 60, aiDenoiseQuality: undefined }, {}).aiDenoiseQuality).toBe('full');
    expect(
      withAiDenoiseVersion({ aiDenoise: 60, aiDenoiseVersion: 5, aiDenoiseQuality: 'fast' }, {}).aiDenoiseQuality
    ).toBe('fast');
    // At 0 the quality renders nothing: none is written.
    expect('aiDenoiseQuality' in withAiDenoiseVersion({ aiDenoise: 0 })).toBe(false);
  });

  it('carry the diffraction version with a copied or preset correction', () => {
    // A recipe or preset from before the key renders version 1; pasted onto a
    // photo whose recipe says 2, it must still render 1.
    expect(withDiffractionVersion({ diffractionCorrection: true }).diffractionVersion).toBe(1);
    expect(withDiffractionVersion({ diffractionCorrection: true }, {}).diffractionVersion).toBe(1);
    // The source's version goes along; an explicit one stays.
    expect(withDiffractionVersion({ diffractionCorrection: true }, { diffractionVersion: 2 }).diffractionVersion).toBe(
      2
    );
    expect(withDiffractionVersion({ diffractionCorrection: true, diffractionVersion: 2 }).diffractionVersion).toBe(2);
    // Nothing to carry when the correction is not copied on.
    expect('diffractionVersion' in withDiffractionVersion({ exposure: 1 } as Partial<Adjustments>)).toBe(false);
  });

  it('carry the LUT reading with a copied, preset or loaded LUT', () => {
    // A LUT from before the key reads a 3D table over 0–1 (version 1), also
    // pasted onto a photo whose recipe says 2.
    expect(withLutVersion({ lutPath: '/a.cube' }).lutVersion).toBe(1);
    expect(withLutVersion({ lutPath: '/a.cube' }, { lutVersion: 2 }).lutVersion).toBe(2);
    expect(withLutVersion({ lutPath: '/a.cube', lutVersion: 2 }).lutVersion).toBe(2);
    expect(withPresetVersions({ lutPath: '/a.cube' }).lutVersion).toBe(1);
    expect('lutVersion' in withLutVersion({ lutPath: null })).toBe(false);
    // New edits and recipes without a LUT read new LUTs per the .cube spec.
    expect(initialAdjustmentsFor(true).lutVersion).toBe(LUT_VERSION);
    expect(initialAdjustmentsFor(false).lutVersion).toBe(LUT_VERSION);
    const loaded = { ...INITIAL_ADJUSTMENTS } as Adjustments;
    expect(normalizeLoadedAdjustments(loaded).lutVersion).toBe(LUT_VERSION);
    expect(normalizeLoadedAdjustments({ ...loaded, lutPath: '/a.cube' }).lutVersion).toBe(1);
    expect(normalizeLoadedAdjustments({ ...loaded, lutPath: '/a.cube', lutVersion: 2 }).lutVersion).toBe(2);
  });

  it('send a LUT choice whole when a part of it changes', () => {
    const primary = { lutPath: '/old.cube', lutName: 'old.cube', lutSize: 17, lutVersion: 1 } as Partial<Adjustments>;
    // The same LUT read again (or undone): the reading goes with its LUT.
    expect(withLutSelection({ lutVersion: 1 }, primary)).toMatchObject({
      lutPath: '/old.cube',
      lutName: 'old.cube',
      lutVersion: 1,
      lutData: null
    });
    // A new LUT whose reading is the new-edit default the diff left out.
    expect(withLutSelection({ lutPath: '/new.cube' }, { lutPath: '/new.cube', lutVersion: 2 }).lutVersion).toBe(2);
    expect(withLutSelection({ exposure: 1 }, primary)).toEqual({ exposure: 1 });
  });

  it('move a built-in look of an older reading to the current one only where it renders alike (LOOKGR2)', () => {
    // A saved edit with a built-in look of lutVersion 2, nothing it hides.
    const clean = {
      ...INITIAL_ADJUSTMENTS,
      lutPath: '/res/Warm 200.cube',
      lutIsSceneReferred: true,
      lutVersion: 2,
      vignetteMidpoint: 30,
      colorGrading: { ...INITIAL_ADJUSTMENTS.colorGrading, balance: 20 }
    } as Adjustments;
    const read = (change: Partial<Adjustments>) => promoteLookReading({ ...clean, ...change }).lutVersion;
    expect(read({})).toBe(LUT_VERSION);
    expect(read({ lutVersion: 3 })).toBe(LUT_VERSION);
    expect(read({ lutVersion: undefined })).toBe(LUT_VERSION);
    // A grading hue without saturation is neutral.
    const hueOnly = { ...clean.colorGrading, midtones: { hue: 40, saturation: 0, luminance: 0 } };
    expect(read({ colorGrading: hueOnly })).toBe(LUT_VERSION);
    // Anything the old reading hides keeps it (choosing the look again moves it).
    const grading = { ...clean.colorGrading, midtones: { hue: 40, saturation: 30, luminance: 0 } };
    expect(read({ blackAndWhite: true })).toBe(2);
    expect(read({ colorGrading: grading })).toBe(2);
    expect(read({ vignetteAmount: -30 })).toBe(2);
    const layer = { id: 'l1', adjustments: { colorGrading: grading } } as unknown as Adjustments['masks'][number];
    expect(read({ masks: [layer] })).toBe(2);
    // Display LUTs, no LUT, the current reading: nothing to move.
    expect(read({ lutIsSceneReferred: false })).toBe(2);
    expect(read({ lutPath: null })).toBe(2);
    const current = { ...clean, lutVersion: LUT_VERSION };
    expect(promoteLookReading(current)).toBe(current);
    // Edit all selected: a moved reading is no LUT choice, in either direction.
    const bw = { ...promoteLookReading(clean), blackAndWhite: true };
    expect(onlyLookReadingMoved(clean, bw)).toBe(true);
    expect(onlyLookReadingMoved(bw, clean)).toBe(true);
    // The same look chosen again on an edit whose old reading hides something
    // is one: it goes with its LUT.
    const hidden = { ...clean, vignetteAmount: -30 };
    expect(onlyLookReadingMoved(hidden, { ...hidden, lutVersion: LUT_VERSION })).toBe(false);
    expect(onlyLookReadingMoved(clean, { ...bw, lutPath: '/res/Cool.cube' })).toBe(false);
  });

  it('keep the AI Denoise version a saved recipe rendered with', () => {
    expect(initialAdjustmentsFor(true).aiDenoiseVersion).toBe(AI_DENOISE_VERSION);
    // Without AI Denoise the version does not change the render: the current one.
    const unused = { ...INITIAL_ADJUSTMENTS, aiDenoise: 0 } as Adjustments;
    expect(normalizeLoadedAdjustments(unused, true).aiDenoiseVersion).toBe(AI_DENOISE_VERSION);
    // Also when it was saved with an earlier version: turning AI Denoise on
    // later starts at the current slider mapping.
    expect(normalizeLoadedAdjustments({ ...unused, aiDenoiseVersion: 4 }, true).aiDenoiseVersion).toBe(
      AI_DENOISE_VERSION
    );
    // With it, a recipe without the key stays on version 1 (missing key).
    const used = { ...INITIAL_ADJUSTMENTS, aiDenoise: 60 } as Adjustments;
    expect(normalizeLoadedAdjustments(used, true).aiDenoiseVersion).toBeUndefined();
    expect('aiDenoiseVersion' in JSON.parse(JSON.stringify(normalizeLoadedAdjustments(used, true)))).toBe(false);
    expect(normalizeLoadedAdjustments({ ...used, aiDenoiseVersion: 2 }, true).aiDenoiseVersion).toBe(2);
  });

  it('start new RAW edits with the automatic lateral CA where the lens data has none', () => {
    const fresh = initialAdjustmentsFor(true);
    expect(fresh.autoCaVersion).toBe(AUTO_CA_VERSION);
    expect(initialAdjustmentsFor(false).autoCaVersion).toBeUndefined();
    expect(autoCaOn(fresh)).toBe(true);
    expect(autoCaOn({ ...fresh, autoChromaticAberration: false })).toBe(false);
    const camera = { ...fresh, lensDistortionParams: { k1: 0, k2: 0, k3: 0, tca_vr: 1.001, tca_vb: 1 } } as Adjustments;
    // Version 3 competes with the camera's own CA data; version 2 leaves it.
    expect(autoCaOn(camera)).toBe(true);
    expect(autoCaOn({ ...camera, autoCaVersion: 2 })).toBe(false);
    expect(autoCaOn({ ...camera, lensTcaAmount: 150 })).toBe(false);
    expect(autoCaOn({ ...camera, autoChromaticAberration: false })).toBe(false);
    expect(autoCaOn({ ...camera, lensTcaEnabled: false })).toBe(true);
    expect(autoCaOn({ ...camera, autoChromaticAberration: true })).toBe(true);
    // Saved recipes keep the switch as it was: off unless set.
    const saved = { ...INITIAL_ADJUSTMENTS, sharpness: 40 } as Adjustments;
    expect(normalizeLoadedAdjustments(saved, true).autoCaVersion).toBeUndefined();
    expect(autoCaOn(normalizeLoadedAdjustments(saved, true))).toBe(false);
    expect(autoCaOn({ ...saved, autoChromaticAberration: true })).toBe(true);
  });

  it('keep the Dehaze response a saved recipe rendered with', () => {
    expect(initialAdjustmentsFor(true).dehazeVersion).toBe(DEHAZE_VERSION);
    expect(initialAdjustmentsFor(false).dehazeVersion).toBe(DEHAZE_VERSION);
    const used = { dehaze: -40 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(used, true).dehazeVersion).toBe(1);
    const layered = { masks: [{ adjustments: { dehaze: -30 }, subMasks: [] }] } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(layered, true).dehazeVersion).toBe(1);
    const none = { clarity: 40 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(none, true).dehazeVersion).toBe(DEHAZE_VERSION);
    const old = { dehaze: 40, dehazeVersion: 1 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(old, true).dehazeVersion).toBe(1);
    // Beside Clarity 2–4 Dehaze 4 renders as 3, so a saved recipe states 3.
    for (const clarityVersion of [2, 3, 4]) {
      const saved = { clarity: 30, clarityVersion } as unknown as Adjustments;
      expect(normalizeLoadedAdjustments(saved, true).dehazeVersion).toBe(3);
    }
    const clarity5 = { clarity: 30, clarityVersion: 5 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(clarity5, true).dehazeVersion).toBe(DEHAZE_VERSION);
    // Copied Dehaze carries its response: the source's, else the first.
    expect(withDehazeVersion({ dehaze: -20 } as Partial<Adjustments>)).toEqual({ dehaze: -20, dehazeVersion: 1 });
    expect(withDehazeVersion({ dehaze: -20 }, { dehazeVersion: 2 } as Partial<Adjustments>).dehazeVersion).toBe(2);
    expect(withDehazeVersion({ exposure: 1 } as Partial<Adjustments>)).toEqual({ exposure: 1 });
    // A layer with Dehaze ties the photo's response (Presence's reset keeps it).
    expect(layersUseDehaze({ masks: [{ adjustments: { dehaze: -50 } }] } as unknown as Adjustments)).toBe(true);
    expect(layersUseDehaze({ masks: [{ adjustments: { clarity: 50 } }] } as unknown as Adjustments)).toBe(false);
  });

  it('keep the Vibrance response a saved recipe rendered with', () => {
    expect(initialAdjustmentsFor(true).vibranceVersion).toBe(VIBRANCE_VERSION);
    expect(initialAdjustmentsFor(false).vibranceVersion).toBe(VIBRANCE_VERSION);
    const used = { vibrance: 40 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(used, true).vibranceVersion).toBe(1);
    const layered = { masks: [{ adjustments: { vibrance: -30 }, subMasks: [] }] } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(layered, true).vibranceVersion).toBe(1);
    const none = { saturation: 40 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(none, true).vibranceVersion).toBe(VIBRANCE_VERSION);
    const old = { vibrance: 40, vibranceVersion: 1 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(old, true).vibranceVersion).toBe(1);
    // Copied Vibrance carries its response: the source's, else the first.
    expect(withVibranceVersion({ vibrance: 20 } as Partial<Adjustments>)).toEqual({ vibrance: 20, vibranceVersion: 1 });
    expect(withVibranceVersion({ vibrance: 20 }, { vibranceVersion: 2 } as Partial<Adjustments>).vibranceVersion).toBe(
      2
    );
    expect(withVibranceVersion({ exposure: 1 } as Partial<Adjustments>)).toEqual({ exposure: 1 });
    // A layer with Vibrance ties the photo's response (Presence's reset keeps it).
    expect(layersUseVibrance({ masks: [{ adjustments: { vibrance: 50 } }] } as unknown as Adjustments)).toBe(true);
    expect(layersUseVibrance({ masks: [{ adjustments: { saturation: 50 } }] } as unknown as Adjustments)).toBe(false);
  });

  it('keep the Clarity response a saved recipe rendered with', () => {
    expect(initialAdjustmentsFor(true).clarityVersion).toBe(CLARITY_VERSION);
    expect(initialAdjustmentsFor(false).clarityVersion).toBe(CLARITY_VERSION);
    // Clarity without a version: the first response, stated so a copy of
    // its Clarity carries it (1 renders as the missing key).
    const used = { clarity: 40 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(used, true).clarityVersion).toBe(1);
    const lowered = { clarity: -20 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(lowered, true).clarityVersion).toBe(1);
    const layered = { masks: [{ adjustments: { clarity: 30 }, subMasks: [] }] } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(layered, true).clarityVersion).toBe(1);
    // No Clarity anywhere: the current response.
    const none = { structure: 40, dehaze: 20 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(none, true).clarityVersion).toBe(CLARITY_VERSION);
    const old = { clarity: 40, clarityVersion: 1 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(old, true).clarityVersion).toBe(1);
  });

  it('keep the Structure travel a saved recipe rendered with', () => {
    expect(initialAdjustmentsFor(true).structureVersion).toBe(STRUCTURE_VERSION);
    expect(initialAdjustmentsFor(false).structureVersion).toBe(STRUCTURE_VERSION);
    // Structure without a version: the first travel, stated.
    const used = { structure: 40 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(used, true).structureVersion).toBe(1);
    const layered = { masks: [{ adjustments: { structure: -30 }, subMasks: [] }] } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(layered, true).structureVersion).toBe(1);
    // No Structure anywhere: the current travel.
    const none = { clarity: 40 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(none, true).structureVersion).toBe(STRUCTURE_VERSION);
    const current = { structure: 40, structureVersion: 2 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(current, true).structureVersion).toBe(2);
    // Copied Structure takes its travel along; nothing else does.
    expect(withStructureVersion({ structure: 30 }, { structureVersion: 2 } as Adjustments).structureVersion).toBe(2);
    expect(withStructureVersion({ structure: 30 }, {} as Adjustments).structureVersion).toBe(1);
    expect(
      withStructureVersion({ clarity: 30 }, { structureVersion: 2 } as Adjustments).structureVersion
    ).toBeUndefined();
    expect(
      pastedAdjustments(
        { structure: 30, structureVersion: 2 } as Adjustments,
        ['structure', 'structureVersion'],
        PasteMode.Replace
      ).structureVersion
    ).toBe(2);
    // A layer with Structure ties the photo's travel (Presence's reset keeps it).
    expect(layersUseStructure({ masks: [{ adjustments: { structure: 50 } }] } as unknown as Adjustments)).toBe(true);
    expect(layersUseStructure({ masks: [{ adjustments: { clarity: 50 } }] } as unknown as Adjustments)).toBe(false);
  });

  it('keep the Temperature and the Tint response apart', () => {
    expect(initialAdjustmentsFor(true).temperatureVersion).toBe(TEMPERATURE_VERSION);
    expect(initialAdjustmentsFor(false).tintVersion).toBe(TINT_VERSION);
    // A Temperature-only preset from before the keys takes only the
    // Temperature response along: the photo's Tint keeps rendering as it did.
    const preset = withWhiteBalanceVersions({ temperature: 12 }, {} as Adjustments);
    expect(preset).toEqual({ temperature: 12, temperatureVersion: 1 });
    expect(withWhiteBalanceVersions({ tint: 40 }, { tintVersion: 2, temperatureVersion: 1 } as Adjustments)).toEqual({
      tint: 40,
      tintVersion: 2
    });
    // A saved recipe keeps each response its own slider rendered with.
    const loaded = normalizeLoadedAdjustments({ tint: 40 } as unknown as Adjustments, true);
    expect([loaded.temperatureVersion, loaded.tintVersion]).toEqual([TEMPERATURE_VERSION, 1]);
    const layered = { masks: [{ adjustments: { temperature: 50 }, subMasks: [] }] } as unknown as Adjustments;
    expect(layersUseWhiteBalance(layered, 'temperature')).toBe(true);
    expect(layersUseWhiteBalance(layered, 'tint')).toBe(false);
    expect(normalizeLoadedAdjustments(layered, true).temperatureVersion).toBe(1);
  });

  it('keep the Shadows response a saved recipe rendered with', () => {
    expect(initialAdjustmentsFor(true).toneVersion).toBe(TONE_VERSION);
    expect(initialAdjustmentsFor(false).toneVersion).toBe(TONE_VERSION);
    // Shadows above +50 without a version: the earlier response, key absent.
    const strong = { shadows: 80 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(strong, true).toneVersion).toBeUndefined();
    expect('toneVersion' in JSON.parse(JSON.stringify(normalizeLoadedAdjustments(strong, true)))).toBe(false);
    const layered = { shadows: 0, masks: [{ adjustments: { shadows: 100 }, subMasks: [] }] } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(layered, true).toneVersion).toBeUndefined();
    // Nothing that renders differently: version 5 (the engine's own phone
    // Whites, Blacks and Clarity keep their response); a new recipe the
    // current one.
    const lowered = { highlights: -60 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(lowered, true).toneVersion).toBeUndefined();
    const layerLowered = { masks: [{ adjustments: { highlights: -10 }, subMasks: [] }] } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(layerLowered, true).toneVersion).toBeUndefined();
    const mild = { shadows: -50, highlights: 40, whites: -30, blacks: 20, exposure: 1 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(mild, true).toneVersion).toBe(KEYLESS_TONE_VERSION);
    expect(KEYLESS_TONE_VERSION).toBe(5);
    expect(normalizeLoadedAdjustments({} as Adjustments, true).toneVersion).toBe(TONE_VERSION);
    // Version 8 changes raised Whites, on the photo or a layer.
    const whiter = { whites: 30 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(whiter, true).toneVersion).toBeUndefined();
    const layerWhiter = { masks: [{ adjustments: { whites: 10 }, subMasks: [] }] } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(layerWhiter, true).toneVersion).toBeUndefined();
    // Version 9 changes lowered Blacks, on the photo or a layer.
    const blacker = { blacks: -30 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(blacker, true).toneVersion).toBeUndefined();
    const layerBlacker = { masks: [{ adjustments: { blacks: -10 }, subMasks: [] }] } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(layerBlacker, true).toneVersion).toBeUndefined();
    // Any raised Shadows renders differently from version 6 on.
    const raised = { shadows: 20 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(raised, true).toneVersion).toBeUndefined();
    // Version 6 reads Clarity's base more precisely: keep the saved response.
    const clarity = { masks: [{ adjustments: { clarity: -20 }, subMasks: [] }] } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(clarity, true).toneVersion).toBeUndefined();
    const versioned = { shadows: 80, toneVersion: 2 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(versioned, true).toneVersion).toBe(2);
    const old = { shadows: 80, toneVersion: 1 } as unknown as Adjustments;
    expect(normalizeLoadedAdjustments(old, true).toneVersion).toBe(1);
  });

  it('keep the sharpening response a saved recipe rendered with', () => {
    expect(initialAdjustmentsFor(true).sharpenVersion).toBe(SHARPEN_VERSION);
    expect(initialAdjustmentsFor(false).sharpenVersion).toBe(SHARPEN_VERSION);
    const load = (recipe: object, isRaw = true) =>
      normalizeLoadedAdjustments(recipe as unknown as Adjustments, isRaw).sharpenVersion;
    // Renders differently with the current response: the earliest response, key absent.
    expect(load({ sharpness: 80 })).toBeUndefined();
    expect(
      'sharpenVersion' in
        JSON.parse(JSON.stringify(normalizeLoadedAdjustments({ sharpness: 80 } as unknown as Adjustments, true)))
    ).toBe(false);
    expect(load({ sharpness: 40, sharpenDetail: 100 })).toBeUndefined();
    expect(load({ sharpenRadius: 2 })).toBeUndefined();
    expect(load({ sharpenMasking: 30 })).toBeUndefined();
    expect(load({ sharpnessFalloff: 50 })).toBeUndefined();
    expect(load({ sharpness: 0, masks: [{ adjustments: { sharpness: 30 }, subMasks: [] }] })).toBeUndefined();
    // Response 3 weights Amount 40 by lightness too (1 and 2 rendered it alike).
    expect(load({ sharpness: 40 })).toBeUndefined();
    expect(load({ exposure: 1 })).toBeUndefined();
    // A new or reset recipe (Library Reset saves {}) renders as a new edit,
    // as the backend gives it (`apply_render_default`).
    expect(load({})).toBe(SHARPEN_VERSION);
    expect(load({ lensProfileFor: '["manual"]' })).toBe(SHARPEN_VERSION);
    // No sharpening renders the same with every response: the current one.
    expect(load({ sharpness: 0 })).toBe(SHARPEN_VERSION);
    expect(load({ sharpness: 0, sharpenDetail: 100 })).toBe(SHARPEN_VERSION);
    expect(load({ sharpness: -20 })).toBe(SHARPEN_VERSION);
    expect(load({}, false)).toBe(SHARPEN_VERSION);
    expect(load({ sharpness: 80, sharpenVersion: 1 })).toBe(1);
    expect(load({ sharpness: 80, sharpenVersion: 2 })).toBe(2);
    expect(load({ sharpness: 40, sharpenVersion: 2 })).toBe(2);
    expect(load({ sharpness: 80, sharpenVersion: 3 })).toBe(3);
    expect(load({ sharpness: 80, sharpenVersion: 4 })).toBe(4);
    expect(load({ sharpness: 80, sharpenVersion: 5 })).toBe(5);
    expect(load({ sharpness: 80, sharpenVersion: 6 })).toBe(6);
  });

  it('keep the luminance noise reduction a saved recipe rendered with', () => {
    expect(initialAdjustmentsFor(true).lumaNoiseVersion).toBe(LUMA_NOISE_VERSION);
    expect(initialAdjustmentsFor(false).lumaNoiseVersion).toBe(LUMA_NOISE_VERSION);
    const load = (recipe: object, isRaw = true) =>
      normalizeLoadedAdjustments(recipe as unknown as Adjustments, isRaw).lumaNoiseVersion;
    // A saved edit that reduces luminance noise (RAWs at the default 15
    // without an amount): the earlier filter, key absent.
    expect(load({ exposure: 0.5 })).toBeUndefined();
    expect(load({ lumaNoiseReduction: 30 })).toBeUndefined();
    expect(
      load({ lumaNoiseReduction: 0, masks: [{ adjustments: { lumaNoiseReduction: 20 }, subMasks: [] }] })
    ).toBeUndefined();
    const saved = normalizeLoadedAdjustments({ exposure: 0.5 } as unknown as Adjustments, true);
    expect('lumaNoiseVersion' in JSON.parse(JSON.stringify(saved))).toBe(false);
    // A new recipe (a Library Reset's, also with its frame) is a new edit, as
    // its export and thumbnail render it (rawtonic_export::normalize).
    expect(load({})).toBe(LUMA_NOISE_VERSION);
    expect(load({ sourceFrameVersion: 3 })).toBe(LUMA_NOISE_VERSION);
    // No luminance noise reduction renders the same with either: the current one.
    expect(load({ lumaNoiseReduction: 0 })).toBe(LUMA_NOISE_VERSION);
    expect(load({}, false)).toBe(LUMA_NOISE_VERSION);
    expect(load({ lumaNoiseReduction: 30, lumaNoiseVersion: 1 })).toBe(1);
    expect(load({ lumaNoiseReduction: 30, lumaNoiseVersion: 2 })).toBe(2);
  });

  it('keep the luminance amount a saved recipe rendered with, whatever new edits start with', () => {
    const load = (recipe: object, isRaw = true) =>
      normalizeLoadedAdjustments(recipe as unknown as Adjustments, isRaw).lumaNoiseReduction;
    // Without the key: a batch edit of a never-opened photo, an import, a partial sidecar.
    expect(load({ exposure: 0.5 })).toBe(15);
    expect(load({ renderVersion: RENDER_VERSION, lumaNoiseVersion: LUMA_NOISE_VERSION })).toBe(15);
    expect(load({ exposure: 0.5, lumaNoiseReduction: null })).toBe(15);
    expect(load({ exposure: 0.5, lumaNoiseReduction: 0 })).toBe(0);
    expect(load({ exposure: 0.5, lumaNoiseReduction: 15 })).toBe(15);
    // A new recipe (a Library Reset's) is a new edit.
    expect(load({})).toBe(RAW_DETAIL_DEFAULTS.lumaNoiseReduction);
    expect(load({ sourceFrameVersion: 3 })).toBe(RAW_DETAIL_DEFAULTS.lumaNoiseReduction);
    // Files other than RAWs start and stay at 0.
    expect(initialAdjustmentsFor(false).lumaNoiseReduction).toBe(0);
    expect(load({ exposure: 0.5 }, false)).toBe(0);
  });

  it('keep the curves version with the curves', () => {
    // New edits render long curves whole; curves saved before keep no version.
    expect(INITIAL_ADJUSTMENTS.curves.version).toBe(CURVE_VERSION);
    const luma = Array.from({ length: 20 }, (_, i) => ({ x: i * 13, y: i * 13 }));
    const legacy = normalizeLoadedAdjustments({ curves: { luma } } as unknown as Adjustments, true);
    expect(legacy.curves.version).toBeUndefined();
    const saved = normalizeLoadedAdjustments({ curves: { luma, version: 2 } } as unknown as Adjustments, true);
    expect(saved.curves.version).toBe(2);
    // Neutral curves from before the version are still the default; long
    // curves differ by version.
    const neutral = { ...INITIAL_ADJUSTMENTS.curves };
    delete neutral.version;
    expect('curves' in pastedAdjustments({ curves: neutral } as Adjustments, ['curves'], PasteMode.Merge)).toBe(false);
    expect(sameAdjustmentValue(neutral, INITIAL_ADJUSTMENTS.curves)).toBe(true);
    expect(sameAdjustmentValue(legacy.curves, saved.curves)).toBe(false);
  });

  it('render changed curves in the wide working space from version 3 only', () => {
    const neutral = { ...INITIAL_ADJUSTMENTS.curves };
    const red = [
      { x: 0, y: 0 },
      { x: 128, y: 160 },
      { x: 255, y: 255 }
    ];
    // Neutral curves render alike in every version; changed ones differ
    // between display values (before 3) and the wide working space.
    expect(sameAdjustmentValue({ ...neutral, version: 2 }, { ...neutral, version: 3 })).toBe(true);
    expect(sameAdjustmentValue({ ...neutral, red, version: 2 }, { ...neutral, red, version: undefined })).toBe(true);
    expect(sameAdjustmentValue({ ...neutral, red, version: 2 }, { ...neutral, red, version: 3 })).toBe(false);
    // An edit keeps the space changed curves render in (at least whole
    // beyond 16 points); neutral or missing curves start in the current one.
    expect(editedCurvesVersion(undefined)).toBe(CURVE_VERSION);
    expect(editedCurvesVersion({ ...neutral, version: 1 })).toBe(CURVE_VERSION);
    expect(editedCurvesVersion({ ...neutral, red, version: undefined })).toBe(LONG_CURVE_VERSION);
    expect(editedCurvesVersion({ ...neutral, red, version: 2 })).toBe(LONG_CURVE_VERSION);
    expect(editedCurvesVersion({ ...neutral, red, version: 3 })).toBe(CURVE_VERSION);
  });

  it('take a neutral Luminance curve for none', () => {
    const neutral = [
      { x: 0, y: 0 },
      { x: 255, y: 255 }
    ];
    // A Luminance point added and deleted again leaves a neutral channel.
    const cleared = { ...INITIAL_ADJUSTMENTS.curves, luminance: neutral };
    expect(sameAdjustmentValue(cleared, INITIAL_ADJUSTMENTS.curves)).toBe(true);
    expect('curves' in pastedAdjustments({ curves: cleared } as Adjustments, ['curves'], PasteMode.Merge)).toBe(false);
    // Pasted onto a photo with an edited red curve, Merge keeps that edit.
    const red = [
      { x: 0, y: 0 },
      { x: 128, y: 160 },
      { x: 255, y: 255 }
    ];
    const target = { ...INITIAL_ADJUSTMENTS, curves: { ...INITIAL_ADJUSTMENTS.curves, red } } as Adjustments;
    const merged = {
      ...target,
      ...pastedAdjustments({ ...target, curves: cleared } as Adjustments, ['curves'], PasteMode.Merge)
    };
    expect(merged.curves.red).toEqual(red);
    // A Luminance curve that changes something counts.
    const lifted = { ...INITIAL_ADJUSTMENTS.curves, luminance: red };
    expect(sameAdjustmentValue(lifted, INITIAL_ADJUSTMENTS.curves)).toBe(false);
  });

  it('carry the luminance noise reduction version with luminance values', () => {
    const all = COPYABLE_ADJUSTMENT_KEYS;
    // A recipe from before the key (version 1 on load): its luminance values
    // paste with version 1, also onto a version-2 photo.
    const old = normalizeLoadedAdjustments({ lumaNoiseReduction: 30 } as unknown as Adjustments, true);
    expect(pastedAdjustments(old, all, PasteMode.Merge).lumaNoiseVersion).toBe(1);
    expect(JSON.parse(JSON.stringify(pastedAdjustments(old, all, PasteMode.Merge))).lumaNoiseVersion).toBe(1);
    const now = { ...INITIAL_ADJUSTMENTS, lumaNoiseReduction: 30, lumaNoiseVersion: LUMA_NOISE_VERSION } as Adjustments;
    expect(pastedAdjustments(now, all, PasteMode.Merge)).toMatchObject({
      lumaNoiseReduction: 30,
      lumaNoiseVersion: LUMA_NOISE_VERSION
    });
    // Without luminance values the version stays out of the patch.
    const exposure = { ...INITIAL_ADJUSTMENTS, exposure: 0.5, lumaNoiseVersion: 1 } as Adjustments;
    expect('lumaNoiseVersion' in pastedAdjustments(exposure, all, PasteMode.Merge)).toBe(false);
    // Tool copy and Edit all selected: an undefined copied key becomes 1.
    expect(withLumaNoiseVersion({ lumaNoiseReduction: 30, lumaNoiseVersion: undefined }).lumaNoiseVersion).toBe(1);
    expect(withLumaNoiseVersion({ lumaNoiseDetail: 70 }, { lumaNoiseVersion: 2 } as Adjustments).lumaNoiseVersion).toBe(
      2
    );
    const layered = { masks: [{ adjustments: { lumaNoiseReduction: 20 }, subMasks: [] }] } as unknown as Adjustments;
    expect(withLumaNoiseVersion(layered, {} as Adjustments).lumaNoiseVersion).toBe(1);
    expect('lumaNoiseVersion' in withLumaNoiseVersion({ exposure: 1 }, {} as Adjustments)).toBe(false);
  });

  it('paste the sharpening response only with sharpening values', () => {
    const all = COPYABLE_ADJUSTMENT_KEYS;
    // Neutral sharpening, response 2, changed exposure: Merge keeps exposure
    // only, so a response-1 photo at Amount 80 keeps its sharpening.
    const neutral = { ...INITIAL_ADJUSTMENTS, exposure: 0.5, sharpenVersion: 2 } as Adjustments;
    expect(pastedAdjustments(neutral, all, PasteMode.Merge)).toEqual({ exposure: 0.5 });
    // Sharpening that survives carries the source's response.
    const sharp = { ...INITIAL_ADJUSTMENTS, sharpness: 80, sharpenVersion: 2 } as Adjustments;
    expect(pastedAdjustments(sharp, all, PasteMode.Merge)).toEqual({ sharpness: 80, sharpenVersion: 2 });
    const old = { ...INITIAL_ADJUSTMENTS, sharpness: 80 } as Adjustments;
    expect(pastedAdjustments(old, all, PasteMode.Merge).sharpenVersion).toBe(1);
    // Replace mode copies every included key, sharpening included, so the response goes along.
    expect(pastedAdjustments(neutral, all, PasteMode.Replace).sharpenVersion).toBe(2);
  });

  it('copy the sharpening response explicitly with sharpening values', () => {
    // From a photo with response 1 (no key): 1, so a version-2 target renders as the source did.
    expect(withSharpenVersion({ sharpness: 80 }, { sharpness: 80 } as Adjustments).sharpenVersion).toBe(1);
    expect(withSharpenVersion({ sharpnessThreshold: 30 }, {} as Adjustments).sharpenVersion).toBe(1);
    expect(
      JSON.parse(JSON.stringify(withSharpenVersion({ sharpenDetail: 100 }, {} as Adjustments))).sharpenVersion
    ).toBe(1);
    // From a photo with response 2: 2.
    expect(withSharpenVersion({ sharpness: 80 }, { sharpenVersion: 2 } as Adjustments).sharpenVersion).toBe(2);
    // Values that carry their own key keep it.
    expect(withSharpenVersion({ sharpness: 80, sharpenVersion: 2 }, {} as Adjustments).sharpenVersion).toBe(2);
    // Presets from before the key (apply, preview, preset Amount: no source): 1,
    // whatever the values — a Radius-only preset must not move a version-1
    // photo at Amount 80 to response 2.
    expect(withSharpenVersion({ sharpness: 80 }).sharpenVersion).toBe(1);
    expect(withSharpenVersion({ sharpness: 40 }).sharpenVersion).toBe(1);
    expect(withSharpenVersion({ sharpenRadius: 1 }).sharpenVersion).toBe(1);
    const target = { sharpness: 80, sharpenRadius: 1 } as Partial<Adjustments>;
    expect({ ...target, ...withSharpenVersion({ sharpenRadius: 1 }) }.sharpenVersion).toBe(1);
    // A preset at full Amount takes its version; blending keeps version keys whole.
    expect(blendPreset({ sharpness: 80 }, withSharpenVersion({ sharpenRadius: 2 }), 1).sharpenVersion).toBe(1);
    // Layers that sharpen count; nothing sharpening, no key.
    const layered = { masks: [{ adjustments: { sharpness: 30 }, subMasks: [] }] } as unknown as Partial<Adjustments>;
    expect(withSharpenVersion(layered, {} as Adjustments).sharpenVersion).toBe(1);
    expect('sharpenVersion' in withSharpenVersion({ exposure: 1 }, {} as Adjustments)).toBe(false);
    // A change back to no key (undo) is response 1, explicitly.
    expect(withSharpenVersion({ sharpenVersion: undefined }, { sharpenVersion: 2 } as Adjustments).sharpenVersion).toBe(
      1
    );
  });
});

describe('sameAdjustmentValue', () => {
  it('ignores object key order and undefined members', () => {
    expect(sameAdjustmentValue({ hue: 0, saturation: 0 }, { saturation: 0, hue: 0 })).toBe(true);
    expect(sameAdjustmentValue({ a: 1, b: undefined }, { a: 1 })).toBe(true);
    expect(sameAdjustmentValue([{ x: 1, y: 2 }], [{ y: 2, x: 1 }])).toBe(true);
  });
  it('still tells different values apart', () => {
    expect(sameAdjustmentValue({ hue: 0 }, { hue: 1 })).toBe(false);
    expect(sameAdjustmentValue([1, 2], [2, 1])).toBe(false);
    expect(sameAdjustmentValue({}, [])).toBe(false);
    expect(sameAdjustmentValue(null, {})).toBe(false);
    expect(sameAdjustmentValue({ a: 1 }, { a: 1, b: 2 })).toBe(false);
  });
});

describe('copy and paste', () => {
  const rustList = (source: string, start: RegExp) => {
    const body = source.slice(source.search(start));
    const list = body.slice(body.indexOf('[') + 1, body.indexOf(']'));
    return [...list.matchAll(/"([^"]+)"/g)].map((match) => match[1]).sort();
  };

  it('copies every adjustment except the per-photo ones', () => {
    const forgotten = Object.keys(INITIAL_ADJUSTMENTS).filter(
      (key) => !COPYABLE_ADJUSTMENT_KEYS.includes(key) && !NON_COPYABLE_ADJUSTMENT_KEYS.includes(key)
    );
    expect(forgotten).toEqual([]);
  });

  it('keeps the backend copy and paste keys equal to the frontend groups', () => {
    // The backend decides what Paste applies (settings.copyPasteSettings) and adds
    // new keys to existing settings; a key missing there is silently not pasted.
    expect(rustList(settings, /pub fn all_available_adjustments\(\)/)).toEqual(
      [...new Set(COPYABLE_ADJUSTMENT_KEYS)].sort()
    );
    const offByDefault = [...ADJUSTMENT_GROUPS.geometry, ...ADJUSTMENT_GROUPS.masks].flatMap((group) => group.keys);
    expect(rustList(settings, /let off_by_default = /)).toEqual([...offByDefault].sort());
  });
});

describe('Grain structure defaults', () => {
  const old = { ...INITIAL_ADJUSTMENTS, grainAmount: 40 } as Adjustments;

  it('keeps recipes and presets from before the choice Even and starts new grain as Clumped', () => {
    expect(INITIAL_ADJUSTMENTS.grainStructure).toBeUndefined();
    expect(effectiveGrainStructure(old)).toBe('even');
    expect(effectiveGrainStructure(INITIAL_ADJUSTMENTS)).toBe('clumped');
    expect(normalizeLoadedAdjustments(old).grainStructure).toBe('even');
    expect(normalizeLoadedAdjustments({ ...INITIAL_ADJUSTMENTS } as Adjustments).grainStructure).toBeUndefined();
    // Old presets and copied grain carry the structure they render with.
    expect(withGrainStructure({ grainAmount: 30 })).toEqual({ grainAmount: 30, grainStructure: 'even' });
    expect(withGrainStructure({ grainAmount: 30, grainStructure: 'soft' }).grainStructure).toBe('soft');
    expect(withGrainStructure({ exposure: 1 })).toEqual({ exposure: 1 });
  });

  it('gives grain turned on in a recipe without a structure the new default only', () => {
    expect(withNewGrainStructure(INITIAL_ADJUSTMENTS, { ...INITIAL_ADJUSTMENTS, grainAmount: 20 }).grainStructure).toBe(
      'clumped'
    );
    // Changing grain that is already on keeps what it renders with.
    expect(withNewGrainStructure(old, { ...old, grainAmount: 60 }).grainStructure).toBeUndefined();
    expect(
      withNewGrainStructure(INITIAL_ADJUSTMENTS, { ...INITIAL_ADJUSTMENTS, grainAmount: 20, grainStructure: 'gritty' })
        .grainStructure
    ).toBe('gritty');
  });
});

describe('Grain version', () => {
  const old = { ...INITIAL_ADJUSTMENTS, grainAmount: 40 } as Adjustments;

  it('keeps grain from before the key on version 1 and gives new grain the portable one', () => {
    expect(INITIAL_ADJUSTMENTS.grainVersion).toBeUndefined();
    expect(normalizeLoadedAdjustments(old).grainVersion).toBe(1);
    expect(normalizeLoadedAdjustments({ ...old, grainVersion: 2 }).grainVersion).toBe(2);
    expect(normalizeLoadedAdjustments({ ...INITIAL_ADJUSTMENTS } as Adjustments).grainVersion).toBe(GRAIN_VERSION);
    expect(initialAdjustmentsFor(true).grainVersion).toBe(GRAIN_VERSION);
    expect(initialAdjustmentsFor(false).grainVersion).toBe(GRAIN_VERSION);
    expect(withLegacyGrainVersion<Partial<Adjustments>>({ grainAmount: 30, grainStructure: 'soft' }).grainVersion).toBe(
      1
    );
    expect(withLegacyGrainVersion({ grainAmount: 30, grainVersion: 2 }).grainVersion).toBe(2);
    // Settings chosen in the Copy/Sync picker without the processing versions
    // keep the destination's version: no stamp there.
    expect('grainVersion' in withGrainStructure({ grainAmount: 30 })).toBe(false);
    expect(withNewGrainStructure(INITIAL_ADJUSTMENTS, { ...INITIAL_ADJUSTMENTS, grainAmount: 20 }).grainVersion).toBe(
      GRAIN_VERSION
    );
    // Grain already on, or turned off and on again, keeps its version.
    const loaded = normalizeLoadedAdjustments(old);
    expect(withNewGrainStructure(loaded, { ...loaded, grainAmount: 60 }).grainVersion).toBe(1);
    const off = { ...loaded, grainAmount: 0 };
    expect(withNewGrainStructure(off, { ...off, grainAmount: 30 }).grainVersion).toBe(1);
  });

  it('goes along with copied grain values only', () => {
    expect(withGrainVersion({ exposure: 1 }, { ...old, grainVersion: 2 })).toEqual({ exposure: 1 });
    expect(withGrainVersion({ grainSize: 40 }, { ...old, grainVersion: 2 }).grainVersion).toBe(2);
    expect(withGrainVersion({ grainSize: 40 }, old).grainVersion).toBe(1);
    expect(withGrainVersion({ grainSize: 40 }, INITIAL_ADJUSTMENTS).grainVersion).toBe(GRAIN_VERSION);
    expect(withGrainVersion({ grainAmount: 40, grainVersion: undefined }).grainVersion).toBe(1);
    // A Merge paste of only the version (grain values at their defaults) leaves the target's grain alone.
    const source = { ...INITIAL_ADJUSTMENTS, grainVersion: 2 } as Adjustments;
    expect(pastedAdjustments(source, ['grainAmount', 'grainSize', 'grainVersion'], PasteMode.Merge)).toEqual({});
    expect(pastedAdjustments({ ...source, grainAmount: 30 }, ['grainAmount', 'grainVersion'], PasteMode.Merge)).toEqual(
      { grainAmount: 30, grainVersion: 2 }
    );
  });
});
