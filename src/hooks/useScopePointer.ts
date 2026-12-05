import { useEffect, type RefObject } from 'react';
import { useEditorStore } from '../store/useEditorStore';
import { pointerToNormalized } from '../utils/pointerSample';
import { POINTER_RADIUS, createScopeSampler, useScopePointerStore, type ScopeFetch } from '../utils/scopeSamples';

/** The vectorscope's ring and the histogram's dot follow the pointer over
 * the photograph while `enabled`: each move samples the 3 × 3 pixels under
 * it in the frame the scopes counted (one request in flight). A press hides
 * them until the next move after its release (a drag on the photograph is a
 * stroke, a crop or a pan); new scopes under a resting pointer are sampled
 * again. Leaving the photograph hides them. */
export function useScopePointer(
  rootRef: RefObject<HTMLElement | null>,
  imageRef: RefObject<Element | null>,
  path: string,
  enabled: boolean,
  fetch?: ScopeFetch
) {
  useEffect(() => {
    const root = rootRef.current;
    const set = useScopePointerStore.getState().set;
    if (!enabled || !root) {
      set(null);
      return;
    }
    let last: { clientX: number; clientY: number } | null = null;
    let held = false;
    const sampler = createScopeSampler((samples, _request, generation) => {
      if (!last || held) return;
      const sample = samples?.[0];
      set(sample && generation !== null ? { sample, generation } : null);
    }, fetch);
    const stop = () => {
      last = null;
      sampler.cancel();
      set(null);
    };
    const ask = () => {
      const image = imageRef.current;
      if (!last || held || !image) return;
      const point = pointerToNormalized(last.clientX, last.clientY, image.getBoundingClientRect());
      if (!point) {
        stop();
        return;
      }
      sampler.request({ path, points: [[point.x, point.y]], radius: POINTER_RADIUS });
    };
    const onMove = (event: PointerEvent) => {
      if (event.buttons !== 0) return;
      held = false;
      last = { clientX: event.clientX, clientY: event.clientY };
      ask();
    };
    const onDown = () => {
      held = true;
      stop();
    };
    const onUp = () => {
      held = false;
    };
    root.addEventListener('pointermove', onMove, { passive: true });
    root.addEventListener('pointerleave', stop);
    root.addEventListener('pointerdown', onDown, true);
    window.addEventListener('pointerup', onUp, true);
    window.addEventListener('pointercancel', onUp, true);
    // New scopes (an edit, the before view) change what lies under a
    // resting pointer.
    const unsubscribe = useEditorStore.subscribe((state, previous) => {
      if (
        state.scopesGeneration !== previous.scopesGeneration ||
        state.histogram !== previous.histogram ||
        state.waveform !== previous.waveform
      )
        ask();
    });
    return () => {
      unsubscribe();
      sampler.cancel();
      set(null);
      root.removeEventListener('pointermove', onMove);
      root.removeEventListener('pointerleave', stop);
      root.removeEventListener('pointerdown', onDown, true);
      window.removeEventListener('pointerup', onUp, true);
      window.removeEventListener('pointercancel', onUp, true);
    };
  }, [enabled, path, rootRef, imageRef, fetch]);
}
