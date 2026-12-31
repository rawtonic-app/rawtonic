// SPDX-License-Identifier: AGPL-3.0-or-later
// The fixture is written by Rust (`library_import.rs`,
// `the_frontend_reads_the_report_rust_writes`): it holds every code once.
import { expect, it } from 'vitest';
import i18n from 'i18next';
import '../../i18n';
import { leftOutLines, smartNoteLines, type LeftOut, type SmartNote } from './importReport';
import fixture from './importReport.fixture.json';

const report = fixture as unknown as {
  leftOut: LeftOut[];
  leftOutEdits: number;
  smartAlbumsSkipped: SmartNote[];
  smartAlbumsByFacts: SmartNote[];
};
const locales = import.meta.glob('../../i18n/locales/*.json', { eager: true }) as Record<string, unknown>;
const languages = Object.keys(locales).map((path) => path.split('/').pop()!.replace('.json', ''));

it('has every one of the 13 languages', () => expect(languages).toHaveLength(13));

it.each(languages)('says every code of the Rust report in %s', (language) => {
  // Without the English fallback: a missing sentence comes back as its key.
  const t = i18n.getFixedT(language, null);
  const own = (key: string) => i18n.exists(key, { lng: language, fallbackLng: false });
  for (const { code, detail } of report.leftOut) {
    expect(own(`session.importLeftOut.${code}`), code).toBe(true);
    if (code === 'upright') expect(own(`studio.upright.modes.${detail}.label`), detail).toBe(true);
  }
  for (const { code } of [...report.smartAlbumsSkipped, ...report.smartAlbumsByFacts])
    expect(own(`session.importSmartNote.${code}`), code).toBe(true);
  const lines = [
    ...leftOutLines(report.leftOut, t),
    ...smartNoteLines([...report.smartAlbumsSkipped, ...report.smartAlbumsByFacts], t)
  ];
  for (const line of lines) expect(line).not.toMatch(/\{\{|importLeftOut|importSmartNote|studio\./);
  report.leftOut.forEach(({ detail, code, count, examples }, index) => {
    if (detail && code !== 'upright') expect(lines[index]).toContain(detail);
    expect(lines[index]).toContain(String(count));
    for (const example of examples) expect(lines[index]).toContain(example);
  });
});

it('puts the setting first, then the photos and their examples', async () => {
  const t = i18n.getFixedT('en', null);
  expect(
    leftOutLines(
      [
        { code: 'calibration', count: 22, examples: ['2024-05 Wedding/IMG_0001.CR2', 'Studio/IMG_0001.CR2 (B&W)'] },
        { code: 'lensBlur', count: 1, examples: ['Studio/A.CR2'] }
      ],
      t
    )
  ).toEqual([
    'Calibration settings were not imported · 22 photos: 2024-05 Wedding/IMG_0001.CR2, Studio/IMG_0001.CR2 (B&W), …',
    'Lens Blur was not imported · 1 photo: Studio/A.CR2'
  ]);
});
