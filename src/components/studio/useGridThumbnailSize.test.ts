// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { deferSettingsSave, flushSettingsSaves, useSettingsStore } from '../../store/useSettingsStore';
import type { AppSettings } from '../ui/AppProperties';
import { useGridThumbnailSize } from './useGridThumbnailSize';

const settings: AppSettings = { lastRootPath: null };
const save = vi.fn(async (appSettings: AppSettings) => {
  useSettingsStore.setState({ appSettings });
});

beforeEach(() => {
  vi.useFakeTimers();
  save.mockClear();
  useSettingsStore.setState({ appSettings: null, handleSettingsChange: save });
});

afterEach(() => {
  cleanup();
  useSettingsStore.setState(useSettingsStore.getInitialState());
  vi.useRealTimers();
});

it.each([
  [250.6, 251],
  [149, 150],
  [321, 320],
  [NaN, 205],
  ['250', 205],
  [undefined, 205]
])('loads %s as %s without saving', (stored, expected) => {
  const { result } = renderHook(useGridThumbnailSize);
  expect(result.current[0]).toBe(205);
  act(() =>
    useSettingsStore.setState({
      appSettings: stored === undefined ? settings : ({ ...settings, gridThumbnailSize: stored } as AppSettings)
    })
  );
  expect(result.current[0]).toBe(expected);
  act(() => vi.advanceTimersByTime(300));
  expect(save).not.toHaveBeenCalled();
});

it('saves the last slider move after 300 ms using the latest settings', () => {
  useSettingsStore.setState({ appSettings: { ...settings, gridThumbnailSize: 240 } });
  const { result } = renderHook(useGridThumbnailSize);
  act(() => result.current[1](260));
  act(() => vi.advanceTimersByTime(200));
  act(() => result.current[1](275));
  act(() => useSettingsStore.setState({ appSettings: { ...settings, gridThumbnailSize: 240, uiScale: 1.25 } }));
  expect(result.current[0]).toBe(275);
  act(() => vi.advanceTimersByTime(299));
  expect(save).not.toHaveBeenCalled();
  act(() => vi.advanceTimersByTime(1));
  expect(save).toHaveBeenCalledExactlyOnceWith({ ...settings, gridThumbnailSize: 275, uiScale: 1.25 });
});

it('keeps the slider move when quitting before the debounce expires', async () => {
  const saveFilters = vi.fn();
  useSettingsStore.setState({ appSettings: settings });
  const { result } = renderHook(useGridThumbnailSize);
  deferSettingsSave(saveFilters, 600);
  act(() => result.current[1](275));
  await act(async () => {
    expect(await flushSettingsSaves()).toEqual([]);
  });
  expect(save).toHaveBeenCalledExactlyOnceWith({ ...settings, gridThumbnailSize: 275 });
  expect(saveFilters).toHaveBeenCalledOnce();
});
