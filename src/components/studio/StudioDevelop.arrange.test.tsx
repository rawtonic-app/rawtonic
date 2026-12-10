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

function exposureSliders() {
  return [...document.querySelectorAll('[data-tool-title="Exposure"] input[type="range"]')].map((el) =>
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
    // A removed key is ignored and an unknown-to-the-preference key is inserted
    // after its standard predecessor.
    useSettingsStore.setState({
      appSettings: {
        ...saved,
        toolLayout: {
          ...saved.toolLayout,
          sliderOrder: {
            [sliderScope]: ['old', 'contrast', 'exposure', 'highlights', 'shadows', 'blacks', 'brightness']
          }
        }
      }
    });
    mount();
    expect(exposureSliders()).toEqual([
      'Contrast',
      'Exposure',
      'Highlights',
      'Shadows',
      'Whites',
      'Blacks',
      'Brightness'
    ]);
    arrange();
    fireEvent.click(screen.getByRole('button', { name: 'Restore default order' }));
    fireEvent.click(screen.getByRole('button', { name: 'Done' }));
    expect(exposureSliders().slice(0, 2)).toEqual(['Exposure', 'Contrast']);
    await act(settingsSavesSettled);
  });
});
