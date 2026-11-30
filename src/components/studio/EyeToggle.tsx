import type { ButtonHTMLAttributes } from 'react';
import { Eye, EyeOff } from 'lucide-react';

/**
 * The one visibility switch of the workspace (tool sections, layers, mask
 * components, healing spots, lights). On is the normal state and stays quiet
 * (no fill, muted icon, brighter on hover or focus); off is the exception and
 * is marked: the struck-through eye in the warning tint (`.studio-eye.is-off`).
 * Callers keep their own labels, `aria-pressed` and click handling.
 */
export function EyeToggle({
  on,
  size = 12,
  className,
  children,
  ...button
}: { on: boolean; size?: number } & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button
      type="button"
      {...button}
      className={['studio-eye', on ? '' : 'is-off', className].filter(Boolean).join(' ')}
    >
      {on ? <Eye size={size} aria-hidden="true" /> : <EyeOff size={size} aria-hidden="true" />}
      {children}
    </button>
  );
}
