import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { ParseKeys, TFunction } from 'i18next';
import { useShallow } from 'zustand/react/shallow';
import { Plus, X } from 'lucide-react';
import { searchTextFilter, useLibraryStore } from '../../store/useLibraryStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { onCatalogChange } from '../../utils/catalogWrites';
import { displayKeyword, keywordLeaf, treeRows } from '../../utils/keywordTree';
import { folderViewMode } from '../../utils/subfolderView';
import { useMetadataBrowserStore } from '../../store/useMetadataBrowserStore';
import { noteFilterClick, noteFilterCount, noteFilterPaint, noteFilterStep } from '../../utils/filterClickTrace';
import {
  FACET_FIELDS,
  SOURCE_TYPES,
  EXCEPT,
  cullingRules,
  dateChosen,
  dateOf,
  dateWithin,
  facetRule,
  isException,
  normalizeDates,
  libraryFacets,
  rawRules,
  scopeRule,
  textRules,
  type FacetField,
  type FacetValue,
  type Facets
} from '../../utils/librarySearch';

/** How long changes pause before the value lists are counted again. */
const COUNT_DELAY_MS = 120;

/** A capture date list value naming a whole year (`2024`), not a month
 * or a day (asked of capture dates only: ISO 3200 is no year). */
export const isYear = (value: string) => /^\d{4}$/.test(value);

/** One row of a list: a value, or (capture date) a year over its months
 * over their days. */
export interface Row {
  value: string;
  count: number;
  /** A year's months or a month's days, as listed. */
  children?: Row[];
  /** 0 for a year (and every other list's values), 1 a month, 2 a day; a
   * Shift-click range stays on one level. */
  depth?: number;
}

/**
 * The values from `anchor` to `clicked` (both included) in the order the
 * list shows them — numbers and dates are listed in order, so this is a
 * range of values (ISO 800 to 3200). Rows of another level (months among
 * years) and "no value" between them are left out.
 */
export function rangeOf(rows: Row[], anchor: string, clicked: string): string[] | null {
  const from = rows.findIndex((row) => row.value === anchor);
  const to = rows.findIndex((row) => row.value === clicked);
  const level = (value: string) => rows.find((row) => row.value === value)?.depth ?? 0;
  if (from < 0 || to < 0) return null;
  // "No value" is of any level: the range takes the other end's.
  const depth = clicked === '' ? level(anchor) : level(clicked);
  if (anchor !== '' && clicked !== '' && level(anchor) !== depth) return null;
  const [low, high] = from < to ? [from, to] : [to, from];
  return rows
    .slice(low, high + 1)
    .filter((row) => row.value === anchor || row.value === clicked || (row.value !== '' && (row.depth ?? 0) === depth))
    .map((row) => row.value);
}

/** The capture date list as years over months over days, each newest
 * first, from the days the catalog counts (and chosen years, months or
 * days no photograph has any more, at 0); "no date" stays last. */
export function dateRows(values: FacetValue[]): Row[] {
  const rows = new Map<string, Row>();
  const years: Row[] = [];
  let none: Row | undefined;
  const row = (value: string, depth: number, parent?: Row): Row => {
    let found = rows.get(value);
    if (!found) {
      found = { value, count: 0, depth, ...(depth < 2 ? { children: [] } : {}) };
      rows.set(value, found);
      (parent ? parent.children! : years).push(found);
    }
    return found;
  };
  for (const { value, count } of values) {
    if (value === '') {
      none = { value, count: (none?.count ?? 0) + count };
      continue;
    }
    const year = row(value.slice(0, 4), 0);
    year.count += count;
    if (value.length < 7) continue;
    const month = row(value.slice(0, 7), 1, year);
    month.count += count;
    if (value.length < 10) continue;
    row(value, 2, month).count += count;
  }
  const newest = (a: Row, b: Row) => b.value.localeCompare(a.value);
  const sort = (list: Row[]) => {
    list.sort(newest);
    for (const child of list) if (child.children) sort(child.children);
  };
  sort(years);
  return none ? [...years, none] : years;
}

/** Lists whose values come in order (the catalog's: numbers ascending),
 * so a Shift-click range is a range of values; capture dates are ordered
 * by `dateRows`. */
const ORDERED: Partial<Record<FacetField, (a: string, b: string) => number>> = {
  iso: (a, b) => Number(a) - Number(b),
  focalLength: (a, b) => Number(a) - Number(b),
  aperture: (a, b) => Number(a) - Number(b)
};

/** A list's values with the chosen ones no photograph has any more (at 0,
 * so they can be taken back): in their place in an ordered list, else last;
 * "no value" stays last. */
function withKept(field: FacetField, values: FacetValue[], kept: string[]): FacetValue[] {
  const listed = [...values, ...kept.map((value) => ({ value, count: 0 }))];
  const order = ORDERED[field];
  if (!order) return listed;
  return [
    ...listed.filter((v) => v.value !== '').sort((a, b) => order(a.value, b.value)),
    ...listed.filter((v) => v.value === '')
  ];
}

/** A list value as the Library shows it ("" is the photographs without one). */
export function facetLabel(field: FacetField, value: string, t: TFunction, locale?: string): string {
  if (value === '') return t(`studio.library.metadataFilter.none.${field}`);
  switch (field) {
    case 'captureDate': {
      if (isYear(value)) return value;
      const [year, month, day] = value.split('-').map(Number);
      return new Date(Date.UTC(year, month - 1, day || 1)).toLocaleDateString(locale, {
        year: 'numeric',
        month: day ? 'short' : 'long',
        ...(day ? { day: 'numeric' } : {}),
        timeZone: 'UTC'
      });
    }
    case 'fileType':
      return t(`studio.library.metadataFilter.fileTypes.${value}` as ParseKeys);
    case 'iso':
      return t('studio.library.metadataFilter.isoValue', { value });
    case 'focalLength':
      return t('studio.library.metadataFilter.focalValue', { value });
    case 'aperture':
      return t('studio.library.metadataFilter.apertureValue', { value });
    case 'ai':
      return t(`studio.library.metadataFilter.aiFacts.${value}` as ParseKeys, { defaultValue: value });
    case 'sourceType':
      return (SOURCE_TYPES as readonly string[]).includes(value)
        ? t(`studio.library.metadataFilter.sourceTypes.${value}` as ParseKeys)
        : value;
    default:
      return value;
  }
}

/** A capture date in the date tree, below its year or month: the month's
 * name, the day's number and weekday. */
export function dateTreeLabel(value: string, locale?: string): string {
  if (value === '' || isYear(value)) return value;
  const [year, month, day] = value.split('-').map(Number);
  return new Date(Date.UTC(year, month - 1, day || 1)).toLocaleDateString(
    locale,
    day ? { day: 'numeric', weekday: 'short', timeZone: 'UTC' } : { month: 'long', timeZone: 'UTC' }
  );
}

/** The rule each list's counts are within: the shown folder or album, the
 * search box, the culling and RAW filters. */
function useBaseRules() {
  const { folder, albumId, text, filter } = useLibraryStore(
    useShallow((s) => ({
      folder: s.currentFolderPath,
      albumId: s.activeAlbumId,
      text: searchTextFilter(s),
      filter: s.filterCriteria
    }))
  );
  const subfolderDefault = useLibraryStore((s) => s.subfolderDefaultRoot);
  const viewMode = useSettingsStore((s) =>
    folder ? folderViewMode(folder, s.appSettings, subfolderDefault) : undefined
  );
  return useMemo(() => {
    const scope = scopeRule(folder, albumId, viewMode);
    return [...(scope ? [scope] : []), ...textRules(text), ...cullingRules(filter), ...rawRules(filter)];
    // The culling filters by value, not by object identity.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [folder, albumId, viewMode, text, filter.rating, filter.colors, filter.flag, filter.rawStatus]);
}

/** More chosen values of one field than this show as one chip. */
const MAX_CHIPS_PER_FIELD = 3;

/** How many recent counts each column keeps (a choice taken back shows
 * the counts from before it at once). */
const COUNTS_KEPT = 8;

/** Counts each of `columns` within the base rules and the other columns'
 * choices. A column whose rule was counted recently (the column just
 * clicked keeps its counts; a choice taken back returns to earlier ones) is
 * not counted again until the catalog changes; a click counts at once,
 * typing and catalog writes after a pause. */
function useColumnCounts(columns: FacetField[]): Facets {
  const { directory, folder, albumId, selection } = useLibraryStore(
    useShallow((s) => ({
      directory: s.sessionDirectory,
      folder: s.currentFolderPath,
      albumId: s.activeAlbumId,
      selection: s.filterCriteria.metadata
    }))
  );
  const base = useBaseRules();
  // A refreshed list (rename, move, background tagging) or a catalog write
  // is counted again.
  const imageList = useLibraryStore((s) => s.imageList);
  const [epoch, setEpoch] = useState(0);
  useEffect(() => onCatalogChange(() => setEpoch((n) => n + 1)), []);
  const firstList = useRef(imageList);
  useEffect(() => {
    if (imageList !== firstList.current) setEpoch((n) => n + 1);
  }, [imageList]);
  const [facets, setFacets] = useState<Facets>({});
  // Per column: its recent counts by what they were asked with, oldest
  // first.
  const counted = useRef(new Map<FacetField, Map<string, FacetValue[]>>());
  const last = useRef({ base, epoch });
  const listed = albumId ? null : folder;

  useEffect(() => {
    if (!directory) return;
    let cancelled = false;
    const epochKey = JSON.stringify([directory, listed, epoch]);
    const keyOf = (field: FacetField) => `${epochKey}${JSON.stringify(facetRule(field, base, selection))}`;
    const known = (field: FacetField) => counted.current.get(field)?.get(keyOf(field));
    const shown = () =>
      Object.fromEntries(
        columns.flatMap((field) => {
          const values = known(field);
          return values ? [[field, values]] : [];
        })
      ) as Facets;
    const keep = (field: FacetField, values: FacetValue[]) => {
      const kept = counted.current.get(field) ?? new Map<string, FacetValue[]>();
      kept.delete(keyOf(field));
      kept.set(keyOf(field), values);
      // Counts from before a catalog change never show again.
      for (const key of kept.keys()) if (kept.size > COUNTS_KEPT || !key.startsWith(epochKey)) kept.delete(key);
      counted.current.set(field, kept);
    };
    const stale = columns.filter((field) => !known(field));
    if (stale.length === 0) {
      noteFilterStep('facets_kept');
      setFacets(shown());
      return;
    }
    const typed = last.current.base !== base || last.current.epoch !== epoch;
    if (last.current.base !== base) noteFilterCount('facets_base_changes');
    if (last.current.epoch !== epoch) noteFilterCount('facets_epoch_changes');
    last.current = { base, epoch };
    const timer = setTimeout(
      () => {
        const asked = performance.now();
        noteFilterCount('facets_asks');
        noteFilterStep('facets_asked', { facets_columns: stale.length });
        libraryFacets(directory, base, selection, listed, stale)
          .then((result) => {
            if (cancelled) return;
            noteFilterStep('facets_answered', { facets_ipc_ms: Math.round(performance.now() - asked) });
            for (const field of stale) keep(field, result?.[field] ?? []);
            setFacets(shown());
          })
          .catch((e) => {
            // No lists rather than another filter's counts.
            if (cancelled) return;
            for (const field of stale) counted.current.get(field)?.delete(keyOf(field));
            setFacets(shown());
            console.error('Metadata lists failed:', e);
          });
      },
      typed ? COUNT_DELAY_MS : 0
    );
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [directory, listed, base, selection, epoch, columns]);
  return facets;
}

/**
 * The Library's metadata browser (Lightroom's metadata columns, Capture
 * One's Filters tool): columns of capture date (year ▸ month ▸ day),
 * camera, lens and a column of the photographer's choice (keyword until
 * changed; also file type, ISO, focal length, aperture, AI edits, the
 * digital source type a file states), each value with how many photographs
 * of the shown folder or album have it within the search box and the
 * culling filters. Choosing values narrows the grid: any chosen value of a
 * column, every column; Shift-click chooses a run of values (ISO 800 to
 * 3200). A column's counts leave out its own choice, so choosing another
 * value of it shows what that adds. Counted by the library's catalog.
 */
export default function StudioMetadataFilter() {
  const { t } = useTranslation();
  const directory = useLibraryStore((s) => s.sessionDirectory);
  const selection = useLibraryStore((s) => s.filterCriteria.metadata);
  const { columns, setColumns } = useMetadataBrowserStore(
    useShallow((s) => ({ columns: s.columns, setColumns: s.setColumns }))
  );
  const facets = useColumnCounts(columns);
  // The capture years and months shown with their parts.
  const [open, setOpen] = useState<Record<string, boolean>>({});
  // The value last clicked in each column (where a Shift-click range
  // starts); read by the handlers only, so it re-renders nothing.
  const anchor = useRef<Partial<Record<FacetField, string>>>({});
  // The handlers stay the same between renders (each column re-renders only
  // when its own values, choice or open rows change); they read the newest
  // choice and columns here.
  const latest = useRef({ selection, columns });
  latest.current = { selection, columns };
  useEffect(() => {
    noteFilterStep('columns_commit');
    noteFilterPaint('columns_paint');
  }, [facets, selection]);

  /** A click chooses a value or takes it back; with Shift, every value from
   * the last one clicked to this one is chosen (Lightroom's columns). */
  const choose = useCallback((field: FacetField, value: string, rows: Row[], shift: boolean) => {
    const { selection } = latest.current;
    const chosen = selection?.[field] ?? [];
    const last = anchor.current[field];
    const range = shift && last !== undefined ? rangeOf(rows, last, value) : null;
    let next: string[];
    if (field !== 'captureDate') {
      if (range) next = [...chosen, ...range.filter((v) => !chosen.includes(v))];
      else if (chosen.includes(value)) next = chosen.filter((v) => v !== value);
      else next = [...chosen, value];
    } else if (range) {
      // Each value of the run not chosen yet: its exception taken back, or
      // the value chosen.
      next = [...chosen];
      for (const v of range.filter((v) => !dateChosen(next, v))) {
        next = next.includes(`${EXCEPT}${v}`) ? next.filter((e) => e !== `${EXCEPT}${v}`) : [...next, v];
      }
    } else {
      // A value of its own entry goes back to what its year or month says;
      // otherwise it is chosen, or (within a chosen year or month) taken
      // out of it, as a whole (what was chosen inside it goes).
      const own = chosen.find((e) => dateOf(e) === value);
      if (own !== undefined) next = chosen.filter((e) => e !== own);
      else
        next = [
          ...chosen.filter((e) => !dateWithin(dateOf(e), value)),
          dateChosen(chosen, value) ? `${EXCEPT}${value}` : value
        ];
    }
    if (field === 'captureDate') next = normalizeDates(next);
    anchor.current = { ...anchor.current, [field]: value };
    useLibraryStore.getState().setFilterCriteria({ metadata: { ...selection, [field]: next } });
  }, []);
  const clear = useCallback((field: FacetField) => {
    const { selection } = latest.current;
    useLibraryStore.getState().setFilterCriteria({ metadata: { ...selection, [field]: [] } });
  }, []);
  /** Another field in a column: the field leaving the browser takes its
   * choice with it (no choice filters the grid unseen). */
  const replace = useCallback(
    (index: number, field: FacetField | null) => {
      const { selection, columns } = latest.current;
      const leaving = columns[index];
      setColumns(
        field === null ? columns.filter((_, i) => i !== index) : columns.map((c, i) => (i === index ? field : c))
      );
      if (selection?.[leaving]?.length)
        useLibraryStore.getState().setFilterCriteria({ metadata: { ...selection, [leaving]: [] } });
    },
    [setColumns]
  );
  const toggle = useCallback((value: string, opened: boolean) => setOpen((o) => ({ ...o, [value]: opened })), []);

  if (!directory) return null;
  const unused = FACET_FIELDS.filter((field) => !columns.includes(field));
  return (
    <div className="studio-metadata-filter" role="group" aria-label={t('studio.library.metadataFilter.label')}>
      {columns.map((field, index) => (
        <MetadataColumn
          key={field}
          field={field}
          index={index}
          values={facets[field] ?? NO_VALUES}
          chosen={selection?.[field] ?? NO_VALUES_CHOSEN}
          removable={columns.length > 1}
          unused={unused.join(' ')}
          // Only the date tree opens rows.
          open={field === 'captureDate' ? open : NO_ROWS_OPEN}
          onChoose={choose}
          onClear={clear}
          onReplace={replace}
          onToggle={toggle}
        />
      ))}
      {unused.length > 0 && (
        <button
          className="studio-metadata-add-column"
          aria-label={t('studio.library.metadataFilter.addColumn')}
          title={t('studio.library.metadataFilter.addColumn')}
          onClick={() => setColumns([...columns, unused[0]])}
        >
          <Plus size={12} />
        </button>
      )}
    </div>
  );
}

const NO_VALUES: FacetValue[] = [];
const NO_VALUES_CHOSEN: string[] = [];
const NO_ROWS_OPEN: Record<string, boolean> = {};

/** One column of the browser: its field menu and its values. Rendered again
 * only when its values, its choice or the open years and months change, so
 * a click in one column leaves the others as they are. */
const MetadataColumn = memo(function MetadataColumn({
  field,
  index,
  values,
  chosen,
  removable,
  unused: unusedFields,
  open,
  onChoose,
  onClear,
  onReplace,
  onToggle
}: {
  field: FacetField;
  index: number;
  values: FacetValue[];
  chosen: string[];
  removable: boolean;
  /** The fields no column shows, space separated (a string, so it compares
   * by value). */
  unused: string;
  open: Record<string, boolean>;
  onChoose(field: FacetField, value: string, rows: Row[], shift: boolean): void;
  onClear(field: FacetField): void;
  onReplace(index: number, field: FacetField | null): void;
  onToggle(value: string, open: boolean): void;
}) {
  const { t, i18n } = useTranslation();
  const fieldName = (field: FacetField) => t(`studio.library.metadataFilter.fields.${field}`);
  const unused = unusedFields ? (unusedFields.split(' ') as FacetField[]) : [];
  const total = values.reduce((n, v) => n + v.count, 0);
  // A chosen value no photograph has any more stays listed (at 0),
  // so it can be taken back.
  // (A taken-back capture date too: it can be chosen again.)
  const gone =
    field === 'captureDate'
      ? chosen.map(dateOf).filter((c) => !values.some((v) => v.value === c))
      : chosen.filter((c) => !values.some((v) => v.value === c));
  const dates = field === 'captureDate' ? dateRows([...values, ...gone.map((value) => ({ value, count: 0 }))]) : null;
  const kept = dates ? [] : withKept(field, values, gone);
  // Keywords in tree order, each under its parent (`Animals`, then
  // `Dogs` indented); choosing a parent finds the keywords under it.
  const keywordRows = field === 'keyword' ? treeRows(kept) : null;
  const depth = new Map(keywordRows?.map(({ row, depth }) => [row.value, depth]));
  const listed: Row[] = dates ?? (keywordRows ? keywordRows.map(({ row }) => row) : kept);
  // Rows as shown: a year's months and a month's days below it while
  // it is open.
  // A year or month holding a choice of its own opens until closed,
  // so no chosen month or day filters the grid unseen.
  const isOpen = (value: string) => open[value] ?? chosen.some((c) => dateWithin(dateOf(c), value));
  const unfold = (rows: Row[]): Row[] =>
    rows.flatMap((row) => (row.children && isOpen(row.value) ? [row, ...unfold(row.children)] : [row]));
  const shown = unfold(listed);
  const heading = fieldName(field);
  const pressed = (value: string) => (dates ? dateChosen(chosen, value) : chosen.includes(value));
  const days = dates ? values.filter((v) => v.value.length === 10 && v.count > 0).length : 0;
  return (
    <div className="studio-metadata-column" role="group" aria-label={heading}>
      <div className="studio-metadata-column-title" title={t('studio.library.metadataFilter.rangeHint')}>
        <select
          aria-label={t('studio.library.metadataFilter.column', { field: heading })}
          value={field}
          onChange={(event) => onReplace(index, event.target.value as FacetField)}
        >
          {[field, ...unused].map((option) => (
            <option key={option} value={option}>
              {fieldName(option)}
            </option>
          ))}
        </select>
        {removable && (
          <button
            className="studio-metadata-column-remove"
            aria-label={t('studio.library.metadataFilter.removeColumn', { field: heading })}
            title={t('studio.library.metadataFilter.removeColumn', { field: heading })}
            onClick={() => onReplace(index, null)}
          >
            <X size={11} />
          </button>
        )}
      </div>
      <div className="studio-metadata-values">
        <button aria-pressed={chosen.length === 0} onClick={() => onClear(field)}>
          <span>
            {t('studio.library.metadataFilter.all', {
              count: dates ? days : listed.length
            })}
          </span>
          {/* A photograph counts once per keyword or AI edit. */}
          {field !== 'keyword' && field !== 'ai' && <small>{total.toLocaleString()}</small>}
        </button>
        {shown.map(({ value, count, children, depth: level = 0 }) => {
          const label =
            field === 'keyword' && value !== ''
              ? keywordLeaf(value)
              : dates && level > 0
                ? dateTreeLabel(value, i18n.language)
                : facetLabel(field, value, t, i18n.language);
          const indent = depth.get(value) ?? 0;
          const parts = level === 0 ? 'Months' : 'Days';
          const name = facetLabel(field, value, t, i18n.language);
          return (
            <div
              key={value}
              className={`studio-metadata-row${level ? ` is-date-${level}` : ''}`}
              style={indent ? { paddingLeft: indent * 10 } : undefined}
              title={field === 'keyword' && indent ? displayKeyword(value) : dates && level ? name : undefined}
            >
              {children && children.length > 0 && (
                <button
                  className="studio-metadata-disclosure"
                  aria-expanded={isOpen(value)}
                  aria-label={t(`studio.library.metadataFilter.${isOpen(value) ? 'hide' : 'show'}${parts}`, {
                    year: name,
                    month: name
                  })}
                  onClick={() => onToggle(value, !isOpen(value))}
                >
                  {isOpen(value) ? '▾' : '▸'}
                </button>
              )}
              <button
                aria-pressed={pressed(value)}
                aria-label={dates && level ? `${name} ${count.toLocaleString()}` : undefined}
                onClick={(event) => {
                  noteFilterClick(field, event.timeStamp);
                  onChoose(field, value, shown, event.shiftKey);
                }}
                // Shift-click chooses a range; it selects no page text.
                onMouseDown={(event) => event.shiftKey && event.preventDefault()}
                className={value === '' ? 'is-none' : undefined}
              >
                <span title={label}>{label}</span>
                <small>{count.toLocaleString()}</small>
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
});

/**
 * The chosen metadata values as a row of chips, for the fields the browser
 * does not show (all of them while it is closed), so no choice filters the
 * grid unseen: a chip's × takes its value back, the chip itself opens the
 * browser.
 */
export function StudioMetadataChips({ onOpen }: { onOpen?: () => void }) {
  const { t, i18n } = useTranslation();
  const { directory, selection, setFilter } = useLibraryStore(
    useShallow((s) => ({
      directory: s.sessionDirectory,
      selection: s.filterCriteria.metadata,
      setFilter: s.setFilterCriteria
    }))
  );
  const { open, columns } = useMetadataBrowserStore(useShallow((s) => ({ open: s.open, columns: s.columns })));
  if (!directory) return null;
  const fields = FACET_FIELDS.filter((field) => !(open && columns.includes(field)) && selection?.[field]?.length);
  if (fields.length === 0) return null;
  const take = (field: FacetField, values: string[]) => {
    const left = (selection?.[field] ?? []).filter((v) => !values.includes(v));
    // A taken-back date whose year or month goes says nothing any more.
    setFilter({ metadata: { ...selection, [field]: field === 'captureDate' ? normalizeDates(left) : left } });
  };
  const chip = (key: string, label: string, remove: () => void) => (
    <span key={key} className="studio-metadata-chip">
      <button onClick={onOpen} title={t('studio.library.metadataFilter.toggle')}>
        {label}
      </button>
      <button
        aria-label={t('studio.library.metadataFilter.removeChoice', { value: label })}
        title={t('studio.library.metadataFilter.removeChoice', { value: label })}
        onClick={remove}
      >
        <X size={10} />
      </button>
    </span>
  );
  return (
    <div className="studio-metadata-chips" role="group" aria-label={t('studio.library.metadataFilter.chips')}>
      {fields.flatMap((field) => {
        const entries = selection?.[field] ?? [];
        const name = t(`studio.library.metadataFilter.fields.${field}`);
        // A long choice (a run of days) is one chip, so the chips never
        // crowd out the grid.
        if (entries.length > MAX_CHIPS_PER_FIELD)
          return [
            chip(
              field,
              t('studio.library.metadataFilter.chosenCount', { field: name, number: entries.length.toLocaleString() }),
              () => take(field, entries)
            )
          ];
        return entries.map((entry) => {
          const value = field === 'captureDate' ? dateOf(entry) : entry;
          const shown =
            field === 'keyword' && value !== '' ? displayKeyword(value) : facetLabel(field, value, t, i18n.language);
          const label = `${name}: ${
            field === 'captureDate' && isException(entry)
              ? t('studio.library.metadataFilter.excluded', { value: shown })
              : shown
          }`;
          return chip(`${field}\u0000${entry}`, label, () => take(field, [entry]));
        });
      })}
    </div>
  );
}
