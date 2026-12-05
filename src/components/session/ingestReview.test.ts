import { describe, expect, it } from 'vitest';
import {
  applyReviewKey,
  cardInsertAction,
  cardToEject,
  companionRaws,
  exampleNameSource,
  onCard,
  reviewKey,
  withRatings
} from './ingestReview';
import type { ImportMetadata } from './IngestMetadata';

describe('review keys', () => {
  it('P, X and 0–5 only, without modifier keys', () => {
    expect(reviewKey({ key: 'p' })).toEqual({ kind: 'include' });
    expect(reviewKey({ key: 'X' })).toEqual({ kind: 'exclude' });
    expect(reviewKey({ key: '4' })).toEqual({ kind: 'rate', rating: 4 });
    expect(reviewKey({ key: '0' })).toEqual({ kind: 'rate', rating: 0 });
    expect(reviewKey({ key: '6' })).toBeNull();
    expect(reviewKey({ key: 'p', metaKey: true })).toBeNull();
    expect(reviewKey({ key: 'z' })).toBeNull();
  });

  it('applies them without changing what it does not touch', () => {
    const selected = new Set(['a']);
    const ratings = { a: 2 };
    const rated = applyReviewKey({ kind: 'rate', rating: 5 }, 'b', selected, ratings);
    expect(rated.selected).toBe(selected);
    expect(rated.ratings).toEqual({ a: 2, b: 5 });
    expect(applyReviewKey({ kind: 'rate', rating: 0 }, 'a', selected, ratings).ratings).toEqual({});
    expect([...applyReviewKey({ kind: 'include' }, 'b', selected, ratings).selected]).toEqual(['a', 'b']);
    expect([...applyReviewKey({ kind: 'exclude' }, 'a', selected, ratings).selected]).toEqual([]);
  });
});

describe('ratings in the import', () => {
  const preset = { creator: 'Me', keywords: [] } as unknown as ImportMetadata;
  it('sends only the imported photographs’ ratings, with the preset or alone', () => {
    const ratings = { '/c/A.NEF': 3, '/c/B.NEF': 5 };
    // Exactly what `session_ingest` gets as `metadata` (Rust deserializes it).
    expect(withRatings(null, ratings, ['/c/A.NEF'])).toEqual({ ratings: { '/c/A.NEF': 3 } });
    expect(withRatings(preset, ratings, ['/c/A.NEF', '/c/C.NEF'])).toEqual({ ...preset, ratings: { '/c/A.NEF': 3 } });
    expect(withRatings(preset, ratings, ['/c/C.NEF'])).toBe(preset);
    expect(withRatings(null, {}, ['/c/A.NEF'])).toBeNull();
  });
});

describe('RAW+JPEG pairs', () => {
  it('a rating given to the JPEG of a pair goes to its RAW, unless the RAW has one', () => {
    const files = ['/c/A.NEF', '/c/a.JPG', '/c/B.NEF', '/c/B.JPG', '/c/C.JPG'];
    const pairs = companionRaws(files, ['nef']);
    expect([...pairs]).toEqual([
      ['/c/a.JPG', '/c/A.NEF'],
      ['/c/B.JPG', '/c/B.NEF']
    ]);
    const ratings = { '/c/a.JPG': 5, '/c/B.JPG': 2, '/c/B.NEF': 4, '/c/C.JPG': 3 };
    expect(withRatings(null, ratings, files, pairs)).toEqual({
      ratings: { '/c/A.NEF': 5, '/c/B.NEF': 4, '/c/C.JPG': 3 }
    });
    // Imported as separate photos: each keeps its own.
    expect(withRatings(null, ratings, files)!.ratings).toEqual(ratings);
  });

  it('the example name takes the RAW of a pair even when its JPEG is shown first (IMPD3)', () => {
    // File-name order puts A.JPG before A.NEF; the import names the pair after the RAW.
    const files = ['/c/A.JPG', '/c/A.NEF', '/c/B.NEF'];
    expect(exampleNameSource(files, ['nef'], false)).toBe('/c/A.NEF');
    // Imported as separate photographs: the JPEG is its own, first photograph.
    expect(exampleNameSource(files, ['nef'], true)).toBe('/c/A.JPG');
    // A JPEG without a RAW, or a RAW first, stays as it is.
    expect(exampleNameSource(['/c/C.JPG', '/c/A.NEF'], ['nef'], false)).toBe('/c/C.JPG');
    expect(exampleNameSource(['/c/A.NEF', '/c/A.JPG'], ['nef'], false)).toBe('/c/A.NEF');
    expect(exampleNameSource([], ['nef'], false)).toBeNull();
  });
});

describe('memory cards', () => {
  it('opens the import only when nothing else is going on; waits for an export', () => {
    const idle = { enabled: true, importing: false, tethering: false, exporting: false, dialogOpen: false };
    expect(cardInsertAction(idle)).toBe('open');
    expect(cardInsertAction({ ...idle, enabled: false })).toBe('ignore');
    expect(cardInsertAction({ ...idle, importing: true })).toBe('ignore');
    expect(cardInsertAction({ ...idle, tethering: true })).toBe('ignore');
    expect(cardInsertAction({ ...idle, dialogOpen: true })).toBe('ignore');
    expect(cardInsertAction({ ...idle, exporting: true })).toBe('wait');
  });

  it('knows which paths are on a card, by whole path components', () => {
    expect(onCard('/Volumes/CARD/DCIM/A.NEF', '/Volumes/CARD')).toBe(true);
    expect(onCard('/Volumes/CARD2/DCIM/A.NEF', '/Volumes/CARD')).toBe(false);
    expect(onCard('E:\\DCIM\\A.NEF', 'E:\\')).toBe(true);
  });

  it('ejects only after every photograph came off the card without an error', () => {
    const files = ['/Volumes/CARD/DCIM/A.NEF', '/Volumes/CARD/DCIM/B.NEF'];
    const ok = files.map((source) => ({
      source,
      error: null,
      destination: source.replace('/Volumes/CARD/DCIM', '/Users/me/Jobs')
    }));
    expect(cardToEject('/Volumes/CARD', files, ok)).toBe('/Volumes/CARD');
    expect(cardToEject(null, files, ok)).toBeNull();
    expect(cardToEject('/Volumes/CARD', files, ok.slice(0, 1))).toBeNull();
    expect(cardToEject('/Volumes/CARD', files, [ok[0], { source: files[1], error: 'checksum' }])).toBeNull();
    expect(cardToEject('/Volumes/CARD', [...files, '/Users/me/C.NEF'], ok)).toBeNull();
    // No place known for a photograph: nothing is ejected.
    expect(cardToEject('/Volumes/CARD', files, [ok[0], { source: files[1], error: null }])).toBeNull();
  });

  it('never ejects a drive the photographs were copied onto', () => {
    // A drive with DCIM at its top counts as a card; a shoot copied into a
    // folder on that drive would go offline with it.
    const files = ['/Volumes/Archive/DCIM/A.NEF', '/Volumes/Archive/DCIM/B.NEF'];
    const results = files.map((source) => ({
      source,
      error: null,
      destination: source.replace('/DCIM/', '/Jobs/')
    }));
    expect(cardToEject('/Volumes/Archive', files, results)).toBeNull();
    // One of them kept on the drive is enough to keep it connected.
    const mixed = [{ ...results[0], destination: '/Users/me/Jobs/A.NEF' }, results[1]];
    expect(cardToEject('/Volumes/Archive', files, mixed)).toBeNull();
  });
});
