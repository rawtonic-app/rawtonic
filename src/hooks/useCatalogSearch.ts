import { useEffect, useRef } from 'react';
import { listen } from '@tauri-apps/api/event';
import i18n from 'i18next';
import { notify } from '../activity/notify';
import { searchTextFilter, useLibraryStore } from '../store/useLibraryStore';
import { catalogChanged, onCatalogChange } from '../utils/catalogWrites';
import { useSettingsStore } from '../store/useSettingsStore';
import { folderViewMode } from '../utils/subfolderView';
import { noteFilterCount, noteFilterStep } from '../utils/filterClickTrace';
import { photographPath, scopeRule, searchLibrary, searchRule, type Rule } from '../utils/librarySearch';

/** How long typing pauses before the catalog is asked (a click on a
 * value, a rating or a flag asks at once). */
export const SEARCH_DELAY_MS = 80;
/** The background pass recorded capture facts (`library_search::FACTS_RECORDED`). */
export const FACTS_RECORDED = 'library-facts-recorded';
/** An edit changed what a recipe says about AI (`library_search::AI_FACTS_CHANGED`). */
export const AI_FACTS_CHANGED = 'library-ai-facts-changed';
/** Eyes were read or called (`face_eyes::EYES_CHANGED`). */
export const EYES_CHANGED = 'library-eyes-changed';
/** Culling suggestions were scored or dismissed (`culling::CULLING_CHANGED`). */
export const CULLING_CHANGED = 'library-culling-changed';

/**
 * Keeps `catalogMatches` to what the library's catalog finds for the search
 * box and the chosen metadata values: asked when either changes (after a
 * short pause in typing) and again after every catalog change (writes,
 * imports, relinks: `onCatalogChange`), so the grid follows keyword,
 * rating or label changes and newly imported photographs. Outside a library, or with
 * nothing to search, it is null and the grid filters by itself.
 */
export function useCatalogSearch() {
  const directory = useLibraryStore((s) => s.sessionDirectory);
  // Content mode's text sorts the view (`useContentSearch`), not a filter.
  const text = useLibraryStore(searchTextFilter);
  const selection = useLibraryStore((s) => s.filterCriteria.metadata);
  const eyes = useLibraryStore((s) => s.filterCriteria.eyes);
  const suggestion = useLibraryStore((s) => s.filterCriteria.suggestion);
  // A new list (a folder refreshed after a rename, move or background
  // tagging) is asked about again: its paths or keywords may have changed.
  const imageList = useLibraryStore((s) => s.imageList);

  // Facts the background pass recorded (a library opened after an update,
  // photographs added by an edit), edits that changed a recipe's AI facts
  // and eyes read or called are catalog changes too: searches, lists and smart albums follow
  // them.
  useEffect(() => {
    if (!directory) return;
    const stops: (() => void)[] = [];
    let gone = false;
    for (const event of [FACTS_RECORDED, AI_FACTS_CHANGED, EYES_CHANGED, CULLING_CHANGED])
      listen(event, () => {
        noteFilterCount(`tauri:${event}`);
        catalogChanged();
      })
        .then((unlisten) => (gone ? unlisten() : stops.push(unlisten)))
        .catch(() => {});
    return () => {
      gone = true;
      for (const stop of stops) stop();
    };
  }, [directory]);

  // Which photographs of the shown folder or album the catalog holds: the
  // same until the listing or the catalog changes, so a click on a value
  // does not ask for (and send) them again (50,000 paths in a large
  // library, task METW1).
  const known = useRef<{ key: string; list: unknown; answer: Promise<Set<string>> } | null>(null);
  useEffect(() => onCatalogChange(() => (known.current = null)), []);
  // Typing pauses before the catalog is asked; a click asks at once.
  const typed = useRef({ directory, text });

  useEffect(() => {
    const rule = directory ? searchRule(text, selection, eyes, suggestion) : null;
    const { setLibrary } = useLibraryStore.getState();
    const typing = typed.current.directory === directory && typed.current.text !== text;
    noteFilterCount('search_effect_runs');
    typed.current = { directory, text };
    if (!directory || !rule) {
      setLibrary({ catalogMatches: null, catalogKnown: null });
      return;
    }
    // Which shown photographs the catalog knows (a listing also shows files
    // it does not hold, e.g. a session's Output; those are matched here).
    const { currentFolderPath, activeAlbumId, subfolderDefaultRoot } = useLibraryStore.getState();
    const viewMode = currentFolderPath
      ? folderViewMode(currentFolderPath, useSettingsStore.getState().appSettings, subfolderDefaultRoot)
      : undefined;
    const scope = scopeRule(currentFolderPath, activeAlbumId, viewMode);
    // A folder the grid lists (not an album view): answers come in its form.
    const listed = activeAlbumId ? null : currentFolderPath;
    const search = (asked: Rule) => searchLibrary(directory, asked, listed);
    const knownKey = JSON.stringify([directory, scope, listed]);
    // Photographs the catalog holds at all (a copy's photograph with it),
    // asked once per listing and catalog state.
    const held = () => {
      const kept = known.current;
      if (kept && kept.key === knownKey && kept.list === imageList) return kept.answer;
      const answer = search(scope ?? { combine: 'all', rules: [] }).then((list) => {
        noteFilterStep('search_known', { search_known: list.length });
        return new Set(list.flatMap((path) => [path, photographPath(path)]));
      });
      const mine = { key: knownKey, list: imageList, answer };
      known.current = mine;
      // A failed question is asked again next time.
      answer.catch(() => {
        if (known.current === mine) known.current = null;
      });
      return answer;
    };
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    // Only the newest request publishes: an older one answering late (a
    // search asked before a write) must not replace a newer answer.
    let generation = 0;
    const ask = (delay: number) => {
      clearTimeout(timer);
      timer = setTimeout(() => {
        noteFilterCount('searches');
        const mine = ++generation;
        const current = () =>
          !cancelled && mine === generation && useLibraryStore.getState().sessionDirectory === directory;
        // Photographs and the virtual copies the rule matches (a copy as
        // `<photograph>?vc=<copy>`, found by its own metadata).
        const asked = performance.now();
        noteFilterStep('search_asked');
        const matched = search(rule).then((list) => {
          noteFilterStep('search_matches', { search_matches: list.length });
          return new Set(list);
        });
        Promise.all([matched, held()])
          .then(([matches, known]) => {
            if (!current()) return;
            noteFilterStep('search_published', { search_ipc_ms: Math.round(performance.now() - asked) });
            setLibrary({ catalogMatches: matches, catalogKnown: known });
          })
          .catch((e) => {
            // The old answer is not this filter's: show nothing and say why.
            if (!current()) return;
            setLibrary({ catalogMatches: new Set(), catalogKnown: null });
            notify.error(i18n.t('studio.library.searchFailed', { error: String(e) }));
          });
      }, delay);
    };
    ask(typing ? SEARCH_DELAY_MS : 0);
    // After a catalog change (its kept answer dropped by the listener
    // above, registered first).
    const stop = onCatalogChange((event?: Event) => {
      noteFilterCount(`catalog_change:${event?.type ?? ''}`);
      ask(SEARCH_DELAY_MS);
    });
    return () => {
      cancelled = true;
      clearTimeout(timer);
      stop();
    };
  }, [directory, text, selection, eyes, suggestion, imageList]);
}
