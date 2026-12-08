import { invoke } from '@tauri-apps/api/core';
import { useEffect, useState } from 'react';
import { Invokes } from '../components/ui/AppProperties';

/** A GPU check's verdict can arrive while the controls are open: asked again
 * this often. */
export const FULL_DENOISE_ON_CPU_REFRESH_MS = 10_000;

/** Whether AI Denoise at Full quality runs on the processor here
 * (`ai_denoise_full_on_cpu`: no GPU, GPU AI off, or the GPU's check
 * rejected it), asked while the quality choice is shown (`asked`) and again
 * for each `photo` and every `FULL_DENOISE_ON_CPU_REFRESH_MS`; false until
 * known. */
export function useAiDenoiseFullOnCpu(photo: string | undefined, asked: boolean): boolean {
  const [onCpu, setOnCpu] = useState(false);
  useEffect(() => {
    setOnCpu(false);
    if (!asked) return;
    let current = true;
    const ask = () =>
      invoke<boolean>(Invokes.AiDenoiseFullOnCpu)
        .then((value) => {
          if (current) setOnCpu(value === true);
        })
        .catch((error) => console.error('AI Denoise Full on the processor:', error));
    void ask();
    const timer = window.setInterval(() => void ask(), FULL_DENOISE_ON_CPU_REFRESH_MS);
    return () => {
      current = false;
      window.clearInterval(timer);
    };
  }, [photo, asked]);
  return onCpu;
}
