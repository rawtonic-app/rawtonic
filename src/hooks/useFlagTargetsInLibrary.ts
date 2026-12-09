import { useEffect, useRef } from 'react';
import { create } from 'zustand';
import { invoke } from '@tauri-apps/api/core';
import { Invokes } from '../components/ui/AppProperties';
import { notifyAppCommandsChanged } from '../utils/appCommands';
import { onCatalogChange } from '../utils/catalogWrites';

/**
 * Whether the open library holds the photographs the flag controls act on
 * (`session_has_assets`). The library keeps picks and rejects, so the bar's
 * buttons (StudioWorkspace), the P/U/X keys and the Pick/Reject/Clear items
 * of the Flag menu (SessionWorkspace) need the same answer to the same
 * question — a second question would let them disagree (B6USEW12, FLAGOUT2).
 *
 * The bar asks it through `useFlagTargetsInLibrary`; the keys and the menu
 * items are synchronous `enabled` callbacks and read the last answer for
 * their own targets through `flagTargetsInLibrary`.
 */
interface FlagAvailabilityState {
  /** The targets the answer belongs to (`questionOf`). */
  question: string;
  /** Whether the library holds every target of that question. */
  held: boolean;
}

const useFlagAvailability = create<FlagAvailabilityState>(() => ({ question: '', held: true }));

/** Names the target set an answer belongs to: an answer for other targets,
 * or none yet, is never used (see `flagTargetsInLibrary`). */
const questionOf = (directory: string | null | undefined, paths: string[]): string =>
  directory ? [directory, ...paths].join('\n') : '';

/** The answer for exactly these targets, and `true` while none has arrived
 * for them (the bar's buttons start enabled as well). */
export function flagTargetsInLibrary(directory: string | null | undefined, paths: string[]): boolean {
  const { question, held } = useFlagAvailability.getState();
  return question === questionOf(directory, paths) ? held : true;
}

/** Asks the open library whether it holds `paths` and keeps the answer fresh:
 * a commit in the library — an import registers the open photograph at its
 * own path — asks again. Without an open library there is nothing to ask and
 * the answer is `true`: everything stays as it is without one. */
export function useFlagTargetsInLibrary(directory: string | null | undefined, paths: string[]): boolean {
  const question = questionOf(directory, paths);
  // The answer of a catalog change follows the targets of this render; the
  // effect below re-asks when they change.
  const pathsRef = useRef(paths);
  pathsRef.current = paths;
  useEffect(() => {
    const answer = (held: boolean) => {
      const current = useFlagAvailability.getState();
      if (current.question === question && current.held === held) return;
      useFlagAvailability.setState({ question, held });
      // The keys and the menu items read this answer: the menu bar re-reads
      // what it shows after it changed.
      notifyAppCommandsChanged();
    };
    if (!question) {
      answer(true);
      return;
    }
    let active = true;
    const ask = () => {
      if (!pathsRef.current.length) {
        answer(true);
        return;
      }
      void invoke<boolean>(Invokes.SessionHasAssets, { directory, paths: pathsRef.current })
        .then((inLibrary) => {
          if (active) answer(inLibrary !== false);
        })
        .catch(console.error);
    };
    ask();
    const stop = onCatalogChange(ask);
    return () => {
      active = false;
      stop();
    };
  }, [question, directory]);
  return useFlagAvailability((state) => (state.question === question ? state.held : true));
}
