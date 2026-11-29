import { invoke } from '@tauri-apps/api/core';
import { EditedStatus, Invokes, LibraryViewMode, RawStatus, type FilterCriteria } from '../components/ui/AppProperties';
import { MISSING_VIEW_ID } from './offline';
import { PREVIOUS_IMPORT_VIEW_ID } from './folderSync';
import { noteTool } from '../components/contribute/usageStats';
import { sourceOf } from '../entities/photo/photoRef';

/**
 * The library's search rules (`rawtonic_catalog::query`): one model for the
 * Library filter and for smart albums. A rule is a condition on one field
 * or a group whose rules must all, any or none hold, nested freely.
 */
export type Field =
  | 'text'
  | 'details'
  | 'filename'
  | 'keyword'
  | 'camera'
  | 'make'
  | 'lens'
  | 'lensImported'
  | 'fileType'
  | 'rating'
  | 'flag'
  | 'label'
  | 'iso'
  | 'focalLength'
  | 'aperture'
  | 'exposure'
  | 'exposureExact'
  | 'captureDate'
  | 'importDate'
  | 'album'
  | 'folder'
  | 'offline'
  | 'previousImport'
  | 'duplicate'
  | 'ai'
  | 'sourceType'
  | 'eyes'
  | 'suggestion'
  | 'stacked'
  | 'virtualCopy';

export type Op =
  | 'contains'
  | 'containsAny'
  | 'notContains'
  | 'words'
  | 'is'
  | 'isNot'
  | 'startsWith'
  | 'endsWith'
  | 'empty'
  | 'notEmpty'
  | 'lt'
  | 'le'
  | 'gt'
  | 'ge'
  | 'between'
  | 'inLast'
  | 'notInLast';

export type Combine = 'all' | 'any' | 'none';
export interface Condition {
  field: Field;
  op: Op;
  value?: unknown;
}
export interface Group {
  combine: Combine;
  rules: Rule[];
}
export type Rule = Condition | Group;

export const isGroup = (rule: Rule): rule is Group => 'combine' in rule;

/** The value lists of the Library filter, left to right (Lightroom's metadata
 * columns, Capture One's Filters tool). */
export const FACET_FIELDS = [
  'captureDate',
  'camera',
  'lens',
  'keyword',
  'fileType',
  'iso',
  'focalLength',
  'aperture',
  'ai',
  'sourceType'
] as const;
export type FacetField = (typeof FACET_FIELDS)[number];
/** Values chosen per list ("" = no value: no keyword, unknown camera, …;
 * a capture date is a day `YYYY-MM-DD`, a month `YYYY-MM` or a whole year
 * `YYYY`, or `!` and one of those taken back out of a chosen year or
 * month). */
export type MetadataSelection = Partial<Record<FacetField, string[]>>;
export interface FacetValue {
  value: string;
  count: number;
}
export type Facets = Partial<Record<FacetField, FacetValue[]>>;

/** What a recipe does with AI, by the names the catalog's `ai` rule takes
 * (`rawtonic_metadata::provenance::AI_FACTS`), in the order it lists them. */
export const AI_FACTS = [
  'generated',
  'fillMoebius',
  'fillMiGan',
  'fillExternal',
  'fillUnrecorded',
  'aiMask',
  'aiDenoise',
  'pendingDetection',
  'missingFill',
  'olderDenoise'
] as const;

/** IPTC Digital Source Types (their codes) the Library names; a file may
 * state another, shown as it is. */
export const SOURCE_TYPES = [
  'trainedAlgorithmicMedia',
  'compositeWithTrainedAlgorithmicMedia',
  'algorithmicMedia',
  'compositeSynthetic',
  'algorithmicallyEnhanced',
  'dataDrivenMedia',
  'digitalCapture',
  'computationalCapture',
  'compositeCapture',
  'humanEdits',
  'digitalArt',
  'negativeFilm',
  'positiveFilm',
  'print',
  'screenCapture',
  'virtualRecording'
] as const;

const NUMERIC: ReadonlySet<FacetField> = new Set(['iso', 'focalLength', 'aperture']);

const all = (rules: Rule[]): Rule => (rules.length === 1 ? rules[0] : { combine: 'all', rules });

/** The last day of a `YYYY-MM` month. */
function monthEnd(month: string): string {
  const [year, m] = month.split('-').map(Number);
  const day = new Date(Date.UTC(year, m, 0)).getUTCDate();
  return `${month}-${String(day).padStart(2, '0')}`;
}

/** One chosen value of a list as a condition. */
function valueRule(field: FacetField, value: string): Rule {
  if (value === '') return { field, op: 'empty' };
  if (field === 'captureDate' && /^\d{4}$/.test(value))
    return { field, op: 'between', value: [`${value}-01-01`, `${value}-12-31`] };
  if (field === 'captureDate' && /^\d{4}-\d{2}$/.test(value))
    return { field, op: 'between', value: [`${value}-01`, monthEnd(value)] };
  if (field === 'captureDate') return { field, op: 'is', value };
  if (field === 'fileType') return { field, op: 'is', value };
  if (NUMERIC.has(field)) return { field, op: 'is', value: Number(value) };
  return { field, op: 'is', value };
}

/** A capture date entry taking a part of a chosen year or month back out
 * (`!2024-11-07` under `2024-11`): the month stays chosen as a whole, so
 * days another filter hides now stay chosen when it is cleared. */
export const EXCEPT = '!';
export const isException = (entry: string) => entry.startsWith(EXCEPT);
/** The year, month or day an entry names. */
export const dateOf = (entry: string) => (isException(entry) ? entry.slice(EXCEPT.length) : entry);
/** Whether capture date `value` lies within `parent` (a year or month), not
 * being it. */
export const dateWithin = (value: string, parent: string) =>
  parent !== '' && value !== parent && value.startsWith(parent);

/** Whether a capture date value is chosen: by the nearest entry over it (or
 * its own), an exception taking it out of a chosen year or month. */
export function dateChosen(entries: string[], value: string): boolean {
  let nearest: string | undefined;
  for (const entry of entries) {
    const date = dateOf(entry);
    if ((date === value || dateWithin(value, date)) && (nearest === undefined || date.length > dateOf(nearest).length))
      nearest = entry;
  }
  return nearest !== undefined && !isException(nearest);
}

/** The entries that change something: a choice within a chosen year or
 * month, or an exception outside one, says nothing and is dropped. */
export function normalizeDates(entries: string[]): string[] {
  const kept: string[] = [];
  for (const entry of [...new Set(entries)].sort((a, b) => dateOf(a).length - dateOf(b).length)) {
    const date = dateOf(entry);
    const inherited =
      date !== '' &&
      dateChosen(
        kept.filter((k) => dateWithin(date, dateOf(k))),
        date
      );
    if (inherited === isException(entry)) kept.push(entry);
  }
  return entries.filter((entry, i) => kept.includes(entry) && entries.indexOf(entry) === i);
}

/** Runs of days a capture date choice keeps apart (see `dateConditions`). */
const MAX_DAY_RUNS = 400;

const nextDay = (day: string) => {
  const date = new Date(`${day}T00:00:00Z`);
  date.setUTCDate(date.getUTCDate() + 1);
  return date.toISOString().slice(0, 10);
};

/** Conditions for sibling entries, runs of consecutive days as one range
 * (a Shift-click over months of days stays a short rule). */
function dateConditions(entries: string[], all: string[]): Rule[] {
  const days = entries.filter((e) => e.length === 10 && !all.some((o) => dateWithin(dateOf(o), e))).sort();
  const rules: Rule[] = [];
  for (let i = 0; i < days.length;) {
    let j = i;
    while (j + 1 < days.length && days[j + 1] === nextDay(days[j])) j++;
    rules.push(
      i === j ? valueRule('captureDate', days[i]) : { field: 'captureDate', op: 'between', value: [days[i], days[j]] }
    );
    i = j + 1;
  }
  // The catalog takes at most 500 conditions: a choice of more runs of days
  // than that (a Shift-click over a sparse year) is the span from its first
  // to its last day, the days between with no photograph in view included.
  if (rules.length > MAX_DAY_RUNS)
    rules.splice(0, rules.length, { field: 'captureDate', op: 'between', value: [days[0], days[days.length - 1]] });
  for (const entry of entries.filter((e) => !days.includes(e))) {
    const inner = all.filter(
      (o) =>
        dateWithin(dateOf(o), entry) &&
        !all.some((m) => dateWithin(dateOf(o), dateOf(m)) && dateWithin(dateOf(m), entry))
    );
    const own = valueRule('captureDate', entry);
    rules.push(
      inner.length
        ? { combine: 'all', rules: [own, { combine: 'none', rules: dateConditions(inner.map(dateOf), all) }] }
        : own
    );
  }
  return rules;
}

/** The capture date choice as one condition (null: nothing chosen). */
function dateRule(entries: string[]): Rule | null {
  const normal = normalizeDates(entries);
  const top = normal.filter((e) => !normal.some((o) => dateWithin(dateOf(e), dateOf(o))));
  const conditions = dateConditions(top.map(dateOf), normal);
  return conditions.length === 0
    ? null
    : conditions.length === 1
      ? conditions[0]
      : { combine: 'any', rules: conditions };
}

/** The chosen values: any value of a list, every list (Lightroom's columns).
 * `except` leaves one list out (its own counts). */
export function selectionRules(selection: MetadataSelection | undefined, except?: FacetField): Rule[] {
  const rules: Rule[] = [];
  for (const field of FACET_FIELDS) {
    const values = selection?.[field];
    if (field === except || !values?.length) continue;
    if (field === 'captureDate') {
      const rule = dateRule(values);
      if (rule) rules.push(rule);
      continue;
    }
    const conditions = values.map((value) => valueRule(field, value));
    rules.push(conditions.length === 1 ? conditions[0] : { combine: 'any', rules: conditions });
  }
  return rules;
}

/** The search box: every word somewhere in the searchable text. */
export const textRules = (text: string): Rule[] =>
  text.trim() ? [{ field: 'text', op: 'contains', value: text.trim() }] : [];

/** The Library's eye filter as a rule: a face whose eyes are closed (or
 * partly; uncertain ones never count), or one that needs a check, by the
 * photographer's call where made. */
export function eyesRules(eyes: FilterCriteria['eyes']): Rule[] {
  if (eyes === 'closed') return [{ field: 'eyes', op: 'is', value: 'closed' }];
  if (eyes === 'check') return [{ field: 'eyes', op: 'is', value: 'uncertain' }];
  return [];
}

/** The Culling panel's filter as a rule: photographs a criterion suggests
 * and the photographer has not dismissed. */
export function suggestionRules(suggestion: FilterCriteria['suggestion']): Rule[] {
  return suggestion && suggestion !== 'all' ? [{ field: 'suggestion', op: 'is', value: suggestion }] : [];
}

/** The Library's culling filters (rating, label, flag, eyes, suggestions)
 * as rules: what the filter bar shows, for a smart album made from it. */
export function cullingRules(filter: FilterCriteria): Rule[] {
  const rules: Rule[] = [...eyesRules(filter.eyes), ...suggestionRules(filter.suggestion)];
  if (filter.rating === -1) rules.push({ field: 'rating', op: 'empty' });
  else if (filter.rating === 5) rules.push({ field: 'rating', op: 'is', value: 5 });
  else if (filter.rating > 0) rules.push({ field: 'rating', op: 'ge', value: filter.rating });
  if (filter.colors.length) rules.push({ field: 'label', op: 'is', value: filter.colors });
  if (filter.flag && filter.flag !== 'all') rules.push({ field: 'flag', op: 'is', value: filter.flag });
  return rules;
}

/** What the grid shows as a rule: a session album, Previous Import, the
 * missing photographs or a folder (with its subfolders in the recursive
 * view). `null`: nothing the catalog can scope (no library). */
export function scopeRule(
  folder: string | null,
  albumId: string | null,
  viewMode: LibraryViewMode | undefined
): Rule | null {
  if (albumId === PREVIOUS_IMPORT_VIEW_ID) return { field: 'previousImport', op: 'is', value: true };
  if (albumId === MISSING_VIEW_ID) return { field: 'offline', op: 'is', value: true };
  if (albumId?.startsWith('session-album:'))
    return { field: 'album', op: 'is', value: albumId.slice('session-album:'.length) };
  if (albumId || !folder) return null;
  return { field: 'folder', op: viewMode === LibraryViewMode.Recursive ? 'contains' : 'is', value: folder };
}

/** The search box, the chosen values, the eye filter and the culling
 * suggestion filter as one rule (null: nothing to search). */
export function searchRule(
  text: string,
  selection: MetadataSelection | undefined,
  eyes?: FilterCriteria['eyes'],
  suggestion?: FilterCriteria['suggestion']
): Rule | null {
  const rules = [...textRules(text), ...selectionRules(selection), ...eyesRules(eyes), ...suggestionRules(suggestion)];
  return rules.length ? all(rules) : null;
}

/** File types the grid counts as RAW (`is_raw`: the RAW formats, DNG among them). */
const RAW_TYPES = ['raw', 'dng'];

/** RAW / not RAW as the grid filters it (`is_raw`), as a file type rule. */
export function rawRules(filter: FilterCriteria): Rule[] {
  if (filter.rawStatus === RawStatus.RawOnly) return [{ field: 'fileType', op: 'is', value: RAW_TYPES }];
  if (filter.rawStatus === RawStatus.NonRawOnly) return [{ field: 'fileType', op: 'isNot', value: RAW_TYPES }];
  return [];
}

/** Everything the Library filters by now, for a new smart album: the shown
 * album or folder, the search box, the chosen values, the culling filters
 * and RAW / not RAW. Null when it also filters by what rules cannot say
 * (edited or not, search tags), so a smart album never silently shows more
 * than the filter did. */
export function filterAsRule(
  scope: Rule | null,
  text: string,
  selection: MetadataSelection | undefined,
  filter: FilterCriteria,
  tags: string[] = []
): Group | null {
  if ((filter.editedStatus ?? EditedStatus.All) !== EditedStatus.All || tags.length > 0) return null;
  const raw = rawRules(filter);
  return {
    combine: 'all',
    rules: [
      ...(scope ? [scope] : []),
      ...textRules(text),
      ...selectionRules(selection),
      ...cullingRules(filter),
      ...raw
    ]
  };
}

/** A library path without a virtual copy's `?vc=` suffix (the catalog finds
 * the photograph; its copies follow it). */
export const photographPath = (path: string): string => sourceOf(path);

/** `listed`: the folder the grid lists, perhaps through a symlink; the
 * answer comes in its form (the catalog holds real paths). */
export const searchLibrary = (directory: string, rule: Rule, listed: string | null = null) => {
  noteTool('search');
  return invoke<string[]>(Invokes.SessionSearch, { directory, rule, listed });
};

/** The rule a list counts within: `base` and the other lists' choices
 * (a list's counts leave out its own choice). */
export const facetRule = (field: FacetField, base: Rule[], selection: MetadataSelection | undefined): Rule =>
  all([...base, ...selectionRules(selection, field)]);

/** Each list's values with counts within `base` and the other lists'
 * choices; `fields`: the lists asked for (all by default). */
export function libraryFacets(
  directory: string,
  base: Rule[],
  selection: MetadataSelection | undefined,
  listed: string | null = null,
  fields: readonly FacetField[] = FACET_FIELDS
) {
  const requests = fields.map((field) => ({ field, rule: facetRule(field, base, selection) }));
  return invoke<Facets>(Invokes.SessionFacets, { directory, requests, listed });
}

/** Number of chosen values. */
export const selectionCount = (selection: MetadataSelection | undefined) =>
  FACET_FIELDS.reduce((n, field) => n + (selection?.[field]?.length ?? 0), 0);
