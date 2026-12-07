import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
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
 * is shown (`asked`), whichever quality is chosen, so it is known before
 * choosing Full starts the run; again for each photo and version and every
 * `FULL_DENOISE_MEMORY_REFRESH_MS`. Null when it fits, is not asked or is
 * not known. */
export function useAiDenoiseFullMemory(
  photo: string | undefined,
  version: number,
  asked: boolean
): FullDenoiseMemory | null {
  const [memory, setMemory] = useState<FullDenoiseMemory | null>(null);
  useEffect(() => {
    setMemory(null);
    if (!asked || !photo) return;
    let current = true;
    const ask = () =>
      invoke<FullDenoiseMemory | null>(Invokes.AiDenoiseFullMemory, { path: photo, version })
        .then((value) => {
          if (current) setMemory(value ?? null);
        })
        .catch((error) => console.error('AI Denoise Full memory:', error));
    void ask();
    const timer = window.setInterval(ask, FULL_DENOISE_MEMORY_REFRESH_MS);
    return () => {
      current = false;
      window.clearInterval(timer);
    };
  }, [photo, version, asked]);
  return memory;
}
