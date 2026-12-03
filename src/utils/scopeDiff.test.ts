import { describe, expect, it } from 'vitest';
import { VECTOR_CENTER, type ScopeSample } from './scopeSamples';
import {
  formatSigned,
  hueDirection,
  sampleDifference,
  signedAngleDiff,
  skinLineDistance,
  vectorHueDegrees
} from './scopeDiff';

function sampleAt(degrees: number, chroma: number, srgb: [number, number, number], luma: number): ScopeSample {
  const rad = (degrees * Math.PI) / 180;
  return {
    rgb: srgb,
    srgb,
    luma,
    vector: [VECTOR_CENTER + chroma * Math.cos(rad), VECTOR_CENTER - chroma * Math.sin(rad)],
    lab: [50, 0, 0]
  };
}

describe('scopeDiff', () => {
  it('wraps signed angles cleanly across 0/360', () => {
    expect(signedAngleDiff(350, 10)).toBeCloseTo(20, 6);
    expect(signedAngleDiff(10, 350)).toBeCloseTo(-20, 6);
    expect(signedAngleDiff(123, 123)).toBe(0);
    expect(signedAngleDiff(0, 180)).toBe(180);
  });

  it('reports the primary or secondary colour moved toward around the circle', () => {
    expect(hueDirection(103, 12)).toBe('orange');
    expect(hueDirection(123, 8)).toBe('orange');
    expect(hueDirection(135, 8)).toBe('yellow');
    expect(hueDirection(123, -8)).toBe('red');
    expect(hueDirection(103, -10)).toBe('magenta');
    expect(hueDirection(167, -10)).toBe('orange');
    expect(hueDirection(167, 10)).toBe('green');
    expect(hueDirection(241, 10)).toBe('cyan');
    expect(hueDirection(283, 10)).toBe('blue');
    expect(hueDirection(347, 10)).toBe('magenta');
    expect(hueDirection(61, 10)).toBe('red');
    // Sub-half-degree differences round to 0° and carry no direction.
    expect(hueDirection(123, 0.3)).toBeNull();
    expect(hueDirection(123, -0.4)).toBeNull();
  });

  it('computes signed luma, saturation, hue and direction for edit − reference', () => {
    const ref = sampleAt(123, 25, [200, 155, 130], 160);
    const edit = sampleAt(131, 30, [225, 165, 110], 185.5);
    const diff = sampleDifference(edit, ref);
    expect(diff.deltaLuma).toBeCloseTo(10, 4);
    expect(diff.deltaSaturation).toBeGreaterThan(0);
    expect(diff.deltaHue).toBeCloseTo(8, 4);
    expect(diff.direction).toBe('orange');

    // Reversed edit/reference flips every sign.
    const reverse = sampleDifference(ref, edit);
    expect(reverse.deltaLuma).toBeCloseTo(-10, 4);
    expect(reverse.deltaSaturation).toBeCloseTo(-diff.deltaSaturation, 4);
    expect(reverse.deltaHue).toBeCloseTo(-8, 4);
    expect(reverse.direction).toBe('red');
  });

  it('omits hue difference when either sample is neutral', () => {
    const grey = sampleAt(0, 0.5, [128, 128, 128], 128);
    const skin = sampleAt(123, 25, [205, 160, 130], 170);
    const diff = sampleDifference(skin, grey);
    expect(diff.deltaHue).toBeNull();
    expect(diff.direction).toBeNull();
    expect(diff.deltaLuma).toBeGreaterThan(0);
  });

  it('measures distance from the skin line only when non-neutral and within 45°', () => {
    const warmSkin = sampleAt(129, 24, [210, 168, 130], 172);
    const d1 = skinLineDistance(warmSkin, 123);
    expect(d1).toEqual({ deltaDegrees: expect.closeTo(6, 4), direction: 'orange' });

    const redderSkin = sampleAt(115, 24, [210, 152, 136], 165);
    const d2 = skinLineDistance(redderSkin, 123);
    expect(d2).toEqual({ deltaDegrees: expect.closeTo(-8, 4), direction: 'red' });

    const onSkin = sampleAt(123.1, 20, [205, 160, 130], 168);
    expect(skinLineDistance(onSkin, 123)).toEqual({ deltaDegrees: expect.closeTo(0.1, 4), direction: null });

    // Exactly 45° is inside; 46° is outside.
    expect(skinLineDistance(sampleAt(168, 20, [220, 220, 100], 200), 123)).not.toBeNull();
    expect(skinLineDistance(sampleAt(169, 20, [220, 220, 100], 200), 123)).toBeNull();
    // Blue sky is far outside 45°.
    expect(skinLineDistance(sampleAt(340, 40, [90, 140, 220], 130), 123)).toBeNull();
    // Neutral grey is not reported as on the skin line.
    expect(skinLineDistance(sampleAt(123, 1.0, [128, 128, 128], 128), 123)).toBeNull();
  });

  it('formats signed integers without -0 and derives vector hue accurately', () => {
    expect(formatSigned(4.4)).toBe('+4');
    expect(formatSigned(-3.6)).toBe('\u22124');
    expect(formatSigned(-0.2)).toBe('0');
    expect(formatSigned(0)).toBe('0');

    const { degrees, chroma } = vectorHueDegrees([VECTOR_CENTER, VECTOR_CENTER - 30]);
    expect(degrees).toBeCloseTo(90, 6);
    expect(chroma).toBeCloseTo(30, 6);
  });
});
