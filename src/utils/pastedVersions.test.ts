import { describe, expect, it } from 'vitest';
import cases from '../../crates/engine/tests/data/pasted_versions.json';
import { expressPastedSettings, structureAmountV2, structureValueV2, toneVersionAfterReset } from './pastedVersions';
import type { Adjustments } from './adjustments';

/** `got` equals `want`, numbers to 1e-6 (as the engine's test compares). */
function expectClose(got: unknown, want: unknown, name: string) {
  if (typeof want === 'number') {
    expect(typeof got, name).toBe('number');
    expect(Math.abs((got as number) - want), `${name}: ${got} != ${want}`).toBeLessThanOrEqual(1e-6);
  } else if (Array.isArray(want)) {
    expect(Array.isArray(got), name).toBe(true);
    expect((got as unknown[]).length, name).toBe(want.length);
    want.forEach((w, i) => expectClose((got as unknown[])[i], w, `${name}[${i}]`));
  } else if (want && typeof want === 'object') {
    expect(Object.keys(got as object).sort(), `${name}: keys`).toEqual(Object.keys(want).sort());
    for (const [k, w] of Object.entries(want)) expectClose((got as Record<string, unknown>)[k], w, `${name}.${k}`);
  } else {
    expect(got, name).toEqual(want);
  }
}

describe('expressPastedSettings', () => {
  it.each(cases.map((c) => [c.name, c] as const))('%s', (name, c) => {
    const destination = c.destination as Partial<Adjustments>;
    const got = expressPastedSettings(c.pasted as Partial<Adjustments>, {
      recipe: (c as { isNew?: boolean }).isNew ? null : destination,
      isRaw: Boolean((c as { isRaw?: boolean }).isRaw),
      replaceLayers: Boolean((c as { replaceLayers?: boolean }).replaceLayers),
      mergeGroups: Boolean((c as { mergeGroups?: boolean }).mergeGroups)
    });
    expectClose(got, c.expected, name);
  });

  it('Structure between versions 1 and 2 keeps the f32 amount', () => {
    for (let i = -1000; i <= 1000; i++) {
      const amount = structureAmountV2(i / 10);
      expect(Math.fround(structureAmountV2(structureValueV2(amount)))).toBe(Math.fround(amount));
    }
  });
});

describe('toneVersionAfterReset', () => {
  const layer = (adjustments: object) => ({ adjustments });
  it("keeps the photo's version where a layer lowers Whites across version 22", () => {
    // Version 22 changes lowered Whites, which no slider value re-expresses.
    expect(toneVersionAfterReset([layer({ whites: -40 })], 21, 22)).toBe(21);
    expect(toneVersionAfterReset([layer({ whites: -40 })], 20, 22)).toBe(20);
    expect(toneVersionAfterReset([layer({ whites: -40 })], 22, 22)).toBe(22);
  });
  it("takes a new edit's version where the layers render the same in both", () => {
    expect(toneVersionAfterReset([layer({ whites: 40 })], 21, 22)).toBe(22);
    expect(toneVersionAfterReset([layer({ shadows: 50 })], 20, 22)).toBe(22);
    expect(toneVersionAfterReset([layer({ whites: -40 })], 20, 21)).toBe(21);
    expect(toneVersionAfterReset([layer({ exposure: 1 })], 12, 22)).toBe(22);
    expect(toneVersionAfterReset([], 21, 22)).toBe(22);
  });
  it("keeps an older version a layer's tone sliders depend on", () => {
    expect(toneVersionAfterReset([layer({ shadows: 50 })], 19, 22)).toBe(19);
  });
  it("keeps the photo's version where a layer raises Shadows or lowers Highlights across version 23", () => {
    // Version 23's pixel anchor changes both, which no slider value re-expresses.
    expect(toneVersionAfterReset([layer({ shadows: 50 })], 22, 23)).toBe(22);
    expect(toneVersionAfterReset([layer({ highlights: -40 })], 21, 23)).toBe(21);
    expect(toneVersionAfterReset([layer({ whites: -40 })], 22, 23)).toBe(23);
    expect(toneVersionAfterReset([layer({ shadows: -50, highlights: 40 })], 22, 23)).toBe(23);
    expect(toneVersionAfterReset([layer({ shadows: 50 })], 23, 23)).toBe(23);
  });
  it("keeps the photo's version where a layer lowers Highlights across version 24", () => {
    // Version 24's edge fall-back changes lowered Highlights only.
    expect(toneVersionAfterReset([layer({ highlights: -40 })], 23, 24)).toBe(23);
    expect(toneVersionAfterReset([layer({ shadows: 50 })], 23, 24)).toBe(24);
    expect(toneVersionAfterReset([layer({ highlights: 40 })], 23, 24)).toBe(24);
  });
  it("keeps the photo's version where a layer raises Blacks or lowers Whites across version 25", () => {
    // Version 25's side level changes raised Blacks and lowered Whites only.
    expect(toneVersionAfterReset([layer({ blacks: 30 })], 24, 25)).toBe(24);
    expect(toneVersionAfterReset([layer({ whites: -40 })], 24, 25)).toBe(24);
    expect(toneVersionAfterReset([layer({ blacks: -30, whites: 40 })], 24, 25)).toBe(25);
    expect(toneVersionAfterReset([layer({ shadows: 50 })], 24, 25)).toBe(25);
  });
  it("keeps the photo's version where a layer raises Shadows across version 26", () => {
    // Version 26 lifts raised Shadows less after lowered Exposure.
    expect(toneVersionAfterReset([layer({ shadows: 50 })], 25, 26)).toBe(25);
    expect(toneVersionAfterReset([layer({ shadows: -50, blacks: 30 })], 25, 26)).toBe(26);
  });
  it("keeps the photo's version where a layer raises Shadows across version 27", () => {
    // Version 27 reads raised Shadows' level from the pixel's region.
    expect(toneVersionAfterReset([layer({ shadows: 50 })], 26, 27)).toBe(26);
    expect(toneVersionAfterReset([layer({ shadows: -50, blacks: 30 })], 26, 27)).toBe(27);
  });
  it("keeps the photo's version where a layer raises Shadows across version 28", () => {
    // Version 28 changes raised Shadows' deep lift, median adaptation and edge bound.
    expect(toneVersionAfterReset([layer({ shadows: 50 })], 27, 28)).toBe(27);
    expect(toneVersionAfterReset([layer({ shadows: -50, blacks: 30 })], 27, 28)).toBe(28);
  });
  it("keeps the photo's version where a layer raises Whites or lowers Blacks across version 29", () => {
    // Version 29 gives raised Whites and lowered Blacks an adaptive per-channel model.
    expect(toneVersionAfterReset([layer({ whites: 20 })], 28, 29)).toBe(28);
    expect(toneVersionAfterReset([layer({ blacks: -20 })], 28, 29)).toBe(28);
    expect(toneVersionAfterReset([layer({ whites: -20, blacks: 30 })], 28, 29)).toBe(29);
  });
  it("keeps the photo's version where a layer lowers Highlights or raises Shadows across version 30", () => {
    // Version 30 corrects lowered Highlights and raised Shadows by the pixel's tone.
    expect(toneVersionAfterReset([layer({ highlights: -20 })], 29, 30)).toBe(29);
    expect(toneVersionAfterReset([layer({ shadows: 20 })], 29, 30)).toBe(29);
    expect(toneVersionAfterReset([layer({ highlights: 20, shadows: -20, whites: -10 })], 29, 30)).toBe(30);
  });
});
