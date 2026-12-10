import '../../i18n';
import { act, fireEvent, screen, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { Invokes, type AppSettings } from '../ui/AppProperties';
import { settingsSavesSettled, useSettingsStore } from '../../store/useSettingsStore';
import { mount, setupDevelopTest } from './StudioDevelop.testSupport';

vi.setConfig({ testTimeout: 30_000 });
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn((name: string) => Promise.resolve(name === 'load_metadata' ? {} : undefined))
}));

setupDevelopTest();
beforeEach(() => {
  vi.mocked(invoke).mockClear();
  useSettingsStore.setState({ appSettings: {} as AppSettings });
});

function arrange() {
  fireEvent.click(screen.getByLabelText('Tool panel menu'));
  fireEvent.click(screen.getByRole('button', { name: 'Arrange sliders…' }));
}

function sliders(title: string) {
  return [...document.querySelectorAll(`[data-tool-title="${title}"] input[type="range"]`)].map((el) =>
    el.getAttribute('aria-label')
  );
}

describe('Develop arrangement', () => {
  it('leaves editing controls free of reorder handles and restores them on Escape', () => {
    const { container } = mount();
    expect(container.querySelector('[draggable="true"]')).toBeNull();
    arrange();
    expect(container.querySelector('[draggable="true"]')).toBeTruthy();
    expect(screen.queryByRole('textbox', { name: 'Exposure value' })).toBeNull();
    expect(fireEvent.keyDown(window, { key: 'Escape' })).toBe(false);
    expect(container.querySelector('[draggable="true"]')).toBeNull();
    expect(screen.getByRole('textbox', { name: 'Exposure value' })).toBeTruthy();
  });

  it('only accepts a slider drop in the list that started the drag', async () => {
    const { container } = mount();
    arrange();
    const exposure = container.querySelector('[data-tool-slot="exposure"]')!;
    const presence = container.querySelector('[data-tool-slot="presence"]')!;
    fireEvent.click(within(presence as HTMLElement).getByRole('button', { name: 'Presence' }));
    const source = exposure.querySelector('.studio-arrange-slider [draggable=true]')!;
    const target = exposure.querySelectorAll('.studio-arrange-slider')[2];
    const data = new Map<string, string>();
    const dataTransfer = {
      setData: (type: string, id: string) => data.set(type, id),
      getData: (type: string) => data.get(type) ?? '',
      get types() {
        return [...data.keys()];
      }
    };
    fireEvent.dragStart(source, { dataTransfer });
    fireEvent.drop(presence.querySelector('.studio-arrange-slider')!, { dataTransfer });
    expect(useSettingsStore.getState().appSettings?.toolLayout?.sliderOrder).toBeUndefined();
    fireEvent.drop(target, { dataTransfer });
    expect(exposure.querySelectorAll('.studio-arrange-slider')[2].textContent).toBe('Exposure');
    await act(settingsSavesSettled);
  });

  it('saves the slider and section order, applies loaded settings and restores defaults', async () => {
    const view = mount();
    arrange();
    const section = screen.getByRole('region', { name: 'Exposure' });
    fireEvent.click(within(section).getAllByRole('button', { name: 'Move Down: Exposure' })[1]);
    const previousSlot = section.parentElement!.previousElementSibling;
    fireEvent.click(within(section).getAllByRole('button', { name: 'Move Up: Exposure' })[0]);
    expect(section.parentElement!.nextElementSibling).toBe(previousSlot);
    await act(settingsSavesSettled);
    const savedArgs = vi
      .mocked(invoke)
      .mock.calls.filter(([name]) => name === Invokes.SaveSettings)
      .at(-1)?.[1] as { settings: AppSettings };
    const saved = savedArgs.settings;
    const sliderScope = JSON.stringify(['Exposure', null]);
    expect(saved.toolLayout?.sliderOrder?.[sliderScope]?.slice(0, 2)).toEqual(['contrast', 'exposure']);
    expect(saved.toolLayout?.order?.['develop:all']).toBeTruthy();

    view.unmount();
    useSettingsStore.setState({ appSettings: saved });
    mount();
    expect(sliders('Exposure')).toEqual(['Contrast', 'Exposure', 'Brightness']);
    arrange();
    fireEvent.click(screen.getByRole('button', { name: 'Restore default order' }));
    fireEvent.click(screen.getByRole('button', { name: 'Done' }));
    expect(sliders('Exposure')).toEqual(['Exposure', 'Contrast', 'Brightness']);
    expect(sliders('Dynamic range')).toEqual(['Highlights', 'Shadows', 'Whites', 'Blacks']);
    await act(settingsSavesSettled);
  });

  it('splits the old Exposure order when loading a saved layout and keeps the new orders independent', async () => {
    const exposureScope = JSON.stringify(['Exposure', null]);
    const dynamicScope = JSON.stringify(['Dynamic range', null]);
    useSettingsStore.setState({
      appSettings: {
        lastRootPath: null,
        toolLayout: {
          order: { 'develop:all': ['presence', 'exposure', 'effects'] },
          sliderOrder: {
            [exposureScope]: ['old', 'blacks', 'contrast', 'shadows', 'brightness', 'highlights', 'shadows', 'exposure']
          }
        }
      }
    });
    const { container } = mount();
    const exposure = container.querySelector('[data-tool-slot="exposure"]')!;
    const dynamic = container.querySelector('[data-tool-slot="dynamicRange"]') as HTMLElement;
    expect(
      exposure.parentElement!.querySelector('[data-tool-slot="presence"]')!.compareDocumentPosition(exposure) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(exposure.nextElementSibling).toBe(dynamic);
    expect(sliders('Exposure')).toEqual(['Contrast', 'Brightness', 'Exposure']);
    expect(sliders('Dynamic range')).toEqual(['Blacks', 'Shadows', 'Whites', 'Highlights']);

    arrange();
    fireEvent.click(within(dynamic).getByRole('button', { name: 'Dynamic range' }));
    fireEvent.click(within(dynamic).getByRole('button', { name: 'Move Up: Highlights' }));
    fireEvent.click(screen.getByRole('button', { name: 'Done' }));
    expect(useSettingsStore.getState().appSettings?.toolLayout?.sliderOrder?.[dynamicScope]).toEqual([
      'blacks',
      'shadows',
      'highlights',
      'whites'
    ]);
    expect(sliders('Exposure')).toEqual(['Contrast', 'Brightness', 'Exposure']);
    expect(sliders('Dynamic range')).toEqual(['Blacks', 'Shadows', 'Highlights', 'Whites']);
    await act(settingsSavesSettled);
  });

  it('keeps the inherited Dynamic range order when Exposure is reordered first', async () => {
    const exposureScope = JSON.stringify(['Exposure', null]);
    useSettingsStore.setState({
      appSettings: {
        lastRootPath: null,
        toolLayout: { sliderOrder: { [exposureScope]: ['exposure', 'blacks', 'contrast', 'shadows'] } }
      }
    });
    const view = mount();
    const inherited = ['Highlights', 'Blacks', 'Shadows', 'Whites'];
    expect(sliders('Dynamic range')).toEqual(inherited);
    arrange();
    fireEvent.click(screen.getByRole('button', { name: 'Move Up: Contrast' }));
    fireEvent.click(screen.getByRole('button', { name: 'Done' }));
    expect(sliders('Exposure')).toEqual(['Contrast', 'Exposure', 'Brightness']);
    await act(settingsSavesSettled);
    view.unmount();
    mount();
    expect(sliders('Dynamic range')).toEqual(inherited);
  });

  it('inherits the old collapsed state and remembers later changes to each section separately', async () => {
    useSettingsStore.setState({
      appSettings: { lastRootPath: null, toolLayout: { open: { 'develop:all/Exposure': false } } }
    });
    const { container, unmount } = mount();
    const exposure = container.querySelector<HTMLDetailsElement>('[data-tool-title="Exposure"]')!;
    const dynamic = container.querySelector<HTMLDetailsElement>('[data-tool-title="Dynamic range"]')!;
    expect(exposure.open).toBe(false);
    expect(dynamic.open).toBe(false);
    exposure.open = true;
    fireEvent(exposure, new Event('toggle'));
    await act(settingsSavesSettled);
    unmount();
    const reloaded = mount().container;
    expect(reloaded.querySelector('[data-tool-title="Exposure"]')?.hasAttribute('open')).toBe(true);
    expect(reloaded.querySelector('[data-tool-title="Dynamic range"]')?.hasAttribute('open')).toBe(false);
  });
});
