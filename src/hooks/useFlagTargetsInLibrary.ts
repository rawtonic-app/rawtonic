import { useEffect, useRef } from 'react';
import { create } from 'zustand';
import { invoke } from '@tauri-apps/api/core';
import { Invokes } from '../components/ui/AppProperties';
import { notifyAppCommandsChanged } from '../utils/appCommands';
import { onCatalogChange } from '../utils/catalogWrites';

/**
 * Whether the open library holds the photographs the flag controls act on
 * (`session_has_assets`). The library keeps picks and rejects, so the bar's
 * buttons (StudioWorkspace), the P/U/X keys, the Pick/Reject/Clear items of
 * the Flag menu and the flag write itself (SessionWorkspace) need the same
 * answer to the same question — a second question would let them disagree
 * (B6USEW12, FLAGOUT2).
 *
 * The bar asks it through `useFlagTargetsInLibrary`; the keys and the menu
 * items are synchronous `enabled` callbacks and read the answer through
 * `flagTargetsInLibrary`; a flag write waits for it through
 * `flagTargetsInLibraryNow`.
 */
interface FlagAvailabilityState {
  /** The targets the answer belongs to (`questionOf`). */
  question: string;
  /** Whether the library holds every target of that question. */
  held: boolean;
}

const useFlagAvailability = create<FlagAvailabilityState>(() => ({ question: '', held: true }));

/** Names the target set an answer belongs to: an answer for other targets,
 * or none yet, is never used as theirs. */
const questionOf = (directory: string | null | undefined, paths: string[]): string =>
  directory ? [directory, ...paths].join('\n') : '';

/** Records an answer for the keys and the menu items to read. */
function remember(question: string, held: boolean): void {
  const current = useFlagAvailability.getState();
  if (current.question === question && current.held === held) return;
  useFlagAvailability.setState({ question, held });
  // The menu bar re-reads what it shows after it changed.
  notifyAppCommandsChanged();
}

/** The lookups on their way, one per question: the bar's question and a key
 * pressed while it is still open share it instead of asking twice. */
const lookups = new Map<string, Promise<boolean>>();

/** Asks the library (or joins the question already on its way) and records
 * the answer. */
function askLibrary(directory: string, paths: string[], question: string): Promise<boolean> {
  const started = lookups.get(question);
  if (started) return started;
  const lookup = invoke<boolean>(Invokes.SessionHasAssets, { directory, paths })
    .then((inLibrary) => {
      const held = inLibrary !== false;
      remember(question, held);
      return held;
    })
    .catch((error) => {
      // An answer that never comes must not put photographs the library does
      // hold out of reach.
      console.error(error);
      remember(question, true);
      return true;
    });
  lookups.set(question, lookup);
  void lookup.then(() => {
    if (lookups.get(question) === lookup) lookups.delete(question);
  });
  return lookup;
}

/** The answer for exactly these targets, and `true` while none has arrived
 * for them (the bar's buttons start enabled as well). */
export function flagTargetsInLibrary(directory: string | null | undefined, paths: string[]): boolean {
  const { question, held } = useFlagAvailability.getState();
  return question === questionOf(directory, paths) ? held : true;
}

/** The answer for exactly these targets, waiting for a question still on its
 * way and asking one that was never asked. The flag write waits here, so a
 * key pressed while the answer is still open cannot submit a batch the
 * library refuses. Without an open library there is nothing to ask and the
 * answer is `true`: everything stays as it is without one. */
export async function flagTargetsInLibraryNow(directory: string | null | undefined, paths: string[]): Promise<boolean> {
  if (!directory || !paths.length) return true;
  const question = questionOf(directory, paths);
  const { question: answered, held } = useFlagAvailability.getState();
  return answered === question ? held : askLibrary(directory, paths, question);
}

/** For tests: forget every answer and question (the store lives for the
 * module, as the session bar's does). */
export function forgetFlagAvailability(): void {
  lookups.clear();
  useFlagAvailability.setState({ question: '', held: true });
}

/** Asks the open library whether it holds `paths` and keeps the answer fresh:
 * a commit in the library — an import registers the open photograph at its
 * own path — asks again. */
export function useFlagTargetsInLibrary(directory: string | null | undefined, paths: string[]): boolean {
  const question = questionOf(directory, paths);
  const pathsRef = useRef(paths);
  pathsRef.current = paths;
  useEffect(() => {
    if (!question || !directory) {
      remember('', true);
      return;
    }
    const ask = () => {
      // A catalog change in the same render as a new target set: the effect
      // below asks for the new question, so only answer this one.
      if (questionOf(directory, pathsRef.current) !== question) return;
      void askLibrary(directory, pathsRef.current, question);
    };
    ask();
    return onCatalogChange(ask);
  }, [question, directory]);
  return useFlagAvailability((state) => (state.question === question ? state.held : true));
}
