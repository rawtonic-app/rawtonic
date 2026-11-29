// Shared setup of the Develop test files (StudioDevelop*.test.tsx), split so that vitest
// runs them in parallel. Each file keeps its own `invoke` mock: `vi.mock` is hoisted per file.
import { afterEach, beforeEach, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import StudioDevelop from './StudioDevelop';
import { useEditorStore } from '../../store/useEditorStore';
import { useUIStore } from '../../store/useUIStore';
import { debouncedSetHistory } from '../../hooks/useEditorActions';
import { INITIAL_ADJUSTMENTS } from '../../utils/adjustments';
import { Panel, type SelectedImage } from '../ui/AppProperties';

/** Registers the hooks every Develop test file needs; call it once at the top of the file. */
export function setupDevelopTest() {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal('requestAnimationFrame', (fn: FrameRequestCallback) => setTimeout(() => fn(0), 16));
    vi.stubGlobal('cancelAnimationFrame', clearTimeout);
    vi.stubGlobal('PointerEvent', MouseEvent);
    useEditorStore.setState({
      ...useEditorStore.getInitialState(),
      adjustments: structuredClone(INITIAL_ADJUSTMENTS),
      selectedImage: {
        path: '/qa/photo.dng',
        width: 6000,
        height: 4000,
        isRaw: true,
        isReady: true
      } as SelectedImage
    });
    useUIStore.setState({ activePanel: Panel.Adjustments });
  });
  afterEach(() => {
    cleanup();
    debouncedSetHistory.cancel();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });
}

export const mount = () => render(<StudioDevelop />);
/** The Layers tab, where the New layer grid shows while there are none. */
export const openLayersTab = () =>
  fireEvent.click(
    within(screen.getByRole('navigation')).getByRole('button', {
      name: 'Layers & masks'
    })
  );
export const openGroups = () =>
  document.querySelectorAll('details').forEach((group) => {
    group.open = true;
  });
export const edit = (label: string, value: number) => {
  const input = screen.getByRole('textbox', { name: `${label} value` });
  fireEvent.focus(input);
  fireEvent.change(input, { target: { value: String(value) } });
  fireEvent.blur(input);
};
