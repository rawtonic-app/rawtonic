import { useEffect, useState } from 'react';

const current = () => (typeof window !== 'undefined' ? window.devicePixelRatio || 1 : 1);

/**
 * Calls `onChange` with the new device pixel ratio whenever it changes (the
 * window moved to a display of another scale, or was shown on one after it
 * was made hidden at scale 1). The layout in CSS pixels stays the same, so no
 * resize event need come with it. Returns the function that stops listening.
 */
export function watchDevicePixelRatio(onChange: (ratio: number) => void): () => void {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return () => {};
  let media: MediaQueryList | null = null;
  const onScale = () => {
    watch();
    onChange(current());
  };
  const watch = () => {
    media?.removeEventListener('change', onScale);
    media = window.matchMedia(`(resolution: ${current()}dppx)`);
    media.addEventListener('change', onScale);
  };
  watch();
  return () => media?.removeEventListener('change', onScale);
}

/** The window's device pixel ratio, kept current (`watchDevicePixelRatio`). */
export function useDevicePixelRatio(): number {
  const [ratio, setRatio] = useState(current);
  useEffect(() => {
    setRatio(current());
    return watchDevicePixelRatio(setRatio);
  }, []);
  return ratio;
}
