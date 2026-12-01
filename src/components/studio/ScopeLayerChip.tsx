import { Pin } from 'lucide-react';
import type { KeyboardEvent as ReactKeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { useEditorStore } from '../../store/useEditorStore';
import { useScopeLayer, useScopeLayerStore } from '../../utils/scopeLayer';

/** Above the histogram while a layer is selected or pinned: the layer the
 * histogram and the scopes are limited to (weighted by its mask), its name
 * pins or unpins it, and "Whole photo" turns the limit off. */
export default function ScopeLayerChip() {
  const { t } = useTranslation();
  const path = useEditorStore((s) => s.selectedImage?.path);
  // The layer the native side counted the shown scopes with, and the one it
  // was asked to count for them.
  const shownLayer = useEditorStore((s) => s.scopesLayer);
  const askedLayer = useEditorStore((s) => s.scopesAskedLayer);
  const { candidate, pinned, wholePhoto, counted } = useScopeLayer();
  if (!path || !candidate) return null;
  const keepKeys = (event: ReactKeyboardEvent) => {
    // Space would otherwise reach the global zoom shortcut.
    if (event.key === ' ' || event.key === 'Enter') event.stopPropagation();
  };
  const want = counted?.id ?? null;
  // Asked, but the layer had no mask to count (hidden, or nothing drawn
  // yet): the scopes show the whole photo, and the chip says so.
  const noMask = want !== null && askedLayer === want && shownLayer === null;
  // Waiting: the scopes still show another layer or the whole photo.
  const waiting = !noMask && want !== shownLayer;
  return (
    <div
      className="studio-scope-layer"
      data-limited={want && !noMask ? 'true' : 'false'}
      data-waiting={waiting || undefined}
      data-no-mask={noMask || undefined}
    >
      <button
        type="button"
        className="studio-clipping-toggle studio-scope-layer-name"
        aria-pressed={pinned}
        title={pinned ? t('studio.scopeLayer.unpinTitle') : t('studio.scopeLayer.pinTitle')}
        onClick={() => {
          const store = useScopeLayerStore.getState();
          if (pinned) store.unpin();
          else store.pin(path, candidate.id);
        }}
        onKeyDown={keepKeys}
      >
        <Pin size={11} aria-hidden="true" />
        <span>{t('studio.scopeLayer.name', { name: candidate.name })}</span>
      </button>
      {noMask && (
        <span className="studio-scope-layer-note" title={t('studio.scopeLayer.noMaskTitle')}>
          {t('studio.scopeLayer.noMask')}
        </span>
      )}
      <button
        type="button"
        className="studio-clipping-toggle"
        aria-pressed={wholePhoto}
        title={t('studio.scopeLayer.wholeTitle')}
        onClick={() => useScopeLayerStore.getState().setWholePhoto(!wholePhoto)}
        onKeyDown={keepKeys}
      >
        {t('studio.scopeLayer.whole')}
      </button>
    </div>
  );
}
