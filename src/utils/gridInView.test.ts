import { afterEach, expect, it } from 'vitest';
import { quickTilesFor, setGridInView } from './gridInView';

afterEach(() => setGridInView([]));

it('names the edited photographs in view, in the order of the grid', () => {
  expect(quickTilesFor(['/a', '/b'])).toEqual({});
  setGridInView(['/c', '/b', '/a']);
  expect(quickTilesFor(['/a', '/b', '/far'])).toEqual({ inView: ['/b', '/a'] });
  expect(quickTilesFor(['/far', '/further'])).toEqual({});
});

it('asks for no quick tile of a single photograph', () => {
  setGridInView(['/a', '/b']);
  expect(quickTilesFor(['/a'])).toEqual({});
});
