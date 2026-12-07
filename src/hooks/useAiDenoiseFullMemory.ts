import { invoke } from '@tauri-apps/api/core';
import { useCallback, useEffect, useRef, useState } from 'react';
import { Invokes } from '../components/ui/AppProperties';

/** What AI Denoise at Full quality needs for a photo beside the memory free
 * now (`ai_denoise_full_memory`), in decimal MB; only when it is more. */
export interface FullDenoiseMemory {
  needMb: number;
  availableMb: number;
}

/** The free memory changes with other work and apps: asked again this often
 * while the quality choice can be made. */
export const FULL_DENOISE_MEMORY_REFRESH_MS = 10_000;

/** Whether Full would squeeze this computer's memory on `photo` with AI
 * Denoise `version` (the network on macOS): asked while the quality choice
 * is shown (`asked`), whichever quality is chosen, again for each photo and
 * version and every `FULL_DENOISE_MEMORY_REFRESH_MS`; `memory` is null when
 * it fits, is not asked or is not known yet. `refresh` asks at once (the
 * controls opened, Full about to be chosen) and resolves with the answer
 * once it is shown, or null when the photo or version changed meanwhile. */
export function useAiDenoiseFullMemory(
  photo: string | undefined,
  version: number,
  asked: boolean
): { memory: FullDenoiseMemory | null; refresh: () => Promise<FullDenoiseMemory | null> } {
  const [memory, setMemory] = useState<FullDenoiseMemory | null>(null);
  // The question asked now; answers to an earlier one are dropped.
  const question = useRef({ photo, version, asked, generation: 0 });
  const refresh = useCallback(async () => {
    const { photo, version, asked, generation } = question.current;
    if (!asked || !photo) return null;
    try {
      const value =
        (await invoke<FullDenoiseMemory | null>(Invokes.AiDenoiseFullMemory, { path: photo, version })) ?? null;
      if (question.current.generation !== generation) return null;
      setMemory(value);
      return value;
    } catch (error) {
      console.error('AI Denoise Full memory:', error);
      return null;
    }
  }, []);
  useEffect(() => {
    question.current = { photo, version, asked, generation: question.current.generation + 1 };
    setMemory(null);
    if (!asked || !photo) return;
    void refresh();
    const timer = window.setInterval(() => void refresh(), FULL_DENOISE_MEMORY_REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [photo, version, asked, refresh]);
  return { memory, refresh };
}
