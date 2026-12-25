// Contract between the frontend and the Rust side, until the IPC types are
// generated (architecture cleanup plan, step 0.2a). Each check compares what
// the two sides spell by hand; today's known differences are listed as
// expected, so any new drift fails and fixing one means deleting its entry.
// @ts-expect-error node:fs is untyped in the frontend tsconfig
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { Invokes } from '../components/ui/AppProperties';
import {
  INITIAL_ADJUSTMENTS,
  INITIAL_MASK_ADJUSTMENTS,
  initialAdjustmentsFor,
  KEYLESS_RAW_LUMA_NOISE_REDUCTION,
  RAW_DETAIL_DEFAULTS
} from '../utils/adjustments';
import newEditRecipe from '../../crates/engine/tests/fixtures/new-edit-recipe.raw.json';

const read = (path: string): string => readFileSync(path, 'utf8') as string;

const rustFiles = (dir: string): string[] =>
  (readdirSync(dir) as string[]).flatMap((name) => {
    const path = `${dir}/${name}`;
    if ((statSync(path) as { isDirectory(): boolean }).isDirectory()) return rustFiles(path);
    return path.endsWith('.rs') ? [path] : [];
  });

const camel = (snake: string): string => snake.replace(/_([a-z0-9])/g, (_, c: string) => c.toUpperCase());

const difference = (a: Iterable<string>, b: Set<string>): string[] => [...a].filter((x) => !b.has(x)).sort();

describe('commands', () => {
  it('Invokes names exactly the commands lib.rs registers', () => {
    const lib = read('src-tauri/src/lib.rs');
    const start = lib.indexOf('generate_handler![');
    const list = lib.slice(start, lib.indexOf('])', start));
    const registered = new Set(
      [...list.matchAll(/([A-Za-z_][A-Za-z0-9_:]*)\s*,/g)].map(([, path]) => path.split('::').pop() as string)
    );
    const invoked = new Set(Object.values(Invokes) as string[]);
    expect(registered.size).toBeGreaterThan(300);
    expect({ notRegistered: difference(invoked, registered), notInInvokes: difference(registered, invoked) }).toEqual({
      notRegistered: [],
      notInInvokes: []
    });
  });
});

describe('settings', () => {
  it('AppSettings has the same fields in TypeScript and Rust', () => {
    const rust = read('src-tauri/src/app_settings.rs');
    const start = rust.indexOf('pub struct AppSettings {');
    const body = rust.slice(start, rust.indexOf('\n}', start));
    // The one flatten is the bag of keys a newer release wrote, kept through
    // a save (`unknown`); it is not a setting the frontend knows.
    const typed = body.replace(/#\[serde\(flatten\)\]\s+pub unknown:[^\n]*\n?/, '');
    expect(typed).not.toMatch(/#\[serde\((rename|alias|flatten)\b/);
    const rustFields = new Set([...typed.matchAll(/^\s+pub ([a-z0-9_]+):/gm)].map(([, name]) => camel(name)));
    const ts = read('src/components/ui/AppProperties.tsx');
    const tsStart = ts.indexOf('export interface AppSettings {');
    const tsBody = ts.slice(tsStart, ts.indexOf('\n}', tsStart));
    const tsFields = new Set([...tsBody.matchAll(/^ {2}([A-Za-z0-9_]+)\??:/gm)].map(([, name]) => name));
    expect(rustFields.size).toBeGreaterThan(100);
    expect({
      onlyInRust: difference(rustFields, tsFields),
      onlyInTypeScript: difference(tsFields, rustFields)
    }).toEqual({
      onlyInRust: [],
      onlyInTypeScript: []
    });
  });
});

describe('recipe', () => {
  // Every recipe key the editor writes must be spelled somewhere in the Rust
  // crates that read recipes; a key renamed on one side would otherwise
  // silently render as its default. Keys that only steer the editor's own
  // interface are listed as such.
  const rustSources = [
    'crates/engine/src',
    'crates/gpu/src',
    'crates/export/src',
    'crates/rawdecode/src',
    'src-tauri/src'
  ]
    .flatMap(rustFiles)
    .map(read)
    .join('\n');
  const spelled = (key: string) => rustSources.includes(`"${key}"`);

  it('every top-level key of a new edit is read by Rust', () => {
    const keys = new Set([...Object.keys(INITIAL_ADJUSTMENTS), ...Object.keys(initialAdjustmentsFor(true))]);
    expect(keys.size).toBeGreaterThan(100);
    expect([...keys].filter((key) => !spelled(key)).sort()).toEqual(
      // Known on aa8e7f3c: keys Rust never reads (interface state, or read under another spelling).
      []
    );
  });

  it('every mask adjustment key is read by Rust', () => {
    const keys = Object.keys(INITIAL_MASK_ADJUSTMENTS);
    expect(keys.length).toBeGreaterThan(20);
    expect(keys.filter((key) => !spelled(key)).sort()).toEqual([]);
  });
});

// The Rust render-input coverage test (crates/export/tests/render_inputs_coverage.rs)
// perturbs every value of the editor's new-edit RAW recipe, read from a committed
// fixture; this keeps the fixture equal to what the editor starts with. After a
// deliberate change to `initialAdjustmentsFor`, regenerate the fixture from it.
describe('new-edit recipe fixture', () => {
  it('equals initialAdjustmentsFor(true)', () => {
    expect(JSON.parse(JSON.stringify(initialAdjustmentsFor(true)))).toEqual(newEditRecipe);
  });
});

describe('RAW detail defaults', () => {
  it('are the same in TypeScript and Rust', () => {
    const rust = read('crates/recipe/src/detail.rs');
    const value = (name: string) => Number(rust.match(new RegExp(`pub const ${name}: \\w+ = ([0-9.]+);`))?.[1]);
    expect({
      sharpness: value('RAW_DEFAULT_SHARPNESS'),
      colorNoiseReduction: value('RAW_DEFAULT_COLOR_NOISE_REDUCTION'),
      lumaNoiseReduction: value('NEW_RAW_EDIT_LUMA_NOISE_REDUCTION')
    }).toEqual(RAW_DETAIL_DEFAULTS);
    expect(value('RAW_DEFAULT_LUMA_NOISE_REDUCTION')).toBe(KEYLESS_RAW_LUMA_NOISE_REDUCTION);
  });
});
