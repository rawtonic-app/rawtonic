// @ts-expect-error node:fs is untyped in the frontend tsconfig
import { readFileSync } from 'node:fs';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { EyeToggle } from './EyeToggle';

describe('EyeToggle', () => {
  it('is quiet when on and marked when off', () => {
    const onClick = vi.fn();
    const { rerender } = render(<EyeToggle on aria-label="Sky" onClick={onClick} />);
    const button = screen.getByRole('button', { name: 'Sky' });
    expect(button.className).toBe('studio-eye');
    expect(button.querySelector('.lucide-eye')).not.toBeNull();
    fireEvent.click(button);
    expect(onClick).toHaveBeenCalledOnce();
    rerender(<EyeToggle on={false} aria-label="Sky" className="studio-row-icon" />);
    expect(button.className).toBe('studio-eye is-off studio-row-icon');
    expect(button.querySelector('.lucide-eye-off')).not.toBeNull();
    expect(button.getAttribute('type')).toBe('button');
  });

  it('keeps the accent off the normal state (UIACC1)', () => {
    const css = readFileSync('src/components/studio/studio.css', 'utf8') as string;
    const block = (selector: string) => css.slice(css.indexOf(`${selector} {`)).split('}')[0];
    // The active tool tab is its underline, not a filled tile.
    expect(block(".studio-tool-tabs button[aria-pressed='true']")).toContain('background: transparent');
    // An eye that is on has no fill and no accent; off is the warning tint.
    const on = block(':is(.studio-workspace, .studio-controls) button.studio-eye.studio-eye');
    expect(on).toContain('background: transparent');
    expect(on).not.toContain('accent');
    expect(block(':is(.studio-workspace, .studio-controls) button.studio-eye.studio-eye.is-off')).toContain(
      'var(--studio-shade-warning)'
    );
    // Hover and focus brighten only an eye that is on: an eye just switched off shows amber at once.
    expect(css).toContain('button.studio-eye.studio-eye:not(:disabled, .is-off):is(:hover, :focus-visible)');
    // The Relight solo outline is a pressed cue; a light's eye that is on carries none.
    expect(css).toContain(".studio-relight-actions button[aria-pressed='true']:where(:not(.studio-eye))");
  });
});
