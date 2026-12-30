import { expect, it } from 'vitest';
import {
  INITIAL_ADJUSTMENTS,
  PasteMode,
  pastedAdjustments,
  withDetailVersions,
  withPresetVersions
} from './adjustments';
import { shapeFrame } from './maskGeometry';
import { framingSignature } from './beforeAfter';

it('copies calibration with either axis and clears it for ordinary presets and paste', () => {
  const source = {
    ...INITIAL_ADJUSTMENTS,
    transformVertical: 30,
    transformHorizontal: -40,
    perspectiveFocalLength: 174
  };
  for (const key of ['transformVertical', 'transformHorizontal'] as const) {
    expect(pastedAdjustments(source, [key], PasteMode.Merge).perspectiveFocalLength).toBe(174);
    expect(withDetailVersions({ [key]: 0 }, source)).toHaveProperty('perspectiveFocalLength', 174);
    expect(withPresetVersions({ [key]: 20 })).toHaveProperty('perspectiveFocalLength', 0);
    expect(pastedAdjustments({ [key]: 20 }, [key], PasteMode.Replace).perspectiveFocalLength).toBe(0);
  }
  expect(pastedAdjustments(source, ['perspectiveFocalLength'], PasteMode.Replace)).toEqual({});
  expect(shapeFrame(source, 600, 400)?.warp?.perspectiveFocalLength).toBe(174);
  expect(framingSignature(source)).not.toEqual(framingSignature({ ...source, perspectiveFocalLength: 0 }));
});
