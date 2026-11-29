import { useEffect } from 'react';
import { create } from 'zustand';
import { useLibraryStore } from './useLibraryStore';
import { FACET_FIELDS, type FacetField, type MetadataSelection } from '../utils/librarySearch';

/** The columns a library's metadata browser starts with: capture date
 * (year ▸ month ▸ day), camera, lens and one of the photographer's choice,
 * keywords until changed (Lightroom's default columns, notes:
 * benchmark-results/uix2-2026-11-28/USE_TEST.md, META-FACETS). */
export const DEFAULT_COLUMNS: readonly FacetField[] = ['captureDate', 'camera', 'lens', 'keyword'];

/** What a library's metadata browser remembers (per library, in this
 * browser only: a convenience, the catalog holds nothing of it). */
export interface MetadataBrowserMemory {
  open: boolean;
  columns: FacetField[];
  selection: MetadataSelection;
}

const KEY = 'rawtonic.metadataBrowser';

/** Known fields only, each once; none left gives the default columns. */
function validColumns(columns: unknown): FacetField[] {
  if (!Array.isArray(columns)) return [...DEFAULT_COLUMNS];
  const known: readonly unknown[] = FACET_FIELDS;
  const valid = columns.filter(
    (field, i): field is FacetField => known.includes(field) && columns.indexOf(field) === i
  );
  return valid.length ? valid : [...DEFAULT_COLUMNS];
}

function validSelection(selection: unknown): MetadataSelection {
  if (!selection || typeof selection !== 'object') return {};
  const result: MetadataSelection = {};
  for (const field of FACET_FIELDS) {
    const values = (selection as Record<string, unknown>)[field];
    if (Array.isArray(values) && values.every((v) => typeof v === 'string') && values.length)
      result[field] = values as string[];
  }
  return result;
}

function stored(): Record<string, MetadataBrowserMemory> {
  try {
    const value = JSON.parse(localStorage.getItem(KEY) ?? '{}');
    return value && typeof value === 'object' ? value : {};
  } catch {
    return {};
  }
}

/** The browser of `directory` as last left: closed with the default
 * columns and nothing chosen if never opened. */
export function rememberedBrowser(directory: string): MetadataBrowserMemory {
  const memory = stored()[directory];
  return {
    open: memory?.open === true,
    columns: validColumns(memory?.columns),
    selection: validSelection(memory?.selection)
  };
}

export function rememberBrowser(directory: string, memory: MetadataBrowserMemory) {
  try {
    localStorage.setItem(KEY, JSON.stringify({ ...stored(), [directory]: memory }));
  } catch {
    // Kept for this session only.
  }
}

interface MetadataBrowserState {
  /** The library whose browser this is. */
  directory: string | null;
  open: boolean;
  columns: FacetField[];
  setOpen: (open: boolean | ((open: boolean) => boolean)) => void;
  setColumns: (columns: FacetField[]) => void;
}

/** Whether the Library's metadata browser shows, and its columns. */
export const useMetadataBrowserStore = create<MetadataBrowserState>((set) => ({
  directory: null,
  open: false,
  columns: [...DEFAULT_COLUMNS],
  setOpen: (open) => set((state) => ({ open: typeof open === 'function' ? open(state.open) : open })),
  setColumns: (columns) => set({ columns: validColumns(columns) })
}));

/** While a library's remembered browser is put back, nothing is saved (the
 * other library's choice must not land in its memory, nor this one's). */
let restoring = false;

/** Keeps the metadata browser (open, columns, chosen values) per library:
 * opening a library brings back its browser as left there, so a choice of
 * one library's cameras or days never filters another's. */
export function useMetadataBrowserMemory() {
  const directory = useLibraryStore((s) => s.sessionDirectory);
  useEffect(() => {
    restoring = true;
    try {
      const memory = directory ? rememberedBrowser(directory) : null;
      useMetadataBrowserStore.setState({
        directory,
        open: memory?.open ?? false,
        columns: memory?.columns ?? [...DEFAULT_COLUMNS]
      });
      useLibraryStore.getState().setFilterCriteria({ metadata: memory?.selection ?? {} });
    } finally {
      restoring = false;
    }
  }, [directory]);
  useEffect(() => {
    const save = () => {
      const { directory, open, columns } = useMetadataBrowserStore.getState();
      if (restoring || !directory) return;
      rememberBrowser(directory, {
        open,
        columns,
        selection: useLibraryStore.getState().filterCriteria.metadata ?? {}
      });
    };
    const browser = useMetadataBrowserStore.subscribe(save);
    const library = useLibraryStore.subscribe((state, previous) => {
      if (state.filterCriteria.metadata !== previous.filterCriteria.metadata) save();
    });
    return () => {
      browser();
      library();
    };
  }, []);
}
