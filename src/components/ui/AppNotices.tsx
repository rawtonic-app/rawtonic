// SPDX-License-Identifier: AGPL-3.0-or-later
import { type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { topLayerHost } from './topLayerHost';
import { cssTransition, ToastContainer } from 'react-toastify';
import { X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { CONFIRMATION_MS } from '../../activity/notify';

/** A short fade, as the studio has no decorative motion (DESIGN.md); with
 * reduced motion the CSS makes it instant. */
const Fade = cssTransition({ enter: 'app-notice-enter', exit: 'app-notice-exit', collapseDuration: 120 });

function CloseButton({ closeToast }: { closeToast(): void }) {
  const { t } = useTranslation();
  return (
    <button type="button" className="app-notice-close" aria-label={t('notifications.close')} onClick={closeToast}>
      <X size={14} aria-hidden />
    </button>
  );
}

/** The one place for transient messages: short confirmations of the
 * user's own action (`notify.success`/`info`), the failure of it
 * (`notify.error`, also kept in the activity centre, which alone holds
 * warnings and failures of background work) and, closest to the corner, persistent notices such
 * as the update notice, in one bottom-right column so they stack instead of
 * covering each other. */
export default function AppNotices({ children }: { children?: ReactNode }) {
  const { t } = useTranslation();
  // In the shared top-layer host, so that a modal dialog (Export) never
  // covers a notice raised while it is open.
  return createPortal(
    <div className="app-notices">
      <ToastContainer
        position="bottom-right"
        autoClose={CONFIRMATION_MS}
        hideProgressBar
        newestOnTop={false}
        // Toasts may hold an action (undo's "Skip"); only the close button closes.
        closeOnClick={false}
        pauseOnFocusLoss
        pauseOnHover
        draggable={false}
        role="status"
        theme="dark"
        transition={Fade}
        closeButton={CloseButton}
        aria-label={t('notifications.region')}
        toastClassName={(context) =>
          `${context?.defaultClassName ?? ''} app-notice app-notice--${context?.type ?? 'default'}`
        }
      />
      {children}
    </div>,
    topLayerHost()
  );
}
