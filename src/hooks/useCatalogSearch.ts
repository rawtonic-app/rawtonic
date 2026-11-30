import { useEffect, useRef } from 'react';
import { listen } from '@tauri-apps/api/event';
import i18n from 'i18next';
import { notify } from '../activity/notify';
import { searchTextFilter, useLibraryStore } from '../store/useLibraryStore';
import { catalogChanged, onCatalogChange } from '../utils/catalogWrites';
import { useSettingsStore } from '../store/useSettingsStore';
import { folderViewMode } from '../utils/subfolderView';
import { noteFilterCount, noteFilterStep } from '../utils/filterClickTrace';
import { useMetadataBrowserStore } from '../store/useMetadataBrowserStore';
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
/** How long filter clicks and typing pause before the facts a background
 * pass recorded make searches and value lists ask again: such a re-ask
 * inside a click doubled its work (XMPQ1). The click's own search and
 * counts read the catalog as it is; only counts kept from earlier clicks
 * wait that long for the new facts. */
export const BACKGROUND_REASK_PAUSE_MS = 2000;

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
  // A folder being opened: its list is emptied until it has loaded. Asked
  // now, the search and the folder's catalog paths would be asked again for
  // the loaded list (METW1, XMPQ1); a photo decoding (also `isViewLoading`)
  // leaves the list as it is.
  const listPending = useLibraryStore((s) => s.isViewLoading && s.imageList.length === 0);

  // Facts the background pass recorded (a library opened after an update,
  // photographs added by an edit), edits that changed a recipe's AI facts
  // and eyes read or called are catalog changes too: searches, lists and smart albums follow
  // them.
  // When the user last changed a filter or the search box (a metadata
  // value, a rating, a flag, a choice cleared, typing, Text or Content
  // mode, which takes the text filter away or back): the background
  // pass's facts wait for a pause after it. Followed through the store,
  // so a change renders nothing more here.
  const lastAsked = useRef(-Infinity);
  useEffect(
    () =>
      useLibraryStore.subscribe((state, before) => {
        if (
          state.filterCriteria !== before.filterCriteria ||
          state.searchCriteria !== before.searchCriteria ||
          searchTextFilter(state) !== searchTextFilter(before)
        )
          lastAsked.current = Date.now();
      }),
    []
  );
  useEffect(() => {
    if (!directory) return;
    const stops: (() => void)[] = [];
    let gone = false;
    let waiting: ReturnType<typeof setTimeout> | undefined;
    const afterPause = () => {
      if (waiting !== undefined) return;
      const check = () => {
        const left = lastAsked.current + BACKGROUND_REASK_PAUSE_MS - Date.now();
        if (left > 0) {
          waiting = setTimeout(check, left);
          return;
        }
        waiting = undefined;
        catalogChanged();
      };
      check();
    };
    for (const event of [FACTS_RECORDED, AI_FACTS_CHANGED, EYES_CHANGED, CULLING_CHANGED])
      listen(event, () => {
        noteFilterCount(`tauri:${event}`);
        if (event === FACTS_RECORDED) afterPause();
        else catalogChanged();
      })
        .then((unlisten) => (gone ? unlisten() : stops.push(unlisten)))
        .catch(() => {});
    return () => {
      gone = true;
      clearTimeout(waiting);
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
  // Asked already when the metadata browser shows, so its first click
  // waits only for its own search.
  const browserOpen = useMetadataBrowserStore((s) => s.open);
  const folder = useLibraryStore((s) => s.currentFolderPath);
  const album = useLibraryStore((s) => s.activeAlbumId);
  // Once the shown folder's list has loaded (asked while it loads, it would
  // be asked again for the loaded list).
  const loading = useLibraryStore((s) => s.isViewLoading);
  useEffect(() => {
    if (directory && browserOpen && !loading) heldIn(directory, imageList, known).catch(() => undefined);
  }, [directory, browserOpen, loading, imageList, folder, album]);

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
    if (listPending) return;
    const { listed } = listing();
    const search = (asked: Rule) => searchLibrary(directory, asked, listed);
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    // Only the newest request publishes: an older one answering late (a
    // search asked before a write) must not replace a newer answer.
    let generation = 0;
    // `quiet`: typed ahead or refreshed by a catalog change, not asked for by a click of the user.
    const ask = (delay: number, quiet: boolean) => {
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
        Promise.all([matched, heldIn(directory, imageList, known)])
          .then(([matches, known]) => {
            if (!current()) return;
            noteFilterStep('search_published', { search_ipc_ms: Math.round(performance.now() - asked) });
            setLibrary({ catalogMatches: matches, catalogKnown: known });
          })
          .catch((e) => {
            // The old answer is not this filter's: show nothing and say why.
            if (!current()) return;
            setLibrary({ catalogMatches: new Set(), catalogKnown: null });
            // Typed ahead or refreshed on its own: the activity centre tells it, not a toast per
            // keystroke; a click on a filter value gets its failure on screen.
            notify.error(i18n.t('studio.library.searchFailed', { error: String(e) }), { background: quiet });
          });
      }, delay);
    };
    ask(typing ? SEARCH_DELAY_MS : 0, typing);
    // After a catalog change (its kept answer dropped by the listener
    // above, registered first).
    const stop = onCatalogChange((event?: Event) => {
      noteFilterCount(`catalog_change:${event?.type ?? ''}`);
      ask(SEARCH_DELAY_MS, true);
    });
    return () => {
      cancelled = true;
      clearTimeout(timer);
      stop();
    };
  }, [directory, text, selection, eyes, suggestion, imageList, listPending]);
}

/** The shown folder's or album's rule (photographs a listing shows that
 * the catalog does not hold, e.g. a session's Output, are matched by the
 * grid) and the folder the grid lists (answers come in its form; none for
 * an album). */
function listing() {
  const { currentFolderPath, activeAlbumId, subfolderDefaultRoot } = useLibraryStore.getState();
  const viewMode = currentFolderPath
    ? folderViewMode(currentFolderPath, useSettingsStore.getState().appSettings, subfolderDefaultRoot)
    : undefined;
  return {
    scope: scopeRule(currentFolderPath, activeAlbumId, viewMode),
    listed: activeAlbumId ? null : currentFolderPath
  };
}

type KnownCache = { current: { key: string; list: unknown; answer: Promise<Set<string>> } | null };

/** The photographs of the shown folder or album the catalog holds (a
 * copy's photograph with it): asked once per listing, list and catalog
 * state, kept in `cache`; a failed question is asked again next time. */
function heldIn(directory: string, imageList: unknown, cache: KnownCache): Promise<Set<string>> {
  const { scope, listed } = listing();
  const key = JSON.stringify([directory, scope, listed]);
  const kept = cache.current;
  if (kept && kept.key === key && kept.list === imageList) return kept.answer;
  const answer = searchLibrary(directory, scope ?? { combine: 'all', rules: [] }, listed).then((list) => {
    noteFilterStep('search_known', { search_known: list.length });
    return new Set(list.flatMap((path) => [path, photographPath(path)]));
  });
  const mine = { key, list: imageList, answer };
  cache.current = mine;
  answer.catch(() => {
    if (cache.current === mine) cache.current = null;
  });
  return answer;
}
