import { describe, expect, it } from 'vitest';
import cases from '../../crates/engine/tests/data/tone_read.json';
import { useEditorStore } from '../store/useEditorStore';
import { normalizeLoadedAdjustments, type Adjustments } from './adjustments';
import { revertStyle } from './appliedStyle';
import { expressPastedSettings } from './pastedVersions';

describe('reading saved tone sliders', () => {
  it.each(cases)('opens $version raw=$raw mapper=$mapper once', ({ version, raw, mapper, expected }) => {
    const sliders = { whites: 74, blacks: -100, shadows: 61, highlights: -31 };
    const saved = {
      ...sliders,
      ...(version === null ? {} : { toneVersion: version }),
      toneMapper: mapper ?? 'standard',
      masks: [{ id: 'layer', adjustments: { ...sliders } }]
    };
    const original = structuredClone(saved);
    const read = (value: unknown) => normalizeLoadedAdjustments(value as Adjustments, raw);
    const edit = read(saved);
    expect(saved).toEqual(original);
    expect(edit.toneVersion).toBe(30);
    for (const opened of [edit, read(edit), read(JSON.parse(JSON.stringify(edit)))]) {
      for (const item of [opened, opened.masks[0].adjustments]) {
        expect(item.whites).toBeCloseTo(expected[0], 5);
        expect(item.blacks).toBeCloseTo(expected[1], 5);
        expect(item.shadows).toBeCloseTo(expected[2], 5);
        expect(item.highlights).toBe(-31);
      }
    }
  });

  it('translates the recorded Before and style values with the edit', () => {
    const saved = {
      toneVersion: 16,
      whites: 74,
      developDefaultsSettings: { toneVersion: 20, shadows: 61 },
      appliedStyle: {
        id: 'one',
        amount: 100,
        changes: [
          { path: ['toneVersion'], from: 16, to: 16 },
          { path: ['whites'], from: 0, to: 74, full: 74 }
        ]
      }
    };
    const edit = normalizeLoadedAdjustments(saved as unknown as Adjustments, true);
    expect(edit.developDefaultsSettings).toEqual({ toneVersion: 30, shadows: 50 });
    expect(revertStyle(edit).recipe).toMatchObject({ toneVersion: 30, whites: 0 });
  });

  it('opens with one history entry and undoes a paste without translating again', () => {
    const edit = normalizeLoadedAdjustments({ whites: 74, toneVersion: 16 } as Adjustments, true);
    const editor = useEditorStore.getState();
    editor.resetHistory(edit);
    expect(useEditorStore.getState().history).toHaveLength(1);
    const target = { recipe: edit, isRaw: true, replaceLayers: false };
    const paste = expressPastedSettings({ whites: 20, toneVersion: 30 }, target);
    expect(paste.whites).toBe(20);
    editor.pushHistory({ ...edit, ...paste });
    editor.undo();
    expect(useEditorStore.getState().adjustments).toMatchObject({ toneVersion: 30, whites: 50 });
    const old = expressPastedSettings({ whites: 74, toneVersion: 16 }, target);
    expect(old.whites).toBe(50);
  });
});
