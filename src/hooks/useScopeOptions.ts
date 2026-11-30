import { useEffect } from 'react';
import { useSettingsStore } from '../store/useSettingsStore';
import { useScopeLayer } from '../utils/scopeLayer';
import { sendScopeView } from '../utils/scopeSamples';

/** Tells the native side the scopes' options (scope_view.rs): the
 * vectorscope's zoom (the setting) and the layer whose mask the histogram
 * and the scopes count (`useScopeLayer`); it counts the last frame again on
 * a change. Mounted with the histogram, which every Develop view shows. */
export function useScopeOptionsSync() {
  const zoom = useSettingsStore((s) => (s.appSettings?.vectorscopeZoom === 2 ? 2 : 1));
  const maskLayer = useScopeLayer().counted?.id ?? null;
  useEffect(() => {
    sendScopeView({ vectorscopeZoom: zoom, maskLayer });
  }, [zoom, maskLayer]);
}
