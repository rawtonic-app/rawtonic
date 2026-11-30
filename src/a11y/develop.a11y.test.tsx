import '../i18n';
import { afterEach, beforeEach, it, vi, expect } from 'vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import StudioDevelop from '../components/studio/StudioDevelop';
import { useEditorStore } from '../store/useEditorStore';
import { useUIStore } from '../store/useUIStore';
import { INITIAL_ADJUSTMENTS } from '../utils/adjustments';
import { Panel, type SelectedImage } from '../components/ui/AppProperties';
import { ContextMenuProvider } from '../context/ContextMenuContext';
import { expectNoNewViolations, KNOWN, type Allowed } from '../utils/axeAudit.testSupport';

// Every test here mounts a big part of the app (jsdom + React): 1-6 s at host load 100 on a fast
// laptop, several times that on a slow loaded host, where the default 5 s limit failed ship runs
// without a defect (UISH2). The limit of this file only; most tests need far less, a hang still fails.
vi.setConfig({ testTimeout: 30_000 });

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn((name: string) => Promise.resolve(name === 'load_metadata' ? {} : undefined))
}));

beforeEach(() => {
  vi.stubGlobal('PointerEvent', MouseEvent);
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      disconnect() {}
    }
  );
  useEditorStore.setState({
    ...useEditorStore.getInitialState(),
    adjustments: structuredClone(INITIAL_ADJUSTMENTS),
    selectedImage: { path: '/qa/photo.dng', width: 6000, height: 4000, isRaw: true, isReady: true } as SelectedImage
  });
  useUIStore.setState({ activePanel: Panel.Adjustments });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const ALLOWED: Allowed[] = [KNOWN.toolHeader];

// One test per tool tab: a full axe scan of the expanded Develop DOM takes seconds, so
// all tabs in one test ran past the 5 s limit on a loaded host. A tab added later fails the count check.
const TAB_COUNT = 6;
const tabsOf = () => within(screen.getByRole('navigation')).getAllByRole('button');

it('Develop: the tool tabs are the ones audited below', () => {
  render(<StudioDevelop />, { wrapper: ContextMenuProvider });
  expect(tabsOf()).toHaveLength(TAB_COUNT);
});

// Each test renders Develop and runs one full axe scan of the expanded DOM. Whole-test durations were
// 0.7–2 s at host load 5–30 (vitest JSON, FTT1 2026-11-29); 15 s is headroom, not a prediction.
it.each(Array.from({ length: TAB_COUNT }, (_, index) => index))(
  'Develop: tool tab %i, with its groups open, has no new accessibility violations',
  { timeout: 15_000 },
  async (index) => {
    render(<StudioDevelop />, { wrapper: ContextMenuProvider });
    const tab = tabsOf()[index];
    const name = tab.getAttribute('aria-label') ?? tab.textContent ?? '';
    act(() => fireEvent.click(tab));
    document.querySelectorAll('details').forEach((group) => {
      group.open = true;
    });
    await expectNoNewViolations(`develop ${name}`, ALLOWED);
  }
);
