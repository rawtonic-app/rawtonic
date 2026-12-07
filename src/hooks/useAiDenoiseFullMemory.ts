import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
import { Invokes } from '../components/ui/AppProperties';

/** What AI Denoise at Full quality needs for a photo beside the memory free
 * now (`ai_denoise_full_memory`), in decimal MB; only when it is more. */
export interface FullDenoiseMemory {
  needMb: number;
  availableMb: number;
}

/** Whether Full would squeeze this computer's memory on `photo`: asked when
 * Full is the quality shown (`asked`), again for each photo and each time
 * Full is chosen; null when it fits, is not asked or is not known. */
export function useAiDenoiseFullMemory(photo: string | undefined, asked: boolean): FullDenoiseMemory | null {
  const [memory, setMemory] = useState<FullDenoiseMemory | null>(null);
  useEffect(() => {
    setMemory(null);
    if (!asked || !photo) return;
    let current = true;
    invoke<FullDenoiseMemory | null>(Invokes.AiDenoiseFullMemory, { path: photo })
      .then((value) => {
        if (current) setMemory(value ?? null);
      })
      .catch((error) => console.error('AI Denoise Full memory:', error));
    return () => {
      current = false;
    };
  }, [photo, asked]);
  return memory;
}
