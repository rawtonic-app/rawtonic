import '../../i18n';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke }));

import StudioWhiteBalance from './StudioWhiteBalance';
import { useSettingsStore } from '../../store/useSettingsStore';
import { KELVIN_SCALE } from '../../utils/whiteBalance';

afterEach(() => {
  cleanup();
  invoke.mockReset();
});

const flushFrames = () => act(() => new Promise((resolve) => requestAnimationFrame(() => resolve(0))));

describe('white balance', () => {
  it("shows the camera's As Shot Kelvin and tint", async () => {
    invoke.mockResolvedValue({ temperature: 6150, tint: 7 });
    render(
      <StudioWhiteBalance values={{}} imagePath="/s/a.NEF" disabled={false} onAuto={vi.fn()} onChange={vi.fn()} />
    );
    const temp = await screen.findByLabelText('White balance temperature value (K)');
    expect(invoke).toHaveBeenCalledWith('white_balance_info', {
      imagePath: '/s/a.NEF',
      recipe: { renderVersion: null, cameraProfile: null, toneMapper: null }
    });
    expect((temp as HTMLInputElement).value).toBe('6150');
    expect((screen.getByLabelText('White balance tint value') as HTMLInputElement).value).toBe('7');
    expect((screen.getByLabelText('White balance mode') as HTMLSelectElement).value).toBe('asShot');
  });

  it("reads As Shot in the Kelvin of the recipe's camera profile, and again when it changes", async () => {
    invoke.mockResolvedValue({ temperature: 6150, tint: 7 });
    const values = { renderVersion: 24, cameraProfile: 'profiles/Studio.dcp' };
    const { rerender } = render(
      <StudioWhiteBalance values={values} imagePath="/s/a.NEF" disabled={false} onAuto={vi.fn()} onChange={vi.fn()} />
    );
    await screen.findByLabelText('White balance temperature value (K)');
    expect(invoke).toHaveBeenCalledWith('white_balance_info', {
      imagePath: '/s/a.NEF',
      recipe: { renderVersion: 24, cameraProfile: 'profiles/Studio.dcp', toneMapper: null }
    });
    // Until the new readout arrives the sliders stay (no flash of the
    // relative fallback).
    let answer: (value: unknown) => void = () => {};
    invoke.mockReturnValueOnce(new Promise((resolve) => (answer = resolve)));
    rerender(
      <StudioWhiteBalance
        values={{ ...values, cameraProfile: undefined }}
        imagePath="/s/a.NEF"
        disabled={false}
        onAuto={vi.fn()}
        onChange={vi.fn()}
        fallback={<span>relative sliders</span>}
      />
    );
    await act(async () => {});
    expect(invoke).toHaveBeenLastCalledWith('white_balance_info', {
      imagePath: '/s/a.NEF',
      recipe: { renderVersion: 24, cameraProfile: null, toneMapper: null }
    });
    expect(screen.queryByText('relative sliders')).toBeNull();
    expect(screen.getByLabelText('White balance temperature value (K)')).toBeTruthy();
    await act(async () => answer({ temperature: 5900, tint: 4 }));
    expect(screen.queryByText('relative sliders')).toBeNull();
  });

  it('reads As Shot again once Preferences have saved a changed RAW tone mapper override', async () => {
    let saved: () => void = () => {};
    invoke.mockImplementation((command: string) =>
      command === 'save_settings'
        ? new Promise<void>((resolve) => (saved = resolve))
        : Promise.resolve({ temperature: 6150, tint: 7 })
    );
    render(
      <StudioWhiteBalance
        values={{ renderVersion: 24, cameraProfile: 'profiles/Studio.dcp' }}
        imagePath="/s/a.NEF"
        disabled={false}
        onAuto={vi.fn()}
        onChange={vi.fn()}
      />
    );
    await screen.findByLabelText('White balance temperature value (K)');
    const readouts = () => invoke.mock.calls.filter(([command]) => command === 'white_balance_info').length;
    const before = readouts();
    await act(async () => {
      void useSettingsStore
        .getState()
        .handleSettingsChange({ ...useSettingsStore.getState().appSettings, tonemapperOverrideEnabled: true } as never);
    });
    // The backend still holds the old Preferences while the save is under way.
    expect(readouts()).toBe(before);
    await act(async () => saved());
    expect(readouts()).toBeGreaterThan(before);
  });

  it('reads As Shot again when a later save writes an override an earlier failed save held', async () => {
    let fail = true;
    invoke.mockImplementation((command: string) =>
      command === 'save_settings'
        ? fail
          ? Promise.reject(new Error('disk full'))
          : Promise.resolve()
        : Promise.resolve({ temperature: 6150, tint: 7 })
    );
    render(
      <StudioWhiteBalance
        values={{ renderVersion: 24, cameraProfile: 'profiles/Studio.dcp' }}
        imagePath="/s/a.NEF"
        disabled={false}
        onAuto={vi.fn()}
        onChange={vi.fn()}
      />
    );
    await screen.findByLabelText('White balance temperature value (K)');
    const readouts = () => invoke.mock.calls.filter(([command]) => command === 'white_balance_info').length;
    const settings = () => useSettingsStore.getState().appSettings;
    await act(async () => {
      await useSettingsStore.getState().handleSettingsChange({
        ...settings(),
        tonemapperOverrideEnabled: !settings()?.tonemapperOverrideEnabled
      } as never);
    });
    const afterFailure = readouts();
    // Another preference saved later writes the override too.
    fail = false;
    await act(async () => {
      await useSettingsStore.getState().handleSettingsChange({ ...settings(), interfaceShade: 'dark' } as never);
    });
    expect(readouts()).toBe(afterFailure + 1);
  });

  it('keeps every digit typed into the As Shot temperature field', async () => {
    invoke.mockResolvedValue({ temperature: 4040, tint: 7 });
    const onChange = vi.fn();
    const keyboard = userEvent.setup();
    render(
      <StudioWhiteBalance values={{}} imagePath="/s/a.NEF" disabled={false} onAuto={vi.fn()} onChange={onChange} />
    );
    const temp = (await screen.findByLabelText('White balance temperature value (K)')) as HTMLInputElement;
    await keyboard.click(temp);
    expect(document.activeElement).toBe(temp);
    expect([temp.selectionStart, temp.selectionEnd]).toEqual([0, 4]);
    await keyboard.keyboard('4');
    expect(temp.value).toBe('4');
    await keyboard.keyboard('800');
    expect(temp.value).toBe('4800');
    await keyboard.keyboard('{Enter}');
    expect(onChange).toHaveBeenCalledExactlyOnceWith({
      whiteBalance: 'custom',
      wbTemperature: 4800,
      wbTint: 7
    });
  });

  it('puts the picker in the WB row beside the presets, as both reference editors do', async () => {
    invoke.mockResolvedValue({ temperature: 6150, tint: 7 });
    render(
      <StudioWhiteBalance
        values={{}}
        imagePath="/s/a.NEF"
        disabled={false}
        onAuto={vi.fn()}
        onChange={vi.fn()}
        picker={<button type="button" aria-label="White balance picker" />}
        fallback={<span>relative</span>}
      />
    );
    const mode = await screen.findByLabelText('White balance mode');
    const picker = screen.getByRole('button', { name: 'White balance picker' });
    // One row: the picker is no separate row above the presets.
    expect(mode.closest('.studio-inline')).toBe(picker.closest('.studio-inline'));
    // A press on the picker does not open the presets (not inside their label).
    expect(picker.closest('label')).toBeNull();
  });

  it('switches to presets and to Custom when a slider moves', async () => {
    invoke.mockResolvedValue({ temperature: 6150, tint: 7 });
    const onChange = vi.fn();
    const { rerender } = render(
      <StudioWhiteBalance values={{}} imagePath="/s/a.NEF" disabled={false} onAuto={vi.fn()} onChange={onChange} />
    );
    const mode = await screen.findByLabelText('White balance mode');
    fireEvent.change(mode, { target: { value: 'tungsten' } });
    expect(onChange).toHaveBeenLastCalledWith({
      whiteBalance: 'tungsten',
      wbTemperature: undefined,
      wbTint: undefined
    });
    rerender(
      <StudioWhiteBalance
        values={{ whiteBalance: 'tungsten' }}
        imagePath="/s/a.NEF"
        disabled={false}
        onAuto={vi.fn()}
        onChange={onChange}
      />
    );
    expect((screen.getByLabelText('White balance temperature value (K)') as HTMLInputElement).value).toBe('2850');
    // The track runs in mireds: its position for 4000 K.
    fireEvent.change(screen.getByLabelText('White balance temperature'), {
      target: { value: String(KELVIN_SCALE.toTrack(4000)) }
    });
    await flushFrames();
    expect(onChange).toHaveBeenLastCalledWith({
      whiteBalance: 'custom',
      wbTemperature: 4000,
      wbTint: 0
    });
    fireEvent.change(mode, { target: { value: 'asShot' } });
    expect(onChange).toHaveBeenLastCalledWith({
      whiteBalance: undefined,
      wbTemperature: undefined,
      wbTint: undefined
    });
  });

  it("Auto in the menu asks for the photo's Auto balance", async () => {
    invoke.mockResolvedValue({ temperature: 6150, tint: 7 });
    const onAuto = vi.fn();
    const onChange = vi.fn();
    render(
      <StudioWhiteBalance values={{}} imagePath="/s/a.NEF" disabled={false} onAuto={onAuto} onChange={onChange} />
    );
    const mode = await screen.findByLabelText('White balance mode');
    fireEvent.change(mode, { target: { value: 'auto' } });
    expect(onAuto).toHaveBeenCalledTimes(1);
    expect(onChange).not.toHaveBeenCalled();
  });

  it('falls back to the relative sliders without a camera calibration', async () => {
    invoke.mockResolvedValue(null);
    render(
      <StudioWhiteBalance
        values={{}}
        imagePath="/s/a.jpg"
        disabled={false}
        onAuto={vi.fn()}
        onChange={vi.fn()}
        fallback={<span>relative sliders</span>}
      />
    );
    await screen.findByText('relative sliders');
    expect(screen.queryByLabelText('White balance mode')).toBeNull();
  });

  it('maps Kelvin to mireds and back', () => {
    for (const k of [2000, 2850, 5500, 12000, 50000]) expect(KELVIN_SCALE.fromTrack(KELVIN_SCALE.toTrack(k))).toBe(k);
    expect(KELVIN_SCALE.toTrack(50000)).toBeGreaterThan(KELVIN_SCALE.toTrack(12000));
  });

  it("travels from As Shot as Lightroom's track does (4050 K: 6093 K at +30 pt, 8314 K at +60 pt)", () => {
    // Lightroom's Basic track is ~150 pt of thumb travel for 2000-50000 K.
    const perPoint = (KELVIN_SCALE.toTrack(50000) - KELVIN_SCALE.toTrack(2000)) / 150;
    const dragged = (from: number, points: number) =>
      KELVIN_SCALE.fromTrack(KELVIN_SCALE.toTrack(from) + points * perPoint);
    expect(Math.abs(dragged(4050, 30) / 6093 - 1)).toBeLessThan(0.003);
    expect(Math.abs(dragged(4050, 60) / 8314 - 1)).toBeLessThan(0.003);
    // The whole range stays on the track, in order.
    expect(KELVIN_SCALE.fromTrack(KELVIN_SCALE.toTrack(50000))).toBe(50000);
    let last = 0;
    for (const k of [2000, 3000, 5000, 9999, 10000, 10001, 20000, 50000]) {
      expect(KELVIN_SCALE.toTrack(k)).toBeGreaterThan(last);
      last = KELVIN_SCALE.toTrack(k);
    }
  });
  it('keeps the Kelvin track monotonic, reversible and As Shot exactly reachable', () => {
    const start = KELVIN_SCALE.toTrack(2000);
    const end = KELVIN_SCALE.toTrack(50000);
    // Every one of the slider's 1000 positions maps to a Kelvin in order and back.
    let last = 0;
    for (let i = 0; i <= 1000; i++) {
      const position = start + ((end - start) * i) / 1000;
      const kelvin = KELVIN_SCALE.fromTrack(position);
      expect(kelvin).toBeGreaterThanOrEqual(last);
      last = kelvin;
      expect(Math.abs(KELVIN_SCALE.toTrack(kelvin) - position)).toBeLessThan((end - start) / 1000);
    }
    expect(KELVIN_SCALE.fromTrack(start)).toBe(2000);
    expect(KELVIN_SCALE.fromTrack(end)).toBe(50000);
    // Any whole As Shot Kelvin (the Cat CR3's 4040 K among them) is a track
    // position of its own: dragging back or resetting lands on it exactly.
    for (let kelvin = 2000; kelvin <= 50000; kelvin += 1) {
      if (KELVIN_SCALE.fromTrack(KELVIN_SCALE.toTrack(kelvin)) !== kelvin) throw new Error(`${kelvin} K not reachable`);
    }
  });
});
