import { createPortal } from 'react-dom';
import { useEffect, useRef, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { useModalFocus } from '../../hooks/useModalFocus';

/**
 * Preferences over the workspace: a modal dialog that holds the keyboard
 * focus, makes the workspace behind it inert and gives the focus back to its
 * opener when it closes. Escape is handled by the shortcut handler.
 */
export default function PreferencesDialog({ children }: { children: ReactNode }) {
  const { t } = useTranslation();
  const ref = useRef<HTMLDivElement>(null);
  useModalFocus(ref, true);
  // The shell around the dialog is clipped (overflow hidden) and never scrolls
  // by hand, yet a focus or scrollIntoView call can still move it, which shifts
  // the whole window up (SETSCR1). Anything scrolled that holds the dialog but
  // is not the dialog's own content goes straight back to its origin.
  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    const keepShellStill = (event: Event) => {
      const target = event.target;
      const box = target instanceof Document ? target.scrollingElement : target;
      if (!(box instanceof HTMLElement) || dialog.contains(box) || !box.contains(dialog)) return;
      if (box.scrollTop !== 0) box.scrollTop = 0;
      if (box.scrollLeft !== 0) box.scrollLeft = 0;
    };
    document.addEventListener('scroll', keepShellStill, { capture: true });
    return () => document.removeEventListener('scroll', keepShellStill, { capture: true });
  }, []);
  return createPortal(
    <div
      ref={ref}
      className="studio-settings"
      role="dialog"
      aria-modal="true"
      aria-label={t('studio.workspace.preferences')}
      tabIndex={-1}
    >
      {children}
    </div>,
    document.querySelector('.studio-app') ?? document.body
  );
}
