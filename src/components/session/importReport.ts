// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * The sentences of an import's report. The import sends codes and parameters
 * (`src-tauri/src/library_import/report.rs`); every code there needs its
 * sentence here in every language (`importReport.test.ts`).
 */
import type { TFunction } from 'i18next';

export interface LeftOut {
  code: string;
  detail?: string;
  count: number;
  /** Up to three edits, each as last folder, file name and copy name. */
  examples: string[];
}

export interface SmartNote {
  name: string;
  code: string;
  detail?: string;
}

/** The keys here are built from the report's codes. */
type Say = (key: string, options?: Record<string, unknown>) => string;

/** One line per setting left out: the setting, how many photos, which. */
export function leftOutLines(leftOut: LeftOut[], t: TFunction): string[] {
  const say = t as unknown as Say;
  return leftOut.map(({ code, detail, count, examples }) => {
    const setting = say(`session.importLeftOut.${code}`, {
      detail: code === 'upright' ? say(`studio.upright.modes.${detail}.label`) : detail
    });
    const names = `${examples.join(', ')}${count > examples.length ? ', …' : ''}`;
    return say('session.importLeftOut.line', { setting, count, examples: names });
  });
}

export function smartNoteLines(notes: SmartNote[], t: TFunction): string[] {
  const say = t as unknown as Say;
  return notes.map(({ name, code, detail }) => `${name}: ${say(`session.importSmartNote.${code}`, { detail })}`);
}
