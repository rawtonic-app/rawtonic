// @ts-expect-error node:fs is untyped in the frontend tsconfig
import { readFileSync } from 'node:fs';
import '../../i18n';
import { beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import StudioDevelop from './StudioDevelop';
import { useEditorStore } from '../../store/useEditorStore';
import { useUIStore } from '../../store/useUIStore';
import { debouncedSetHistory } from '../../hooks/useEditorActions';
import {
  INITIAL_ADJUSTMENTS,
  initialAdjustmentsFor,
  normalizeLoadedAdjustments,
  type Adjustments,
  TONE_VERSION
} from '../../utils/adjustments';
import { Panel, type AppSettings, type SelectedImage } from '../ui/AppProperties';
import { Mask } from '../panel/right/Masks';
import { useSettingsStore } from '../../store/useSettingsStore';
import { ContextMenuProvider } from '../../context/ContextMenuContext';
import { createSubMask } from '../../utils/maskUtils';
import { INITIAL_MASK_CONTAINER } from '../../utils/adjustments';
import { setupDevelopTest, mount, openLayersTab, openGroups, edit } from './StudioDevelop.testSupport';

// Every test here mounts a big part of the app (jsdom + React): 1-6 s at host load 100 on a fast
// laptop, several times that on a slow loaded host, where the default 5 s limit failed ship runs
// without a defect (UISH2). The limit of this file only; most tests need far less, a hang still fails.
vi.setConfig({ testTimeout: 30_000 });

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn((name: string) => Promise.resolve(name === 'load_metadata' ? {} : undefined))
}));

setupDevelopTest();

describe("face retouch (Capture One's Retouch Faces)", () => {
  const face = (index: number) => ({
    id: `face-${index + 1}`,
    crop: [2, 0, 100 + index * 500, 0, 2, 100],
    size: 768,
    eyeDistance: 120,
    skin: 'data:image/png;base64,',
    underEyes: null,
    blemishes: [{ id: 1, x: 300, y: 300, r: 6, score: 0.9 }],
    kept: [],
    settings: {},
    enabled: true,
    box: [200 + index * 500, 200, 300, 300],
    thumbnail: 'data:image/jpeg;base64,'
  });

  it('finds faces in its tab and keeps them in the recipe once a slider moves', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockImplementation(
      (name: string) =>
        Promise.resolve(
          name === 'analyze_face_retouch'
            ? { frame: '{}', faces: [face(0), face(1)] }
            : name === 'load_metadata'
              ? {}
              : undefined
        ) as never
    );
    mount();
    fireEvent.click(screen.getByRole('button', { name: 'Retouch' }));
    expect(screen.getByText('Finding faces…')).toBeTruthy();
    await act(async () => {
      await vi.runAllTimersAsync();
    });
    const call = vi.mocked(invoke).mock.calls.find(([name]) => name === 'analyze_face_retouch');
    expect(call?.[1]).toMatchObject({ jsAdjustments: { orientationSteps: 0 } });
    // Viewing the tool does not change the photo.
    expect(useEditorStore.getState().adjustments.faceRetouch).toBeNull();
    edit('Face blemishes', 40);
    const retouch = () => useEditorStore.getState().adjustments.faceRetouch!;
    expect(retouch().settings).toEqual({ blemishes: 40 });
    expect(retouch().faces.map((f) => f.id)).toEqual(['face-1', 'face-2']);
    expect(retouch().frame).toBe('{}');
    // One face gets its own value; the others keep all faces' values.
    fireEvent.click(screen.getByRole('radio', { name: 'Face 2' }));
    edit('Face even skin', 70);
    expect(retouch().faces[1].settings).toEqual({ evenSkin: 70 });
    expect(retouch().settings.evenSkin).toBeUndefined();
    // Copy/apply: the same retouch on the other selected photos, the second
    // face's own values sent by its place in the photo.
    const { useLibraryStore } = await import('../../store/useLibraryStore');
    act(() => useLibraryStore.setState({ multiSelectedPaths: ['/qa/photo.dng', '/qa/other.dng'] }));
    fireEvent.click(screen.getByRole('button', { name: 'Apply to 1 selected photo' }));
    const applied = vi.mocked(invoke).mock.calls.find(([name]) => name === 'apply_face_retouch_to_paths');
    expect(applied?.[1]).toMatchObject({
      paths: ['/qa/other.dng'],
      settings: { blemishes: 40 },
      faceSettings: [{ settings: { evenSkin: 70 } }]
    });
    const center = (applied?.[1] as { faceSettings: { center: number[] }[] }).faceSettings[0].center;
    expect(center[0]).toBeCloseTo((700 + 150) / 6000);
    act(() => useLibraryStore.setState({ multiSelectedPaths: [] }));
    fireEvent.click(screen.getByRole('button', { name: 'Use the values of all faces' }));
    expect(retouch().faces[1].settings).toEqual({});
    fireEvent.click(screen.getByRole('button', { name: 'Reset Face retouch' }));
    expect(useEditorStore.getState().adjustments.faceRetouch).toBeNull();
    vi.mocked(invoke).mockImplementation(
      (name: string) => Promise.resolve(name === 'load_metadata' ? {} : undefined) as never
    );
  });
});

describe('what the tools act on (tool tabs vs. the selected layer)', () => {
  const tab = (name: string) => fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name }));
  const withSky = () => {
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = [{ ...structuredClone(INITIAL_MASK_CONTAINER), id: 'sky', name: 'Sky', subMasks: [] }];
    useEditorStore.setState({ adjustments, activeMaskContainerId: 'sky' });
    useUIStore.setState({ activePanel: Panel.Masks });
  };

  it('keeps the selected layer when another tool tab is chosen', () => {
    withSky();
    mount();
    tab('Detail');
    expect(useEditorStore.getState().activeMaskContainerId).toBe('sky');
    expect(useUIStore.getState().activePanel).toBe(Panel.Masks);
    expect(screen.getByRole('status').textContent).toContain('Editing: Sky');
    // A change in that tab goes to the layer, not the photo.
    openGroups();
    edit('Defringe', 30);
    expect(useEditorStore.getState().adjustments.masks[0].adjustments.defringe).toBe(30);
    expect(useEditorStore.getState().adjustments.defringePurpleAmount).toBe(0);
    // Background is an explicit choice.
    fireEvent.click(screen.getByRole('button', { name: 'Edit Background' }));
    expect(useEditorStore.getState().activeMaskContainerId).toBeNull();
    expect(useUIStore.getState().activePanel).toBe(Panel.Adjustments);
    expect(screen.getByRole('status').textContent).toBe('Editing: Background');
  });

  it('says where photo-only tools are and leaves the layer for Crop', () => {
    withSky();
    mount();
    tab('Retouch');
    expect(screen.getByText(/Face retouch works on the whole photo/)).toBeTruthy();
    tab('Crop, geometry & lens');
    expect(useEditorStore.getState().activeMaskContainerId).toBeNull();
    expect(useUIStore.getState().activePanel).toBe(Panel.Crop);
  });

  it('labels the adjustment target above the tools in Adjust and Layers', () => {
    withSky();
    mount();
    const readout = screen.getByText('Editing: Sky');
    expect(readout.closest('.studio-tools-scroll')).toBeNull();
    openLayersTab();
    expect(screen.getByText('Editing: Sky')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Edit Background' }));
    expect(screen.getByText('Editing: Background')).toBeTruthy();
  });

  it('keeps the Adjust tab short while the photo has no layers', () => {
    mount();
    expect(screen.queryByRole('group', { name: 'New layer' })).toBeNull();
    expect(screen.getByText(/No layers yet/)).toBeTruthy();
    // The quick row still makes a layer in one click.
    const quick = screen.getByRole('toolbar', { name: 'Quick new layer' });
    fireEvent.click(within(quick).getByRole('button', { name: 'New subject layer' }));
    expect(useEditorStore.getState().adjustments.masks[0].subMasks[0].type).toBe(Mask.AiForeground);
  });
});

describe('tool tabs', () => {
  it('shows every tool in one tab only (Snapshots and History in all of them)', () => {
    mount();
    const seen = new Map<string, string>();
    const twice: string[] = [];
    for (const name of ['Adjustments', 'Color', 'Detail', 'Crop, geometry & lens', 'Retouch']) {
      fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name }));
      for (const group of document.querySelectorAll<HTMLElement>('[data-tool-title]')) {
        const tool = group.dataset.toolTitle!;
        if (tool === 'History' || tool === 'Snapshots') continue;
        if (seen.has(tool)) twice.push(`${tool}: ${seen.get(tool)} + ${name}`);
        else seen.set(tool, name);
      }
    }
    expect(twice).toEqual([]);
    expect(seen.get('Exposure')).toBe('Adjustments');
    expect(seen.get('Tone curve')).toBe('Adjustments');
    expect(seen.has('Effects')).toBe(false);
    expect(seen.get('Vignette')).toBe('Adjustments');
    expect(seen.get('Light effects')).toBe('Adjustments');
    expect(seen.get('LUT')).toBe('Adjustments');
    expect(seen.get('Grain')).toBe('Detail');
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Detail' }));
    const order = [...document.querySelectorAll<HTMLElement>('[data-tool-title]')].map((el) => el.dataset.toolTitle);
    expect(order.indexOf('Grain')).toBe(order.indexOf('Noise reduction') + 1);
    expect(seen.get('Color mixer')).toBe('Color');
    expect(seen.get('Lens correction')).toBe('Crop, geometry & lens');
  });
});

it('anchors keyboard copy at its trigger and restores focus after closing', () => {
  mount();
  const trigger = screen.getByRole('button', { name: 'Copy and apply Exposure' });
  trigger.focus();
  vi.spyOn(trigger, 'getBoundingClientRect').mockReturnValue({ left: 400, bottom: 300 } as DOMRect);
  fireEvent.click(trigger, { detail: 0 });
  const panel = screen.getByRole('dialog', { name: 'Copy and apply Exposure' });
  expect(panel.style.left).toBe('400px');
  expect(panel.contains(document.activeElement)).toBe(true);
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  expect(document.activeElement).toBe(trigger);
});

describe('mask display mode hint', () => {
  it.each([
    ['drawing', 'While drawing'],
    ['grayscale', 'Grayscale'],
    ['never', 'Never']
  ] as const)('marks %s and names the mode while options are closed', (mode, label) => {
    useSettingsStore.setState({ appSettings: { maskDisplay: mode } as AppSettings });
    mount();
    openLayersTab();
    openGroups();
    const button = screen.getByRole('button', { name: `Mask display: ${label}` });
    expect(button.title).toBe(`Mask display: ${label}`);
    expect(button.getAttribute('aria-pressed')).toBe('false');
    expect(button.querySelector('.studio-mask-display-dot')?.getAttribute('aria-hidden')).toBe('true');
    fireEvent.click(button);
    const select = screen.getByRole('combobox', { name: 'Mask display' });
    expect((select as HTMLSelectElement).value).toBe(mode);
    fireEvent.change(select, { target: { value: 'always' } });
    expect(button.querySelector('.studio-mask-display-dot')).toBeNull();
    expect(button.getAttribute('aria-label')).toBe('Mask overlay');
    expect(button.title).toBe('Mask overlay: when and how masks are shown');
  });
});

describe("spot removal in the Retouch tab (Lightroom's Remove panel)", () => {
  const tab = (name: string) => fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name }));
  const pressed = () =>
    within(screen.getByRole('navigation'))
      .getAllByRole('button')
      .find((b) => b.getAttribute('aria-pressed') === 'true')?.textContent;

  it('shows the spot settings in the tab; a mode or the button starts the tool, opening the panel passively', () => {
    mount();
    tab('Retouch');
    const group = document.querySelector<HTMLElement>('[data-tool-title="Spot removal"]')!;
    expect(within(group).getByRole('radiogroup', { name: 'Spot mode' })).toBeTruthy();
    // Showing the settings does not start the tool.
    expect(useEditorStore.getState().isSpotToolActive).toBe(false);
    // The button names the tool's key.
    const start = within(group).getByRole('button', { name: /^Start spot removal/ });
    expect(start.textContent).toMatch(/\(Q\)$/);
    fireEvent.click(start);
    expect(useEditorStore.getState().isSpotToolActive).toBe(true);
    fireEvent.click(within(group).getByRole('button', { name: /^End spot removal/ }));
    expect(useEditorStore.getState().isSpotToolActive).toBe(false);
    // Choosing a mode chooses the tool (Lightroom); choosing again keeps it on.
    fireEvent.click(within(group).getByRole('radio', { name: 'Clone' }));
    expect(useEditorStore.getState().spotSettings.mode).toBe('clone');
    expect(useEditorStore.getState().isSpotToolActive).toBe(true);
    fireEvent.click(within(group).getByRole('radio', { name: 'Heal' }));
    expect(useEditorStore.getState().isSpotToolActive).toBe(true);
    // The size only sets what the tool does.
    act(() => useEditorStore.setState({ isSpotToolActive: false }));
    tab('Retouch');
    fireEvent.change(within(group).getByLabelText('Spot size'), { target: { value: '80' } });
    expect(useEditorStore.getState().isSpotToolActive).toBe(false);
    fireEvent.click(within(group).getByRole('button', { name: 'Reset Spot removal' }));
    expect(useEditorStore.getState().spotSettings.mode).toBe('heal');
  });

  it('opens a closed spot removal group when the tool starts', () => {
    mount();
    tab('Retouch');
    const group = document.querySelector<HTMLDetailsElement>('[data-tool-title="Spot removal"]')!;
    act(() => {
      group.open = false;
      group.dispatchEvent(new Event('toggle'));
    });
    expect(group.open).toBe(false);
    act(() => useEditorStore.setState({ isSpotToolActive: true }));
    expect(document.querySelector<HTMLDetailsElement>('[data-tool-title="Spot removal"]')!.open).toBe(true);
  });

  it('opens the Retouch tab with the tool and returns to the tab it came from', () => {
    mount();
    tab('Detail');
    act(() => useEditorStore.setState({ isSpotToolActive: true }));
    expect(pressed()).toBe('Retouch');
    expect(document.querySelector('[data-tool-title="Spot removal"]')).toBeTruthy();
    act(() => useEditorStore.setState({ isSpotToolActive: false }));
    expect(pressed()).toBe('Detail');
    // A tab chosen while the tool is on is kept when it ends.
    act(() => useEditorStore.setState({ isSpotToolActive: true }));
    tab('Color');
    act(() => useEditorStore.setState({ isSpotToolActive: false }));
    expect(pressed()).toBe('Color');
  });

  it('returns to Adjust when started from Crop, which the tool ends', () => {
    useUIStore.setState({ activePanel: Panel.Crop });
    mount();
    expect(pressed()).toBe('Crop');
    act(() => {
      useEditorStore.setState({ isSpotToolActive: true });
      useUIStore.setState({ activePanel: Panel.Adjustments });
    });
    expect(pressed()).toBe('Retouch');
    act(() => useEditorStore.setState({ isSpotToolActive: false }));
    expect(pressed()).toBe('Adjust');
  });
});

describe('Develop column on a laptop screen', () => {
  const isOpen = (title: string) => document.querySelector<HTMLDetailsElement>(`[data-tool-title="${title}"]`)!.open;

  it('folds empty Layers & masks and Snapshots, so White balance and Exposure lead', () => {
    mount();
    expect(isOpen('Layers & masks')).toBe(false);
    expect(isOpen('Snapshots')).toBe(false);
    expect(isOpen('White balance')).toBe(true);
    expect(isOpen('Exposure')).toBe(true);
    // The Layers tab shows its list open.
    openLayersTab();
    expect(isOpen('Layers & masks')).toBe(true);
  });

  it('opens Layers & masks in Adjust when the photo has layers', () => {
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = [{ ...structuredClone(INITIAL_MASK_CONTAINER), id: 'sky', name: 'Sky', subMasks: [] }];
    useEditorStore.setState({ adjustments });
    mount();
    expect(isOpen('Layers & masks')).toBe(true);
  });
});

describe('mask overlay outside the mask tabs', () => {
  const tab = (name: string) => fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name }));
  const outside = () => useEditorStore.getState().maskOverlayOutsideMaskTab;

  it('shows only while drawing in tabs that do not edit masks', () => {
    mount();
    expect(outside()).toBe(false);
    tab('Retouch');
    expect(outside()).toBe(true);
    tab('Color');
    expect(outside()).toBe(true);
    tab('Adjustments');
    expect(outside()).toBe(false);
    tab('Layers & masks');
    expect(outside()).toBe(false);
  });

  it('leaves the automatic overlay to the edits made in those tabs', () => {
    mount();
    tab('Color');
    // A stroke there shows the overlay again ('auto'); the tab still hides
    // it after the stroke.
    act(() => useEditorStore.setState({ maskOverlayAuto: 'auto' }));
    expect(outside()).toBe(true);
    // The layer's first adjustment there hides it; back in Adjust it stays
    // hidden.
    act(() => useEditorStore.setState({ maskOverlayAuto: 'hidden' }));
    tab('Adjustments');
    expect(useEditorStore.getState().maskOverlayAuto).toBe('hidden');
    expect(outside()).toBe(false);
  });
});

describe('Subject starts when the masking tools are reached for', () => {
  const subjectAsked = async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    return vi.mocked(invoke).mock.calls.filter(([name]) => name === 'precompute_ai_foreground_mask').length;
  };
  const layersGroup = () => document.querySelector('details[data-tool-title="Layers & masks"]') as HTMLDetailsElement;
  beforeEach(async () => {
    const { resetAiMaskSession } = await import('../../hooks/useAiMasking');
    resetAiMaskSession();
    const { invoke } = await import('@tauri-apps/api/core');
    vi.mocked(invoke).mockClear();
  });

  it('unfolding Layers & masks in Adjust starts Subject; a folded group does not', async () => {
    mount();
    expect(layersGroup().open).toBe(false);
    expect(await subjectAsked()).toBe(0);
    // The header click: the browser opens the details, then fires toggle.
    act(() => {
      layersGroup().open = true;
      fireEvent(layersGroup(), new Event('toggle'));
    });
    expect(await subjectAsked()).toBe(1);
  });

  it("an open group that the photo's layers open is no reach for the tools", async () => {
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = [{ ...structuredClone(INITIAL_MASK_CONTAINER), id: 'layer', subMasks: [] }];
    useEditorStore.setState({ adjustments });
    mount();
    expect(layersGroup().open).toBe(true);
    fireEvent(layersGroup(), new Event('toggle'));
    expect(await subjectAsked()).toBe(0);
  });

  it('the Layers tab starts Subject on the press', async () => {
    mount();
    const tab = within(screen.getByRole('navigation')).getByRole('button', { name: 'Layers & masks' });
    fireEvent.pointerDown(tab);
    expect(await subjectAsked()).toBe(1);
  });
});

describe('Group reset', () => {
  const setEdit = (patch: Record<string, unknown>) =>
    act(() => {
      useEditorStore.setState((state) => ({ adjustments: { ...state.adjustments, ...patch } }));
      debouncedSetHistory.cancel();
      useEditorStore.getState().resetHistory(useEditorStore.getState().adjustments);
    });
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const adjustments = () => useEditorStore.getState().adjustments as Record<string, any>;
  const step = () => {
    const { history, historyIndex } = useEditorStore.getState();
    return history[historyIndex];
  };
  const inColor = () => {
    fireEvent.click(within(screen.getByRole('navigation')).getByRole('button', { name: 'Color' }));
    openGroups();
  };

  it('the Presence reset button resets its sliders only, as one undo step named "Reset Presence"', async () => {
    const { historyStepName } = await import('./historyLabels');
    const { default: i18n } = await import('i18next');
    setEdit({ clarity: 30, dehaze: -20, vibrance: 40, saturation: -10, exposure: 0.7, contrast: 25 });
    mount();
    openGroups();
    const stepsBefore = useEditorStore.getState().history.length;
    fireEvent.click(screen.getByRole('button', { name: 'Reset Presence' }));
    const now = adjustments();
    expect([now.clarity, now.dehaze, now.vibrance, now.saturation]).toEqual([0, 0, 0, 0]);
    // No other group is touched.
    expect([now.exposure, now.contrast]).toEqual([0.7, 25]);
    expect(useEditorStore.getState().history.length).toBe(stepsBefore + 1);
    expect(historyStepName(step(), i18n.t.bind(i18n))).toBe('Reset Presence');
    act(() => useEditorStore.getState().undo());
    expect([adjustments().clarity, adjustments().vibrance, adjustments().exposure]).toEqual([30, 40, 0.7]);
  });

  it('a plain click or Alt-click on the group name does not reset', () => {
    setEdit({ clarity: 30 });
    mount();
    openGroups();
    fireEvent.click(screen.getByText('Presence', { selector: '.studio-tool-name' }));
    fireEvent.click(screen.getByText('Presence', { selector: '.studio-tool-name' }), {
      altKey: true
    });
    expect(adjustments().clarity).toBe(30);
  });

  it('offers "Reset group" in the group context menu and shows the Solo hint on the group name', () => {
    setEdit({ shadows: 40, whites: -15, clarity: 30 });
    render(
      <ContextMenuProvider>
        <StudioDevelop />
      </ContextMenuProvider>
    );
    openGroups();
    const name = screen.getByText('Dynamic range', { selector: '.studio-tool-name' });
    expect(name.getAttribute('title')).toBe('Alt/Option-click to open only this tool');
    fireEvent.contextMenu(name);
    fireEvent.click(screen.getByText('Reset group'));
    expect([adjustments().shadows, adjustments().whites]).toEqual([0, 0]);
    expect(adjustments().clarity).toBe(30);
  });

  it('White balance goes back to As Shot with its version keys, none while a layer uses the slider', () => {
    setEdit({ temperature: 35, tint: -12, temperatureVersion: 1, tintVersion: 1 });
    mount();
    openGroups();
    const reset = () => screen.getByRole('button', { name: 'Reset White balance' });
    fireEvent.click(reset());
    expect([adjustments().temperature, adjustments().tint]).toEqual([0, 0]);
    expect(adjustments().temperatureVersion).toBe(initialAdjustmentsFor(true).temperatureVersion);
    expect(adjustments().tintVersion).toBe(initialAdjustmentsFor(true).tintVersion);
    act(() => useEditorStore.getState().undo());
    // A layer uses Temperature: the photo's response (version key) must stay.
    const layer = { ...structuredClone(INITIAL_MASK_CONTAINER), id: 'l1', adjustments: { temperature: 20 } };
    setEdit({ temperature: 35, tint: -12, temperatureVersion: 1, tintVersion: 1, masks: [layer] });
    fireEvent.click(reset());
    expect([adjustments().temperature, adjustments().tint]).toEqual([0, 0]);
    expect(adjustments().temperatureVersion).toBe(1);
    expect(adjustments().tintVersion).toBe(initialAdjustmentsFor(true).tintVersion);
    expect(adjustments().masks[0].adjustments.temperature).toBe(20);
  });

  it('Color mixer resets all 24 values (every band, hue, saturation, luminance) and nothing else', () => {
    const hsl = structuredClone(INITIAL_ADJUSTMENTS.hsl) as unknown as Record<string, Record<string, number>>;
    for (const band of Object.keys(hsl)) Object.keys(hsl[band]).forEach((k) => (hsl[band][k] = 12));
    setEdit({ hsl, vibrance: 33 });
    mount();
    inColor();
    fireEvent.click(screen.getByRole('button', { name: 'Reset Color mixer' }));
    expect(adjustments().hsl).toEqual(INITIAL_ADJUSTMENTS.hsl);
    expect(Object.keys(adjustments().hsl)).toHaveLength(8);
    expect(adjustments().vibrance).toBe(33);
    act(() => useEditorStore.getState().undo());
    expect(adjustments().hsl.blues.saturation).toBe(12);
  });

  it('Black & white resets its 8-channel mix and leaves the colour mixer alone', () => {
    const gray = { red: 10, orange: 20, yellow: -30, green: 5, aqua: 6, blue: -7, purple: 8, magenta: 9 };
    const hsl = structuredClone(INITIAL_ADJUSTMENTS.hsl) as unknown as Record<string, Record<string, number>>;
    hsl.reds.hue = 9;
    setEdit({ blackAndWhite: true, grayMixer: gray, hsl });
    mount();
    inColor();
    fireEvent.click(screen.getByRole('button', { name: 'Reset Black & white' }));
    expect(adjustments().grayMixer).toEqual(INITIAL_ADJUSTMENTS.grayMixer);
    expect(adjustments().hsl.reds.hue).toBe(9);
  });

  it("names the reset of a layer's group, which changes only that layer", async () => {
    const { historyStepName } = await import('./historyLabels');
    const { default: i18n } = await import('i18next');
    mount();
    openLayersTab();
    fireEvent.click(screen.getByRole('button', { name: 'New linear gradient layer' }));
    openGroups();
    edit('Brightness', -0.25);
    expect(adjustments().masks[0].adjustments.brightness).toBe(-0.25);
    fireEvent.click(screen.getByRole('button', { name: 'Reset Exposure' }));
    expect(adjustments().masks[0].adjustments.brightness).toBe(0);
    expect(historyStepName(step(), i18n.t.bind(i18n))).toBe('Reset Exposure');
  });

  it('keeps the saved Contrast response when resetting Dynamic range', () => {
    useEditorStore.setState((state) => ({ selectedImage: { ...state.selectedImage!, isRaw: true } }));
    setEdit(
      normalizeLoadedAdjustments(
        { toneVersion: 14, contrast: 35, shadows: 30, masks: [] } as unknown as Adjustments,
        true
      )
    );
    mount();
    openGroups();
    fireEvent.click(screen.getByRole('button', { name: 'Reset Dynamic range' }));
    expect(adjustments()).toMatchObject({ toneVersion: 30, contrast: 35, shadows: 0 });
  });

  it("the photo's Exposure reset preserves migrated Shadows", () => {
    const layerOf = (adjustments: Record<string, number>) => ({
      ...structuredClone(INITIAL_MASK_CONTAINER),
      id: 'l',
      name: 'l',
      subMasks: [createSubMask(Mask.Linear, { width: 6000, height: 4000 } as SelectedImage)],
      adjustments: { ...structuredClone(INITIAL_MASK_CONTAINER.adjustments), ...adjustments }
    });
    setEdit(
      normalizeLoadedAdjustments(
        {
          toneVersion: 20,
          exposure: 0.5,
          shadows: 30,
          masks: [layerOf({ shadows: 61, whites: 40 })]
        } as unknown as Adjustments,
        true
      )
    );
    mount();
    openGroups();
    fireEvent.click(screen.getByRole('button', { name: 'Reset Dynamic range' }));
    expect(adjustments().toneVersion).toBe(30);
    expect(adjustments().exposure).toBe(0.5);
    expect(adjustments().shadows).toBe(0);
    expect(adjustments().masks[0].adjustments.shadows).toBe(50);
    expect(adjustments().masks[0].adjustments.whites).toBe(40);
  });

  it("the photo's Dynamic range reset preserves layer Whites", () => {
    const layerOf = (adjustments: Record<string, number>) => ({
      ...structuredClone(INITIAL_MASK_CONTAINER),
      id: 'l',
      name: 'l',
      subMasks: [createSubMask(Mask.Linear, { width: 6000, height: 4000 } as SelectedImage)],
      adjustments: { ...structuredClone(INITIAL_MASK_CONTAINER.adjustments), ...adjustments }
    });
    setEdit(
      normalizeLoadedAdjustments(
        {
          toneVersion: 20,
          exposure: 0.5,
          shadows: 30,
          masks: [layerOf({ whites: 40, shadows: -20 })]
        } as unknown as Adjustments,
        true
      )
    );
    mount();
    openGroups();
    fireEvent.click(screen.getByRole('button', { name: 'Reset Dynamic range' }));
    expect(adjustments().toneVersion).toBe(30);
    expect(adjustments().exposure).toBe(0.5);
    expect(adjustments().shadows).toBe(0);
    expect(adjustments().masks[0].adjustments.whites).toBe(40);
    expect(adjustments().masks[0].adjustments.shadows).toBe(-20);
  });

  it("a slider's develop default on an edit of another tone version keeps the default's amount", () => {
    act(() =>
      useEditorStore.setState((state) => ({
        selectedImage: {
          ...state.selectedImage!,
          isRaw: true,
          photoDefaults: {
            camera: null,
            resolved: { levels: ['global'], settings: { shadows: 50, toneVersion: TONE_VERSION } }
          }
        } as SelectedImage
      }))
    );
    setEdit(normalizeLoadedAdjustments({ toneVersion: 20, shadows: 10 } as unknown as Adjustments, true));
    mount();
    openGroups();
    fireEvent.doubleClick(screen.getByRole('slider', { name: 'Shadows' }));
    expect(adjustments().shadows).toBe(50);
    expect(adjustments().toneVersion).toBe(30);
  });

  it("the photo's Dynamic range reset preserves migrated layer Shadows", () => {
    const layer = {
      ...structuredClone(INITIAL_MASK_CONTAINER),
      id: 'l',
      name: 'l',
      subMasks: [createSubMask(Mask.Linear, { width: 6000, height: 4000 } as SelectedImage)],
      adjustments: { ...structuredClone(INITIAL_MASK_CONTAINER.adjustments), shadows: 61 }
    };
    setEdit(
      normalizeLoadedAdjustments({ toneVersion: 19, exposure: 0.5, masks: [layer] } as unknown as Adjustments, true)
    );
    mount();
    openGroups();
    fireEvent.click(screen.getByRole('button', { name: 'Reset Dynamic range' }));
    expect(adjustments().exposure).toBe(0.5);
    expect(adjustments().toneVersion).toBe(30);
    expect(adjustments().masks[0].adjustments.shadows).toBe(50);
    setEdit(normalizeLoadedAdjustments({ toneVersion: 19, exposure: 0.5, masks: [] } as unknown as Adjustments, true));
    fireEvent.click(screen.getByRole('button', { name: 'Reset Dynamic range' }));
    expect(adjustments().toneVersion).toBe(TONE_VERSION);
  });

  it('a reset of values already at their defaults names no step', async () => {
    const { historyStepName } = await import('./historyLabels');
    const { default: i18n } = await import('i18next');
    mount();
    openGroups();
    const presence = () => screen.getByRole('button', { name: 'Reset Presence' });
    // The first reset takes the new edit's version keys; the second finds nothing to change.
    fireEvent.click(presence());
    const first = step();
    fireEvent.click(presence());
    expect(step()).not.toBe(first);
    expect(historyStepName(step(), i18n.t.bind(i18n))).toBeNull();
  });
});

// jsdom cannot lay out or perform native wheel/scrollbar scrolling. These
// checks cover the height contract and event cancellation; Windows QA covers
// the browser's actual scroll range and real mouse input.
// 0.85–1.3 s whole-test duration in three full runs at host load 5–30 (vitest JSON, FTT1 2026-11-29): the whole stylesheet
// in jsdom at every scale. It timed out at 5 s in a one-worker ship run on a busy host; 15 s is headroom, not a prediction.
it('bounds the Adjust scroller through flex sizing at every interface scale', { timeout: 15_000 }, () => {
  const css = readFileSync('src/components/studio/studio.css', 'utf8') as string;
  const style = document.createElement('style');
  style.textContent = css;
  document.head.append(style);
  onTestFinished(() => style.remove());
  const { container } = mount();
  const panel = document.createElement('aside');
  panel.className = 'studio-primary-panel is-develop';
  container.before(panel);
  panel.append(container);
  onTestFinished(() => panel.remove());
  for (const scale of [0.75, 0.875, 1, 1.125, 1.25, 1.5]) {
    panel.style.setProperty('--ui-scale', String(scale));
    expect(getComputedStyle(panel).display).toBe('flex');
    expect(getComputedStyle(panel).flexDirection).toBe('column');
    const develop = getComputedStyle(container.querySelector('.studio-develop')!);
    expect(develop.flexGrow).toBe('1');
    expect(develop.minHeight).toBe('0px');
    const scroll = getComputedStyle(container.querySelector('.studio-tools-scroll')!);
    expect(scroll.overflow).toBe('auto');
    expect(scroll.minHeight).toBe('0px');
    expect(scroll.flexGrow).toBe('1');
  }
  const slider = screen.getAllByRole('slider')[0];
  slider.focus();
  const before = useEditorStore.getState().adjustments;
  expect(fireEvent.wheel(slider, { deltaY: 120, cancelable: true })).toBe(true);
  expect(useEditorStore.getState().adjustments).toBe(before);
});
