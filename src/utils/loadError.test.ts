import '../i18n';
import { expect, it } from 'vitest';
import { loadErrorText } from './loadError';

it('explains a file the decoder cannot read instead of quoting it', () => {
  const text = loadErrorText("Error: No decoder found, model '', make: '', mode: ''", '/p/Capture/4.dng');
  expect(text).toContain('4.dng');
  expect(text).not.toContain('decoder');
  expect(text).toMatch(/damaged|support/i);
});

it('names the file and the reason for other failures', () => {
  const text = loadErrorText('Error: Permission denied (os error 13)', '/p/a.jpg');
  expect(text).toContain('a.jpg');
  expect(text).toContain('Permission denied');
});

it('counts a camera the decoder does not know as unreadable', () => {
  const text = loadErrorText("Error: Unknown camera, model 'ILCE-7M5', make: 'SONY', mode: ''", '/p/a.ARW');
  expect(text).not.toContain('ILCE');
  expect(text).toMatch(/damaged|support/i);
});

it.each([
  ['clip.GPR', 'GoPro GPR'],
  ['stack.ARQ', 'Sony Pixel Shift ARQ']
])('uses the existing unreadable RAW message for %s', (name, format) => {
  expect(loadErrorText(`Unsupported RAW format: ${format}`, `/p/${name}`)).toBe(
    loadErrorText('No decoder found', `/p/${name}`)
  );
});

it('recognizes the structured rejection even when the NEF has no embedded preview', () => {
  const error = { code: 'unsupported_nikon_high_efficiency', message: 'codec failure' };
  expect(loadErrorText(error, '/p/a.NEF')).toContain('TicoRAW');
});
