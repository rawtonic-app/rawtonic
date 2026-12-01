import '../../i18n';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import StudioHistogram from './StudioHistogram';
import { useEditorStore } from '../../store/useEditorStore';
import { useUIStore } from '../../store/useUIStore';
import { useSettingsStore } from '../../store/useSettingsStore';
import { scopeLayerOf, useScopeLayerStore } from '../../utils/scopeLayer';
import { Invokes, Panel, type AppSettings, type SelectedImage } from '../ui/AppProperties';
import type { MaskContainer } from '../../utils/adjustments';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve(null)) }));

const layer = (id: string, name: string) => ({ id, name, subMasks: [] }) as unknown as MaskContainer;

beforeEach(() => {
  vi.mocked(invoke).mockClear();
  const { adjustments } = useEditorStore.getState();
  useEditorStore.setState({
    selectedImage: { path: '/a.raw', isReady: true } as SelectedImage,
    adjustments: { ...adjustments, masks: [layer('sky', 'Sky'), layer('face', 'Face')] },
    activeMaskContainerId: 'face'
  });
  useUIStore.setState({ activePanel: Panel.Masks });
  useSettingsStore.setState({ appSettings: {} as AppSettings });
});

afterEach(() => {
  cleanup();
  useEditorStore.setState(useEditorStore.getInitialState());
  useScopeLayerStore.setState(useScopeLayerStore.getInitialState());
  useUIStore.setState({ activePanel: Panel.Adjustments });
});

it('limits the scopes to the selected layer while the layer tools are open, a pinned one under every tool', () => {
  const editor = useEditorStore.getState();
  const none = { pinned: null, wholePhoto: false };
  expect(scopeLayerOf(editor, Panel.Masks, none)).toEqual({ id: 'face', name: 'Face' });
  expect(scopeLayerOf(editor, Panel.Adjustments, none)).toBeNull();
  const pinned = { pinned: { path: '/a.raw', id: 'sky' }, wholePhoto: false };
  expect(scopeLayerOf(editor, Panel.Adjustments, pinned)).toEqual({ id: 'sky', name: 'Sky' });
  // Pinned on another photo, or a layer since deleted: not this one's.
  expect(scopeLayerOf(editor, Panel.Adjustments, { ...pinned, pinned: { path: '/b.raw', id: 'sky' } })).toBeNull();
  expect(scopeLayerOf(editor, Panel.Adjustments, { ...pinned, pinned: { path: '/a.raw', id: 'gone' } })).toBeNull();
  // Whole photo wins.
  expect(scopeLayerOf(editor, Panel.Masks, { ...pinned, wholePhoto: true })).toBeNull();
});

it('shows the layer above the histogram, pins it and tells the native side', async () => {
  await act(async () => {
    render(<StudioHistogram />);
  });
  expect(invoke).toHaveBeenCalledWith(Invokes.SetScopeView, { view: { vectorscopeZoom: 1, maskLayer: 'face' } });
  const name = screen.getByRole('button', { name: /Layer: Face/ });
  expect(name.getAttribute('aria-pressed')).toBe('false');
  // Not yet counted with the layer: shown as waiting.
  expect(document.querySelector('.studio-scope-layer')?.hasAttribute('data-waiting')).toBe(true);
  await act(async () => {
    useEditorStore.setState({ scopesLayer: 'face' });
  });
  expect(document.querySelector('.studio-scope-layer')?.hasAttribute('data-waiting')).toBe(false);
  // Pinned, it stays when another tool opens.
  fireEvent.click(name);
  expect(useScopeLayerStore.getState().pinned).toEqual({ path: '/a.raw', id: 'face' });
  vi.mocked(invoke).mockClear();
  await act(async () => {
    useUIStore.setState({ activePanel: Panel.Adjustments });
  });
  expect(screen.getByRole('button', { name: /Layer: Face/ }).getAttribute('aria-pressed')).toBe('true');
  expect(invoke).not.toHaveBeenCalledWith(Invokes.SetScopeView, expect.anything());
  // Whole photo turns the limit off.
  await act(async () => {
    fireEvent.click(screen.getByRole('button', { name: 'Whole photo' }));
  });
  expect(invoke).toHaveBeenCalledWith(Invokes.SetScopeView, { view: { vectorscopeZoom: 1, maskLayer: null } });
});

it('shows nothing without a selected or pinned layer', async () => {
  useUIStore.setState({ activePanel: Panel.Adjustments });
  await act(async () => {
    render(<StudioHistogram />);
  });
  expect(document.querySelector('.studio-scope-layer')).toBeNull();
  expect(invoke).toHaveBeenCalledWith(Invokes.SetScopeView, { view: { vectorscopeZoom: 1, maskLayer: null } });
});

it('says so when the layer has no mask to count (hidden or empty)', async () => {
  useEditorStore.setState({ scopesAskedLayer: 'face', scopesLayer: null });
  await act(async () => {
    render(<StudioHistogram />);
  });
  const chip = document.querySelector('.studio-scope-layer')!;
  expect(chip.hasAttribute('data-no-mask')).toBe(true);
  expect(chip.hasAttribute('data-waiting')).toBe(false);
  expect(chip.getAttribute('data-limited')).toBe('false');
  expect(screen.getByText('whole photo')).toBeTruthy();
});
