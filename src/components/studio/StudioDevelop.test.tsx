import '../../i18n';
import { describe, expect, it, onTestFinished, vi } from 'vitest';
import { act, cleanup, fireEvent, render, renderHook, screen, within } from '@testing-library/react';
import StudioDevelop from './StudioDevelop';
import { useEditorStore } from '../../store/useEditorStore';
import { useUIStore } from '../../store/useUIStore';
import { debouncedSetHistory, useEditorActions } from '../../hooks/useEditorActions';
import {
  COLOR_NOISE_VERSION,
  GRAIN_VERSION,
  INITIAL_ADJUSTMENTS,
  normalizeLoadedAdjustments
} from '../../utils/adjustments';
import { Panel, type AppSettings, type SelectedImage } from '../ui/AppProperties';
import { Mask, SubMaskMode } from '../panel/right/Masks';
import { useSettingsStore } from '../../store/useSettingsStore';
import { ContextMenuProvider } from '../../context/ContextMenuContext';
import { createSubMask } from '../../utils/maskUtils';
import { registerSliderDraftRenderer } from '../../utils/sliderDraft';
import { INITIAL_MASK_CONTAINER } from '../../utils/adjustments';
import { invoke } from '@tauri-apps/api/core';
import { Invokes } from '../ui/AppProperties';
import { FULL_DENOISE_MEMORY_REFRESH_MS } from '../../hooks/useAiDenoiseFullMemory';
import sensorWire from '../../contracts/rawSensorKind.json';
import { setupDevelopTest, mount, openLayersTab, openGroups, edit } from './StudioDevelop.testSupport';

// Every test here mounts a big part of the app (jsdom + React): 1-6 s at host load 100 on a fast
// laptop, several times that on a slow loaded host, where the default 5 s limit failed ship runs
// without a defect (UISH2). The limit of this file only; most tests need far less, a hang still fails.
vi.setConfig({ testTimeout: 30_000 });

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn((name: string) => Promise.resolve(name === 'load_metadata' ? {} : undefined))
}));

setupDevelopTest();

describe('Develop tool contracts', () => {
  it('shows a sensor read problem and keeps AI Denoise disabled', async () => {
    mount();
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    openGroups();
    await act(async () => {});
    expect((screen.getByRole('textbox', { name: 'AI Denoise value' }) as HTMLInputElement).disabled).toBe(true);
    expect(screen.getByText('Could not read a supported RAW sensor for AI Denoise.')).toBeTruthy();
    expect(screen.queryByRole('combobox', { name: /AI Denoise quality/i })).toBeNull();
  });
  it.each([
    { amount: 20, version: 3, expected: 3 },
    { amount: 20, version: 5, expected: 6 },
    { amount: 0, version: 3, expected: 6 }
  ])(
    'stores offline AI Denoise from $amount at version $version as version $expected',
    async ({ amount, version, expected }) => {
      useEditorStore.setState((state) => ({
        selectedImage: { ...state.selectedImage!, offline: 'standard', isDecoded: true },
        adjustments: { ...state.adjustments, aiDenoise: amount, aiDenoiseVersion: version }
      }));
      mount();
      fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
      openGroups();
      await act(async () => {});
      const slider = screen.getByRole('textbox', { name: 'AI Denoise value' }) as HTMLInputElement;
      expect(slider.disabled).toBe(false);
      expect(screen.getByText('The sensor type is read when the original is available.')).toBeTruthy();
      const quality = screen.getByRole('combobox', { name: 'AI Denoise quality' }) as HTMLSelectElement;
      expect(quality.disabled).toBe(false);
      edit('AI Denoise', 43);
      fireEvent.change(quality, { target: { value: 'fast' } });
      expect(useEditorStore.getState().adjustments).toMatchObject({
        aiDenoise: 43,
        aiDenoiseVersion: expected,
        aiDenoiseQuality: 'fast'
      });
    }
  );
  it.each([
    { stored: sensorWire[1], expected: 6, quality: false },
    { stored: sensorWire[0], expected: 3, quality: true }
  ])(
    'an offline photo with a remembered $stored sensor gets its online controls',
    async ({ stored, expected, quality }) => {
      const original = vi.mocked(invoke).getMockImplementation()!;
      vi.mocked(invoke).mockImplementation((name, args) =>
        name === Invokes.RawSensorKind ? Promise.resolve(stored) : original(name, args)
      );
      onTestFinished(() => {
        vi.mocked(invoke).mockImplementation(original);
      });
      useEditorStore.setState((state) => ({
        selectedImage: { ...state.selectedImage!, offline: 'standard', isDecoded: true },
        adjustments: { ...state.adjustments, aiDenoise: 20, aiDenoiseVersion: 3 }
      }));
      mount();
      fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
      openGroups();
      await act(async () => {});
      expect(invoke).toHaveBeenCalledWith(Invokes.RawSensorKind, { path: '/qa/photo.dng' });
      expect(screen.queryByText('The sensor type is read when the original is available.')).toBeNull();
      expect(Boolean(screen.queryByText(/X-Trans sensors get AI Denoise/))).toBe(!quality);
      expect(Boolean(screen.queryByRole('combobox', { name: 'AI Denoise quality' }))).toBe(quality);
      const slider = screen.getByRole('textbox', { name: 'AI Denoise value' }) as HTMLInputElement;
      expect(slider.disabled).toBe(false);
      edit('AI Denoise', 43);
      expect(useEditorStore.getState().adjustments).toMatchObject({ aiDenoise: 43, aiDenoiseVersion: expected });
    }
  );
  it('tells before Full is chosen when it needs more memory than is free (WINMEM1)', async () => {
    const original = vi.mocked(invoke).getMockImplementation()!;
    let available = 2480;
    vi.mocked(invoke).mockImplementation((name, args) =>
      name === Invokes.RawSensorKind
        ? Promise.resolve(sensorWire[0])
        : name === Invokes.AiDenoiseFullMemory
          ? Promise.resolve(available < 3970 ? { needMb: 3970, availableMb: available } : null)
          : original(name, args)
    );
    onTestFinished(() => {
      vi.mocked(invoke).mockImplementation(original);
    });
    vi.useFakeTimers({ shouldAdvanceTime: true });
    onTestFinished(() => {
      vi.useRealTimers();
    });
    // Fast applied: the note is there before the photographer picks Full.
    useEditorStore.setState((state) => ({
      selectedImage: { ...state.selectedImage!, isDecoded: true },
      adjustments: { ...state.adjustments, aiDenoise: 20, aiDenoiseVersion: 3, aiDenoiseQuality: 'fast' }
    }));
    mount();
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    openGroups();
    await act(async () => {});
    expect(invoke).toHaveBeenCalledWith(Invokes.AiDenoiseFullMemory, { path: '/qa/photo.dng', version: 3 });
    expect(
      screen.getByText(/Full needs about 4 GB of memory for this photo, more than the 2.5 GB free now/)
    ).toBeTruthy();
    // Memory freed meanwhile: asked again, the note goes.
    available = 9000;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(FULL_DENOISE_MEMORY_REFRESH_MS);
    });
    expect(screen.queryByText(/Full needs about/)).toBeNull();
  });

  it('tells that Full runs on the processor here, only while Full is the shown quality (GPUCHK1)', async () => {
    const original = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((name, args) =>
      name === Invokes.RawSensorKind
        ? Promise.resolve(sensorWire[0])
        : name === Invokes.AiDenoiseFullOnCpu
          ? Promise.resolve(true)
          : original(name, args)
    );
    onTestFinished(() => {
      vi.mocked(invoke).mockImplementation(original);
    });
    useEditorStore.setState((state) => ({
      selectedImage: { ...state.selectedImage!, isDecoded: true },
      adjustments: { ...state.adjustments, aiDenoise: 20, aiDenoiseVersion: 3, aiDenoiseQuality: 'full' }
    }));
    mount();
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    openGroups();
    await act(async () => {});
    expect(screen.getByText(/Full runs on the processor on this computer/)).toBeTruthy();
    // Fast shown: nothing to tell.
    fireEvent.change(screen.getByRole('combobox', { name: 'AI Denoise quality' }), { target: { value: 'fast' } });
    await act(async () => {});
    expect(screen.queryByText(/Full runs on the processor/)).toBeNull();
  });

  it('chooses Full only once its memory note is in, for the version the decode runs (WINMEM1 review r2)', async () => {
    const original = vi.mocked(invoke).getMockImplementation()!;
    let answer: ((value: unknown) => void) | null = null;
    vi.mocked(invoke).mockImplementation((name, args) =>
      name === Invokes.RawSensorKind
        ? Promise.resolve(sensorWire[0])
        : name === Invokes.AiDenoiseFullMemory
          ? new Promise((resolve) => {
              answer = resolve;
            })
          : original(name, args)
    );
    onTestFinished(() => {
      vi.mocked(invoke).mockImplementation(original);
    });
    // An older edit without the version key: the decode runs version 1.
    useEditorStore.setState((state) => ({
      selectedImage: { ...state.selectedImage!, isDecoded: true },
      adjustments: { ...state.adjustments, aiDenoise: 20, aiDenoiseVersion: undefined, aiDenoiseQuality: 'fast' }
    }));
    mount();
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    openGroups();
    await act(async () => {});
    expect(invoke).toHaveBeenCalledWith(Invokes.AiDenoiseFullMemory, { path: '/qa/photo.dng', version: 1 });
    fireEvent.change(screen.getByRole('combobox', { name: 'AI Denoise quality' }), { target: { value: 'full' } });
    await act(async () => {});
    // Not chosen while the note is asked for.
    expect(useEditorStore.getState().adjustments.aiDenoiseQuality).toBe('fast');
    await act(async () => {
      answer!({ needMb: 3970, availableMb: 2480 });
    });
    expect(screen.getByText(/Full needs about 4 GB of memory/)).toBeTruthy();
    expect(useEditorStore.getState().adjustments.aiDenoiseQuality).toBe('full');
  });

  it('keeps AI Denoise waiting while an offline photo asks for its remembered sensor', async () => {
    const original = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((name, args) =>
      name === Invokes.RawSensorKind ? new Promise(() => {}) : original(name, args)
    );
    onTestFinished(() => {
      vi.mocked(invoke).mockImplementation(original);
    });
    useEditorStore.setState((state) => ({
      selectedImage: { ...state.selectedImage!, offline: 'standard', isDecoded: true },
      adjustments: { ...state.adjustments, aiDenoise: 20, aiDenoiseVersion: 3 }
    }));
    mount();
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    openGroups();
    await act(async () => {});
    expect((screen.getByRole('textbox', { name: 'AI Denoise value' }) as HTMLInputElement).disabled).toBe(true);
    expect(screen.queryByRole('combobox', { name: 'AI Denoise quality' })).toBeNull();
  });
  it('accepts adjustments only after the selected source and metadata are ready', () => {
    useEditorStore.setState((state) => ({ selectedImage: { ...state.selectedImage!, isReady: false } }));
    const before = useEditorStore.getState().adjustments;
    const { result } = renderHook(() => useEditorActions());
    mount();
    openGroups();
    expect((screen.getByRole('textbox', { name: 'Exposure value' }) as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByRole('button', { name: 'Auto' }) as HTMLButtonElement).disabled).toBe(true);
    act(() => result.current.setAdjustments({ exposure: 3 }));
    act(() => result.current.handleRotate(90));
    expect(useEditorStore.getState().adjustments).toBe(before);
    act(() => useEditorStore.setState((state) => ({ selectedImage: { ...state.selectedImage!, isReady: true } })));
    edit('Exposure', 1.5);
    expect(useEditorStore.getState().adjustments.exposure).toBe(1.5);
  });
  it('exposes inherited section bypasses and allows re-enabling them', () => {
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.sectionVisibility.details = false;
    adjustments.sectionVisibility.basic = false;
    adjustments.exposure = 1;
    useEditorStore.setState({ adjustments });
    mount();
    // Master switches without a tool eye are listed; Exposure shows its eye.
    expect(screen.getByText('Detail bypassed')).toBeTruthy();
    expect(screen.queryByText('Exposure bypassed')).toBeNull();
    expect(screen.getByRole('button', { name: 'Exposure on' }).getAttribute('aria-pressed')).toBe('false');
    fireEvent.click(screen.getByRole('button', { name: 'Enable Detail' }));
    expect(useEditorStore.getState().adjustments.sectionVisibility.details).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: 'Exposure on' }));
    expect(useEditorStore.getState().adjustments.sectionVisibility.basic).toBe(true);
    expect(useEditorStore.getState().adjustments.exposure).toBe(1);
  });
  it('matches the processing units for every primary image slider', () => {
    mount();
    openGroups();
    const expected: [string, number, number, number, number][] = [
      ['Temperature', -100, 100, 1, 0],
      ['Tint', -100, 100, 1, 0],
      ['Exposure', -5, 5, 0.01, 0],
      ['Brightness', -2, 2, 0.01, 0],
      ...[
        'Contrast',
        'Highlights',
        'Shadows',
        'Whites',
        'Blacks',
        'Clarity',
        'Structure',
        'Dehaze',
        'Vibrance',
        'Saturation',
        'Amount',
        'Vignette'
      ].map((label): [string, number, number, number, number] => [label, -100, 100, 1, 0]),
      ['Threshold', 0, 80, 1, 15],
      ['Luminance', 0, 100, 1, 0],
      ['Color', 0, 100, 1, 0],
      ['Midpoint', 0, 100, 1, 50],
      ['Feather', 0, 100, 1, 50],
      ['Grain', 0, 100, 1, 0],
      ['Size', 0, 100, 1, 25]
    ];
    // Each slider lives in one tab; names overlap (noise Luminance/Color,
    // sharpening and moiré Amount), so any matching control counts.
    const found = new Set<string>();
    for (const tabName of ['Adjustments', 'Detail']) {
      fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: tabName }));
      openGroups();
      const controls = screen.getAllByRole<HTMLInputElement>('slider');
      for (const [label, min, max, step, initial] of expected) {
        if (
          controls.some(
            (s) =>
              s.getAttribute('aria-label') === label &&
              +s.min === min &&
              +s.max === max &&
              +s.step === step &&
              +s.value === initial
          )
        )
          found.add(label);
      }
    }
    expect(expected.map(([label]) => label).filter((l) => !found.has(l))).toEqual([]);
    fireEvent.click(screen.getByRole('button', { name: 'Crop, geometry & lens' }));
    for (const [label, min, max, step, initial] of [
      ['Straighten', -45, 45, 0.1, 0],
      ['Rotation', -45, 45, 0.1, 0],
      ['Vertical', -100, 100, 1, 0],
      ['Horizontal', -100, 100, 1, 0],
      ['Aspect', -100, 100, 1, 0],
      ['Scale', 50, 150, 1, 100]
    ] as const) {
      const slider = screen.getByRole('slider', {
        name: label
      }) as HTMLInputElement;
      expect([+slider.min, +slider.max, +slider.step, +slider.value]).toEqual([min, max, step, initial]);
    }
  });

  it('offers sharpening amounts to 150 from response 2 on, layers to 100', () => {
    const sharpening = () => {
      fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
      openGroups();
      return within(screen.getByRole('slider', { name: 'Threshold' }).closest('details')!);
    };
    const amountMax = () => +(sharpening().getByRole('slider', { name: 'Amount' }) as HTMLInputElement).max;
    useEditorStore.setState({ adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), sharpenVersion: 5 } });
    mount();
    expect(amountMax()).toBe(150);
    const input = sharpening().getByRole('textbox', { name: 'Amount value' });
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: '140' } });
    fireEvent.blur(input);
    expect(useEditorStore.getState().adjustments.sharpness).toBe(140);
    cleanup();
    // Response 1 (recipes without the key): its halos grew with the amount.
    useEditorStore.setState({ adjustments: structuredClone(INITIAL_ADJUSTMENTS) });
    mount();
    expect(amountMax()).toBe(100);
    cleanup();
    useEditorStore.setState({ adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), sharpenVersion: 5 } });
    mount();
    fireEvent.click(screen.getByRole('button', { name: 'Layers & masks' }));
    fireEvent.click(screen.getByRole('button', { name: 'New linear gradient layer' }));
    expect(amountMax()).toBe(100);
  });

  // UXR3: Capture One names a new layer after its mask ("Brush mask 1"), so
  // the layer list and the viewer bar's layer menu say what each one holds.
  it('names a new layer after its kind, numbered per kind', () => {
    mount();
    fireEvent.click(screen.getByRole('button', { name: 'Layers & masks' }));
    fireEvent.click(screen.getByRole('button', { name: 'New linear gradient layer' }));
    fireEvent.click(screen.getByRole('button', { name: 'New linear gradient layer' }));
    fireEvent.click(screen.getByRole('button', { name: 'New radial gradient layer' }));
    expect(useEditorStore.getState().adjustments.masks.map((m) => m.name)).toEqual([
      'Linear 1',
      'Linear 2',
      'Radial 1'
    ]);
  });

  // UXR3 D3 (notes reference/ux-local-tools-2026-10-31): dodge and burn
  // on a layer starts with Exposure, which sat under White balance and the
  // Snapshots/History dock (4 actions against Lightroom's and Capture
  // One's 3). For a layer Exposure comes first, as in Lightroom's masks.
  it('puts Exposure before White balance for a layer, after it for the photo', () => {
    mount();
    const order = () =>
      [...document.querySelectorAll<HTMLElement>('details.studio-tool-group')]
        .map((group) => group.dataset.toolTitle)
        .filter((title) => title === 'White balance' || title === 'Exposure');
    expect(order()).toEqual(['White balance', 'Exposure']);
    fireEvent.click(screen.getByRole('button', { name: 'Layers & masks' }));
    fireEvent.click(screen.getByRole('button', { name: 'New brush layer' }));
    expect(order()).toEqual(['Exposure', 'White balance']);
  });

  it('makes brightness fine-grained, preserves stored units and isolates local edits', () => {
    useEditorStore.setState({
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), brightness: 0.4 }
    });
    mount();
    const slider = screen.getByRole('slider', { name: 'Brightness' });
    expect((slider as HTMLInputElement).value).toBe('0.4');
    fireEvent.keyDown(slider, { key: 'ArrowRight' });
    expect(useEditorStore.getState().adjustments.brightness).toBe(0.41);
    edit('Brightness', 80);
    expect(useEditorStore.getState().adjustments.brightness).toBe(2);
    fireEvent.doubleClick(slider);
    expect(useEditorStore.getState().adjustments.brightness).toBe(0);
    fireEvent.click(screen.getByRole('button', { name: 'Layers & masks' }));
    fireEvent.click(screen.getByRole('button', { name: 'New linear gradient layer' }));
    edit('Brightness', -0.25);
    const { adjustments } = useEditorStore.getState();
    expect(adjustments.brightness).toBe(0);
    expect(adjustments.masks[0].adjustments.brightness).toBe(-0.25);
    expect(screen.queryByRole('slider', { name: 'Brush size' })).toBeNull();
    expect(
      (
        screen.getByRole('button', {
          name: 'White balance picker'
        }) as HTMLButtonElement
      ).disabled
    ).toBe(true);
    // Auto adjusts the photograph, so a layer's Exposure tool has none.
    expect(screen.queryByRole('button', { name: 'Auto' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Reset Exposure' }));
    expect(useEditorStore.getState().adjustments.masks[0].adjustments.brightness).toBe(0);
  });

  it("resets the profile: camera profile, look and the browser's black-and-white mix", () => {
    useEditorStore.setState((state) => ({
      adjustments: {
        ...state.adjustments,
        lutPath: '/res/Warm 200.cube',
        lutIntensity: 150,
        blackAndWhite: true,
        grayMixer: { ...state.adjustments.grayMixer!, blue: -40 }
      }
    }));
    mount();
    openGroups();
    fireEvent.click(screen.getByRole('button', { name: 'Reset Profile' }));
    const after = useEditorStore.getState().adjustments;
    expect(after.lutPath ?? null).toBeNull();
    expect(after.lutIntensity).toBe(100);
    expect(after.blackAndWhite).toBe(false);
    expect(after.grayMixer?.blue).toBe(0);
  });

  it('resets vignette and grain independently in their own tabs', () => {
    mount();
    openGroups();
    edit('Midpoint', 20);
    edit('Feather', 90);
    edit('Vignette', -25);
    fireEvent.click(screen.getByRole('button', { name: 'Reset Vignette' }));
    expect(useEditorStore.getState().adjustments.vignetteMidpoint).toBe(50);
    expect(useEditorStore.getState().adjustments.vignetteFeather).toBe(50);
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    openGroups();
    edit('Size', 70);
    edit('Grain', 40);
    // A new edit's grain is film grain: Colour instead of a structure.
    expect(useEditorStore.getState().adjustments.grainVersion).toBe(GRAIN_VERSION);
    expect(screen.queryByRole('combobox', { name: 'Grain structure' })).toBeNull();
    edit('Grain color', 30);
    expect(useEditorStore.getState().adjustments.grainColor).toBe(30);
    fireEvent.click(screen.getByRole('button', { name: 'Reset Grain' }));
    const a = useEditorStore.getState().adjustments;
    expect([a.vignetteAmount, a.vignetteMidpoint, a.vignetteFeather, a.grainAmount, a.grainSize, a.grainColor]).toEqual(
      [0, 50, 50, 0, 25, undefined]
    );
  });

  it('identifies the Grain Amount control from press through release', () => {
    mount();
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    openGroups();
    const slider = screen.getByRole('slider', { name: 'Grain' });
    slider.setPointerCapture = vi.fn();
    fireEvent.pointerDown(slider, { button: 0 });
    expect(useEditorStore.getState()).toMatchObject({ isSliderDragging: true, grainSliderDrag: 'amount' });
    fireEvent.pointerUp(slider);
    expect(useEditorStore.getState()).toMatchObject({ isSliderDragging: false, grainSliderDrag: null });
  });

  it('keeps the structure choice for grain made before film grain', () => {
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        grainAmount: 30,
        grainStructure: 'clumped',
        grainVersion: 2
      }
    });
    mount();
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    openGroups();
    expect(screen.queryByRole('slider', { name: 'Grain color' })).toBeNull();
    const structure = screen.getByRole('combobox', { name: 'Grain structure' }) as HTMLSelectElement;
    expect(structure.value).toBe('clumped');
    fireEvent.change(structure, { target: { value: 'gritty' } });
    expect(useEditorStore.getState().adjustments.grainStructure).toBe('gritty');
    expect(useEditorStore.getState().adjustments.grainVersion).toBe(2);
  });

  it('copies and resets each effect tool independently and exposes the saved master bypass', () => {
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        glowAmount: 20,
        halationAmount: 10,
        flareAmount: 5,
        vignetteAmount: -20,
        grainAmount: 30,
        sectionVisibility: { ...INITIAL_ADJUSTMENTS.sectionVisibility, effects: false }
      }
    });
    mount();
    openGroups();
    expect(screen.getByRole('button', { name: 'Effects' }).getAttribute('aria-pressed')).toBe('false');
    fireEvent.click(screen.getByRole('button', { name: 'Effects' }));
    expect(useEditorStore.getState().adjustments.sectionVisibility.effects).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: 'Effects' }));
    expect(useEditorStore.getState().adjustments.sectionVisibility.effects).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: 'Effects' }));
    fireEvent.click(screen.getByRole('button', { name: 'Copy and apply Light effects' }), { altKey: true });
    expect(useEditorStore.getState().toolClipboard?.values).toEqual({
      glowAmount: 20,
      halationAmount: 10,
      flareAmount: 5
    });
    fireEvent.click(screen.getByRole('button', { name: 'Reset Light effects' }));
    const a = useEditorStore.getState().adjustments;
    expect([a.glowAmount, a.halationAmount, a.flareAmount]).toEqual([0, 0, 0]);
    expect([a.vignetteAmount, a.grainAmount]).toEqual([-20, 30]);
    expect(screen.getByRole('button', { name: 'Copy and apply LUT' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Reset LUT' })).toBeTruthy();
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    fireEvent.click(screen.getByRole('button', { name: 'Effects' }));
    expect(useEditorStore.getState().adjustments.sectionVisibility.effects).toBe(false);
    expect(useEditorStore.getState().adjustments.grainAmount).toBe(30);
  });

  it('keeps the Even grain of recipes from before the structure choice', () => {
    useEditorStore.setState({
      adjustments: normalizeLoadedAdjustments(
        { ...structuredClone(INITIAL_ADJUSTMENTS), grainAmount: 40, grainStructure: undefined },
        true
      )
    });
    mount();
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    openGroups();
    const structure = screen.getByRole('combobox', { name: 'Grain structure' }) as HTMLSelectElement;
    expect(structure.value).toBe('even');
    edit('Grain', 0);
    edit('Grain', 25);
    expect(useEditorStore.getState().adjustments.grainStructure).toBe('even');
  });

  it('marks mixer and opacity drags interactive and flushes release', () => {
    mount();
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Color' }));
    openGroups();
    const hue = screen.getByRole('slider', { name: 'Hue' });
    fireEvent.pointerDown(hue);
    expect(useEditorStore.getState().isSliderDragging).toBe(true);
    fireEvent.change(hue, { target: { value: 25 } });
    fireEvent.pointerUp(hue);
    expect(useEditorStore.getState().isSliderDragging).toBe(false);
    expect(useEditorStore.getState().adjustments.hsl.reds.hue).toBe(25);
    fireEvent.click(screen.getByRole('button', { name: 'Layers & masks' }));
    fireEvent.click(screen.getByRole('button', { name: 'New radial gradient layer' }));
    const opacity = screen.getByRole('slider', { name: 'Opacity' });
    fireEvent.pointerDown(opacity);
    expect(useEditorStore.getState().isSliderDragging).toBe(true);
    fireEvent.change(opacity, { target: { value: 35 } });
    fireEvent.pointerCancel(opacity);
    expect(useEditorStore.getState().adjustments.masks[0].opacity).toBe(35);
    expect(useEditorStore.getState().isSliderDragging).toBe(false);
  });

  it('applies a real crop immediately and preserves it when unlocking its ratio', () => {
    mount();
    fireEvent.click(screen.getByRole('button', { name: 'Crop, geometry & lens' }));
    const ratio = screen.getByRole('combobox', { name: 'Crop aspect ratio' });
    fireEvent.change(ratio, { target: { value: '1' } });
    expect(useEditorStore.getState().adjustments.crop).toEqual({
      unit: 'px',
      x: 1000,
      y: 0,
      width: 4000,
      height: 4000
    });
    fireEvent.change(ratio, { target: { value: '0' } });
    expect(useEditorStore.getState().adjustments.crop?.width).toBe(4000);
    fireEvent.click(screen.getByRole('button', { name: 'Reset Crop' }));
    expect(useEditorStore.getState().adjustments.crop).toBeNull();
  });

  it('does not permit a seventeenth GPU curve point', () => {
    const curves = structuredClone(INITIAL_ADJUSTMENTS.curves);
    curves.luma = [...Array.from({ length: 15 }, (_, x) => ({ x, y: x })), { x: 255, y: 255 }];
    useEditorStore.setState({
      adjustments: { ...structuredClone(INITIAL_ADJUSTMENTS), curves }
    });
    mount();
    openGroups();
    const curve = screen.getByRole('group', { name: /^RGB point curve/ });
    Object.assign(curve, {
      getScreenCTM: () => ({ inverse: () => ({ a: 1, b: 0, c: 0, d: 1, e: 0, f: 0 }) })
    });
    fireEvent.pointerDown(curve, { button: 0, clientX: 100, clientY: 200 });
    expect(useEditorStore.getState().adjustments.curves.luma).toHaveLength(16);
    expect(useEditorStore.getState().isSliderDragging).toBe(false);
  });

  it('edits the Luminance curve in its own channel', () => {
    mount();
    openGroups();
    fireEvent.click(screen.getByRole('button', { name: 'Luminance' }));
    const curve = screen.getByRole('group', { name: /^luminance point curve/ });
    Object.assign(curve, {
      getScreenCTM: () => ({ inverse: () => ({ a: 1, b: 0, c: 0, d: 1, e: 0, f: 0 }) })
    });
    curve.setPointerCapture = vi.fn();
    fireEvent.pointerDown(curve, { button: 0, clientX: 100, clientY: 135 });
    const { curves } = useEditorStore.getState().adjustments;
    // A new point on a neutral Luminance curve; the RGB curve stays.
    expect(curves.luminance).toEqual([
      { x: 0, y: 0 },
      { x: 100, y: 120 },
      { x: 255, y: 255 }
    ]);
    expect(curves.luma).toEqual(INITIAL_ADJUSTMENTS.curves.luma);
    fireEvent.pointerCancel(curve);
  });

  it('draws a long Luminance curve as it renders, cut after 16 points', () => {
    // Twenty points (an import); the renderer takes the first 16, ending
    // at (150, 150), so the drawn curve holds 150 from there.
    const luminance = [
      ...Array.from({ length: 16 }, (_, i) => ({ x: i * 10, y: i * 10 })),
      { x: 200, y: 240 },
      { x: 220, y: 250 },
      { x: 240, y: 252 },
      { x: 255, y: 255 }
    ];
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        curves: { ...INITIAL_ADJUSTMENTS.curves, luminance, version: 3 }
      }
    });
    mount();
    openGroups();
    fireEvent.click(screen.getByRole('button', { name: 'Luminance' }));
    const curve = screen.getByRole('group', { name: /^luminance point curve/ });
    const line = curve.querySelector('polyline.curve-line')!;
    const drawn = line
      .getAttribute('points')!
      .split(' ')
      .map((p) => p.split(',').map(Number));
    const [, y] = drawn[drawn.length - 1];
    expect(255 - y).toBeCloseTo(150, 5);
    cleanup();
    // A long curve that changes nothing renders as none: drawn neutral,
    // not cut after its 16th point.
    const identity = Array.from({ length: 20 }, (_, i) => ({ x: (i * 255) / 19, y: (i * 255) / 19 }));
    useEditorStore.setState({
      adjustments: {
        ...structuredClone(INITIAL_ADJUSTMENTS),
        curves: { ...INITIAL_ADJUSTMENTS.curves, luminance: identity, version: 3 }
      }
    });
    mount();
    openGroups();
    fireEvent.click(screen.getByRole('button', { name: 'Luminance' }));
    const neutral = screen
      .getByRole('group', { name: /^luminance point curve/ })
      .querySelector('polyline.curve-line')!
      .getAttribute('points')!
      .split(' ')
      .map((p) => p.split(',').map(Number));
    for (const [x, py] of neutral) expect(255 - py).toBeCloseTo(x, 5);
  });

  it('draws a dragged curve point at every move, before the store commits it', () => {
    // Drag moves render as drafts and commit every COMMIT_INTERVAL_MS.
    const unregister = registerSliderDraftRenderer(() => true);
    mount();
    openGroups();
    const curve = screen.getByRole('group', { name: /^RGB point curve/ });
    Object.assign(curve, {
      getScreenCTM: () => ({ inverse: () => ({ a: 1, b: 0, c: 0, d: 1, e: 0, f: 0 }) })
    });
    curve.setPointerCapture = vi.fn();
    curve.hasPointerCapture = vi.fn(() => false);
    fireEvent.pointerDown(curve, { button: 0, clientX: 128, clientY: 127 });
    const drawnAt = (x: number) => {
      const points = curve
        .querySelector('polyline.curve-line')!
        .getAttribute('points')!
        .split(' ')
        .map((p) => p.split(',').map(Number));
      return 255 - points.find(([px]) => px === x)![1];
    };
    for (const [move, y] of [
      [1, 160],
      [2, 180],
      [3, 200]
    ] as const) {
      vi.advanceTimersByTime(16);
      fireEvent.pointerMove(curve, { buttons: 1, clientX: 128, clientY: 255 - y });
      const point = curve.querySelectorAll('circle.curve-point')[1];
      expect(Number(point.getAttribute('cy')), `move ${move}`).toBe(255 - y);
      // The line passes the point (sampled at x 127.5, beside it).
      expect(Math.abs(drawnAt(127.5) - y)).toBeLessThan(2);
    }
    // The store holds the drag's start until its commit; the drag ends with
    // its last move.
    expect(useEditorStore.getState().adjustments.curves.luma[1].y).toBe(128);
    fireEvent.pointerUp(curve);
    expect(useEditorStore.getState().adjustments.curves.luma[1]).toEqual({ x: 128, y: 200 });
    unregister();
  });

  it('draws the region curve under the tone curve at every region slider move', () => {
    const unregister = registerSliderDraftRenderer(() => true);
    mount();
    openGroups();
    const curve = screen.getByRole('group', { name: /^RGB point curve/ });
    const region = () => curve.querySelector('polyline.curve-region')?.getAttribute('points') ?? null;
    expect(region()).toBeNull();
    const slider = screen.getByRole('slider', { name: 'Region curve highlights' });
    fireEvent.pointerDown(slider);
    fireEvent.change(slider, { target: { value: '40' } });
    const first = region();
    expect(first).not.toBeNull();
    vi.advanceTimersByTime(16);
    fireEvent.change(slider, { target: { value: '80' } });
    expect(region()).not.toBe(first);
    // Not committed yet: drawn from the drag's draft.
    expect(useEditorStore.getState().adjustments.regionCurve?.highlights ?? 0).toBe(0);
    fireEvent.pointerUp(slider);
    expect(useEditorStore.getState().adjustments.regionCurve?.highlights).toBe(80);
    unregister();
  });

  it("makes a press beside a slider's thumb and its drag one undo step", () => {
    // Codex r1: the jump to the pointer went out before the drag began, so
    // it became a history step of its own and Undo stopped at it.
    mount();
    const slider = screen.getByRole('slider', { name: 'Exposure' }) as HTMLInputElement;
    vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue({
      left: -1.5,
      top: 0,
      width: 112,
      height: 20
    } as DOMRect);
    slider.setPointerCapture = vi.fn();
    const exposure = () => useEditorStore.getState().adjustments.exposure;
    fireEvent.pointerDown(slider, { button: 0, clientX: 14.5, clientY: 10 });
    // Long enough for the drag's drafts to be committed on the way.
    for (const x of [19.5, 24.5]) {
      act(() => vi.advanceTimersByTime(300));
      fireEvent.pointerMove(slider, { clientX: x, clientY: 10 });
    }
    fireEvent.pointerUp(slider);
    expect(exposure()).toBe(-3);
    act(() => debouncedSetHistory.flush());
    act(() => useEditorStore.getState().undo());
    expect(exposure()).toBe(0);
  });

  it('ends a curve drag on cancellation and unmount', () => {
    const view = mount();
    openGroups();
    const curve = screen.getByRole('group', { name: /^RGB point curve/ });
    Object.assign(curve, {
      getScreenCTM: () => ({ inverse: () => ({ a: 1, b: 0, c: 0, d: 1, e: 0, f: 0 }) })
    });
    curve.setPointerCapture = vi.fn();
    fireEvent.pointerDown(curve, { button: 0, clientX: 120, clientY: 120 });
    expect(useEditorStore.getState().isSliderDragging).toBe(true);
    fireEvent.pointerCancel(curve);
    expect(useEditorStore.getState().isSliderDragging).toBe(false);
    fireEvent.pointerDown(curve, { button: 0, clientX: 120, clientY: 120 });
    view.unmount();
    expect(useEditorStore.getState().isSliderDragging).toBe(false);
  });

  it('leaves recipes unchanged when no photograph is selected', () => {
    mount();
    openGroups();
    act(() => useEditorStore.setState({ selectedImage: null }));
    const before = useEditorStore.getState().adjustments;
    fireEvent.doubleClick(screen.getByText('Brightness', { selector: 'label' }));
    fireEvent.click(screen.getByRole('button', { name: 'Reset Vignette' }));
    expect(useEditorStore.getState().adjustments).toBe(before);
  });
});

describe('Base characteristics curve (Capture One)', () => {
  it('chooses the curve for RAW photographs and resets it', () => {
    mount();
    openGroups();
    const curve = screen.getByRole('combobox', { name: 'Curve' }) as HTMLSelectElement;
    expect(curve.value).toBe('standard');
    fireEvent.change(curve, { target: { value: 'highContrast' } });
    expect(useEditorStore.getState().adjustments.baseCurve).toBe('highContrast');
    fireEvent.click(screen.getByRole('button', { name: 'Reset Base characteristics' }));
    expect(useEditorStore.getState().adjustments.baseCurve).toBe('standard');
  });

  it('is not offered for non-RAW photographs', () => {
    useEditorStore.setState((state) => ({
      selectedImage: { ...state.selectedImage!, path: '/qa/photo.jpg', isRaw: false }
    }));
    mount();
    openGroups();
    expect(screen.queryByRole('combobox', { name: 'Curve' })).toBeNull();
  });
});

describe('Capture One-style layer masks', () => {
  const image = { width: 6000, height: 4000 } as SelectedImage;
  const withRadialLayer = () => {
    const radial = createSubMask(Mask.Radial, image);
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = [
      { ...structuredClone(INITIAL_MASK_CONTAINER), id: 'layer', name: 'Layer 1', subMasks: [radial] }
    ];
    useEditorStore.setState({ adjustments, activeMaskContainerId: 'layer', activeMaskId: radial.id });
    useUIStore.setState({ activePanel: Panel.Masks });
    return radial;
  };
  const layer = () => useEditorStore.getState().adjustments.masks[0];

  it('toggles a linear band and edits its dimensions without changing the old gradient', () => {
    const linear = createSubMask(Mask.Linear, image);
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = [
      { ...structuredClone(INITIAL_MASK_CONTAINER), id: 'layer', name: 'Layer 1', subMasks: [linear] }
    ];
    useEditorStore.setState({ adjustments, activeMaskContainerId: 'layer', activeMaskId: linear.id });
    useUIStore.setState({ activePanel: Panel.Masks });
    mount();
    const original = structuredClone(linear.parameters);
    const toggle = screen.getByRole('checkbox', { name: 'Two-sided band' });
    fireEvent.click(toggle);
    expect(layer().subMasks[0].parameters.band).toBeDefined();
    for (const [name, value] of [
      ['Band width value (px)', '120'],
      ['Feather value (px)', '30']
    ]) {
      const input = screen.getByRole('textbox', { name });
      fireEvent.focus(input);
      fireEvent.change(input, { target: { value } });
      fireEvent.blur(input);
    }
    expect(layer().subMasks[0].parameters.band).toEqual({ width: 120, feather: 30 });
    fireEvent.click(toggle);
    expect(layer().subMasks[0].parameters).toEqual(original);
  });

  it("sets a radial mask's feathering from the Layers panel", () => {
    const radial = withRadialLayer();
    mount();
    const input = screen.getByRole('textbox', { name: 'Feather value (%)' });
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: '20' } });
    fireEvent.blur(input);
    expect(layer().subMasks.find((m) => m.id === radial.id)?.parameters.feather).toBe(0.2);
  });

  it('draws and erases with brush components that keep the gradient editable', () => {
    const radial = withRadialLayer();
    mount();
    fireEvent.click(screen.getByRole('button', { name: /Draw/ }));
    const additive = layer().subMasks.find((m) => m.type === Mask.Brush && m.mode === SubMaskMode.Additive);
    expect(additive).toBeTruthy();
    expect(useEditorStore.getState().activeMaskId).toBe(additive!.id);
    fireEvent.click(screen.getByRole('button', { name: /Erase/ }));
    const subtractive = layer().subMasks.find((m) => m.type === Mask.Brush && m.mode === SubMaskMode.Subtractive);
    expect(subtractive).toBeTruthy();
    expect(useEditorStore.getState().activeMaskId).toBe(subtractive!.id);
    // Drawing again reuses the existing component; the radial stays parametric.
    fireEvent.click(screen.getByRole('button', { name: /Draw/ }));
    expect(layer().subMasks).toHaveLength(3);
    expect(layer().subMasks[0]).toEqual(radial);
  });

  it("sets a layer's Defringe (Lightroom's local Defringe)", () => {
    withRadialLayer();
    useEditorStore.setState({ activeMaskId: null });
    mount();
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    openGroups();
    edit('Defringe', 60);
    expect(layer().adjustments.defringe).toBe(60);
  });

  it("inverts a layer's mask, after which drawing removes from the inverted coverage", () => {
    withRadialLayer();
    mount();
    fireEvent.click(screen.getByRole('button', { name: /^Invert$/ }));
    expect(layer().invert).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: /Draw/ }));
    const active = layer().subMasks.find((m) => m.id === useEditorStore.getState().activeMaskId);
    expect(active?.mode).toBe(SubMaskMode.Subtractive);
  });

  it('creates radial layers on the outside when Draw Mask Inside is off', () => {
    useSettingsStore.setState({ appSettings: { radialDrawInside: true } as AppSettings });
    useUIStore.setState({ activePanel: Panel.Masks });
    render(
      <ContextMenuProvider>
        <StudioDevelop />
      </ContextMenuProvider>
    );
    openLayersTab();
    fireEvent.contextMenu(screen.getByRole('button', { name: 'New radial gradient layer' }));
    fireEvent.click(screen.getByText('Draw Mask Inside'));
    expect(useSettingsStore.getState().appSettings?.radialDrawInside).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: 'New radial gradient layer' }));
    const added = useEditorStore.getState().adjustments.masks.at(-1)!;
    expect(added.subMasks[0].type).toBe(Mask.Radial);
    expect(added.subMasks[0].invert).toBe(true);
  });
});

describe('per-tool copy and apply (Capture One)', () => {
  it('copies and resets the colour noise filter with the Noise reduction tool, as a full copy and Reset do', () => {
    useEditorStore.setState((state) => ({
      adjustments: { ...state.adjustments, colorNoiseReduction: 40, colorNoiseVersion: 1 }
    }));
    mount();
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    fireEvent.click(screen.getByRole('button', { name: 'Copy and apply Noise reduction' }), { altKey: true });
    expect(useEditorStore.getState().toolClipboard?.values).toMatchObject({
      colorNoiseReduction: 40,
      colorNoiseVersion: 1
    });
    fireEvent.click(screen.getByRole('button', { name: 'Reset Noise reduction' }));
    expect(useEditorStore.getState().adjustments.colorNoiseVersion).toBe(COLOR_NOISE_VERSION);
  });

  it('copies chosen values, applies them to the other selected photos and here', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    const { useLibraryStore } = await import('../../store/useLibraryStore');
    useEditorStore.setState((state) => ({
      adjustments: { ...state.adjustments, exposure: 1.2, contrast: 15 }
    }));
    useLibraryStore.setState({ multiSelectedPaths: ['/qa/photo.dng', '/qa/other.dng'] });
    mount();
    // Option-click copies the whole tool at once.
    fireEvent.click(screen.getByRole('button', { name: 'Copy and apply Exposure' }), { altKey: true });
    expect(useEditorStore.getState().toolClipboard).toMatchObject({
      tool: 'Exposure',
      source: '/qa/photo.dng',
      values: { exposure: 1.2, contrast: 15, brightness: 0 }
    });
    expect(useEditorStore.getState().toolClipboard?.values).not.toHaveProperty('highlights');
    fireEvent.click(screen.getByRole('button', { name: 'Copy and apply Exposure' }));
    const dialog = screen.getByRole('dialog', { name: 'Copy and apply Exposure' });
    fireEvent.click(screen.getByRole('checkbox', { name: 'Contrast' }));
    fireEvent.click(screen.getByRole('button', { name: 'Apply (1)' }));
    expect(dialog.isConnected).toBe(false);
    await act(async () => {
      await vi.runAllTimersAsync();
    });
    const applied = vi.mocked(invoke).mock.calls.find(([name]) => name === 'apply_adjustments_to_paths');
    expect(applied?.[1]).toMatchObject({ paths: ['/qa/other.dng'] });
    expect((applied?.[1] as { adjustments: object }).adjustments).not.toHaveProperty('contrast');
    expect((applied?.[1] as { adjustments: object }).adjustments).toHaveProperty('exposure', 1.2);
    // On another photo the copied values can be applied here.
    act(() =>
      useEditorStore.setState({
        selectedImage: {
          path: '/qa/other.dng',
          width: 6000,
          height: 4000,
          isRaw: true,
          isReady: true
        } as SelectedImage,
        adjustments: structuredClone(INITIAL_ADJUSTMENTS)
      })
    );
    fireEvent.click(screen.getByRole('button', { name: 'Copy and apply Exposure' }));
    fireEvent.click(screen.getByRole('button', { name: 'Apply here' }));
    expect(useEditorStore.getState().adjustments.exposure).toBe(1.2);
    useLibraryStore.setState({ multiSelectedPaths: [] });
  });

  it("is not offered for a layer's values", () => {
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = [{ ...structuredClone(INITIAL_MASK_CONTAINER), id: 'l', name: 'L', subMasks: [] }];
    useEditorStore.setState({ adjustments, activeMaskContainerId: 'l' });
    useUIStore.setState({ activePanel: Panel.Masks });
    mount();
    expect(screen.queryByRole('button', { name: 'Copy and apply Exposure' })).toBeNull();
  });
});

describe("tool on/off (Lightroom's eye)", () => {
  it('switches one tool without touching its values or the others', () => {
    useEditorStore.setState((state) => ({
      adjustments: { ...state.adjustments, temperature: 20, saturation: 30 }
    }));
    mount();
    const eye = screen.getByRole('button', { name: 'White balance on' });
    expect(eye.getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(eye);
    const { adjustments } = useEditorStore.getState();
    expect(adjustments.sectionVisibility.whiteBalance).toBe(false);
    expect(adjustments.sectionVisibility.color).toBe(true);
    expect(adjustments.temperature).toBe(20);
    expect(screen.getByRole('button', { name: 'White balance on' }).getAttribute('aria-pressed')).toBe('false');
    fireEvent.click(screen.getByRole('button', { name: 'White balance on' }));
    expect(useEditorStore.getState().adjustments.sectionVisibility.whiteBalance).toBe(true);
  });
});
